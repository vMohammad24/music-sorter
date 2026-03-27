mod cache;
mod export;
mod quality;
mod upload;

use anyhow::{Context, Result};
use cache::{AudioCache, CachedAudioInfo};
use clap::{Parser, Subcommand};
use colored::Colorize;
use export::{DuplicateGroup, DuplicateReport, FileInfo};
use indicatif::{ProgressBar, ProgressStyle};
use quality::{MatchType, QualityAssessor};
use rayon::prelude::*;
use sha2::{Digest, Sha256};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::SystemTime;
use symphonia::core::formats::FormatOptions;
use symphonia::core::io::MediaSourceStream;
use symphonia::core::meta::MetadataOptions;
use symphonia::core::probe::Hint;
use walkdir::WalkDir;

#[derive(Parser)]
#[command(name = "MusicSorter")]
#[command(about = "Advanced music sorter with similarity matching and deduplication", long_about = None)]
struct Cli {
    #[command(subcommand)]
    command: Commands,
}

#[derive(Subcommand)]
enum Commands {
    /// Scan a folder and find duplicate music files
    Scan {
        /// Path to the music folder
        #[arg(short, long)]
        path: PathBuf,

        /// Similarity threshold (0.0-1.0, higher = more strict)
        #[arg(short, long, default_value = "0.95")]
        threshold: f32,

        /// Show detailed output
        #[arg(short, long)]
        verbose: bool,

        /// Export report to JSON
        #[arg(long)]
        export_json: Option<PathBuf>,

        /// Export report to CSV
        #[arg(long)]
        export_csv: Option<PathBuf>,

        /// Export playlist of files to keep
        #[arg(long)]
        export_playlist: Option<PathBuf>,

        /// Disable cache
        #[arg(long)]
        no_cache: bool,
    },
    /// Remove duplicate files
    Dedupe {
        /// Path to the music folder
        #[arg(short, long)]
        path: PathBuf,

        /// Similarity threshold (0.0-1.0)
        #[arg(short, long, default_value = "0.95")]
        threshold: f32,

        /// Dry run (don't actually delete)
        #[arg(short, long)]
        dry_run: bool,

        /// Move duplicates to folder instead of deleting
        #[arg(short, long)]
        move_to: Option<PathBuf>,

        /// Move files to keep (organize mode) - opposite of move-to
        #[arg(long, conflicts_with = "move_to")]
        move_keep_to: Option<PathBuf>,

        /// Export report before deduping
        #[arg(long)]
        export_report: Option<PathBuf>,

        /// Disable cache
        #[arg(long)]
        no_cache: bool,
    },
    /// Manage cache
    Cache {
        #[command(subcommand)]
        operation: CacheOperation,
    },
    /// Upload track to Tidal
    Upload {
        /// Path to the audio file or folder
        #[arg(short, long)]
        path: PathBuf,

        /// Tidal Access Token
        #[arg(short, long)]
        token: String,

        /// Artist ID
        #[arg(short, long)]
        artist_id: String,
    },
    /// Update covers and metadata for existing tracks
    UpdateCovers {
        /// Path to the audio file or folder
        #[arg(short, long)]
        path: PathBuf,

        /// Tidal Access Token
        #[arg(short, long)]
        token: String,

        /// Owner ID (for fetching tracks)
        #[arg(short, long)]
        owner_id: String,
    },
}

#[derive(Subcommand)]
enum CacheOperation {
    /// Show cache statistics
    Stats,
    /// Clear the cache
    Clear,
    /// Clean up entries for deleted files
    Cleanup {
        /// Path to scan for existing files
        #[arg(short, long)]
        path: PathBuf,
    },
}

#[derive(Debug, Clone)]
struct AudioFile {
    path: PathBuf,
    size: u64,
    fingerprint: Vec<u8>,
    duration: Option<f64>,
    bitrate: Option<u32>,
    sample_rate: Option<u32>,
    format: String,
    is_lossless: bool,
    quality_score: f32,
}

