use std::collections::{HashMap, HashSet};
use std::fs::{self, File};
use std::io::{self, Cursor, Read};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::time::Duration;

use image::{DynamicImage, GenericImageView, ImageReader, Limits};
use serde::{Deserialize, Serialize};

use crate::annotations::{CullStatus, PhotoAnnotation};
use crate::i18n;
use crate::model::{MediaEntry, MediaKind, path_key};

const CACHE_VERSION: u32 = 2;
const MAX_CACHE_FILE_BYTES: u64 = 96 * 1024 * 1024;
const MAX_RECORDS: usize = 100_000;
const MIN_WORKERS: usize = 4;
const MAX_WORKERS: usize = 16;
const EXACT_PAIRWISE_LIMIT: usize = 2_400;
/// 预读流水线总在途字节预算（192 MB），避免 SMB 吞吐高于解码时撑爆内存。
const PIPELINE_BYTE_BUDGET: usize = 192 * 1024 * 1024;
/// 单文件走内存单次读取（复用同一份字节计算 SHA-256 + 解码）的上限（128 MB）。
const SINGLE_READ_MAX_BYTES: u64 = 128 * 1024 * 1024;
/// 大图（编码体积 > 16 MB）并发解码配额上限，压平 2.27 GB 内存尖峰。
const LARGE_FILE_THRESHOLD: u64 = 16 * 1024 * 1024;
const MAX_CONCURRENT_LARGE_DECODES: usize = 4;
const CACHE_SAVE_INTERVAL: Duration = Duration::from_secs(60);
const CACHE_SAVE_MIN_NEW: usize = 200;

/// User-selectable duplicate matching strictness.
/// Changing this re-clusters cached fingerprints instantaneously without re-decoding images.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum DuplicateSensitivity {
    /// Byte-identical files only (SHA-256).
    ExactOnly,
    /// Exact duplicates + near-identical recompressions/resizes.
    Strict,
    /// Default: duplicates + tight burst shots.
    #[default]
    Balanced,
    /// Wider burst shots, minor crops, and larger exposure changes.
    Loose,
}

impl DuplicateSensitivity {
    pub const ALL: [Self; 4] = [Self::ExactOnly, Self::Strict, Self::Balanced, Self::Loose];

    pub fn label(self) -> &'static str {
        match self {
            Self::ExactOnly => i18n::tr("仅完全重复", "Exact Only"),
            Self::Strict => i18n::tr("严格", "Strict"),
            Self::Balanced => i18n::tr("标准", "Balanced"),
            Self::Loose => i18n::tr("宽松", "Loose"),
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            Self::ExactOnly => i18n::tr(
                "仅匹配字节完全一致的文件（SHA-256）",
                "Match only byte-identical files (SHA-256)",
            ),
            Self::Strict => i18n::tr(
                "匹配完全重复、重压缩或等比缩放副本",
                "Match exact duplicates, recompressed copies, and rescaled frames",
            ),
            Self::Balanced => i18n::tr(
                "匹配重复副本与轻微抖动/曝光差异的连拍",
                "Match duplicates plus burst shots with minor shake or exposure shifts",
            ),
            Self::Loose => i18n::tr(
                "匹配较宽松的连拍、轻微裁切或明显曝光变化",
                "Match looser bursts, slight crops, and stronger exposure changes",
            ),
        }
    }

    fn thresholds(self) -> MatchThresholds {
        match self {
            Self::ExactOnly => MatchThresholds {
                max_phash: 0,
                max_dhash: 0,
                max_combined: 0,
                max_color_dist: 0.0,
                max_exposure_shift: 0.0,
                max_aspect_ratio_diff: 0.0,
                min_similarity: 100,
                probe_two_bit: false,
            },
            Self::Strict => MatchThresholds {
                max_phash: 6,
                max_dhash: 8,
                max_combined: 12,
                max_color_dist: 18.0,
                max_exposure_shift: 24.0,
                max_aspect_ratio_diff: 0.04,
                min_similarity: 84,
                probe_two_bit: false,
            },
            Self::Balanced => MatchThresholds {
                max_phash: 10,
                max_dhash: 12,
                max_combined: 20,
                max_color_dist: 30.0,
                max_exposure_shift: 42.0,
                max_aspect_ratio_diff: 0.09,
                min_similarity: 74,
                probe_two_bit: true,
            },
            Self::Loose => MatchThresholds {
                max_phash: 14,
                max_dhash: 16,
                max_combined: 28,
                max_color_dist: 44.0,
                max_exposure_shift: 60.0,
                max_aspect_ratio_diff: 0.16,
                min_similarity: 64,
                probe_two_bit: true,
            },
        }
    }
}

