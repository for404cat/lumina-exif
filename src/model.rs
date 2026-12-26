use std::fmt;
use std::path::{Path, PathBuf};

use chrono::{DateTime, Datelike, Local, NaiveDateTime, Timelike};
use serde::{Deserialize, Serialize};

use crate::i18n;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum MediaKind {
    Image,
    Video,
}

impl MediaKind {
    pub fn label(self) -> &'static str {
        match self {
            MediaKind::Image => i18n::tr("图片", "Photo"),
            MediaKind::Video => i18n::tr("视频", "Video"),
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct ImageInfo {
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub make: Option<String>,
    pub model: Option<String>,
    pub lens: Option<String>,
    pub taken_at: Option<NaiveDateTime>,
    pub iso: Option<u32>,
    pub f_number: Option<f64>,
    pub exposure_time: Option<f64>,
    pub focal_length: Option<f64>,
    pub focal_length_35mm: Option<u32>,
    pub orientation: u16,
    pub gps: Option<(f64, f64)>,
    pub has_exif: bool,
}

impl Default for ImageInfo {
    fn default() -> Self {
        Self {
            width: None,
            height: None,
            make: None,
            model: None,
            lens: None,
            taken_at: None,
            iso: None,
            f_number: None,
            exposure_time: None,
            focal_length: None,
            focal_length_35mm: None,
            orientation: 1,
            gps: None,
            has_exif: false,
        }
    }
}

fn format_camera_label(make: Option<&str>, model: Option<&str>) -> Option<String> {
    match (
        make.map(str::trim).filter(|s| !s.is_empty()),
        model.map(str::trim).filter(|s| !s.is_empty()),
    ) {
        (Some(make), Some(model)) => {
            let make_lower = make.to_ascii_lowercase();
            let model_lower = model.to_ascii_lowercase();
            if model_lower.contains(&make_lower) {
                return Some(model.to_string());
            }
            let short_make = strip_corporate_suffix(make);
            let short_lower = short_make.to_ascii_lowercase();
            if !short_lower.is_empty() && model_lower.starts_with(&short_lower) {
                return Some(model.to_string());
            }
            let first_make = short_make
                .split_whitespace()
                .next()
                .unwrap_or("")
                .to_ascii_lowercase();
            let first_model = model
                .split_whitespace()
                .next()
                .unwrap_or("")
                .to_ascii_lowercase();
            if !first_make.is_empty() && first_make == first_model {
                return Some(model.to_string());
            }
            Some(format!("{short_make} {model}"))
        }
        (Some(make), None) => Some(strip_corporate_suffix(make).to_string()),
        (None, Some(model)) => Some(model.to_string()),
        (None, None) => None,
    }
}

fn strip_corporate_suffix(make: &str) -> &str {
    let mut s = make.trim();
    const SUFFIXES: &[&str] = &[
        "imaging company, ltd.",
        "imaging company ltd.",
        "imaging corporation",
        "imaging corp.",
        "imaging corp",
        "corporation",
        "camera ag",
        "co., ltd.",
        "co.,ltd.",
        "co. ltd.",
        "corp.",
        "corp",
        "inc.",
        "inc",
        "ltd.",
        "ltd",
    ];
    loop {
        let lower = s.to_ascii_lowercase();
        let mut trimmed = false;
        for suffix in SUFFIXES {
            if lower.ends_with(suffix) && s.len() > suffix.len() {
                let candidate = s[..s.len() - suffix.len()]
                    .trim_end_matches(|c: char| c.is_whitespace() || c == ',');
                if !candidate.is_empty() {
                    s = candidate;
                    trimmed = true;
                    break;
                }
            }
        }
        if !trimmed {
            break;
        }
    }
    s
}

impl ImageInfo {
    pub fn camera_label(&self) -> Option<String> {
        format_camera_label(self.make.as_deref(), self.model.as_deref())
    }

    pub fn exposure_label(&self) -> Option<String> {
        let mut parts = Vec::new();
        if let Some(t) = self.exposure_time {
            parts.push(format_exposure(t));
        }
        if let Some(f) = self.f_number {
            parts.push(format!("f/{}", trim_float(f, 1)));
        }
        if let Some(iso) = self.iso {
            parts.push(format!("ISO {iso}"));
        }
        if parts.is_empty() {
            None
        } else {
            Some(parts.join("  "))
        }
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct VideoInfo {
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub duration_secs: Option<f64>,
    pub fps: Option<f64>,
    pub codec: Option<String>,
    pub container: Option<String>,
    pub make: Option<String>,
    pub model: Option<String>,
    pub created_at: Option<NaiveDateTime>,
    pub gps: Option<(f64, f64)>,
    pub tags: Vec<(String, String)>,
}

impl VideoInfo {
    pub fn resolution_label(&self) -> Option<String> {
        match (self.width, self.height) {
            (Some(w), Some(h)) if w > 0 && h > 0 => Some(format!("{w}×{h}")),
            _ => None,
        }
    }

    pub fn duration_label(&self) -> Option<String> {
        self.duration_secs.map(format_duration)
    }

    pub fn camera_label(&self) -> Option<String> {
        format_camera_label(self.make.as_deref(), self.model.as_deref())
    }
}

#[derive(Clone, Debug)]
pub struct MediaEntry {
    pub path: PathBuf,
    pub kind: MediaKind,
    pub name: String,
    pub ext: String,
    pub size: u64,
    pub modified: Option<DateTime<Local>>,
    pub image: Option<ImageInfo>,
    pub video: Option<VideoInfo>,
    pub read_error: Option<String>,
}

impl MediaEntry {
    pub fn format_label(&self) -> String {
        self.ext.to_uppercase()
    }

    pub fn size_label(&self) -> String {
        format_bytes(self.size)
    }

    pub fn modified_ns(&self) -> i64 {
        self.modified
            .and_then(|value| value.timestamp_nanos_opt())
            .unwrap_or(0)
    }

    pub fn resolution_label(&self) -> Option<String> {
        match self.kind {
            MediaKind::Image => {
                let info = self.image.as_ref()?;
                match (info.width, info.height) {
                    (Some(w), Some(h)) if w > 0 && h > 0 => Some(format!("{w}×{h}")),
                    _ => None,
                }
            }
            MediaKind::Video => self.video.as_ref()?.resolution_label(),
        }
    }

    pub fn camera_label(&self) -> Option<String> {
        match self.kind {
            MediaKind::Image => self.image.as_ref()?.camera_label(),
            MediaKind::Video => self.video.as_ref()?.camera_label(),
        }
    }

    pub fn taken_at(&self) -> Option<NaiveDateTime> {
        match self.kind {
            MediaKind::Image => self.image.as_ref()?.taken_at,
            MediaKind::Video => self.video.as_ref()?.created_at,
        }
    }

    pub fn list_subtitle(&self) -> String {
        let mut parts = Vec::new();
        parts.push(self.format_label());
        if let Some(res) = self.resolution_label() {
            parts.push(res);
        }
        if self.kind == MediaKind::Video
            && let Some(v) = &self.video
            && let Some(d) = v.duration_label()
        {
            parts.push(d);
        }
        parts.push(self.size_label());
        parts.join("  ·  ")
    }
}

impl fmt::Display for MediaKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.label())
    }
}

pub fn image_extensions() -> &'static [&'static str] {
    &[
        "jpg", "jpeg", "png", "tif", "tiff", "webp", "heic", "heif", "hif", "avif", "jxl",
    ]
}

