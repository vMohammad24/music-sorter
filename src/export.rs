use anyhow::Result;
use chrono::Utc;
use serde::{Deserialize, Serialize};
use std::fs::File;
use std::path::Path;

#[derive(Debug, Serialize, Deserialize)]
pub struct DuplicateReport {
    pub generated_at: String,
    pub total_groups: usize,
    pub total_duplicates: usize,
    pub total_wasted_bytes: u64,
    pub threshold: f32,
    pub groups: Vec<DuplicateGroup>,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct DuplicateGroup {
    pub group_id: usize,
    pub files: Vec<FileInfo>,
    pub recommended_keep: usize,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct FileInfo {
    pub path: String,
    pub size_bytes: u64,
    pub duration_seconds: Option<f64>,
    pub bitrate: Option<u32>,
    pub sample_rate: Option<u32>,
    pub format: Option<String>,
    pub is_lossless: Option<bool>,
    pub quality_score: f32,
    pub is_recommended_keep: bool,
}

impl DuplicateReport {
    pub fn new(threshold: f32) -> Self {
        Self {
            generated_at: Utc::now().to_rfc3339(),
            total_groups: 0,
            total_duplicates: 0,
            total_wasted_bytes: 0,
            threshold,
            groups: Vec::new(),
        }
    }

    pub fn add_group(&mut self, group: DuplicateGroup) {
        self.total_duplicates += group.files.len() - 1;

        for (idx, file) in group.files.iter().enumerate() {
            if idx > 0 {
                self.total_wasted_bytes += file.size_bytes;
            }
        }

        self.groups.push(group);
        self.total_groups = self.groups.len();
    }

    pub fn export_json(&self, path: &Path) -> Result<()> {
        let file = File::create(path)?;
        serde_json::to_writer_pretty(file, self)?;
        Ok(())
    }

    pub fn export_csv(&self, path: &Path) -> Result<()> {
        let mut wtr = csv::Writer::from_path(path)?;

        wtr.write_record(&[
            "Group ID",
            "File Path",
            "Size (bytes)",
            "Duration (s)",
            "Bitrate",
            "Sample Rate",
            "Format",
            "Lossless",
            "Quality Score",
            "Recommended Action",
        ])?;

        for group in &self.groups {
            for file in &group.files {
                wtr.write_record(&[
                    group.group_id.to_string(),
                    file.path.clone(),
                    file.size_bytes.to_string(),
                    file.duration_seconds
                        .map(|d| format!("{:.2}", d))
                        .unwrap_or_else(|| "N/A".to_string()),
                    file.bitrate
                        .map(|b| b.to_string())
                        .unwrap_or_else(|| "N/A".to_string()),
                    file.sample_rate
                        .map(|s| s.to_string())
                        .unwrap_or_else(|| "N/A".to_string()),
                    file.format
                        .clone()
                        .unwrap_or_else(|| "Unknown".to_string()),
                    file.is_lossless
                        .map(|l| if l { "Yes" } else { "No" }.to_string())
                        .unwrap_or_else(|| "Unknown".to_string()),
                    format!("{:.2}", file.quality_score),
                    if file.is_recommended_keep {
                        "KEEP"
                    } else {
                        "DELETE"
                    }
                    .to_string(),
                ])?;
            }
        }

        wtr.flush()?;
        Ok(())
    }

    pub fn export_m3u_playlist(&self, path: &Path, keep_only: bool) -> Result<()> {
        let mut content = String::from("#EXTM3U\n");

        for group in &self.groups {
            for file in &group.files {
                if !keep_only || file.is_recommended_keep {
                    if let Some(duration) = file.duration_seconds {
                        content.push_str(&format!(
                            "#EXTINF:{},{}\n",
                            duration.round() as i32,
                            Path::new(&file.path)
                                .file_stem()
                                .and_then(|s| s.to_str())
                                .unwrap_or("Unknown")
                        ));
                    }
                    content.push_str(&format!("{}\n", file.path));
                }
            }
        }

        std::fs::write(path, content)?;
        Ok(())
    }
}