impl AudioFile {
    fn new(path: PathBuf, cache: Option<&AudioCache>) -> Result<Self> {
        let metadata = fs::metadata(&path)?;
        let size = metadata.len();
        let modified_time = metadata
            .modified()?
            .duration_since(SystemTime::UNIX_EPOCH)?
            .as_secs() as i64;

        if let Some(cache) = cache {
            if let Some(cached) = cache.get_cached(&path, size, modified_time)? {
                let (_, format_str) = QualityAssessor::detect_format(&path);
                let is_lossless = cached.is_lossless.unwrap_or(false);
                let quality_score = QualityAssessor::calculate_quality_score(
                    &path,
                    cached.bitrate,
                    cached.sample_rate,
                    Some(is_lossless),
                    size,
                );

                return Ok(Self {
                    path,
                    size,
                    fingerprint: cached.fingerprint,
                    duration: cached.duration,
                    bitrate: cached.bitrate,
                    sample_rate: cached.sample_rate,
                    format: format_str,
                    is_lossless,
                    quality_score,
                });
            }
        }

        let fingerprint = Self::compute_fingerprint(&path)?;
        let (duration, bitrate, sample_rate, channels) = Self::extract_audio_info(&path);
        let (audio_format, format_str) = QualityAssessor::detect_format(&path);
        let is_lossless = audio_format == quality::AudioFormat::Lossless;
        let quality_score = QualityAssessor::calculate_quality_score(
            &path,
            bitrate,
            sample_rate,
            Some(is_lossless),
            size,
        );

        if let Some(cache) = cache {
            let cached_info = CachedAudioInfo {
                fingerprint: fingerprint.clone(),
                duration,
                bitrate,
                sample_rate,
                format: Some(format_str.clone()),
                channels,
                is_lossless: Some(is_lossless),
            };
            let _ = cache.store(&path, size, modified_time, &cached_info);
        }

        Ok(Self {
            path,
            size,
            fingerprint,
            duration,
            bitrate,
            sample_rate,
            format: format_str,
            is_lossless,
            quality_score,
        })
    }

    fn compute_fingerprint(path: &Path) -> Result<Vec<u8>> {
        let data = fs::read(path).context("Failed to read audio file")?;
        let mut hasher = Sha256::new();
        hasher.update(&data[..std::cmp::min(data.len(), 1024 * 1024)]);
        Ok(hasher.finalize().to_vec())
    }

    fn extract_audio_info(path: &Path) -> (Option<f64>, Option<u32>, Option<u32>, Option<u32>) {
        let file = match fs::File::open(path) {
            Ok(f) => f,
            Err(_) => return (None, None, None, None),
        };

        let file_size = match file.metadata() {
            Ok(m) => m.len(),
            Err(_) => 0,
        };

        let mss = MediaSourceStream::new(Box::new(file), Default::default());

        let mut hint = Hint::new();
        if let Some(ext) = path.extension().and_then(|e| e.to_str()) {
            hint.with_extension(ext);
        }

        let meta_opts: MetadataOptions = Default::default();
        let fmt_opts: FormatOptions = Default::default();

        let probed = match symphonia::default::get_probe().format(&hint, mss, &fmt_opts, &meta_opts)
        {
            Ok(p) => p,
            Err(_) => {
                return Self::estimate_from_file_size(path, file_size);
            }
        };

        let format = probed.format;
        let track = match format.default_track() {
            Some(t) => t,
            None => {
                return Self::estimate_from_file_size(path, file_size);
            }
        };

        let codec_params = &track.codec_params;

        let mut duration = if let Some(n_frames) = codec_params.n_frames {
            if let Some(sample_rate) = codec_params.sample_rate {
                Some(n_frames as f64 / sample_rate as f64)
            } else {
                None
            }
        } else {
            None
        };

        if duration.is_none() {
            if let Some(tb) = codec_params.time_base {
                if let Some(n_frames) = codec_params.n_frames {
                    duration =
                        Some(tb.calc_time(n_frames).seconds as f64 + tb.calc_time(n_frames).frac);
                }
            }
        }

        let sample_rate = codec_params.sample_rate.or(Some(44100));
        let channels = codec_params.channels.map(|c| c.count() as u32).or(Some(2));

        let bitrate = if let Some(sample_rate) = codec_params.sample_rate {
            if let Some(bits_per_sample) = codec_params.bits_per_sample {
                let ch = codec_params.channels.map(|c| c.count()).unwrap_or(2);
                Some(sample_rate * bits_per_sample * ch as u32)
            } else if let Some(dur) = duration {
                if dur > 0.0 && file_size > 0 {
                    Some(((file_size * 8) as f64 / dur) as u32)
                } else {
                    Self::estimate_bitrate_from_extension(path, file_size)
                }
            } else {
                Self::estimate_bitrate_from_extension(path, file_size)
            }
        } else if let Some(dur) = duration {
            if dur > 0.0 && file_size > 0 {
                Some(((file_size * 8) as f64 / dur) as u32)
            } else {
                Self::estimate_bitrate_from_extension(path, file_size)
            }
        } else {
            Self::estimate_bitrate_from_extension(path, file_size)
        };

        if duration.is_some() && bitrate.is_some() {
            (duration, bitrate, sample_rate, channels)
        } else {
            Self::estimate_from_file_size(path, file_size)
        }
    }

