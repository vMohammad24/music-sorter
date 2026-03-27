use std::path::Path;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum AudioFormat {
    Unknown = 0,
    Lossy = 1,
    Lossless = 2,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum FormatTier {
    Unknown = 0,
    LowQualityLossy = 1,
    MediumQualityLossy = 2,
    HighQualityLossy = 3,
    CompressedLossless = 4,
    UncompressedLossless = 5,
}

pub struct QualityAssessor;

impl QualityAssessor {
    pub fn detect_format(path: &Path) -> (AudioFormat, String) {
        let ext = path
            .extension()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .to_lowercase();

        match ext.as_str() {
            "flac" | "alac" | "ape" | "wav" | "aiff" | "aif" => {
                (AudioFormat::Lossless, ext.to_uppercase())
            }
            "mp3" | "aac" | "ogg" | "opus" | "m4a" | "wma" => {
                (AudioFormat::Lossy, ext.to_uppercase())
            }
            _ => (AudioFormat::Unknown, "UNKNOWN".to_string()),
        }
    }

    pub fn assess_format_tier(
        path: &Path,
        bitrate: Option<u32>,
        is_lossless: Option<bool>,
    ) -> FormatTier {
        let (audio_format, format_str) = Self::detect_format(path);

        if is_lossless == Some(true) || audio_format == AudioFormat::Lossless {
            match format_str.as_str() {
                "WAV" | "AIFF" | "AIF" => FormatTier::UncompressedLossless,
                "FLAC" | "ALAC" | "APE" => FormatTier::CompressedLossless,
                _ => FormatTier::CompressedLossless,
            }
        } else if audio_format == AudioFormat::Lossy {
            if let Some(br) = bitrate {
                if br >= 256_000 {
                    FormatTier::HighQualityLossy
                } else if br >= 192_000 {
                    FormatTier::MediumQualityLossy
                } else {
                    FormatTier::LowQualityLossy
                }
            } else {
                FormatTier::MediumQualityLossy
            }
        } else {
            FormatTier::Unknown
        }
    }

    pub fn calculate_quality_score(
        path: &Path,
        bitrate: Option<u32>,
        sample_rate: Option<u32>,
        is_lossless: Option<bool>,
        size: u64,
    ) -> f32 {
        let mut score = 0.0;

        let tier = Self::assess_format_tier(path, bitrate, is_lossless);
        score += match tier {
            FormatTier::UncompressedLossless => 10.0,
            FormatTier::CompressedLossless => 9.5,
            FormatTier::HighQualityLossy => 7.5,
            FormatTier::MediumQualityLossy => 5.0,
            FormatTier::LowQualityLossy => 2.5,
            FormatTier::Unknown => 1.0,
        };

        if let Some(br) = bitrate {
            let bitrate_score = (br as f32 / 320_000.0).min(3.0);
            score += bitrate_score;
        }

        if let Some(sr) = sample_rate {
            let sample_rate_score = match sr {
                192_000.. => 2.0,
                96_000..=191_999 => 1.5,
                48_000..=95_999 => 1.0,
                44_100..=47_999 => 0.5,
                _ => 0.0,
            };
            score += sample_rate_score;
        }

        let size_score = (size as f64 / (10.0 * 1024.0 * 1024.0)).min(1.0) as f32;
        score += size_score;

        score
    }

    pub fn compare_quality(
        path1: &Path,
        bitrate1: Option<u32>,
        sample_rate1: Option<u32>,
        is_lossless1: Option<bool>,
        size1: u64,
        path2: &Path,
        bitrate2: Option<u32>,
        sample_rate2: Option<u32>,
        is_lossless2: Option<bool>,
        size2: u64,
    ) -> std::cmp::Ordering {
        let score1 = Self::calculate_quality_score(path1, bitrate1, sample_rate1, is_lossless1, size1);
        let score2 = Self::calculate_quality_score(path2, bitrate2, sample_rate2, is_lossless2, size2);

        score2.partial_cmp(&score1).unwrap_or(std::cmp::Ordering::Equal)
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum MatchType {
    Exact,
    HighConfidence,
    Likely,
    Possible,
}

impl MatchType {
    pub fn from_similarity(similarity: f32) -> Self {
        if similarity >= 0.98 {
            MatchType::Exact
        } else if similarity >= 0.90 {
            MatchType::HighConfidence
        } else if similarity >= 0.80 {
            MatchType::Likely
        } else {
            MatchType::Possible
        }
    }

    pub fn to_string(&self) -> &'static str {
        match self {
            MatchType::Exact => "EXACT",
            MatchType::HighConfidence => "HIGH",
            MatchType::Likely => "LIKELY",
            MatchType::Possible => "POSSIBLE",
        }
    }

    pub fn color(&self) -> colored::Color {
        match self {
            MatchType::Exact => colored::Color::Red,
            MatchType::HighConfidence => colored::Color::Yellow,
            MatchType::Likely => colored::Color::Cyan,
            MatchType::Possible => colored::Color::Blue,
        }
    }
}
