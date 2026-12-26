use std::collections::BTreeMap;
use std::path::PathBuf;

use crate::model::{MediaEntry, MediaKind};

#[derive(Clone, Debug, PartialEq)]
pub struct GpsCluster {
    pub label: String,
    pub lat: f64,
    pub lon: f64,
    pub count: usize,
}

#[derive(Clone, Default)]
pub struct Stats {
    pub images: usize,
    pub videos: usize,
    pub image_bytes: u64,
    pub video_bytes: u64,
    pub errors: usize,
    pub formats: BTreeMap<String, usize>,
    pub makes: BTreeMap<String, usize>,
    pub models: BTreeMap<String, usize>,
    pub lenses: BTreeMap<String, usize>,
    pub isos: BTreeMap<u32, usize>,
    pub apertures: BTreeMap<u32, usize>,
    pub focal_bins: Vec<(String, usize)>,
    pub years: BTreeMap<i32, usize>,
    pub months: [usize; 12],
    pub year_samples: BTreeMap<i32, PathBuf>,
    pub month_samples: [Option<PathBuf>; 12],
    pub gps_count: usize,
    pub gps_points: Vec<(f64, f64)>,
    pub gps_clusters: Vec<GpsCluster>,
    pub total_gps_clusters: usize,
    pub image_resolutions: BTreeMap<String, usize>,
    pub video_codecs: BTreeMap<String, usize>,
    pub video_resolutions: BTreeMap<String, usize>,
    pub video_makes: BTreeMap<String, usize>,
    pub video_years: BTreeMap<i32, usize>,
    pub video_seconds: f64,
}

const FOCAL_BINS: [(&str, f64, f64); 8] = [
    ("< 16mm", 0.0, 16.0),
    ("16–23mm", 16.0, 24.0),
    ("24–34mm", 24.0, 35.0),
    ("35–49mm", 35.0, 50.0),
    ("50–84mm", 50.0, 85.0),
    ("85–134mm", 85.0, 135.0),
    ("135–199mm", 135.0, 200.0),
    ("≥ 200mm", 200.0, f64::INFINITY),
];

impl Stats {
    pub fn compute(entries: &[MediaEntry]) -> Stats {
        let mut stats = Stats {
            focal_bins: FOCAL_BINS
                .iter()
                .map(|(label, _, _)| (label.to_string(), 0))
                .collect(),
            ..Default::default()
        };
        let mut gps_all: Vec<(f64, f64)> = Vec::new();
        // (lat_sum, lon_sum, count) 按 ~1km (0.01°) 栅格聚合成真实足迹点
        let mut cluster_acc: BTreeMap<String, (f64, f64, usize)> = BTreeMap::new();

        for entry in entries {
            if entry.read_error.is_some() {
                stats.errors += 1;
            }
            *stats
                .formats
                .entry(normalize_format(&entry.ext))
                .or_insert(0) += 1;

            match entry.kind {
                MediaKind::Image => {
                    stats.images += 1;
                    stats.image_bytes += entry.size;
                    let Some(info) = &entry.image else { continue };
                    if let Some(make) = clean(&info.make) {
                        *stats.makes.entry(make).or_insert(0) += 1;
                    }
                    if let Some(camera) = info.camera_label() {
                        *stats.models.entry(camera).or_insert(0) += 1;
                    }
                    if let Some(lens) = clean(&info.lens) {
                        *stats.lenses.entry(lens).or_insert(0) += 1;
                    }
                    if let Some(iso) = info.iso {
                        *stats.isos.entry(iso).or_insert(0) += 1;
                    }
                    if let Some(f) = info
                        .f_number
                        .filter(|f| f.is_finite() && *f > 0.0 && *f <= 256.0)
                    {
                        let key = (f * 10.0).round() as u32;
                        *stats.apertures.entry(key).or_insert(0) += 1;
                    }
                    if let Some(focal) = info.focal_length.filter(|v| v.is_finite() && *v > 0.0)
                        && let Some(index) = FOCAL_BINS
                            .iter()
                            .position(|(_, min, max)| focal >= *min && focal < *max)
                    {
                        stats.focal_bins[index].1 += 1;
                    }
                    if let Some(at) = info.taken_at {
                        use chrono::Datelike;
                        let year = at.year();
                        *stats.years.entry(year).or_insert(0) += 1;
                        stats
                            .year_samples
                            .entry(year)
                            .or_insert_with(|| entry.path.clone());
                        let month = at.month0() as usize;
                        stats.months[month] += 1;
                        if stats.month_samples[month].is_none() {
                            stats.month_samples[month] = Some(entry.path.clone());
                        }
                    }
                    if let Some(resolution) = resolution_label(info.width, info.height) {
                        *stats.image_resolutions.entry(resolution).or_insert(0) += 1;
                    }
                    if let Some((lat, lon)) = info.gps.filter(|&(la, lo)| valid_gps(la, lo)) {
                        stats.gps_count += 1;
                        gps_all.push((lat, lon));
                        let key = cluster_key(lat, lon);
                        let acc = cluster_acc.entry(key).or_insert((0.0, 0.0, 0));
                        acc.0 += lat;
                        acc.1 += lon;
                        acc.2 += 1;
                    }
                }
                MediaKind::Video => {
                    stats.videos += 1;
                    stats.video_bytes += entry.size;
                    let Some(info) = &entry.video else { continue };
                    if let Some(codec) = clean(&info.codec) {
                        *stats.video_codecs.entry(codec).or_insert(0) += 1;
                    }
                    if let Some(resolution) = resolution_label(info.width, info.height) {
                        *stats.video_resolutions.entry(resolution).or_insert(0) += 1;
                    }
                    if let Some(make) = clean(&info.make) {
                        *stats.video_makes.entry(make).or_insert(0) += 1;
                    }
                    if let Some(at) = info.created_at {
                        use chrono::Datelike;
                        *stats.video_years.entry(at.year()).or_insert(0) += 1;
                    }
                    if let Some(duration) = info.duration_secs {
                        stats.video_seconds += duration;
                    }
                    if let Some((lat, lon)) = info.gps.filter(|&(la, lo)| valid_gps(la, lo)) {
                        stats.gps_count += 1;
                        gps_all.push((lat, lon));
                        let key = cluster_key(lat, lon);
                        let acc = cluster_acc.entry(key).or_insert((0.0, 0.0, 0));
                        acc.0 += lat;
                        acc.1 += lon;
                        acc.2 += 1;
                    }
                }
            }
        }

        if gps_all.len() > 600 {
            let step = (gps_all.len() as f64 / 600.0).ceil() as usize;
            stats.gps_points = gps_all.into_iter().step_by(step.max(1)).collect();
        } else {
            stats.gps_points = gps_all;
        }

        let mut clusters: Vec<GpsCluster> = cluster_acc
            .into_iter()
            .map(|(label, (lat_sum, lon_sum, count))| GpsCluster {
                label,
                lat: lat_sum / count as f64,
                lon: lon_sum / count as f64,
                count,
            })
            .collect();
        clusters.sort_by(|a, b| b.count.cmp(&a.count).then_with(|| a.label.cmp(&b.label)));
        stats.total_gps_clusters = clusters.len();
        clusters.truncate(32);
        stats.gps_clusters = clusters;

        stats
    }
}