    fn estimate_bitrate_from_extension(path: &Path, file_size: u64) -> Option<u32> {
        let ext = path.extension()?.to_str()?.to_lowercase();

        let avg_duration = 180.0;

        match ext.as_str() {
            "m4a" | "aac" => {
                if file_size > 0 {
                    let estimated_duration = (file_size as f64 / 1024.0 / 1024.0) / 0.8 * 60.0;
                    Some(((file_size * 8) as f64 / estimated_duration.max(avg_duration)) as u32)
                } else {
                    Some(256_000)
                }
            }
            "mp3" => Some(((file_size * 8) as f64 / avg_duration) as u32),
            "flac" | "wav" => Some(1411_000),
            "ogg" | "opus" => Some(192_000),
            _ => None,
        }
    }

    fn estimate_from_file_size(
        path: &Path,
        file_size: u64,
    ) -> (Option<f64>, Option<u32>, Option<u32>, Option<u32>) {
        let ext = path
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("")
            .to_lowercase();

        let (estimated_bitrate, estimated_sample_rate) = match ext.as_str() {
            "m4a" | "aac" => (256_000, 44100),
            "mp3" => (320_000, 44100),
            "flac" | "wav" | "aiff" => (1411_000, 44100),
            "ogg" | "opus" => (192_000, 48000),
            _ => (256_000, 44100),
        };

        let estimated_duration = if file_size > 0 && estimated_bitrate > 0 {
            Some((file_size * 8) as f64 / estimated_bitrate as f64)
        } else {
            None
        };

        (
            estimated_duration,
            Some(estimated_bitrate),
            Some(estimated_sample_rate),
            Some(2),
        )
    }

    fn similarity(&self, other: &AudioFile) -> f32 {
        let mut score = 0.0;
        let mut factors = 0.0;

        if self.fingerprint == other.fingerprint {
            return 1.0;
        }

        if let (Some(d1), Some(d2)) = (self.duration, other.duration) {
            let duration_diff = (d1 - d2).abs() / d1.max(d2);
            score += (1.0 - duration_diff as f32) * 0.4;
            factors += 0.4;
        }

        let size_diff =
            (self.size as f64 - other.size as f64).abs() / self.size.max(other.size) as f64;
        score += (1.0 - size_diff as f32) * 0.3;
        factors += 0.3;

        if let (Some(br1), Some(br2)) = (self.bitrate, other.bitrate) {
            let bitrate_diff = (br1 as f64 - br2 as f64).abs() / br1.max(br2) as f64;
            score += (1.0 - bitrate_diff as f32) * 0.2;
            factors += 0.2;
        }

        let fingerprint_similarity = self.compare_fingerprints(&other.fingerprint);
        score += fingerprint_similarity * 0.1;
        factors += 0.1;

        if factors > 0.0 { score / factors } else { 0.0 }
    }

    fn compare_fingerprints(&self, other: &[u8]) -> f32 {
        let len = self.fingerprint.len().min(other.len());
        let mut matches = 0;

        for i in 0..len {
            if self.fingerprint[i] == other[i] {
                matches += 1;
            }
        }

        matches as f32 / len as f32
    }
}

struct MusicScanner {
    supported_extensions: Vec<&'static str>,
    cache: Option<AudioCache>,
}

impl MusicScanner {
    fn new(use_cache: bool) -> Result<Self> {
        let cache = if use_cache {
            let cache_dir = dirs::cache_dir()
                .or_else(|| dirs::home_dir().map(|h| h.join(".cache")))
                .unwrap_or_else(|| PathBuf::from("."));

            let cache_path = cache_dir.join("music_sorter").join("cache.db");
            fs::create_dir_all(cache_path.parent().unwrap())?;

            Some(AudioCache::new(&cache_path)?)
        } else {
            None
        };

        Ok(Self {
            supported_extensions: vec![
                "mp3", "flac", "wav", "ogg", "m4a", "aac", "wma", "opus", "aiff",
            ],
            cache,
        })
    }