pub fn video_extensions() -> &'static [&'static str] {
    &["mp4", "m4v", "mov", "3gp", "3g2"]
}

pub fn is_video_extension(ext: &str) -> bool {
    video_extensions().contains(&ext)
}

/// Extensions which little_exif can write. JPEG-family files are all mapped to JPEG.
pub fn is_writable_extension(ext: &str) -> bool {
    matches!(
        ext,
        "jpg" | "jpeg" | "png" | "tif" | "tiff" | "webp" | "heic" | "heif" | "hif" | "avif" | "jxl"
    )
}

pub const CAMERA_BRANDS: [&str; 17] = [
    "SONY",
    "Canon",
    "Nikon",
    "Lumix",
    "Fujifilm",
    "Leica",
    "HASSELBLAD",
    "SIGMA",
    "PENTAX",
    "RICOH",
    "Minolta",
    "Phase One",
    "小蚁",
    "永诺",
    "DJI",
    "Insta360",
    "其他",
];

pub fn known_camera_brand(make: &str) -> Option<&'static str> {
    let make = make.trim().to_lowercase();
    if make.is_empty() {
        return None;
    }
    let brand = match make.as_str() {
        "sony" => "SONY",
        "canon" => "Canon",
        "nikon" | "niokn" => "Nikon",
        "lumix" | "panasonic" => "Lumix",
        "fujifilm" | "fuji" => "Fujifilm",
        "leica" => "Leica",
        "hasselblad" => "HASSELBLAD",
        "sigma" => "SIGMA",
        "pentax" => "PENTAX",
        "ricoh" => "RICOH",
        "minolta" | "konica minolta" => "Minolta",
        "phase one" | "phaseone" => "Phase One",
        "小蚁" | "xiaoyi" | "yi" => "小蚁",
        "永诺" | "yongnuo" => "永诺",
        "dji" => "DJI",
        "insta360" | "insta 360" => "Insta360",
        _ => return None,
    };
    Some(brand)
}

pub fn kind_for_extension(ext: &str) -> Option<MediaKind> {
    if image_extensions().contains(&ext) {
        Some(MediaKind::Image)
    } else if video_extensions().contains(&ext) {
        Some(MediaKind::Video)
    } else {
        None
    }
}