fn valid_gps(lat: f64, lon: f64) -> bool {
    lat.is_finite()
        && lon.is_finite()
        && (-90.0..=90.0).contains(&lat)
        && (-180.0..=180.0).contains(&lon)
        && !(lat.abs() < 1e-6 && lon.abs() < 1e-6)
}

fn cluster_key(lat: f64, lon: f64) -> String {
    let mut qlat = (lat * 100.0).round() / 100.0;
    if qlat == 0.0 {
        qlat = 0.0;
    }
    let mut qlon = (lon * 100.0).round() / 100.0;
    if qlon == 0.0 {
        qlon = 0.0;
    } else if qlon <= -180.0 {
        qlon = 180.0;
    }
    format!("{qlat:.2}, {qlon:.2}")
}

fn clean(value: &Option<String>) -> Option<String> {
    value
        .as_ref()
        .map(|v| v.trim())
        .filter(|v| !v.is_empty())
        .map(ToString::to_string)
}

fn normalize_format(ext: &str) -> String {
    match ext {
        "jpg" | "jpeg" => "JPEG",
        "tif" | "tiff" => "TIFF",
        "heic" | "heif" | "hif" => "HEIF",
        "mov" => "MOV",
        "mp4" => "MP4",
        "m4v" => "M4V",
        "3gp" => "3GP",
        "3g2" => "3G2",
        other => other,
    }
    .to_uppercase()
}

fn resolution_label(width: Option<u32>, height: Option<u32>) -> Option<String> {
    match (width, height) {
        (Some(w), Some(h)) if w > 0 && h > 0 => Some(format!("{w}×{h}")),
        _ => None,
    }
}

pub fn sorted_counts(map: &BTreeMap<String, usize>, limit: usize) -> Vec<(String, usize)> {
    let mut values: Vec<(String, usize)> = map.iter().map(|(k, v)| (k.clone(), *v)).collect();
    values.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    values.truncate(limit);
    values
}

pub fn sorted_numeric_counts(map: &BTreeMap<u32, usize>, limit: usize) -> Vec<(u32, usize)> {
    if limit == 0 {
        return Vec::new();
    }
    let mut values: Vec<(u32, usize)> = map.iter().map(|(k, v)| (*k, *v)).collect();
    if values.len() > limit {
        values.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        values.truncate(limit);
    }
    values.sort_by_key(|(k, _)| *k);
    values
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{ImageInfo, MediaEntry};

    #[test]
    fn filters_invalid_gps_aperture_focal_and_merges_neg_zero() {
        let mk =
            |name: &str, gps: Option<(f64, f64)>, f_number: Option<f64>, focal: Option<f64>| {
                MediaEntry {
                    path: PathBuf::from(name),
                    kind: MediaKind::Image,
                    name: name.to_string(),
                    ext: "jpg".to_string(),
                    size: 100,
                    modified: None,
                    image: Some(ImageInfo {
                        gps,
                        f_number,
                        focal_length: focal,
                        ..Default::default()
                    }),
                    video: None,
                    read_error: None,
                }
            };
        let entries = vec![
            mk(
                "nan.jpg",
                Some((f64::NAN, f64::NAN)),
                Some(f64::INFINITY),
                Some(0.0),
            ),
            mk("null.jpg", Some((0.0, 0.0)), Some(2.8), Some(35.0)),
            mk("g1.jpg", Some((51.48, -0.002)), None, None),
            mk("g2.jpg", Some((51.48, 0.002)), None, None),
        ];
        let s = Stats::compute(&entries);
        assert_eq!(s.gps_count, 2);
        assert_eq!(s.gps_clusters.len(), 1);
        assert_eq!(s.total_gps_clusters, 1);
        assert_eq!(s.gps_clusters[0].label, "51.48, 0.00");
        assert_eq!(s.apertures.len(), 1);
        assert_eq!(s.focal_bins[0].1, 0);
    }
}