    fn scan_directory(&self, path: &Path, verbose: bool) -> Result<Vec<AudioFile>> {
        println!("{}", "Scanning directory for music files...".cyan());

        let entries: Vec<_> = WalkDir::new(path)
            .follow_links(true)
            .into_iter()
            .filter_map(|e| e.ok())
            .filter(|e| e.file_type().is_file())
            .filter(|e| {
                e.path()
                    .extension()
                    .and_then(|s| s.to_str())
                    .map(|ext| {
                        self.supported_extensions
                            .contains(&ext.to_lowercase().as_str())
                    })
                    .unwrap_or(false)
            })
            .collect();

        println!("Found {} audio files", entries.len());

        let pb = ProgressBar::new(entries.len() as u64);
        pb.set_style(
            ProgressStyle::default_bar()
                .template("[{elapsed_precise}] {bar:40.cyan/blue} {pos}/{len} {msg}")
                .unwrap()
                .progress_chars("=>-"),
        );

        let audio_files: Vec<AudioFile> = entries
            .par_iter()
            .filter_map(|entry| {
                let path = entry.path().to_path_buf();
                pb.inc(1);

                match AudioFile::new(path.clone(), self.cache.as_ref()) {
                    Ok(audio) => {
                        if verbose {
                            pb.println(format!("Processed: {}", path.display()));
                        }
                        Some(audio)
                    }
                    Err(e) => {
                        if verbose {
                            pb.println(format!("Error processing {}: {}", path.display(), e));
                        }
                        None
                    }
                }
            })
            .collect();

        pb.finish_with_message("Scan complete");

        if let Some(cache) = &self.cache {
            if let Ok(stats) = cache.get_stats() {
                println!(
                    "Cache stats: {} total entries, {} with metadata",
                    stats.total_entries, stats.with_metadata
                );
            }
        }

        Ok(audio_files)
    }

    fn find_duplicates(
        &self,
        files: &[AudioFile],
        threshold: f32,
        verbose: bool,
    ) -> Vec<(Vec<usize>, MatchType)> {
        println!("{}", "Finding duplicates...".cyan());

        let pb = ProgressBar::new(files.len() as u64);
        pb.set_style(
            ProgressStyle::default_bar()
                .template("[{elapsed_precise}] {bar:40.cyan/blue} {pos}/{len} {msg}")
                .unwrap()
                .progress_chars("=>-"),
        );

        let mut groups: Vec<(Vec<usize>, MatchType)> = Vec::new();
        let mut assigned = vec![false; files.len()];

        for i in 0..files.len() {
            pb.inc(1);

            if assigned[i] {
                continue;
            }

            let mut group = vec![i];
            let mut max_similarity: f32 = 1.0;
            assigned[i] = true;

            for j in (i + 1)..files.len() {
                if assigned[j] {
                    continue;
                }

                let similarity = files[i].similarity(&files[j]);

                if similarity >= threshold {
                    group.push(j);
                    assigned[j] = true;
                    max_similarity = max_similarity.min(similarity);

                    if verbose {
                        let match_type = MatchType::from_similarity(similarity);
                        pb.println(format!(
                            "Match found [{}] ({:.2}%): {} <-> {}",
                            match_type.to_string().color(match_type.color()),
                            similarity * 100.0,
                            files[i].path.display(),
                            files[j].path.display()
                        ));
                    }
                }
            }

            if group.len() > 1 {
                let match_type = MatchType::from_similarity(max_similarity);
                groups.push((group, match_type));
            }
        }

        pb.finish_with_message("Duplicate detection complete");
        groups
    }
}

fn format_size(bytes: u64) -> String {
    const KB: u64 = 1024;
    const MB: u64 = KB * 1024;
    const GB: u64 = MB * 1024;

    if bytes >= GB {
        format!("{:.2} GB", bytes as f64 / GB as f64)
    } else if bytes >= MB {
        format!("{:.2} MB", bytes as f64 / MB as f64)
    } else if bytes >= KB {
        format!("{:.2} KB", bytes as f64 / KB as f64)
    } else {
        format!("{} B", bytes)
    }
}

