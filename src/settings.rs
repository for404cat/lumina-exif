use std::fs;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::frame_watermark::{FrameLogoSettings, FrameStyle};
use crate::i18n::{self, Language};
use crate::platform;
use crate::vision::DuplicateSensitivity;

const DEFAULT_CACHE_LIMIT_MB: u64 = 1024;
const DEFAULT_API_PORT: u16 = 7420;
const MIN_CACHE_LIMIT_MB: u64 = 64;
const MAX_CACHE_LIMIT_MB: u64 = 65_536;
pub const DEFAULT_COMPARE_MAX_PX: u32 = 1600;
pub const COMPARE_MAX_PRESETS: [u32; 3] = [1200, 1600, 2400];
pub const DEFAULT_QUARANTINE_FOLDER: &str = "_exif_studio_duplicates";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum ThemeMode {
    Light,
    #[default]
    Dark,
}

impl ThemeMode {
    pub fn label(self) -> &'static str {
        match self {
            Self::Light => i18n::tr("晨露浅色", "Morning Dew (Light)"),
            Self::Dark => i18n::tr("夜露深色", "Night Dew (Dark)"),
        }
    }

    pub fn short_label(self) -> &'static str {
        match self {
            Self::Light => i18n::tr("晨露", "Light"),
            Self::Dark => i18n::tr("夜露", "Dark"),
        }
    }

    pub fn toggle(self) -> Self {
        match self {
            Self::Light => Self::Dark,
            Self::Dark => Self::Light,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum DuplicatesLayout {
    #[default]
    Paged,
    Waterfall,
}

impl DuplicatesLayout {
    pub fn label(self) -> &'static str {
        match self {
            Self::Paged => i18n::tr("分页列表", "Paged"),
            Self::Waterfall => i18n::tr("瀑布流", "Waterfall"),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum PhotoSort {
    #[default]
    Filename,
    TakenTime,
    Resolution,
}

impl PhotoSort {
    pub fn label(self) -> &'static str {
        match self {
            Self::Filename => i18n::tr("文件名", "Filename"),
            Self::TakenTime => i18n::tr("拍摄时间（新→旧）", "Date Taken (Newest)"),
            Self::Resolution => i18n::tr("分辨率（高→低）", "Resolution (Highest)"),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum DuplicateSort {
    #[default]
    Count,
    Reclaimable,
    Similarity,
    TakenTime,
    Resolution,
}

impl DuplicateSort {
    pub const ALL: [Self; 5] = [
        Self::Count,
        Self::Reclaimable,
        Self::Similarity,
        Self::TakenTime,
        Self::Resolution,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Count => i18n::tr("重复数量（高→低）", "Group Size (Most)"),
            Self::Reclaimable => i18n::tr("可省空间（大→小）", "Space Saved (Most)"),
            Self::Similarity => i18n::tr("相似度（高→低）", "Similarity (Highest)"),
            Self::TakenTime => i18n::tr("拍摄时间（新→旧）", "Date Taken (Newest)"),
            Self::Resolution => i18n::tr("分辨率（高→低）", "Resolution (Highest)"),
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub cache_dir: Option<PathBuf>,
    pub cache_limit_mb: u64,
    pub backup: bool,
    pub show_raw_tags: bool,
    pub confirm_external_video: bool,
    pub hide_output_subfolders: bool,
    pub scan_threads: usize,
    pub batch_write_threads: usize,
    pub compare_max_px: u32,
    pub watermark_robust: bool,
    pub thumbnail_zoom: f32,
    pub watermark_folder: String,
    pub frame_folder: String,
    pub frame_style: FrameStyle,
    pub frame_logo: FrameLogoSettings,
    pub quarantine_folder: String,
    pub duplicates_layout: DuplicatesLayout,
    pub duplicates_sensitivity: DuplicateSensitivity,
    pub theme: ThemeMode,
    pub language: Language,
    pub photo_sort: PhotoSort,
    pub duplicates_sort: DuplicateSort,
    pub api_enabled: bool,
    pub api_allow_annotations: bool,
    pub api_port: u16,
    pub api_token: String,
    pub last_seen_guide_version: String,
    pub stats_bar_hover_preview: bool,
    pub duplicates_infinite_waterfall: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            cache_dir: None,
            cache_limit_mb: DEFAULT_CACHE_LIMIT_MB,
            backup: true,
            show_raw_tags: false,
            confirm_external_video: true,
            hide_output_subfolders: false,
            scan_threads: 0,
            batch_write_threads: 0,
            compare_max_px: DEFAULT_COMPARE_MAX_PX,
            watermark_robust: true,
            thumbnail_zoom: 0.22,
            watermark_folder: "watermarked".to_string(),
            frame_folder: "framed".to_string(),
            frame_style: FrameStyle::default(),
            frame_logo: FrameLogoSettings::default(),
            quarantine_folder: DEFAULT_QUARANTINE_FOLDER.to_string(),
            duplicates_layout: DuplicatesLayout::default(),
            duplicates_sensitivity: DuplicateSensitivity::default(),
            theme: ThemeMode::default(),
            language: Language::default(),
            photo_sort: PhotoSort::default(),
            duplicates_sort: DuplicateSort::default(),
            api_enabled: false,
            api_allow_annotations: true,
            api_port: DEFAULT_API_PORT,
            api_token: String::new(),
            last_seen_guide_version: String::new(),
            stats_bar_hover_preview: true,
            duplicates_infinite_waterfall: false,
        }
    }
}

impl Settings {
    pub fn load() -> Self {
        let path = Self::path();
        let Ok(bytes) = fs::read(&path) else {
            return Self::default();
        };
        let mut settings: Settings = serde_json::from_slice(&bytes).unwrap_or_default();
        settings.normalize();
        settings
    }

    pub fn save(&self) {
        let path = Self::path();
        let Some(parent) = path.parent() else {
            return;
        };
        if fs::create_dir_all(parent).is_err() {
            return;
        }
        let Ok(json) = serde_json::to_vec_pretty(self) else {
            return;
        };
        let temporary = path.with_extension(format!("tmp-{}", std::process::id()));
        let write_ok = (|| -> std::io::Result<()> {
            use std::io::Write;
            let mut opts = fs::OpenOptions::new();
            opts.write(true).create(true).truncate(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                opts.mode(0o600);
            }
            let mut file = opts.open(&temporary)?;
            file.write_all(&json)?;
            file.sync_all()
        })();
        if write_ok.is_err() {
            let _ = fs::remove_file(&temporary);
            return;
        }
        if fs::rename(&temporary, &path).is_err() {
            let _ = fs::remove_file(&temporary);
        }
    }

    pub fn cache_dir(&self) -> PathBuf {
        self.cache_dir
            .clone()
            .unwrap_or_else(platform::default_cache_dir)
    }

    pub fn cache_limit_bytes(&self) -> u64 {
        self.cache_limit_mb.saturating_mul(1024 * 1024)
    }

    pub fn ensure_api_token(&mut self) {
        if self.api_token.is_empty() {
            self.api_token = crate::api::generate_token();
        }
    }

    pub fn normalize(&mut self) {
        self.cache_limit_mb = self
            .cache_limit_mb
            .clamp(MIN_CACHE_LIMIT_MB, MAX_CACHE_LIMIT_MB);
        self.scan_threads = self.scan_threads.min(32);
        self.batch_write_threads = self.batch_write_threads.min(16);
        self.compare_max_px = normalize_compare_max_px(self.compare_max_px);
        self.thumbnail_zoom = self.thumbnail_zoom.clamp(0.0, 1.0);
        self.watermark_folder = sanitize_subfolder(&self.watermark_folder, "watermarked");
        self.frame_folder = sanitize_subfolder(&self.frame_folder, "framed");
        self.quarantine_folder =
            sanitize_subfolder(&self.quarantine_folder, DEFAULT_QUARANTINE_FOLDER);
        self.frame_logo
            .brand_rules
            .retain(|r| !r.keyword.trim().is_empty());
        if self.api_port < 1024 {
            self.api_port = DEFAULT_API_PORT;
        }
        if self
            .cache_dir
            .as_ref()
            .is_some_and(|path| path.as_os_str().is_empty())
        {
            self.cache_dir = None;
        }
    }

    pub fn effective_compare_variant(&self) -> u32 {
        match self.compare_max_px {
            1200 => 41,
            2400 => 43,
            _ => 4,
        }
    }

    fn path() -> PathBuf {
        platform::config_dir().join("settings.json")
    }
}

fn normalize_compare_max_px(value: u32) -> u32 {
    if value <= 1350 {
        1200
    } else if value >= 2000 {
        2400
    } else {
        1600
    }
}

fn sanitize_subfolder(raw: &str, fallback: &str) -> String {
    let folder = raw.trim();
    let trimmed_end = folder.trim_end_matches(['.', ' ']);
    let upper = trimmed_end.to_ascii_uppercase();
    let reserved = matches!(
        upper.as_str(),
        "CON"
            | "PRN"
            | "AUX"
            | "NUL"
            | "COM1"
            | "COM2"
            | "COM3"
            | "COM4"
            | "COM5"
            | "COM6"
            | "COM7"
            | "COM8"
            | "COM9"
            | "LPT1"
            | "LPT2"
            | "LPT3"
            | "LPT4"
            | "LPT5"
            | "LPT6"
            | "LPT7"
            | "LPT8"
            | "LPT9"
    );
    if trimmed_end.is_empty()
        || folder == "."
        || folder == ".."
        || folder != trimmed_end
        || reserved
        || folder.contains(['/', '\\', ':', '\0', '<', '>', '"', '|', '?', '*'])
    {
        fallback.to_string()
    } else {
        folder.to_string()
    }
}

pub fn cache_limit_range_mb() -> std::ops::RangeInclusive<u64> {
    MIN_CACHE_LIMIT_MB..=MAX_CACHE_LIMIT_MB
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_invalid_values() {
        let mut settings = Settings {
            cache_limit_mb: 1,
            api_port: 80,
            quarantine_folder: "../bad".to_string(),
            scan_threads: 99,
            batch_write_threads: 99,
            compare_max_px: 5000,
            ..Settings::default()
        };
        settings.normalize();
        assert_eq!(settings.cache_limit_mb, MIN_CACHE_LIMIT_MB);
        assert_eq!(settings.api_port, DEFAULT_API_PORT);
        assert_eq!(settings.quarantine_folder, DEFAULT_QUARANTINE_FOLDER);
        assert_eq!(settings.scan_threads, 32);
        assert_eq!(settings.batch_write_threads, 16);
        assert_eq!(settings.compare_max_px, 2400);
    }

    #[test]
    fn missing_fields_use_defaults() {
        let settings: Settings = serde_json::from_str("{\"backup\":false}").unwrap();
        assert!(!settings.backup);
        assert_eq!(settings.cache_limit_mb, DEFAULT_CACHE_LIMIT_MB);
        assert_eq!(settings.api_port, DEFAULT_API_PORT);
        assert_eq!(settings.duplicates_layout, DuplicatesLayout::Paged);
        assert_eq!(
            settings.duplicates_sensitivity,
            DuplicateSensitivity::Balanced
        );
        assert_eq!(settings.photo_sort, PhotoSort::Filename);
        assert_eq!(settings.duplicates_sort, DuplicateSort::Count);
        assert!(settings.confirm_external_video);
        assert!(!settings.hide_output_subfolders);
        assert!(settings.watermark_robust);
        assert_eq!(settings.scan_threads, 0);
        assert_eq!(settings.batch_write_threads, 0);
        assert_eq!(settings.compare_max_px, DEFAULT_COMPARE_MAX_PX);
        assert!(settings.stats_bar_hover_preview);
        assert!(!settings.duplicates_infinite_waterfall);
    }
}