/// Stable, filesystem-safe cache key for a path without exposing it in JSON keys.
pub fn path_key(path: &Path) -> String {
    hex_encode_bytes(path.as_os_str().as_encoded_bytes())
}

/// Cross-platform normalized key (on Windows: `/` -> `\` and ASCII lowercase) for API/annotation matching.
pub fn normalized_path_key(path: &Path) -> String {
    if cfg!(windows) {
        let mut norm = path.to_string_lossy().replace('/', "\\");
        norm.make_ascii_lowercase();
        hex_encode_bytes(norm.as_bytes())
    } else {
        path_key(path)
    }
}

fn hex_encode_bytes(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut key = String::with_capacity(bytes.len() * 2);
    for &byte in bytes {
        key.push(HEX[(byte >> 4) as usize] as char);
        key.push(HEX[(byte & 0x0f) as usize] as char);
    }
    key
}

pub fn format_bytes(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit < UNITS.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{bytes} B")
    } else {
        format!("{value:.1} {}", UNITS[unit])
    }
}

pub fn format_duration(seconds: f64) -> String {
    if !seconds.is_finite() || seconds < 0.0 {
        return "—".to_string();
    }
    let total = seconds.round() as u64;
    let h = total / 3600;
    let m = (total % 3600) / 60;
    let s = total % 60;
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m}:{s:02}")
    }
}

pub fn format_exposure(seconds: f64) -> String {
    if !seconds.is_finite() || seconds <= 0.0 {
        return "—".to_string();
    }
    if seconds >= 1.0 {
        format!("{}s", trim_float(seconds, 1))
    } else {
        let denom = (1.0 / seconds).round() as u64;
        format!("1/{denom}s")
    }
}

pub fn trim_float(value: f64, decimals: usize) -> String {
    let mut text = format!("{value:.decimals$}");
    if text.contains('.') {
        while text.ends_with('0') {
            text.pop();
        }
        if text.ends_with('.') {
            text.pop();
        }
    }
    text
}

pub fn format_datetime(value: &NaiveDateTime) -> String {
    value.format("%Y-%m-%d %H:%M:%S").to_string()
}

pub fn format_friendly_datetime(value: &NaiveDateTime) -> String {
    if i18n::is_en() {
        const WEEKDAYS_EN: [&str; 7] = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];
        let weekday = WEEKDAYS_EN[value.weekday().num_days_from_monday() as usize];
        return format!(
            "{}-{:02}-{:02} ({}) {:02}:{:02}",
            value.year(),
            value.month(),
            value.day(),
            weekday,
            value.hour(),
            value.minute()
        );
    }
    const WEEKDAYS: [&str; 7] = [
        "星期一",
        "星期二",
        "星期三",
        "星期四",
        "星期五",
        "星期六",
        "星期日",
    ];
    let weekday = WEEKDAYS[value.weekday().num_days_from_monday() as usize];
    format!(
        "{}.{:02}.{:02}（{}）{:02}:{:02}",
        value.year(),
        value.month(),
        value.day(),
        weekday,
        value.hour(),
        value.minute()
    )
}

pub fn format_friendly_local(value: &DateTime<Local>) -> String {
    format_friendly_datetime(&value.naive_local())
}

pub fn format_fps(fps: f64) -> String {
    if !fps.is_finite() || fps <= 0.0 {
        "—".to_string()
    } else {
        format!("{} fps", trim_float(fps, 2))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::NaiveDate;

    #[test]
    fn formats_friendly_datetime_with_weekday() {
        let value = NaiveDate::from_ymd_opt(2026, 7, 22)
            .unwrap()
            .and_hms_opt(23, 33, 0)
            .unwrap();
        assert_eq!(
            format_friendly_datetime(&value),
            "2026.07.22（星期三）23:33"
        );
    }

    #[test]
    fn deduplicates_corporate_camera_labels() {
        assert_eq!(
            format_camera_label(Some("NIKON CORPORATION"), Some("NIKON Z 8")).as_deref(),
            Some("NIKON Z 8")
        );
        assert_eq!(
            format_camera_label(Some("LEICA CAMERA AG"), Some("LEICA Q3")).as_deref(),
            Some("LEICA Q3")
        );
        assert_eq!(
            format_camera_label(Some("Canon Inc."), Some("Canon EOS R5")).as_deref(),
            Some("Canon EOS R5")
        );
        assert_eq!(
            format_camera_label(Some("OLYMPUS IMAGING CORP."), Some("E-M1")).as_deref(),
            Some("OLYMPUS E-M1")
        );
        assert_eq!(
            format_camera_label(Some("Panasonic"), Some("DC-S1")).as_deref(),
            Some("Panasonic DC-S1")
        );
    }
}