fn scan_command(
    path: PathBuf,
    threshold: f32,
    verbose: bool,
    export_json: Option<PathBuf>,
    export_csv: Option<PathBuf>,
    export_playlist: Option<PathBuf>,
    use_cache: bool,
) -> Result<()> {
    let scanner = MusicScanner::new(use_cache)?;
    let files = scanner.scan_directory(&path, verbose)?;

    if files.is_empty() {
        println!("{}", "No audio files found!".yellow());
        return Ok(());
    }

    let duplicates = scanner.find_duplicates(&files, threshold, verbose);

    if duplicates.is_empty() {
        println!("{}", "No duplicates found!".green());
        return Ok(());
    }

    println!(
        "\n{}",
        format!("Found {} duplicate groups:", duplicates.len())
            .green()
            .bold()
    );

    let mut total_wasted = 0u64;
    let mut report = DuplicateReport::new(threshold);

    for (group_idx, (group, match_type)) in duplicates.iter().enumerate() {
        println!(
            "\n{} {} [{}]:",
            "Group".yellow(),
            group_idx + 1,
            match_type.to_string().color(match_type.color())
        );

        let mut group_files: Vec<_> = group.iter().map(|&i| &files[i]).collect();
        group_files.sort_by(|a, b| {
            QualityAssessor::compare_quality(
                &a.path,
                a.bitrate,
                a.sample_rate,
                Some(a.is_lossless),
                a.size,
                &b.path,
                b.bitrate,
                b.sample_rate,
                Some(b.is_lossless),
                b.size,
            )
        });

        let mut export_files = Vec::new();

        for (idx, file) in group_files.iter().enumerate() {
            let marker = if idx == 0 {
                "  [KEEP]".green()
            } else {
                "  [DUP] ".red()
            };

            let quality_badge = if file.is_lossless {
                "[LOSSLESS]".bright_green()
            } else {
                "[LOSSY]".yellow()
            };

            println!(
                "{} {} {} {} ({}{}{}{}{})",
                marker,
                quality_badge,
                file.format.bright_blue(),
                file.path.display(),
                format_size(file.size),
                file.duration
                    .map(|d| format!(", {:.1}s", d))
                    .unwrap_or_default(),
                file.bitrate
                    .map(|b| format!(", {}kbps", b / 1000))
                    .unwrap_or_default(),
                file.sample_rate
                    .map(|s| format!(", {}Hz", s))
                    .unwrap_or_default(),
                format!(", Q:{:.1}", file.quality_score).bright_cyan()
            );

            export_files.push(FileInfo {
                path: file.path.to_string_lossy().to_string(),
                size_bytes: file.size,
                duration_seconds: file.duration,
                bitrate: file.bitrate,
                sample_rate: file.sample_rate,
                format: Some(file.format.clone()),
                is_lossless: Some(file.is_lossless),
                quality_score: file.quality_score,
                is_recommended_keep: idx == 0,
            });

            if idx > 0 {
                total_wasted += file.size;
            }
        }

        report.add_group(DuplicateGroup {
            group_id: group_idx + 1,
            files: export_files,
            recommended_keep: 0,
        });
    }

    println!(
        "\n{}",
        format!("Total wasted space: {}", format_size(total_wasted))
            .yellow()
            .bold()
    );

    if let Some(json_path) = export_json {
        report.export_json(&json_path)?;
        println!(
            "{} {}",
            "Exported JSON report to:".green(),
            json_path.display()
        );
    }

    if let Some(csv_path) = export_csv {
        report.export_csv(&csv_path)?;
        println!(
            "{} {}",
            "Exported CSV report to:".green(),
            csv_path.display()
        );
    }

    if let Some(playlist_path) = export_playlist {
        report.export_m3u_playlist(&playlist_path, true)?;
        println!(
            "{} {}",
            "Exported playlist to:".green(),
            playlist_path.display()
        );
    }

    Ok(())
}