#[derive(Clone, Copy)]
struct MatchThresholds {
    max_phash: u32,
    max_dhash: u32,
    max_combined: u32,
    max_color_dist: f32,
    max_exposure_shift: f32,
    max_aspect_ratio_diff: f32,
    min_similarity: u8,
    probe_two_bit: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DuplicateKind {
    /// All items in the group are byte-identical.
    Exact,
    /// Perceptually near-identical (re-encoded / resized / metadata changed).
    NearDuplicate,
    /// Burst shots or slight framing / exposure variations.
    SimilarBurst,
}

impl DuplicateKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Exact => i18n::tr("完全重复", "Exact Match"),
            Self::NearDuplicate => i18n::tr("近似重复", "Near Duplicate"),
            Self::SimilarBurst => i18n::tr("相似连拍", "Burst / Similar"),
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct VisualFeatures {
    /// 64-bit separable 2D DCT perceptual hash (32x32 -> 8x8 low-freq AC).
    pub phash: u64,
    /// 64-bit horizontal gradient difference hash (9x8).
    pub dhash_h: u64,
    /// 64-bit vertical gradient difference hash (8x9).
    pub dhash_v: u64,
    pub width: u32,
    pub height: u32,
    pub aspect: f32,
    /// 4x4 spatial YCbCr color descriptor (16 cells * 3 bytes: [Y, Cb, Cr]).
    pub color_grid: Vec<u8>,
    pub avg_rgb: [u8; 3],
    /// Normalized optical focus sharpness (0..=1), measured on full-res ROIs.
    pub sharpness: f32,
    /// Mean luminance (0..=1).
    pub brightness: f32,
    /// Luminance standard deviation (0..=1).
    pub contrast: f32,
    /// Fraction of pixels near black/white clipping (0..=1).
    pub clipped: f32,
    /// Fraction of pixels clipped to highlight white (y >= 248).
    #[serde(default)]
    pub highlight_clip: f32,
    /// Fraction of pixels crushed to shadow black (y <= 7).
    #[serde(default)]
    pub shadow_clip: f32,
    /// Summary quality score (0..=1).
    pub quality: f32,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Fingerprint {
    pub size: u64,
    pub modified_ns: i64,
    /// Optional SHA-256 content hash, populated whenever >= 2 files share the same size.
    #[serde(default)]
    pub content_hash: Option<[u8; 32]>,
    pub features: VisualFeatures,
}

impl VisualFeatures {
    pub fn pixels(&self) -> u64 {
        self.width as u64 * self.height as u64
    }

    pub fn exposure_score(&self) -> f32 {
        let centered = (1.0 - ((self.brightness - 0.48).abs() * 2.0)).clamp(0.0, 1.0);
        (centered * (1.0 - self.clipped * 0.85)).clamp(0.0, 1.0)
    }

    /// Relative preference score inside a duplicate group (0..=1).
    /// Balances resolution, full-resolution optical focus sharpness, exposure,
    /// contrast, and compression fidelity (bytes per pixel).
    pub fn preference_score(&self, file_size: u64) -> f64 {
        let pixels = self.pixels();
        let resolution = if pixels > 0 {
            (((pixels as f64).log10() - 4.8) / 3.0).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let sharpness = (self.sharpness as f64).clamp(0.0, 1.0);
        let exposure = (self.exposure_score() as f64).clamp(0.0, 1.0);
        let contrast = (self.contrast as f64 / 0.26).clamp(0.0, 1.0);
        let bpp = if pixels > 0 && file_size > 0 {
            let ratio = file_size as f64 / pixels as f64;
            (ratio / (ratio + 0.55)).clamp(0.0, 1.0)
        } else {
            0.0
        };
        resolution * 0.38 + sharpness * 0.34 + exposure * 0.13 + contrast * 0.08 + bpp * 0.07
    }
}

#[derive(Clone, Debug)]
pub struct DuplicateItem {
    pub path: PathBuf,
    pub file_size: u64,
    pub width: u32,
    pub height: u32,
    pub sharpness: f32,
    pub exposure: f32,
    pub contrast: f32,
    pub preference_score: f64,
    pub similarity: u8,
    pub exact_match: bool,
}

impl DuplicateItem {
    pub fn pixels(&self) -> u64 {
        self.width as u64 * self.height as u64
    }

    pub fn sharpness_percent(&self) -> u8 {
        (self.sharpness * 100.0).round().clamp(0.0, 100.0) as u8
    }
}

#[derive(Clone, Debug)]
pub struct DuplicateGroup {
    pub kind: DuplicateKind,
    pub items: Vec<DuplicateItem>,
    pub paths: Vec<PathBuf>,
    pub preferred: PathBuf,
    pub preferred_reason: String,
    pub similarity: u8,
    pub min_similarity: u8,
    pub reclaimable_bytes: u64,
}

impl DuplicateGroup {
    pub fn similarity_percent(&self) -> u8 {
        self.similarity
    }
}

#[derive(Clone, Default)]
pub struct VisionReport {
    pub groups: Vec<DuplicateGroup>,
    pub preferred: Arc<HashSet<PathBuf>>,
    pub sensitivity: DuplicateSensitivity,
    pub analyzed: usize,
    pub failed: usize,
    pub total: usize,
    pub reclaimable_bytes: u64,
    pub exact_group_count: usize,
    /// Retained fingerprints so sensitivity changes re-cluster instantaneously.
    pub fingerprints: Arc<Vec<(PathBuf, Fingerprint)>>,
}

impl VisionReport {
    /// Re-cluster the already analyzed fingerprints under a new sensitivity preset.
    pub fn recluster(&self, sensitivity: DuplicateSensitivity) -> Self {
        build_report_from_arc(
            self.fingerprints.clone(),
            self.failed,
            self.total,
            sensitivity,
        )
    }

    /// Return a new report after removing quarantined/deleted paths from the groups.
    pub fn without_paths(&self, removed: &HashSet<PathBuf>) -> Self {
        let remaining: Vec<(PathBuf, Fingerprint)> = self
            .fingerprints
            .iter()
            .filter(|(path, _)| !removed.contains(path))
            .cloned()
            .collect();
        let total = self.total.saturating_sub(removed.len());
        build_report(remaining, self.failed, total, self.sensitivity)
    }

    /// 零依赖纯 Rust 基础自动选片：结合连拍优选、5-ROI 光学锐度与高光/暗部裁切比例，
    /// 生成与外部 AI 插件统一格式的 `PhotoAnnotation` 建议（绝不修改任何原文件）。
    pub fn build_auto_cull_annotations(&self) -> Vec<PhotoAnnotation> {
        let mut group_non_best: HashSet<&Path> = HashSet::new();
        for group in &self.groups {
            for item in &group.items {
                if item.path != group.preferred {
                    group_non_best.insert(item.path.as_path());
                }
            }
        }

        let mut out = Vec::with_capacity(self.fingerprints.len());
        for (path, fp) in self.fingerprints.iter() {
            let f = &fp.features;
            let score = ((f.preference_score(fp.size) * 10.0) as f32).clamp(0.0, 10.0);
            let mut badges: Vec<String> = Vec::new();
            let mut tags: Vec<String> = Vec::new();
            let mut status: Option<CullStatus> = None;

            let is_blur = f.sharpness < 0.14 && f.contrast > 0.04;
            let is_over = f.highlight_clip > 0.22 || f.brightness > 0.90;
            let is_under = f.shadow_clip > 0.35 || f.brightness < 0.08;

            if self.preferred.contains(path) {
                status = Some(CullStatus::Pick);
                badges.push(i18n::tr("连拍最佳", "Burst Best").to_string());
                tags.push("burst-best".to_string());
            } else if group_non_best.contains(path.as_path()) {
                status = Some(CullStatus::Reject);
                badges.push(i18n::tr("连拍次选", "Burst Alt").to_string());
                tags.push("burst-alt".to_string());
            }

            if is_blur {
                if status != Some(CullStatus::Pick) {
                    status = Some(CullStatus::Reject);
                }
                badges.push(i18n::tr("疑似糊片", "Soft Focus").to_string());
                tags.push("blurry".to_string());
            }
            if is_over {
                if status.is_none() {
                    status = Some(CullStatus::Maybe);
                }
                badges.push(i18n::tr("疑似过曝", "Overexposed").to_string());
                tags.push("overexposed".to_string());
            } else if is_under {
                if status.is_none() {
                    status = Some(CullStatus::Maybe);
                }
                badges.push(i18n::tr("疑似欠曝", "Underexposed").to_string());
                tags.push("underexposed".to_string());
            }

            if status.is_none() && f.sharpness >= 0.42 && f.exposure_score() >= 0.55 {
                status = Some(CullStatus::Pick);
                badges.push(i18n::tr("画质优秀", "Sharp Pick").to_string());
                tags.push("sharp".to_string());
            }

            if status.is_some() || !badges.is_empty() {
                out.push(PhotoAnnotation {
                    path: path.to_string_lossy().into_owned(),
                    source: "builtin:auto-cull".to_string(),
                    status,
                    score: Some((score * 10.0).round() / 10.0),
                    badges,
                    tags,
                    note: Some(format!(
                        "锐度 {:.0}% · 曝光 {:.0}% · 高光裁切 {:.0}% · 暗部死黑 {:.0}%",
                        f.sharpness * 100.0,
                        f.exposure_score() * 100.0,
                        f.highlight_clip * 100.0,
                        f.shadow_clip * 100.0,
                    )),
                    updated_at: 0,
                });
            }
        }
        out
    }
}

pub enum VisionMsg {
    Progress { done: usize, total: usize },
    Finished(VisionReport),
    Failed(String),
}

pub struct VisionHandle {
    pub rx: Receiver<VisionMsg>,
    pub cancel: Arc<AtomicBool>,
}

impl Drop for VisionHandle {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

#[derive(Clone)]
struct VisionEntry {
    path: PathBuf,
    size: u64,
    modified_ns: i64,
    orientation: u16,
}

fn supported_entry(entry: &MediaEntry) -> Option<VisionEntry> {
    if entry.kind != MediaKind::Image || !is_visual_extension(&entry.ext) {
        return None;
    }
    let image = entry.image.as_ref();
    Some(VisionEntry {
        path: entry.path.clone(),
        size: entry.size,
        modified_ns: entry.modified_ns(),
        orientation: image.map(|value| value.orientation).unwrap_or(1),
    })
}

pub fn worker_count() -> usize {
    std::thread::available_parallelism()
        .map(|value| value.get())
        .unwrap_or(4)
        .clamp(MIN_WORKERS, MAX_WORKERS)
}

pub fn is_visual_extension(ext: &str) -> bool {
    matches!(
        ext,
        "jpg" | "jpeg" | "png" | "tif" | "tiff" | "webp" | "bmp" | "gif"
    )
}

pub fn start_entries(
    entries: &[MediaEntry],
    cache: Arc<VisionCache>,
    sensitivity: DuplicateSensitivity,
) -> Option<VisionHandle> {
    let entries: Vec<VisionEntry> = entries.iter().filter_map(supported_entry).collect();
    if entries.is_empty() {
        return None;
    }
    let (tx, rx) = mpsc::channel();
    let cancel = Arc::new(AtomicBool::new(false));
    let thread_cancel = cancel.clone();

    std::thread::Builder::new()
        .name("exif-vision".to_string())
        .spawn(move || {
            run_analysis(entries, cache, sensitivity, tx, thread_cancel);
        })
        .expect("无法启动视觉分析线程");

    Some(VisionHandle { rx, cancel })
}

/// Build a provisional report from cached fingerprints only.
pub fn cached_report(
    entries: &[MediaEntry],
    cache: &VisionCache,
    sensitivity: DuplicateSensitivity,
) -> Option<VisionReport> {
    let total = entries
        .iter()
        .filter(|entry| supported_entry(entry).is_some())
        .count();
    let mut items = Vec::new();
    for entry in entries {
        let Some(entry) = supported_entry(entry) else {
            continue;
        };
        if let Some(fingerprint) = cache.lookup(&entry.path, entry.size, entry.modified_ns) {
            items.push((entry.path, fingerprint));
        }
    }
    if items.is_empty() {
        return None;
    }
    Some(build_report(items, 0, total, sensitivity))
}

/// 在途内存字节预算锁：预读线程按需申请，解码完成后 RAII 归还，取消时通过超时唤醒立即退出。
struct ByteBudget {
    max_bytes: usize,
    state: Mutex<usize>,
    cv: Condvar,
}

impl ByteBudget {
    fn new(max_bytes: usize) -> Arc<Self> {
        Arc::new(Self {
            max_bytes,
            state: Mutex::new(0),
            cv: Condvar::new(),
        })
    }

    fn acquire(self: &Arc<Self>, bytes: usize, cancel: &AtomicBool) -> Option<BudgetGuard> {
        let need = bytes.min(self.max_bytes).max(1);
        let mut used = self.state.lock().unwrap_or_else(|e| e.into_inner());
        while *used > 0 && *used + need > self.max_bytes {
            if cancel.load(Ordering::Relaxed) {
                return None;
            }
            let (next, _) = self
                .cv
                .wait_timeout(used, Duration::from_millis(60))
                .unwrap_or_else(|e| e.into_inner());
            used = next;
        }
        *used += need;
        Some(BudgetGuard {
            budget: self.clone(),
            amount: need,
        })
    }

    fn release(&self, amount: usize) {
        let mut used = self.state.lock().unwrap_or_else(|e| e.into_inner());
        *used = used.saturating_sub(amount);
        self.cv.notify_all();
    }
}

struct BudgetGuard {
    budget: Arc<ByteBudget>,
    amount: usize,
}

impl Drop for BudgetGuard {
    fn drop(&mut self) {
        self.budget.release(self.amount);
    }
}

/// 大图解码并发配额，防止 16 个工作线程同时解码 40MP–60MP 大图导致内存飙升至 2GB+。
struct LargeDecodeGate {
    limit: usize,
    active: Mutex<usize>,
    cv: Condvar,
}

impl LargeDecodeGate {
    fn new(limit: usize) -> Arc<Self> {
        Arc::new(Self {
            limit: limit.max(1),
            active: Mutex::new(0),
            cv: Condvar::new(),
        })
    }

    fn acquire(self: &Arc<Self>, cancel: &AtomicBool) -> Option<DecodePermit> {
        let mut count = self.active.lock().unwrap_or_else(|e| e.into_inner());
        while *count >= self.limit {
            if cancel.load(Ordering::Relaxed) {
                return None;
            }
            let (next, _) = self
                .cv
                .wait_timeout(count, Duration::from_millis(60))
                .unwrap_or_else(|e| e.into_inner());
            count = next;
        }
        *count += 1;
        Some(DecodePermit { gate: self.clone() })
    }

    fn release(&self) {
        let mut count = self.active.lock().unwrap_or_else(|e| e.into_inner());
        *count = count.saturating_sub(1);
        self.cv.notify_all();
    }
}

struct DecodePermit {
    gate: Arc<LargeDecodeGate>,
}

impl Drop for DecodePermit {
    fn drop(&mut self) {
        self.gate.release();
    }
}

enum PrefetchedItem {
    Bytes {
        entry: VisionEntry,
        needs_content_hash: bool,
        bytes: Vec<u8>,
        _budget: BudgetGuard,
    },
    StreamPath {
        entry: VisionEntry,
        needs_content_hash: bool,
    },
    ReadError {
        path: PathBuf,
        error: String,
    },
}

fn run_analysis(
    entries: Vec<VisionEntry>,
    cache: Arc<VisionCache>,
    sensitivity: DuplicateSensitivity,
    tx: Sender<VisionMsg>,
    cancel: Arc<AtomicBool>,
) {
    let total = entries.len();
    let mut size_counts: HashMap<u64, usize> = HashMap::with_capacity(total);
    for entry in &entries {
        if entry.size > 0 {
            *size_counts.entry(entry.size).or_insert(0) += 1;
        }
    }

    let mut cached = Vec::new();
    let mut missing = Vec::new();
    for entry in entries {
        if cancel.load(Ordering::Relaxed) {
            cache.save();
            return;
        }
        let needs_content_hash = size_counts.get(&entry.size).copied().unwrap_or(0) >= 2;
        if let Some(mut fingerprint) = cache.lookup(&entry.path, entry.size, entry.modified_ns) {
            if needs_content_hash && fingerprint.content_hash.is_none() {
                if let Ok(hash) = sha256_file(&entry.path) {
                    fingerprint.content_hash = Some(hash);
                    cache.put(&entry.path, fingerprint.clone());
                }
            }
            cached.push((entry.path, fingerprint));
        } else {
            missing.push((entry, needs_content_hash));
        }
    }

    let mut done = cached.len();
    let _ = tx.send(VisionMsg::Progress { done, total });

    if missing.is_empty() {
        let report = build_report(cached, 0, total, sensitivity);
        cache.save();
        let _ = tx.send(VisionMsg::Finished(report));
        return;
    }

    // 按路径排序，提高 SMB 机械盘顺序读取命中率，减少多路随机寻道
    missing.sort_by(|a, b| a.0.path.cmp(&b.0.path));

    let missing_count = missing.len();
    let large_gate = LargeDecodeGate::new(MAX_CONCURRENT_LARGE_DECODES);
    let (result_tx, result_rx) = mpsc::channel::<(PathBuf, Result<Fingerprint, String>)>();
    let mut spawned = 0usize;

    if missing_count >= 16 {
        // 流水线模式：3 个顺序预读线程 + CPU 并行解码池（单次读盘复用字节算 SHA-256 + 解码）
        let missing = Arc::new(missing);
        let next_io = Arc::new(AtomicUsize::new(0));
        let budget = ByteBudget::new(PIPELINE_BYTE_BUDGET);
        let (io_tx, io_rx) = mpsc::sync_channel::<PrefetchedItem>(16);
        let io_rx = Arc::new(Mutex::new(io_rx));

        let io_workers = 3usize.min(missing_count);
        for i in 0..io_workers {
            let missing = missing.clone();
            let next_io = next_io.clone();
            let cancel = cancel.clone();
            let budget = budget.clone();
            let io_tx = io_tx.clone();
            let _ = std::thread::Builder::new()
                .name(format!("exif-vision-io-{i}"))
                .spawn(move || {
                    loop {
                        if cancel.load(Ordering::Relaxed) {
                            return;
                        }
                        let pos = next_io.fetch_add(1, Ordering::Relaxed);
                        let Some((entry, needs_hash)) = missing.get(pos) else {
                            return;
                        };
                        let item = if entry.size > SINGLE_READ_MAX_BYTES {
                            PrefetchedItem::StreamPath {
                                entry: entry.clone(),
                                needs_content_hash: *needs_hash,
                            }
                        } else {
                            let est = (entry.size as usize).max(64 * 1024);
                            let Some(guard) = budget.acquire(est, &cancel) else {
                                return;
                            };
                            match fs::read(&entry.path) {
                                Ok(bytes) => PrefetchedItem::Bytes {
                                    entry: entry.clone(),
                                    needs_content_hash: *needs_hash,
                                    bytes,
                                    _budget: guard,
                                },
                                Err(err) => PrefetchedItem::ReadError {
                                    path: entry.path.clone(),
                                    error: format!("无法读取图片：{err}"),
                                },
                            }
                        };
                        if io_tx.send(item).is_err() {
                            return;
                        }
                    }
                });
        }
        drop(io_tx);

        let workers = worker_count().min(missing_count);
        for index in 0..workers {
            let io_rx = io_rx.clone();
            let cancel = cancel.clone();
            let large_gate = large_gate.clone();
            let result_tx = result_tx.clone();
            let spawn = std::thread::Builder::new()
                .name(format!("exif-vision-{index}"))
                .spawn(move || {
                    loop {
                        if cancel.load(Ordering::Relaxed) {
                            return;
                        }
                        let item = {
                            let rx = io_rx.lock().unwrap_or_else(|e| e.into_inner());
                            rx.recv_timeout(Duration::from_millis(80))
                        };
                        let item = match item {
                            Ok(it) => it,
                            Err(mpsc::RecvTimeoutError::Timeout) => continue,
                            Err(mpsc::RecvTimeoutError::Disconnected) => return,
                        };
                        let (path, result) = match item {
                            PrefetchedItem::Bytes {
                                entry,
                                needs_content_hash,
                                bytes,
                                _budget,
                            } => {
                                let _permit = if entry.size > LARGE_FILE_THRESHOLD {
                                    let Some(p) = large_gate.acquire(&cancel) else {
                                        return;
                                    };
                                    Some(p)
                                } else {
                                    None
                                };
                                let res = fingerprint_entry_from_bytes(
                                    &entry,
                                    &bytes,
                                    needs_content_hash,
                                );
                                drop(bytes);
                                drop(_budget);
                                (entry.path, res)
                            }
                            PrefetchedItem::StreamPath {
                                entry,
                                needs_content_hash,
                            } => {
                                let _permit = large_gate.acquire(&cancel);
                                if _permit.is_none() {
                                    return;
                                }
                                let res = fingerprint_entry(&entry, needs_content_hash);
                                (entry.path, res)
                            }
                            PrefetchedItem::ReadError { path, error } => (path, Err(error)),
                        };
                        if result_tx.send((path, result)).is_err() {
                            return;
                        }
                    }
                });
            if spawn.is_err() {
                break;
            }
            spawned += 1;
        }
    } else {
        let missing = Arc::new(missing);
        let next = Arc::new(AtomicUsize::new(0));
        let workers = worker_count().min(missing_count);
        for index in 0..workers {
            let missing = missing.clone();
            let next = next.clone();
            let cancel = cancel.clone();
            let large_gate = large_gate.clone();
            let result_tx = result_tx.clone();
            let spawn = std::thread::Builder::new()
                .name(format!("exif-vision-{index}"))
                .spawn(move || {
                    loop {
                        if cancel.load(Ordering::Relaxed) {
                            return;
                        }
                        let position = next.fetch_add(1, Ordering::Relaxed);
                        let Some((entry, needs_content_hash)) = missing.get(position) else {
                            return;
                        };
                        let _permit = if entry.size > LARGE_FILE_THRESHOLD {
                            let Some(p) = large_gate.acquire(&cancel) else {
                                return;
                            };
                            Some(p)
                        } else {
                            None
                        };
                        let result = fingerprint_entry(entry, *needs_content_hash);
                        if result_tx.send((entry.path.clone(), result)).is_err() {
                            return;
                        }
                    }
                });
            if spawn.is_err() {
                break;
            }
            spawned += 1;
        }
    }
    drop(result_tx);

    if spawned == 0 {
        let _ = tx.send(VisionMsg::Failed("无法启动视觉分析工作线程".to_string()));
        return;
    }

    let mut failed = 0usize;
    let mut unsaved = 0usize;
    let mut last_save = std::time::Instant::now();
    while done < total {
        if cancel.load(Ordering::Relaxed) {
            cache.save();
            return;
        }
        match result_rx.recv_timeout(Duration::from_millis(120)) {
            Ok((path, Ok(fingerprint))) => {
                cache.put(&path, fingerprint.clone());
                cached.push((path, fingerprint));
                done += 1;
                unsaved += 1;
                if done % 8 == 0 || done == total {
                    let _ = tx.send(VisionMsg::Progress { done, total });
                }
                if unsaved >= CACHE_SAVE_MIN_NEW && last_save.elapsed() >= CACHE_SAVE_INTERVAL {
                    cache.save();
                    unsaved = 0;
                    last_save = std::time::Instant::now();
                }
            }
            Ok((_, Err(_))) => {
                failed += 1;
                done += 1;
                if done % 8 == 0 || done == total {
                    let _ = tx.send(VisionMsg::Progress { done, total });
                }
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        }
    }

    if done < total {
        failed += total - done;
    }
    cache.save();
    let report = build_report(cached, failed, total, sensitivity);
    let _ = tx.send(VisionMsg::Finished(report));
}

fn fingerprint_entry_from_bytes(
    entry: &VisionEntry,
    bytes: &[u8],
    needs_content_hash: bool,
) -> Result<Fingerprint, String> {
    let mut reader = ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .map_err(|error| format!("无法识别图片格式：{error}"))?;
    let mut limits = Limits::default();
    limits.max_image_width = Some(16_384);
    limits.max_image_height = Some(16_384);
    limits.max_alloc = Some(512 * 1024 * 1024);
    reader.limits(limits);
    let decoded = reader
        .decode()
        .map_err(|error| format!("无法解码图片：{error}"))?;
    let oriented = apply_orientation(decoded, entry.orientation);
    let (width, height) = oriented.dimensions();
    let features = fingerprint_image(&oriented, width, height);
    drop(oriented);
    // 复用同一份内存字节直接算 SHA-256，彻底消灭 SMB 二次重读整文件
    let content_hash = needs_content_hash.then(|| sha256_bytes(bytes));
    Ok(Fingerprint {
        size: entry.size,
        modified_ns: entry.modified_ns,
        content_hash,
        features,
    })
}

fn fingerprint_entry(entry: &VisionEntry, needs_content_hash: bool) -> Result<Fingerprint, String> {
    if entry.size <= SINGLE_READ_MAX_BYTES
        && let Ok(bytes) = fs::read(&entry.path)
    {
        return fingerprint_entry_from_bytes(entry, &bytes, needs_content_hash);
    }
    let decoded = decode_full_source(&entry.path)?;
    let oriented = apply_orientation(decoded, entry.orientation);
    let (width, height) = oriented.dimensions();
    let features = fingerprint_image(&oriented, width, height);
    let content_hash = if needs_content_hash {
        sha256_file(&entry.path).ok()
    } else {
        None
    };
    Ok(Fingerprint {
        size: entry.size,
        modified_ns: entry.modified_ns,
        content_hash,
        features,
    })
}

/// Always decodes actual image pixels instead of EXIF 160x120 embedded thumbnails
/// (which often carry camera letterbox black bars and destroy both hashes and sharpness).
fn decode_full_source(path: &Path) -> Result<DynamicImage, String> {
    let mut reader = ImageReader::open(path)
        .map_err(|error| format!("无法打开图片：{error}"))?
        .with_guessed_format()
        .map_err(|error| format!("无法识别图片格式：{error}"))?;
    let mut limits = Limits::default();
    limits.max_image_width = Some(16_384);
    limits.max_image_height = Some(16_384);
    limits.max_alloc = Some(512 * 1024 * 1024);
    reader.limits(limits);
    reader
        .decode()
        .map_err(|error| format!("无法解码图片：{error}"))
}

pub fn fingerprint_image(image: &DynamicImage, width: u32, height: u32) -> VisualFeatures {
    // 1. True optical focus sharpness on full-resolution ROIs BEFORE downscaling.
    let sharpness = measure_optical_sharpness(image);

    // 2. Single 32x32 RGB downscale used for pHash, H/V dHash, spatial color, and tone stats.
    let small32 = image
        .resize_exact(32, 32, image::imageops::FilterType::Triangle)
        .to_rgb8();
    let mut luma32 = [0.0f32; 32 * 32];
    let mut sum_y = 0.0f64;
    let mut sum_y2 = 0.0f64;
    let mut clipped = 0usize;
    let mut hi_clip = 0usize;
    let mut lo_clip = 0usize;
    for (idx, pixel) in small32.pixels().enumerate() {
        let r = pixel[0] as f32;
        let g = pixel[1] as f32;
        let b = pixel[2] as f32;
        let y = 0.299 * r + 0.587 * g + 0.114 * b;
        luma32[idx] = y;
        let yd = y as f64;
        sum_y += yd;
        sum_y2 += yd * yd;
        if y <= 5.0 || y >= 250.0 {
            clipped += 1;
        }
        if y >= 248.0 {
            hi_clip += 1;
        } else if y <= 7.0 {
            lo_clip += 1;
        }
    }
    let count = (32 * 32) as f64;
    let mean_y = sum_y / count;
    let variance_y = (sum_y2 / count - mean_y * mean_y).max(0.0);
    let brightness = (mean_y / 255.0) as f32;
    let contrast = (variance_y.sqrt() / 255.0) as f32;
    let clipped_ratio = (clipped as f64 / count) as f32;
    let highlight_clip = (hi_clip as f64 / count) as f32;
    let shadow_clip = (lo_clip as f64 / count) as f32;

    // 3. Separable 2D DCT pHash (64-bit).
    let phash = phash_32x32(&luma32);

    // 4. Dual directional dHash (horizontal 9x8 + vertical 8x9) computed cleanly from luma32.
    let dhash_h = dhash_horizontal_from_luma32(&luma32);
    let dhash_v = dhash_vertical_from_luma32(&luma32);

    // 5. 4x4 spatial YCbCr color descriptor + global average RGB.
    let (color_grid, avg_rgb) = spatial_ycbcr_grid(&small32);

    let aspect = if height > 0 {
        width as f32 / height as f32
    } else {
        1.0
    };

    let mut features = VisualFeatures {
        phash,
        dhash_h,
        dhash_v,
        width,
        height,
        aspect,
        color_grid,
        avg_rgb,
        sharpness,
        brightness,
        contrast,
        clipped: clipped_ratio,
        highlight_clip,
        shadow_clip,
        quality: 0.0,
    };
    features.quality = features.preference_score(0) as f32;
    features
}

/// Measures optical focus sharpness directly on full-resolution patches using
/// combined Tenengrad (Sobel gradient energy) and Laplacian variance.
/// Uses the top-2 sharpest of 5 patches (center + 4 rule-of-thirds quadrants)
/// so shallow-DOF portraits with blurred bokeh backgrounds still score accurately.
fn measure_optical_sharpness(image: &DynamicImage) -> f32 {
    let (w, h) = image.dimensions();
    if w < 4 || h < 4 {
        return 0.0;
    }

    let mut patch_scores = Vec::with_capacity(5);
    if w <= 384 && h <= 384 {
        patch_scores.push(patch_focus_energy(image, 0, 0, w, h));
    } else {
        let cw = w.min(320);
        let ch = h.min(320);
        patch_scores.push(patch_focus_energy(
            image,
            (w - cw) / 2,
            (h - ch) / 2,
            cw,
            ch,
        ));
        let qw = (w / 3).clamp(96, 192).min(w);
        let qh = (h / 3).clamp(96, 192).min(h);
        let xs = [(w / 6).min(w - qw), w.saturating_sub(w / 6 + qw)];
        let ys = [(h / 6).min(h - qh), h.saturating_sub(h / 6 + qh)];
        for &py in &ys {
            for &px in &xs {
                patch_scores.push(patch_focus_energy(image, px, py, qw, qh));
            }
        }
    }

    patch_scores.sort_by(|a, b| b.total_cmp(a));
    let take = patch_scores.len().min(2);
    let top_mean = patch_scores[..take].iter().sum::<f64>() / take.max(1) as f64;
    // Smooth asymptotic curve mapping raw gradient energy into (0..1).
    (top_mean / (top_mean + 26.0)) as f32
}

fn patch_focus_energy(image: &DynamicImage, x0: u32, y0: u32, pw: u32, ph: u32) -> f64 {
    if pw < 3 || ph < 3 {
        return 0.0;
    }
    let w = pw as usize;
    let h = ph as usize;
    let mut luma = vec![0.0f32; w * h];
    match image {
        DynamicImage::ImageRgb8(buf) => {
            for dy in 0..ph {
                let row = dy as usize * w;
                for dx in 0..pw {
                    let p = buf.get_pixel(x0 + dx, y0 + dy).0;
                    luma[row + dx as usize] =
                        0.299 * p[0] as f32 + 0.587 * p[1] as f32 + 0.114 * p[2] as f32;
                }
            }
        }
        DynamicImage::ImageRgba8(buf) => {
            for dy in 0..ph {
                let row = dy as usize * w;
                for dx in 0..pw {
                    let p = buf.get_pixel(x0 + dx, y0 + dy).0;
                    luma[row + dx as usize] =
                        0.299 * p[0] as f32 + 0.587 * p[1] as f32 + 0.114 * p[2] as f32;
                }
            }
        }
        DynamicImage::ImageLuma8(buf) => {
            for dy in 0..ph {
                let row = dy as usize * w;
                for dx in 0..pw {
                    luma[row + dx as usize] = buf.get_pixel(x0 + dx, y0 + dy).0[0] as f32;
                }
            }
        }
        _ => {
            for dy in 0..ph {
                let row = dy as usize * w;
                for dx in 0..pw {
                    let p = image.get_pixel(x0 + dx, y0 + dy).0;
                    luma[row + dx as usize] =
                        0.299 * p[0] as f32 + 0.587 * p[1] as f32 + 0.114 * p[2] as f32;
                }
            }
        }
    }

    let mut tenengrad_sum = 0.0f64;
    let mut lap_sum = 0.0f64;
    let mut count = 0usize;
    for y in 1..(h - 1) {
        let up = (y - 1) * w;
        let mid = y * w;
        let dn = (y + 1) * w;
        for x in 1..(w - 1) {
            let tl = luma[up + x - 1] as f64;
            let tc = luma[up + x] as f64;
            let tr = luma[up + x + 1] as f64;
            let ml = luma[mid + x - 1] as f64;
            let mc = luma[mid + x] as f64;
            let mr = luma[mid + x + 1] as f64;
            let bl = luma[dn + x - 1] as f64;
            let bc = luma[dn + x] as f64;
            let br = luma[dn + x + 1] as f64;

            let gx = (tr + 2.0 * mr + br) - (tl + 2.0 * ml + bl);
            let gy = (bl + 2.0 * bc + br) - (tl + 2.0 * tc + tr);
            tenengrad_sum += gx * gx + gy * gy;

            let lap = 4.0 * mc - tc - bc - ml - mr;
            lap_sum += lap * lap;
            count += 1;
        }
    }
    if count == 0 {
        return 0.0;
    }
    let tenengrad_rms = (tenengrad_sum / count as f64).sqrt() * 0.25;
    let lap_rms = (lap_sum / count as f64).sqrt();
    tenengrad_rms * 0.55 + lap_rms * 0.45
}

fn dct32_table() -> &'static [[f64; 8]; 32] {
    static TABLE: OnceLock<[[f64; 8]; 32]> = OnceLock::new();
    TABLE.get_or_init(|| {
        let mut table = [[0.0f64; 8]; 32];
        for (x, row) in table.iter_mut().enumerate() {
            for (u, slot) in row.iter_mut().enumerate() {
                *slot = (((2 * x + 1) as f64 * u as f64 * std::f64::consts::PI) / 64.0).cos();
            }
        }
        table
    })
}

/// Fast separable 2D DCT pHash over a 32x32 luminance buffer.
/// Computes the 8x8 low-frequency block in O(32*32*8 + 32*8*8) instead of O(32*32*64),
/// and is shared with `watermark.rs`.
pub fn phash_32x32(luma32: &[f32; 32 * 32]) -> u64 {
    let cos = dct32_table();
    // Pass 1: 1D DCT across rows (32 x 8).
    let mut temp = [[0.0f64; 8]; 32];
    for y in 0..32 {
        let row = &luma32[y * 32..(y + 1) * 32];
        for u in 0..8 {
            let mut sum = 0.0f64;
            for x in 0..32 {
                sum += row[x] as f64 * cos[x][u];
            }
            temp[y][u] = sum;
        }
    }
    // Pass 2: 1D DCT across columns (8 x 8), skipping DC (0, 0).
    let mut coeffs = [0.0f64; 63];
    let mut idx = 0usize;
    for v in 0..8 {
        for u in 0..8 {
            if u == 0 && v == 0 {
                continue;
            }
            let sum: f64 = temp
                .iter()
                .zip(cos.iter())
                .map(|(t_row, c_row)| t_row[u] * c_row[v])
                .sum();
            coeffs[idx] = sum;
            idx += 1;
        }
    }
    let mut sorted = coeffs;
    sorted.sort_by(f64::total_cmp);
    let median = sorted[31];
    let mut hash = 0u64;
    for (i, &value) in coeffs.iter().enumerate() {
        if value > median {
            hash |= 1u64 << i;
        }
    }
    hash
}

fn sample_luma32(luma32: &[f32; 32 * 32], cols: usize, rows: usize) -> Vec<f32> {
    let mut out = vec![0.0f32; cols * rows];
    for r in 0..rows {
        let y0 = r * 32 / rows;
        let y1 = ((r + 1) * 32 / rows).max(y0 + 1).min(32);
        for c in 0..cols {
            let x0 = c * 32 / cols;
            let x1 = ((c + 1) * 32 / cols).max(x0 + 1).min(32);
            let mut sum = 0.0f32;
            let mut n = 0usize;
            for y in y0..y1 {
                for x in x0..x1 {
                    sum += luma32[y * 32 + x];
                    n += 1;
                }
            }
            out[r * cols + c] = sum / n.max(1) as f32;
        }
    }
    out
}

fn dhash_horizontal_from_luma32(luma32: &[f32; 32 * 32]) -> u64 {
    let grid = sample_luma32(luma32, 9, 8);
    let mut hash = 0u64;
    for y in 0..8 {
        for x in 0..8 {
            if grid[y * 9 + x] > grid[y * 9 + x + 1] {
                hash |= 1u64 << (y * 8 + x);
            }
        }
    }
    hash
}

fn dhash_vertical_from_luma32(luma32: &[f32; 32 * 32]) -> u64 {
    let grid = sample_luma32(luma32, 8, 9);
    let mut hash = 0u64;
    for y in 0..8 {
        for x in 0..8 {
            if grid[y * 8 + x] > grid[(y + 1) * 8 + x] {
                hash |= 1u64 << (y * 8 + x);
            }
        }
    }
    hash
}

fn spatial_ycbcr_grid(small32: &image::RgbImage) -> (Vec<u8>, [u8; 3]) {
    let mut grid = Vec::with_capacity(16 * 3);
    let mut total_r = 0u64;
    let mut total_g = 0u64;
    let mut total_b = 0u64;
    for gy in 0..4u32 {
        for gx in 0..4u32 {
            let mut sr = 0.0f32;
            let mut sg = 0.0f32;
            let mut sb = 0.0f32;
            for dy in 0..8u32 {
                for dx in 0..8u32 {
                    let p = small32.get_pixel(gx * 8 + dx, gy * 8 + dy).0;
                    sr += p[0] as f32;
                    sg += p[1] as f32;
                    sb += p[2] as f32;
                    total_r += p[0] as u64;
                    total_g += p[1] as u64;
                    total_b += p[2] as u64;
                }
            }
            let r = sr / 64.0;
            let g = sg / 64.0;
            let b = sb / 64.0;
            let y = (0.299 * r + 0.587 * g + 0.114 * b).clamp(0.0, 255.0);
            let cb = (128.0 - 0.168736 * r - 0.331264 * g + 0.5 * b).clamp(0.0, 255.0);
            let cr = (128.0 + 0.5 * r - 0.418688 * g - 0.081312 * b).clamp(0.0, 255.0);
            grid.push(y.round() as u8);
            grid.push(cb.round() as u8);
            grid.push(cr.round() as u8);
        }
    }
    let avg_rgb = [
        (total_r / 1024) as u8,
        (total_g / 1024) as u8,
        (total_b / 1024) as u8,
    ];
    (grid, avg_rgb)
}

fn apply_orientation(image: DynamicImage, orientation: u16) -> DynamicImage {
    match orientation {
        2 => image.fliph(),
        3 => image.rotate180(),
        4 => image.flipv(),
        5 => image.rotate90().fliph(),
        6 => image.rotate90(),
        7 => image.rotate270().fliph(),
        8 => image.rotate270(),
        _ => image,
    }
}

fn build_report(
    mut items: Vec<(PathBuf, Fingerprint)>,
    failed: usize,
    total: usize,
    sensitivity: DuplicateSensitivity,
) -> VisionReport {
    items.sort_by(|left, right| {
        left.0
            .file_name()
            .map(|value| value.to_string_lossy().to_lowercase())
            .cmp(
                &right
                    .0
                    .file_name()
                    .map(|value| value.to_string_lossy().to_lowercase()),
            )
            .then_with(|| left.0.cmp(&right.0))
    });
    build_report_from_arc(Arc::new(items), failed, total, sensitivity)
}

fn build_report_from_arc(
    items: Arc<Vec<(PathBuf, Fingerprint)>>,
    failed: usize,
    total: usize,
    sensitivity: DuplicateSensitivity,
) -> VisionReport {
    let analyzed = items.len();
    let groups = duplicate_groups(&items, sensitivity);
    let preferred = Arc::new(groups.iter().map(|group| group.preferred.clone()).collect());
    let reclaimable_bytes = groups.iter().map(|group| group.reclaimable_bytes).sum();
    let exact_group_count = groups
        .iter()
        .filter(|group| group.kind == DuplicateKind::Exact)
        .count();
    VisionReport {
        groups,
        preferred,
        sensitivity,
        analyzed,
        failed,
        total,
        reclaimable_bytes,
        exact_group_count,
        fingerprints: items,
    }
}

struct UnionFind {
    parent: Vec<usize>,
    anchor: Vec<usize>,
    /// Earliest/lowest-scored anchor kept so an increasing-score chain cannot drag the anchor across unrelated photos.
    origin: Vec<usize>,
    size: Vec<usize>,
}

impl UnionFind {
    fn new(scores: &[f64]) -> Self {
        let n = scores.len();
        Self {
            parent: (0..n).collect(),
            anchor: (0..n).collect(),
            origin: (0..n).collect(),
            size: vec![1; n],
        }
    }

    fn find(&mut self, mut x: usize) -> usize {
        while self.parent[x] != x {
            self.parent[x] = self.parent[self.parent[x]];
            x = self.parent[x];
        }
        x
    }

    fn union(&mut self, a: usize, b: usize, scores: &[f64]) {
        let ra = self.find(a);
        let rb = self.find(b);
        if ra == rb {
            return;
        }
        let best = if scores[self.anchor[ra]] >= scores[self.anchor[rb]] {
            self.anchor[ra]
        } else {
            self.anchor[rb]
        };
        let worst = if scores[self.origin[ra]] <= scores[self.origin[rb]] {
            self.origin[ra]
        } else {
            self.origin[rb]
        };
        self.parent[rb] = ra;
        self.anchor[ra] = best;
        self.origin[ra] = worst;
        self.size[ra] += self.size[rb];
    }
}

fn duplicate_groups(
    items: &[(PathBuf, Fingerprint)],
    sensitivity: DuplicateSensitivity,
) -> Vec<DuplicateGroup> {
    let n = items.len();
    if n < 2 {
        return Vec::new();
    }

    let scores: Vec<f64> = items
        .iter()
        .map(|(_, fp)| fp.features.preference_score(fp.size))
        .collect();
    let mut uf = UnionFind::new(&scores);

    // Phase 1: Exact byte-identical duplicates via SHA-256.
    let mut by_hash: HashMap<[u8; 32], Vec<usize>> = HashMap::new();
    for (idx, (_, fp)) in items.iter().enumerate() {
        if let Some(hash) = fp.content_hash {
            by_hash.entry(hash).or_default().push(idx);
        }
    }
    for bucket in by_hash.values() {
        if bucket.len() >= 2 {
            for &other in &bucket[1..] {
                uf.union(bucket[0], other, &scores);
            }
        }
    }

    // Phase 2: Perceptual similarity edges (skipped in ExactOnly mode).
    if sensitivity != DuplicateSensitivity::ExactOnly {
        let cfg = sensitivity.thresholds();
        let guard_cfg = sensitivity.thresholds();
        let mut edges: Vec<(usize, usize, u8)> = Vec::new();

        if n <= EXACT_PAIRWISE_LIMIT {
            // Sort by aspect ratio to prune incompatible shapes cleanly while staying 100% exact.
            let mut by_aspect: Vec<usize> = (0..n).collect();
            by_aspect.sort_by(|&a, &b| {
                items[a]
                    .1
                    .features
                    .aspect
                    .total_cmp(&items[b].1.features.aspect)
            });
            let aspect_factor = 1.0 + cfg.max_aspect_ratio_diff;
            for pos_a in 0..n {
                let i = by_aspect[pos_a];
                let max_aspect = items[i].1.features.aspect * aspect_factor + 1e-4;
                for &j in &by_aspect[(pos_a + 1)..] {
                    if items[j].1.features.aspect > max_aspect {
                        break;
                    }
                    if uf.find(i) == uf.find(j) {
                        continue;
                    }
                    if let Some((sim, _)) = evaluate_pair(&items[i].1, &items[j].1, cfg) {
                        edges.push((i, j, sim));
                    }
                }
            }
        } else {
            // Dual-hash multi-index candidate probing for large libraries (10k+ images).
            let mut p_buckets: [HashMap<u16, Vec<usize>>; 4] = Default::default();
            let mut d_buckets: [HashMap<u16, Vec<usize>>; 4] = Default::default();
            let mut candidates: Vec<usize> = Vec::new();

            for (i, (_, fp)) in items.iter().enumerate() {
                candidates.clear();
                probe_buckets(
                    &p_buckets,
                    fp.features.phash,
                    cfg.probe_two_bit,
                    &mut candidates,
                );
                probe_buckets(&d_buckets, fp.features.dhash_h, false, &mut candidates);
                candidates.sort_unstable();
                candidates.dedup();

                for &j in &candidates {
                    if uf.find(i) == uf.find(j) {
                        continue;
                    }
                    if let Some((sim, _)) = evaluate_pair(&items[i].1, &items[j].1, cfg) {
                        edges.push((i, j, sim));
                    }
                }

                for (block, map) in p_buckets.iter_mut().enumerate() {
                    map.entry(hash_block(fp.features.phash, block))
                        .or_default()
                        .push(i);
                }
                for (block, map) in d_buckets.iter_mut().enumerate() {
                    map.entry(hash_block(fp.features.dhash_h, block))
                        .or_default()
                        .push(i);
                }
            }
        }

        // Merge strongest matches first, guarding against unrelated chain snowballing.
        edges.sort_by(|a, b| b.2.cmp(&a.2).then_with(|| a.0.cmp(&b.0)));
        for (i, j, _) in edges {
            let ri = uf.find(i);
            let rj = uf.find(j);
            if ri == rj {
                continue;
            }
            let anchor_i = uf.anchor[ri];
            let anchor_j = uf.anchor[rj];
            let origin_i = uf.origin[ri];
            let origin_j = uf.origin[rj];
            let both_singletons = uf.size[ri] == 1 && uf.size[rj] == 1;
            let guard_ok = both_singletons
                || (evaluate_pair(&items[anchor_i].1, &items[anchor_j].1, guard_cfg).is_some()
                    && evaluate_pair(&items[origin_i].1, &items[origin_j].1, guard_cfg).is_some()
                    && evaluate_pair(&items[anchor_i].1, &items[origin_j].1, guard_cfg).is_some()
                    && evaluate_pair(&items[origin_i].1, &items[anchor_j].1, guard_cfg).is_some());
            if guard_ok {
                uf.union(ri, rj, &scores);
            }
        }
    }

    // Phase 3: Materialize groups with rich per-item metrics and preferred explanations.
    let mut components: HashMap<usize, Vec<usize>> = HashMap::new();
    for idx in 0..n {
        let root = uf.find(idx);
        components.entry(root).or_default().push(idx);
    }

    let mut groups = Vec::new();
    for (_, mut indices) in components {
        if indices.len() < 2 {
            continue;
        }
        indices.sort_by(|&left, &right| {
            scores[right]
                .total_cmp(&scores[left])
                .then_with(|| {
                    items[right]
                        .1
                        .features
                        .pixels()
                        .cmp(&items[left].1.features.pixels())
                })
                .then_with(|| items[right].1.size.cmp(&items[left].1.size))
                .then_with(|| items[left].0.cmp(&items[right].0))
        });

        let best_idx = indices[0];
        let best_fp = &items[best_idx].1;
        let mut group_items = Vec::with_capacity(indices.len());
        let mut all_exact = true;
        let mut sim_sum = 0u32;
        let mut min_sim = 100u8;

        for (rank, &idx) in indices.iter().enumerate() {
            let (path, fp) = &items[idx];
            let (sim, exact) = if rank == 0 {
                (100u8, true)
            } else {
                let (s, e) = raw_pair_similarity(best_fp, fp);
                if !e {
                    all_exact = false;
                }
                sim_sum += s as u32;
                min_sim = min_sim.min(s);
                (s, e)
            };
            group_items.push(DuplicateItem {
                path: path.clone(),
                file_size: fp.size,
                width: fp.features.width,
                height: fp.features.height,
                sharpness: fp.features.sharpness,
                exposure: fp.features.exposure_score(),
                contrast: fp.features.contrast,
                preference_score: scores[idx],
                similarity: sim,
                exact_match: exact,
            });
        }

        let avg_similarity = (sim_sum / (group_items.len() - 1) as u32).min(100) as u8;
        let kind = if all_exact {
            DuplicateKind::Exact
        } else if avg_similarity >= 90 {
            DuplicateKind::NearDuplicate
        } else {
            DuplicateKind::SimilarBurst
        };
        let preferred_reason = explain_preferred(&group_items[0], &group_items[1], kind);
        let reclaimable_bytes: u64 = group_items[1..].iter().map(|item| item.file_size).sum();
        let paths: Vec<PathBuf> = group_items.iter().map(|item| item.path.clone()).collect();
        let preferred = paths[0].clone();

        groups.push(DuplicateGroup {
            kind,
            items: group_items,
            paths,
            preferred,
            preferred_reason,
            similarity: avg_similarity,
            min_similarity: min_sim,
            reclaimable_bytes,
        });
    }

    groups.sort_by(|left, right| {
        right
            .items
            .len()
            .cmp(&left.items.len())
            .then_with(|| right.reclaimable_bytes.cmp(&left.reclaimable_bytes))
            .then_with(|| right.similarity.cmp(&left.similarity))
            .then_with(|| left.preferred.cmp(&right.preferred))
    });
    groups
}

fn explain_preferred(
    best: &DuplicateItem,
    runner_up: &DuplicateItem,
    kind: DuplicateKind,
) -> String {
    if kind == DuplicateKind::Exact {
        return "文件内容完全一致".to_string();
    }
    let mut reasons = Vec::new();
    if best.pixels() > (runner_up.pixels() as f64 * 1.05) as u64 {
        reasons.push("分辨率更高");
    }
    if best.sharpness > runner_up.sharpness + 0.04 {
        reasons.push("对焦更锐利");
    }
    if best.exposure > runner_up.exposure + 0.08 {
        reasons.push("曝光更均衡");
    }
    if reasons.is_empty() && best.file_size > (runner_up.file_size as f64 * 1.1) as u64 {
        reasons.push("压缩保留更多细节");
    }
    if reasons.is_empty() {
        "综合画质最佳".to_string()
    } else {
        reasons.join(" · ")
    }
}

fn probe_buckets(
    buckets: &[HashMap<u16, Vec<usize>>; 4],
    hash: u64,
    two_bit: bool,
    out: &mut Vec<usize>,
) {
    for (block, map) in buckets.iter().enumerate() {
        let key = hash_block(hash, block);
        // Distance 0: probe once (fixes legacy 16x duplicate lookup bug).
        if let Some(list) = map.get(&key) {
            out.extend_from_slice(list);
        }
        // Distance 1: 16 probes.
        for b1 in 0..16 {
            let p1 = key ^ (1u16 << b1);
            if let Some(list) = map.get(&p1) {
                out.extend_from_slice(list);
            }
            // Distance 2: 120 probes (guarantees 100% recall up to Hamming distance 11).
            if two_bit {
                for b2 in (b1 + 1)..16 {
                    let p2 = p1 ^ (1u16 << b2);
                    if let Some(list) = map.get(&p2) {
                        out.extend_from_slice(list);
                    }
                }
            }
        }
    }
}

fn hash_block(hash: u64, block: usize) -> u16 {
    ((hash >> (block * 16)) & 0xFFFF) as u16
}

fn evaluate_pair(
    left: &Fingerprint,
    right: &Fingerprint,
    cfg: MatchThresholds,
) -> Option<(u8, bool)> {
    if let (Some(a), Some(b)) = (left.content_hash, right.content_hash)
        && a == b
    {
        return Some((100, true));
    }
    if cfg.max_phash == 0 {
        return None;
    }
    let a = &left.features;
    let b = &right.features;

    let ratio = (a.aspect / b.aspect.max(1e-4)).max(b.aspect / a.aspect.max(1e-4)) - 1.0;
    if ratio > cfg.max_aspect_ratio_diff {
        return None;
    }

    let p_dist = (a.phash ^ b.phash).count_ones();
    if p_dist > cfg.max_phash {
        return None;
    }
    let dh_dist = (a.dhash_h ^ b.dhash_h).count_ones();
    let dv_dist = (a.dhash_v ^ b.dhash_v).count_ones();
    let d_dist = (dh_dist + dv_dist) / 2;
    if d_dist > cfg.max_dhash || (p_dist + d_dist) > cfg.max_combined {
        return None;
    }

    let (color_dist, exposure_shift) = spatial_color_distance(&a.color_grid, &b.color_grid);
    if exposure_shift > cfg.max_exposure_shift || color_dist > cfg.max_color_dist {
        return None;
    }

    let sim = compute_similarity_score(p_dist, dh_dist, dv_dist, color_dist, false);
    if sim < cfg.min_similarity {
        return None;
    }
    Some((sim, false))
}

fn raw_pair_similarity(left: &Fingerprint, right: &Fingerprint) -> (u8, bool) {
    if let (Some(a), Some(b)) = (left.content_hash, right.content_hash)
        && a == b
    {
        return (100, true);
    }
    let a = &left.features;
    let b = &right.features;
    let p_dist = (a.phash ^ b.phash).count_ones();
    let dh_dist = (a.dhash_h ^ b.dhash_h).count_ones();
    let dv_dist = (a.dhash_v ^ b.dhash_v).count_ones();
    let (color_dist, _) = spatial_color_distance(&a.color_grid, &b.color_grid);
    (
        compute_similarity_score(p_dist, dh_dist, dv_dist, color_dist, false),
        false,
    )
}

fn compute_similarity_score(
    p_dist: u32,
    dh_dist: u32,
    dv_dist: u32,
    color_dist: f32,
    exact: bool,
) -> u8 {
    if exact {
        return 100;
    }
    let p_sim = 1.0 - (p_dist as f32 / 32.0).min(1.0);
    let d_sim = 1.0 - ((dh_dist + dv_dist) as f32 / 64.0).min(1.0);
    let c_sim = 1.0 - (color_dist / 90.0).min(1.0);
    let blended = (p_sim * 0.45 + d_sim * 0.30 + c_sim * 0.25).clamp(0.0, 1.0);
    let pct = (blended * 100.0).round() as u8;
    if p_dist == 0 && dh_dist == 0 && dv_dist == 0 && color_dist < 1.0 {
        99
    } else {
        pct.min(99)
    }
}

/// Exposure-tolerant 4x4 spatial YCbCr color distance.
/// Returns `(combined_color_distance, abs_mean_exposure_shift)`.
/// Separates global exposure drift from chromatic / structural color differences
/// so burst shots with slight exposure shifts still match while differently colored
/// scenes with similar gradients are rejected.
fn spatial_color_distance(left: &[u8], right: &[u8]) -> (f32, f32) {
    if left.len() != 48 || right.len() != 48 {
        return (0.0, 0.0);
    }
    let mut sum_dy = 0.0f32;
    for cell in 0..16 {
        sum_dy += left[cell * 3] as f32 - right[cell * 3] as f32;
    }
    let mean_dy = sum_dy / 16.0;

    let mut rel_y = 0.0f32;
    let mut chroma = 0.0f32;
    for cell in 0..16 {
        let base = cell * 3;
        let dy = (left[base] as f32 - right[base] as f32) - mean_dy;
        let dcb = left[base + 1] as f32 - right[base + 1] as f32;
        let dcr = left[base + 2] as f32 - right[base + 2] as f32;
        rel_y += dy.abs();
        chroma += (dcb * dcb + dcr * dcr).sqrt();
    }
    rel_y /= 16.0;
    chroma /= 16.0;
    let exposure_shift = mean_dy.abs();
    let combined = chroma * 1.2 + rel_y * 0.65 + exposure_shift * 0.25;
    (combined, exposure_shift)
}

// ============================================================================
// Pure-Rust FIPS 180-4 SHA-256 (used for exact duplicates & manifest exports)
// ============================================================================

const SHA256_K: [u32; 64] = [
    0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,
    0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
    0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
    0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
    0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
    0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
    0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
    0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
];

struct Sha256 {
    state: [u32; 8],
    buffer: [u8; 64],
    buf_len: usize,
    total_bits: u64,
}

impl Sha256 {
    fn new() -> Self {
        Self {
            state: [
                0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
                0x5be0cd19,
            ],
            buffer: [0u8; 64],
            buf_len: 0,
            total_bits: 0,
        }
    }

    fn update(&mut self, mut data: &[u8]) {
        self.total_bits = self.total_bits.wrapping_add((data.len() as u64) * 8);
        if self.buf_len > 0 {
            let take = (64 - self.buf_len).min(data.len());
            self.buffer[self.buf_len..self.buf_len + take].copy_from_slice(&data[..take]);
            self.buf_len += take;
            data = &data[take..];
            if self.buf_len == 64 {
                let block = self.buffer;
                self.compress(&block);
                self.buf_len = 0;
            }
        }
        while data.len() >= 64 {
            let mut block = [0u8; 64];
            block.copy_from_slice(&data[..64]);
            self.compress(&block);
            data = &data[64..];
        }
        if !data.is_empty() {
            self.buffer[..data.len()].copy_from_slice(data);
            self.buf_len = data.len();
        }
    }

    fn finalize(mut self) -> [u8; 32] {
        self.buffer[self.buf_len] = 0x80;
        self.buf_len += 1;
        if self.buf_len > 56 {
            for b in &mut self.buffer[self.buf_len..64] {
                *b = 0;
            }
            let block = self.buffer;
            self.compress(&block);
            self.buf_len = 0;
        }
        for b in &mut self.buffer[self.buf_len..56] {
            *b = 0;
        }
        self.buffer[56..64].copy_from_slice(&self.total_bits.to_be_bytes());
        let block = self.buffer;
        self.compress(&block);

        let mut out = [0u8; 32];
        for (i, word) in self.state.iter().enumerate() {
            out[i * 4..i * 4 + 4].copy_from_slice(&word.to_be_bytes());
        }
        out
    }

    fn compress(&mut self, block: &[u8; 64]) {
        let mut w = [0u32; 64];
        for i in 0..16 {
            w[i] = u32::from_be_bytes([
                block[i * 4],
                block[i * 4 + 1],
                block[i * 4 + 2],
                block[i * 4 + 3],
            ]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }

        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut h] = self.state;
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let temp1 = h
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(SHA256_K[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let temp2 = s0.wrapping_add(maj);

            h = g;
            g = f;
            f = e;
            e = d.wrapping_add(temp1);
            d = c;
            c = b;
            b = a;
            a = temp1.wrapping_add(temp2);
        }

        self.state[0] = self.state[0].wrapping_add(a);
        self.state[1] = self.state[1].wrapping_add(b);
        self.state[2] = self.state[2].wrapping_add(c);
        self.state[3] = self.state[3].wrapping_add(d);
        self.state[4] = self.state[4].wrapping_add(e);
        self.state[5] = self.state[5].wrapping_add(f);
        self.state[6] = self.state[6].wrapping_add(g);
        self.state[7] = self.state[7].wrapping_add(h);
    }
}

pub fn sha256_bytes(data: &[u8]) -> [u8; 32] {
    let mut hasher = Sha256::new();
    hasher.update(data);
    hasher.finalize()
}

pub fn sha256_file(path: &Path) -> io::Result<[u8; 32]> {
    let mut file = File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hasher.finalize())
}

pub fn sha256_hex(digest: &[u8; 32]) -> String {
    let mut out = String::with_capacity(64);
    for byte in digest {
        use std::fmt::Write as _;
        let _ = write!(&mut out, "{byte:02x}");
    }
    out
}

// ============================================================================
// Persistent Vision Cache
// ============================================================================

#[derive(Serialize, Deserialize)]
struct CacheFile {
    version: u32,
    entries: HashMap<String, Fingerprint>,
}

pub struct VisionCache {
    path: PathBuf,
    records: Mutex<HashMap<String, Fingerprint>>,
    save_lock: Mutex<()>,
    dirty: AtomicBool,
}

impl VisionCache {
    pub fn load(path: PathBuf) -> Self {
        let records = read_cache(&path);
        Self {
            path,
            records: Mutex::new(records),
            save_lock: Mutex::new(()),
            dirty: AtomicBool::new(false),
        }
    }

    pub fn lookup(&self, path: &Path, size: u64, modified_ns: i64) -> Option<Fingerprint> {
        let records = self
            .records
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let fingerprint = records.get(&path_key(path))?;
        if fingerprint.size != size || fingerprint.modified_ns != modified_ns {
            return None;
        }
        Some(fingerprint.clone())
    }

    pub fn put(&self, path: &Path, fingerprint: Fingerprint) {
        self.records
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .insert(path_key(path), fingerprint);
        self.dirty.store(true, Ordering::Relaxed);
    }

    pub fn save(&self) {
        let _guard = self
            .save_lock
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if !self.dirty.load(Ordering::Relaxed) {
            return;
        }
        let snapshot = {
            let mut records = self
                .records
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if records.len() > MAX_RECORDS {
                let extra = records.len() - MAX_RECORDS;
                let keys: Vec<String> = records.keys().take(extra).cloned().collect();
                for key in keys {
                    records.remove(&key);
                }
            }
            self.dirty.store(false, Ordering::Release);
            records.clone()
        };
        if write_cache(&self.path, snapshot).is_err() {
            self.dirty.store(true, Ordering::Relaxed);
        }
    }

    pub fn clear(&self) {
        let _guard = self
            .save_lock
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        self.records
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clear();
        self.dirty.store(false, Ordering::Release);
        let _ = fs::remove_file(&self.path);
    }

    pub fn file_size(&self) -> u64 {
        fs::metadata(&self.path)
            .map(|value| value.len())
            .unwrap_or(0)
    }

    pub fn len(&self) -> usize {
        self.records
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

fn read_cache(path: &Path) -> HashMap<String, Fingerprint> {
    let Ok(metadata) = fs::metadata(path) else {
        return HashMap::new();
    };
    if metadata.len() > MAX_CACHE_FILE_BYTES {
        return HashMap::new();
    }
    let Ok(bytes) = fs::read(path) else {
        return HashMap::new();
    };
    let Ok(cache) = serde_json::from_slice::<CacheFile>(&bytes) else {
        return HashMap::new();
    };
    if cache.version != CACHE_VERSION {
        return HashMap::new();
    }
    cache.entries
}

fn write_cache(path: &Path, entries: HashMap<String, Fingerprint>) -> Result<(), std::io::Error> {
    let Some(parent) = path.parent() else {
        return Err(std::io::Error::other("视觉缓存路径没有父目录"));
    };
    fs::create_dir_all(parent)?;
    let cache = CacheFile {
        version: CACHE_VERSION,
        entries,
    };
    let bytes =
        serde_json::to_vec(&cache).map_err(|error| std::io::Error::other(error.to_string()))?;
    let temporary = path.with_extension(format!("tmp-{}", std::process::id()));
    fs::write(&temporary, bytes)?;
    if let Err(error) = fs::rename(&temporary, path) {
        let _ = fs::remove_file(&temporary);
        return Err(error);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{ImageBuffer, Rgb};

    fn rich_scene(shift_brightness: i16, blur: bool, swap_rb: bool) -> DynamicImage {
        let base: ImageBuffer<Rgb<u8>, Vec<u8>> = ImageBuffer::from_fn(240, 160, |x, y| {
            let xf = x as f32 / 240.0;
            let yf = y as f32 / 160.0;
            // Sky + mountain silhouette + crisp geometric cabin for realistic frequency/edge content.
            let ridge = 0.48 + 0.14 * (xf * 7.0).sin() + 0.06 * (xf * 19.0).cos();
            let (mut r, mut g, mut b) = if yf < ridge {
                (
                    (50.0 + 130.0 * yf) as i16,
                    (110.0 + 90.0 * (1.0 - yf)) as i16,
                    (200.0 - 40.0 * yf) as i16,
                )
            } else {
                let stripe = if ((x / 6) + (y / 6)) % 2 == 0 {
                    24
                } else {
                    -18
                };
                (
                    (48 + stripe + (xf * 45.0) as i16),
                    (92 + stripe + (yf * 40.0) as i16),
                    (52 + stripe / 2),
                )
            };
            // High-frequency detail block near center.
            if (90..150).contains(&x) && (60..110).contains(&y) {
                let grid = if (x % 4 < 2) ^ (y % 4 < 2) { 215 } else { 35 };
                r = grid;
                g = (grid - 15).max(0);
                b = (grid - 30).max(0);
            }
            if swap_rb {
                std::mem::swap(&mut r, &mut b);
            }
            Rgb([
                (r + shift_brightness).clamp(0, 255) as u8,
                (g + shift_brightness).clamp(0, 255) as u8,
                (b + shift_brightness).clamp(0, 255) as u8,
            ])
        });
        let img = DynamicImage::ImageRgb8(base);
        if blur { img.blur(2.6) } else { img }
    }

    #[test]
    fn sha256_matches_standard_test_vectors() {
        assert_eq!(
            sha256_hex(&sha256_bytes(b"")),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            sha256_hex(&sha256_bytes(b"abc")),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[test]
    fn identical_images_have_identical_fingerprints() {
        let image = rich_scene(0, false, false);
        let a = fingerprint_image(&image, 240, 160);
        let b = fingerprint_image(&image, 240, 160);
        assert_eq!(a.phash, b.phash);
        assert_eq!(a.dhash_h, b.dhash_h);
        assert_eq!(a.dhash_v, b.dhash_v);
        assert_eq!(a.color_grid, b.color_grid);
        assert!(a.sharpness > 0.2);
    }

    #[test]
    fn exposure_shifted_burst_still_matches_in_balanced_mode() {
        let a = fingerprint_image(&rich_scene(0, false, false), 2400, 1600);
        let b = fingerprint_image(&rich_scene(18, false, false), 2400, 1600);
        let fp_a = Fingerprint {
            size: 3_000_000,
            modified_ns: 1,
            content_hash: None,
            features: a,
        };
        let fp_b = Fingerprint {
            size: 2_900_000,
            modified_ns: 2,
            content_hash: None,
            features: b,
        };
        let groups = duplicate_groups(
            &[
                (PathBuf::from("a.jpg"), fp_a),
                (PathBuf::from("b.jpg"), fp_b),
            ],
            DuplicateSensitivity::Balanced,
        );
        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0].items.len(), 2);
        assert!(groups[0].similarity >= 80);
    }

    #[test]
    fn differently_colored_scenes_do_not_false_match() {
        let a = fingerprint_image(&rich_scene(0, false, false), 2400, 1600);
        let b = fingerprint_image(&rich_scene(0, false, true), 2400, 1600);
        let fp_a = Fingerprint {
            size: 1000,
            modified_ns: 1,
            content_hash: None,
            features: a,
        };
        let fp_b = Fingerprint {
            size: 1001,
            modified_ns: 2,
            content_hash: None,
            features: b,
        };
        let groups = duplicate_groups(
            &[
                (PathBuf::from("blue.jpg"), fp_a),
                (PathBuf::from("red.jpg"), fp_b),
            ],
            DuplicateSensitivity::Balanced,
        );
        assert!(groups.is_empty());
    }

    #[test]
    fn sharp_photo_beats_blurry_photo_of_same_resolution() {
        let sharp = fingerprint_image(&rich_scene(0, false, false), 4000, 2667);
        let blurry = fingerprint_image(&rich_scene(0, true, false), 4000, 2667);
        assert!(
            sharp.sharpness > blurry.sharpness + 0.12,
            "sharp={} blurry={}",
            sharp.sharpness,
            blurry.sharpness
        );
        let items = vec![
            (
                PathBuf::from("blurry.jpg"),
                Fingerprint {
                    size: 2_000_000,
                    modified_ns: 1,
                    content_hash: None,
                    features: blurry,
                },
            ),
            (
                PathBuf::from("sharp.jpg"),
                Fingerprint {
                    size: 2_000_000,
                    modified_ns: 2,
                    content_hash: None,
                    features: sharp,
                },
            ),
        ];
        let groups = duplicate_groups(&items, DuplicateSensitivity::Balanced);
        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0].preferred, PathBuf::from("sharp.jpg"));
        assert!(groups[0].preferred_reason.contains("锐利"));
    }

    #[test]
    fn exact_only_mode_groups_only_byte_identical_files() {
        let hash = sha256_bytes(b"same-image-bytes");
        let a = fingerprint_image(&rich_scene(0, false, false), 2400, 1600);
        let b = fingerprint_image(&rich_scene(10, false, false), 2400, 1600);
        let items = vec![
            (
                PathBuf::from("orig.jpg"),
                Fingerprint {
                    size: 12345,
                    modified_ns: 1,
                    content_hash: Some(hash),
                    features: a.clone(),
                },
            ),
            (
                PathBuf::from("copy.jpg"),
                Fingerprint {
                    size: 12345,
                    modified_ns: 2,
                    content_hash: Some(hash),
                    features: a,
                },
            ),
            (
                PathBuf::from("burst.jpg"),
                Fingerprint {
                    size: 12346,
                    modified_ns: 3,
                    content_hash: None,
                    features: b,
                },
            ),
        ];
        let exact = duplicate_groups(&items, DuplicateSensitivity::ExactOnly);
        assert_eq!(exact.len(), 1);
        assert_eq!(exact[0].kind, DuplicateKind::Exact);
        assert_eq!(exact[0].items.len(), 2);
        assert_eq!(exact[0].reclaimable_bytes, 12345);

        let balanced = duplicate_groups(&items, DuplicateSensitivity::Balanced);
        assert_eq!(balanced.len(), 1);
        assert_eq!(balanced[0].items.len(), 3);
    }

    #[test]
    fn recluster_switches_sensitivity_without_redecoding() {
        let a = fingerprint_image(&rich_scene(0, false, false), 2400, 1600);
        let b = fingerprint_image(&rich_scene(16, false, false), 2400, 1600);
        let report = build_report(
            vec![
                (
                    PathBuf::from("a.jpg"),
                    Fingerprint {
                        size: 1000,
                        modified_ns: 1,
                        content_hash: None,
                        features: a,
                    },
                ),
                (
                    PathBuf::from("b.jpg"),
                    Fingerprint {
                        size: 1001,
                        modified_ns: 2,
                        content_hash: None,
                        features: b,
                    },
                ),
            ],
            0,
            2,
            DuplicateSensitivity::ExactOnly,
        );
        assert!(report.groups.is_empty());
        let loose = report.recluster(DuplicateSensitivity::Balanced);
        assert_eq!(loose.groups.len(), 1);
    }

    #[test]
    fn optical_sharpness_handles_thin_banners_and_strips() {
        for (w, h) in [
            (1920, 100),
            (728, 90),
            (100, 800),
            (400, 6),
            (400, 114),
            (114, 400),
        ] {
            let img = DynamicImage::ImageRgb8(image::ImageBuffer::from_fn(w, h, |x, y| {
                image::Rgb([(x % 255) as u8, (y % 255) as u8, ((x ^ y) % 255) as u8])
            }));
            let score = measure_optical_sharpness(&img);
            assert!(
                score.is_finite() && (0.0..=1.0).contains(&score),
                "dims=({w},{h}) score={score}"
            );
        }
    }

    #[test]
    fn union_find_guard_blocks_increasing_score_drift_chain() {
        let make_fp = |phash: u64, dhash: u64, size: u64| Fingerprint {
            size,
            modified_ns: 1,
            content_hash: None,
            features: VisualFeatures {
                phash,
                dhash_h: dhash,
                dhash_v: 0,
                width: 2400,
                height: 1600,
                aspect: 1.5,
                color_grid: vec![128; 48],
                avg_rgb: [120, 120, 120],
                sharpness: 0.5,
                brightness: 0.5,
                contrast: 0.5,
                clipped: 0.0,
                highlight_clip: 0.0,
                shadow_clip: 0.0,
                quality: 0.5,
            },
        };
        // Each step differs by 5 bits in pHash (passes Strict <= 6), increasing size raises score.
        // Endpoints X0 and X3 differ by 15 bits (must NOT merge into one cluster).
        let x0 = make_fp(0b0000_0000_0000_0000, 0, 1000);
        let x1 = make_fp(0b0000_0000_0001_1111, 0, 5000);
        let x2 = make_fp(0b0000_0011_1111_1111, 0, 10_000);
        let x3 = make_fp(0b0111_1111_1111_1111, 0, 20_000);
        let items = vec![
            (PathBuf::from("0.jpg"), x0),
            (PathBuf::from("1.jpg"), x1),
            (PathBuf::from("2.jpg"), x2),
            (PathBuf::from("3.jpg"), x3),
        ];
        let groups = duplicate_groups(&items, DuplicateSensitivity::Strict);
        assert!(
            groups.iter().all(|g| g.items.len() < 4),
            "drift chain collapsed all 4 items into one group: {groups:?}"
        );
    }
}