fn dedupe_command(
    path: PathBuf,
    threshold: f32,
    dry_run: bool,
    move_to: Option<PathBuf>,
    move_keep_to: Option<PathBuf>,
    export_report: Option<PathBuf>,
    use_cache: bool,
) -> Result<()> {
    let scanner = MusicScanner::new(use_cache)?;
    let files = scanner.scan_directory(&path, false)?;

    if files.is_empty() {
        println!("{}", "No audio files found!".yellow());
        return Ok(());
    }

    let duplicates = scanner.find_duplicates(&files, threshold, false);

    if duplicates.is_empty() {
        println!("{}", "No duplicates found!".green());
        return Ok(());
    }

    if let Some(ref dest) = move_to {
        fs::create_dir_all(dest).context("Failed to create destination directory")?;
    }

    if let Some(ref dest) = move_keep_to {
        fs::create_dir_all(dest).context("Failed to create destination directory")?;
    }

    let mut report = DuplicateReport::new(threshold);
    let mut removed_count = 0;
    let mut freed_space = 0u64;
    let mut moved_keep_count = 0;

    let mut files_in_duplicate_groups = std::collections::HashSet::new();
    for (group, _) in &duplicates {
        for &idx in group {
            files_in_duplicate_groups.insert(idx);
        }
    }

    for (group_idx, (group, _match_type)) in duplicates.iter().enumerate() {
        let mut group_files: Vec<_> = group.iter().map(|&i| &files[i]).collect();
        group_files.sort_by(|a, b| {
            QualityAssessor::compare_quality(
                &a.path,
                a.bitrate,
                a.sample_rate,
                Some(a.is_lossless),
                a.size,
                &b.path,
                b.bitrate,
                b.sample_rate,
                Some(b.is_lossless),
                b.size,
            )
        });

        let mut export_files = Vec::new();

        for (idx, file) in group_files.iter().enumerate() {
            export_files.push(FileInfo {
                path: file.path.to_string_lossy().to_string(),
                size_bytes: file.size,
                duration_seconds: file.duration,
                bitrate: file.bitrate,
                sample_rate: file.sample_rate,
                format: Some(file.format.clone()),
                is_lossless: Some(file.is_lossless),
                quality_score: file.quality_score,
                is_recommended_keep: idx == 0,
            });

            if move_keep_to.is_some() {
                if idx == 0 {
                    moved_keep_count += 1;
                    if dry_run {
                        println!(
                            "{} {} (Q:{:.1})",
                            "[DRY RUN] Would move (keep):".green(),
                            file.path.display(),
                            file.quality_score
                        );
                    } else {
                        let dest = move_keep_to.as_ref().unwrap();
                        let file_name = file.path.file_name().unwrap();
                        let dest_path = dest.join(file_name);
                        fs::rename(&file.path, &dest_path)
                            .context(format!("Failed to move {}", file.path.display()))?;
                        println!(
                            "{} {} -> {}",
                            "Moved (keep):".green(),
                            file.path.display(),
                            dest_path.display()
                        );
                    }
                }
            } else if idx > 0 {
                freed_space += file.size;
                removed_count += 1;

                if dry_run {
                    println!(
                        "{} {} (Q:{:.1})",
                        "[DRY RUN] Would remove:".yellow(),
                        file.path.display(),
                        file.quality_score
                    );
                } else {
                    if let Some(ref dest) = move_to {
                        let file_name = file.path.file_name().unwrap();
                        let dest_path = dest.join(file_name);
                        fs::rename(&file.path, &dest_path)
                            .context(format!("Failed to move {}", file.path.display()))?;
                        println!(
                            "{} {} -> {}",
                            "Moved:".cyan(),
                            file.path.display(),
                            dest_path.display()
                        );
                    } else {
                        fs::remove_file(&file.path)
                            .context(format!("Failed to delete {}", file.path.display()))?;
                        println!("{} {}", "Deleted:".red(), file.path.display());
                    }
                }
            }
        }

        report.add_group(DuplicateGroup {
            group_id: group_idx + 1,
            files: export_files,
            recommended_keep: 0,
        });
    }

    if let Some(ref dest) = move_keep_to {
        for (idx, file) in files.iter().enumerate() {
            if !files_in_duplicate_groups.contains(&idx) {
                moved_keep_count += 1;
                if dry_run {
                    println!(
                        "{} {} (Q:{:.1})",
                        "[DRY RUN] Would move (non-duplicate):".cyan(),
                        file.path.display(),
                        file.quality_score
                    );
                } else {
                    let file_name = file.path.file_name().unwrap();
                    let dest_path = dest.join(file_name);
                    fs::rename(&file.path, &dest_path)
                        .context(format!("Failed to move {}", file.path.display()))?;
                    println!(
                        "{} {} -> {}",
                        "Moved (non-dup):".cyan(),
                        file.path.display(),
                        dest_path.display()
                    );
                }
            }
        }
    }

    if move_keep_to.is_some() {
        println!(
            "\n{} {} files to organized folder{}",
            if dry_run { "Would move" } else { "Moved" },
            moved_keep_count,
            if !dry_run {
                format!(
                    ", {} duplicates left behind",
                    files.len() - moved_keep_count
                )
            } else {
                String::new()
            }
        );
    } else {
        println!(
            "\n{} {} files, freed {}",
            if dry_run { "Would remove" } else { "Removed" },
            removed_count,
            format_size(freed_space)
        );
    }

    if let Some(report_path) = export_report {
        if report_path.extension().and_then(|s| s.to_str()) == Some("json") {
            report.export_json(&report_path)?;
        } else {
            report.export_csv(&report_path)?;
        }
        println!(
            "{} {}",
            "Exported report to:".green(),
            report_path.display()
        );
    }

    Ok(())
}

fn cache_command(operation: CacheOperation) -> Result<()> {
    let cache_dir = dirs::cache_dir()
        .or_else(|| dirs::home_dir().map(|h| h.join(".cache")))
        .unwrap_or_else(|| PathBuf::from("."));

    let cache_path = cache_dir.join("music_sorter").join("cache.db");

    match operation {
        CacheOperation::Stats => {
            if !cache_path.exists() {
                println!("{}", "No cache database found!".yellow());
                return Ok(());
            }

            let cache = AudioCache::new(&cache_path)?;
            let stats = cache.get_stats()?;

            println!("{}", "Cache Statistics:".cyan().bold());
            println!("  Total entries: {}", stats.total_entries);
            println!("  With metadata: {}", stats.with_metadata);
            println!("  Cache location: {}", cache_path.display());

            if let Ok(metadata) = fs::metadata(&cache_path) {
                println!("  Cache size: {}", format_size(metadata.len()));
            }
        }
        CacheOperation::Clear => {
            if cache_path.exists() {
                fs::remove_file(&cache_path)?;
                println!("{}", "Cache cleared successfully!".green());
            } else {
                println!("{}", "No cache to clear!".yellow());
            }
        }
        CacheOperation::Cleanup { path } => {
            if !cache_path.exists() {
                println!("{}", "No cache database found!".yellow());
                return Ok(());
            }

            println!("{}", "Scanning for existing files...".cyan());

            let scanner = MusicScanner::new(false)?;
            let entries: Vec<PathBuf> = WalkDir::new(path)
                .follow_links(true)
                .into_iter()
                .filter_map(|e| e.ok())
                .filter(|e| e.file_type().is_file())
                .filter(|e| {
                    e.path()
                        .extension()
                        .and_then(|s| s.to_str())
                        .map(|ext| {
                            scanner
                                .supported_extensions
                                .contains(&ext.to_lowercase().as_str())
                        })
                        .unwrap_or(false)
                })
                .map(|e| e.path().to_path_buf())
                .collect();

            let cache = AudioCache::new(&cache_path)?;
            let deleted = cache.cleanup_missing(&entries)?;

            println!(
                "{}",
                format!("Cleaned up {} stale cache entries", deleted).green()
            );
        }
    }

    Ok(())
}

fn main() -> Result<()> {
    let cli = Cli::parse();

    match cli.command {
        Commands::Scan {
            path,
            threshold,
            verbose,
            export_json,
            export_csv,
            export_playlist,
            no_cache,
        } => {
            if !path.exists() {
                anyhow::bail!("Path does not exist: {}", path.display());
            }
            scan_command(
                path,
                threshold,
                verbose,
                export_json,
                export_csv,
                export_playlist,
                !no_cache,
            )?;
        }
        Commands::Dedupe {
            path,
            threshold,
            dry_run,
            move_to,
            move_keep_to,
            export_report,
            no_cache,
        } => {
            if !path.exists() {
                anyhow::bail!("Path does not exist: {}", path.display());
            }
            dedupe_command(
                path,
                threshold,
                dry_run,
                move_to,
                move_keep_to,
                export_report,
                !no_cache,
            )?;
        }
        Commands::Cache { operation } => {
            cache_command(operation)?;
        }
        Commands::Upload {
            path,
            token,
            artist_id,
        } => {
            let rt = tokio::runtime::Runtime::new()?;
            rt.block_on(upload::upload_path(&path, &token, &artist_id))?;
        }
        Commands::UpdateCovers {
            path,
            token,
            owner_id,
        } => {
            let rt = tokio::runtime::Runtime::new()?;
            rt.block_on(upload::update_covers(&path, &token, &owner_id))?;
        }
    }

    Ok(())
}
