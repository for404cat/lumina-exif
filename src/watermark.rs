use std::fs::{self, File};
use std::io::{BufReader, BufWriter, Write};
use std::path::{Component, Path, PathBuf};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use image::codecs::png::{CompressionType, FilterType as PngFilterType, PngEncoder};
use image::imageops::FilterType;
use image::{DynamicImage, ExtendedColorType, GrayImage, ImageReader, Limits, RgbaImage};
use serde::{Deserialize, Serialize};

use crate::platform;

const MAGIC: &[u8; 4] = b"EXSW";
const VERSION_V1: u8 = 1;
const VERSION_V2_TILED: u8 = 2;
const TILE_SIZE: u32 = 64;
const TILE_CAPACITY: usize = (TILE_SIZE as usize) * (TILE_SIZE as usize) * 3;
const HEADER_BYTES: usize = 9;
const MAX_TEXT_BYTES: usize = 4096;
const INDEX_VERSION: u32 = 1;
const MAX_INDEX_BYTES: u64 = 16 * 1024 * 1024;
const MAX_INDEX_RECORDS: usize = 2000;
const VISUAL_SEARCH_LIMIT: usize = 60;
const VISUAL_SEARCH_BUDGET: Duration = Duration::from_millis(2400);

#[derive(Clone, Serialize, Deserialize)]
pub struct VisualHash {
    dhash: u64,
    #[serde(default)]
    vdhash: u64,
    phash: u64,
    avg_rgb: [u8; 3],
}

#[derive(Clone, Serialize, Deserialize)]
pub struct VisualRecord {
    pub text: String,
    pub output: PathBuf,
    pub width: u32,
    pub height: u32,
    hashes: Vec<VisualHash>,
    #[serde(default)]
    key_hash: u64,
    created_at: u64,
}

#[derive(Clone, Debug)]
pub enum Recognition {
    Embedded(String),
    Visual(String),
}

pub struct EmbedOutcome {
    pub path: PathBuf,
    pub metadata_copied: bool,
    pub record: VisualRecord,
}

pub fn validate_folder_name(name: &str) -> Result<String, String> {
    let name = name.trim();
    if name.is_empty() {
        return Err("输出子文件夹名称不能为空".to_string());
    }
    let path = Path::new(name);
    let mut components = path.components();
    let valid = matches!(components.next(), Some(Component::Normal(_)))
        && components.next().is_none()
        && !name.contains(['/', '\\', ':', '\0']);
    if !valid {
        return Err("输出子文件夹只能是单个文件夹名称，不能包含路径分隔符".to_string());
    }
    Ok(name.to_string())
}

pub fn default_output_path(source: &Path, folder: &str) -> Result<PathBuf, String> {
    let folder = validate_folder_name(folder)?;
    let parent = source.parent().unwrap_or_else(|| Path::new("."));
    let output_dir = parent.join(folder);
    let stem = source
        .file_stem()
        .map(|value| value.to_string_lossy().into_owned())
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| "image".to_string());
    let mut candidate = output_dir.join(format!("{stem}.watermarked.png"));
    let mut suffix = 1u32;
    while candidate.exists() {
        candidate = output_dir.join(format!("{stem}.watermarked-{suffix}.png"));
        suffix += 1;
    }
    Ok(candidate)
}

pub fn embed(
    source: &Path,
    output: &Path,
    text: &str,
    passphrase: &str,
) -> Result<EmbedOutcome, String> {
    embed_with_options(source, output, text, passphrase, true)
}

pub fn embed_with_options(
    source: &Path,
    output: &Path,
    text: &str,
    passphrase: &str,
    robust: bool,
) -> Result<EmbedOutcome, String> {
    if output == source {
        return Err("不会覆盖原文件，请选择另一个输出路径".to_string());
    }
    let orientation = crate::exif_io::read_image_info(source).0.orientation;
    let (decoded, icc) = decode_with_icc(source)?;
    let image = apply_orientation(decoded, orientation);
    let rgba = image.to_rgba8();
    embed_rgba_to_file_with_icc(
        rgba,
        source,
        output,
        text,
        passphrase,
        robust,
        icc.as_deref(),
    )
}

/// 直接在内存中的 `RgbaImage` 上嵌入像素级 LSB 隐写水印、计算多尺度视觉指纹并写入瘦身 PNG，
/// 避免画框导出场景下先落盘临时 PNG 再解码二次写盘的双倍开销。
pub fn embed_rgba_to_file(
    rgba: RgbaImage,
    source_for_exif: &Path,
    output: &Path,
    text: &str,
    passphrase: &str,
    robust: bool,
) -> Result<EmbedOutcome, String> {
    embed_rgba_to_file_with_icc(
        rgba,
        source_for_exif,
        output,
        text,
        passphrase,
        robust,
        None,
    )
}

pub(crate) fn embed_rgba_to_file_with_icc(
    mut rgba: RgbaImage,
    source_for_exif: &Path,
    output: &Path,
    text: &str,
    passphrase: &str,
    robust: bool,
    icc_profile: Option<&[u8]>,
) -> Result<EmbedOutcome, String> {
    let text = text.trim();
    if text.is_empty() {
        return Err("水印内容不能为空".to_string());
    }
    if text.len() > MAX_TEXT_BYTES {
        return Err(format!("水印内容过长（最多 {MAX_TEXT_BYTES} 字节）"));
    }
    if output == source_for_exif {
        return Err("不会覆盖原文件，请选择另一个输出路径".to_string());
    }
    let (width, height) = rgba.dimensions();

    let v2_payload = build_payload(text.as_bytes(), VERSION_V2_TILED);
    let use_tiled = robust
        && width >= TILE_SIZE
        && height >= TILE_SIZE
        && v2_payload.len() * 8 <= TILE_CAPACITY;

    if use_tiled {
        let tile = TileGeometry::new(passphrase);
        write_tiled_payload(&mut rgba, &v2_payload, &tile);
    } else {
        let payload = build_payload(text.as_bytes(), VERSION_V1);
        let geometry = Geometry::new(width, height, passphrase);
        if payload.len() * 8 > geometry.capacity {
            return Err(format!(
                "水印容量不足：图片最多容纳 {} 字节",
                geometry.capacity / 8
            ));
        }
        write_payload(&mut rgba, &payload, &geometry);
    }

    let record = build_visual_record(&rgba, output, text, passphrase, robust);

    let Some(parent) = output.parent() else {
        return Err("输出路径没有父目录".to_string());
    };
    fs::create_dir_all(parent).map_err(|error| format!("无法创建输出目录：{error}"))?;
    let temporary = output.with_extension(format!(
        "tmp-{}-{}",
        std::process::id(),
        WM_TMP_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    ));
    let result = (|| -> Result<(), String> {
        let mut file =
            File::create(&temporary).map_err(|error| format!("无法创建水印文件：{error}"))?;
        write_optimized_png(&rgba, &mut file, icc_profile)?;
        file.sync_all()
            .map_err(|error| format!("无法同步水印文件：{error}"))?;
        fs::rename(&temporary, output).map_err(|error| format!("无法保存水印文件：{error}"))
    })();
    if let Err(error) = result {
        let _ = fs::remove_file(&temporary);
        return Err(error);
    }

    let metadata_copied = copy_metadata(source_for_exif, output, width, height);
    Ok(EmbedOutcome {
        path: output.to_path_buf(),
        metadata_copied,
        record,
    })
}

/// 仅计算并生成 v2 抗裁剪/抗二创视觉指纹记录（供轻量 JPEG 画框直出使用，不强转大体积无损 PNG）。
pub fn register_visual_fingerprint_for_rgba(
    rgba: &RgbaImage,
    output: &Path,
    text: &str,
    passphrase: &str,
    robust: bool,
) -> Result<VisualRecord, String> {
    let text = text.trim();
    if text.is_empty() {
        return Err("水印内容不能为空".to_string());
    }
    if text.len() > MAX_TEXT_BYTES {
        return Err(format!("水印内容过长（最多 {MAX_TEXT_BYTES} 字节）"));
    }
    Ok(build_visual_record(rgba, output, text, passphrase, robust))
}

fn build_visual_record(
    rgba: &RgbaImage,
    output: &Path,
    text: &str,
    passphrase: &str,
    robust: bool,
) -> VisualRecord {
    let (width, height) = rgba.dimensions();
    let hashes = if robust {
        visual_hashes_robust(rgba)
    } else {
        visual_hashes(rgba)
    };
    VisualRecord {
        text: text.to_string(),
        output: output.to_path_buf(),
        width,
        height,
        hashes,
        key_hash: if passphrase.is_empty() {
            0
        } else {
            seed_from(passphrase)
        },
        created_at: unix_seconds(),
    }
}

static WM_TMP_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

/// 瘦身 PNG 写入：全不透明照片自动剥离多余 Alpha 通道（存 3 通道 RGB8）并启用 Adaptive 自适应行滤波，可选保留 ICC。
fn write_optimized_png(
    rgba: &RgbaImage,
    file: &mut File,
    icc_profile: Option<&[u8]>,
) -> Result<(), String> {
    use image::ImageEncoder;
    let (width, height) = rgba.dimensions();
    let has_alpha = rgba.pixels().any(|p| p[3] != 255);
    let mut writer = BufWriter::new(file);
    let mut encoder = PngEncoder::new_with_quality(
        &mut writer,
        CompressionType::Default,
        PngFilterType::Adaptive,
    );
    if let Some(icc) = icc_profile {
        let _ = encoder.set_icc_profile(icc.to_vec());
    }
    if has_alpha {
        encoder
            .write_image(rgba.as_raw(), width, height, ExtendedColorType::Rgba8)
            .map_err(|error| format!("无法写入 PNG：{error}"))?;
    } else {
        let mut rgb = Vec::with_capacity((width as usize) * (height as usize) * 3);
        for px in rgba.pixels() {
            rgb.push(px[0]);
            rgb.push(px[1]);
            rgb.push(px[2]);
        }
        encoder
            .write_image(&rgb, width, height, ExtendedColorType::Rgb8)
            .map_err(|error| format!("无法写入 PNG：{error}"))?;
    }
    writer
        .flush()
        .map_err(|error| format!("无法刷新 PNG 写入缓冲：{error}"))
}

fn decode_oriented(path: &Path) -> Result<RgbaImage, String> {
    let orientation = crate::exif_io::read_image_info(path).0.orientation;
    Ok(apply_orientation(decode(path)?, orientation).to_rgba8())
}

pub fn extract(path: &Path, passphrase: &str) -> Result<Option<String>, String> {
    let rgba = decode_oriented(path)?;
    extract_from_rgba(&rgba, passphrase)
}

fn extract_from_rgba(rgba: &RgbaImage, passphrase: &str) -> Result<Option<String>, String> {
    if let Some(text) = extract_v1(rgba, passphrase)? {
        return Ok(Some(text));
    }
    extract_v2_tiled(rgba, passphrase)
}

fn extract_v1(rgba: &RgbaImage, passphrase: &str) -> Result<Option<String>, String> {
    let geometry = Geometry::new(rgba.width(), rgba.height(), passphrase);
    if geometry.capacity < HEADER_BYTES * 8 {
        return Ok(None);
    }
    let mut header = vec![0u8; HEADER_BYTES];
    read_payload(rgba, &mut header, &geometry);
    if &header[0..4] != MAGIC || header[4] != VERSION_V1 {
        return Ok(None);
    }
    let length = u32::from_le_bytes([header[5], header[6], header[7], header[8]]) as usize;
    if length == 0 || length > MAX_TEXT_BYTES {
        return Ok(None);
    }
    let total = HEADER_BYTES + length + 4;
    if total * 8 > geometry.capacity {
        return Ok(None);
    }
    let mut payload = vec![0u8; total];
    read_payload(rgba, &mut payload, &geometry);
    verify_payload(&payload, length)
}

fn extract_v2_tiled(rgba: &RgbaImage, passphrase: &str) -> Result<Option<String>, String> {
    let (width, height) = rgba.dimensions();
    if width < TILE_SIZE || height < TILE_SIZE {
        return Ok(None);
    }
    let tile = TileGeometry::new(passphrase);
    let prefix_bits = [MAGIC[0], MAGIC[1], MAGIC[2], MAGIC[3], VERSION_V2_TILED];
    let prefix_locs: Vec<(u32, u32, usize, u8, u8)> = (0..prefix_bits.len() * 8)
        .map(|bit_index| {
            let (lx, ly, ch, mask) = tile.bit_location(bit_index);
            let expected = (prefix_bits[bit_index / 8] >> (7 - (bit_index % 8))) & 1;
            (lx, ly, ch, mask, expected)
        })
        .collect();

    // 遍历 64×64 全部可能裁剪相位偏移 (ox, oy)：
    // 利用 tile 周期性，任意位置裁剪只要 >= 64×64 必然精准对齐某一个 (ox, oy)，
    // 并对全图所有 tile 副本逐 bit 多数表决，抗局部贴纸/马赛克/涂鸦遮挡。
    for oy in 0..TILE_SIZE {
        for ox in 0..TILE_SIZE {
            let mut matched = true;
            for &(lx, ly, ch, mask, expected) in &prefix_locs {
                let bit = sample_tiled_bit(
                    rgba,
                    (lx + ox) % TILE_SIZE,
                    (ly + oy) % TILE_SIZE,
                    ch,
                    mask,
                    9,
                );
                if bit != expected {
                    matched = false;
                    break;
                }
            }
            if !matched {
                continue;
            }
            // 前 5 字节命中，使用全图所有 tile 副本进行完整多数表决解码
            let mut header = [0u8; HEADER_BYTES];
            read_tiled_payload(rgba, &mut header, &tile, ox, oy);
            if &header[0..4] != MAGIC || header[4] != VERSION_V2_TILED {
                continue;
            }
            let length = u32::from_le_bytes([header[5], header[6], header[7], header[8]]) as usize;
            let total = HEADER_BYTES + length + 4;
            if length == 0 || length > MAX_TEXT_BYTES || total * 8 > TILE_CAPACITY {
                continue;
            }
            let mut payload = vec![0u8; total];
            read_tiled_payload(rgba, &mut payload, &tile, ox, oy);
            if let Ok(Some(text)) = verify_payload(&payload, length) {
                return Ok(Some(text));
            }
        }
    }
    Ok(None)
}

fn verify_payload(payload: &[u8], length: usize) -> Result<Option<String>, String> {
    let total = HEADER_BYTES + length + 4;
    if payload.len() < total {
        return Ok(None);
    }
    let text = &payload[HEADER_BYTES..HEADER_BYTES + length];
    let expected = u32::from_le_bytes(
        payload[total - 4..total]
            .try_into()
            .map_err(|_| "水印长度无效".to_string())?,
    );
    if crc32(text) != expected {
        return Ok(None);
    }
    let text = String::from_utf8(text.to_vec()).map_err(|_| "水印内容不是有效文本".to_string())?;
    Ok(Some(text))
}

pub fn recognize(
    path: &Path,
    passphrase: &str,
    records: &[VisualRecord],
) -> Result<Option<Recognition>, String> {
    let rgba = decode_oriented(path)?;
    if let Some(text) = extract_from_rgba(&rgba, passphrase)? {
        return Ok(Some(Recognition::Embedded(text)));
    }
    if records.is_empty() {
        return Ok(None);
    }
    Ok(find_visual_match(&rgba, passphrase, records).map(Recognition::Visual))
}

fn find_visual_match(
    query: &RgbaImage,
    passphrase: &str,
    records: &[VisualRecord],
) -> Option<String> {
    let key = if passphrase.is_empty() {
        0
    } else {
        seed_from(passphrase)
    };
    let direct = visual_hashes_query(query);
    if let Some(text) = match_direct_hashes(&direct, key, records) {
        return Some(text);
    }
    // 应对常见盗图/二创手法：水平镜像翻转（零额外索引存储成本）
    let flipped = image::imageops::flip_horizontal(query);
    let flipped_direct = visual_hashes_query(&flipped);
    if let Some(text) = match_direct_hashes(&flipped_direct, key, records) {
        return Some(text);
    }

    let downscale = |img: &RgbaImage| -> RgbaImage {
        let max_dimension = img.width().max(img.height());
        if max_dimension > 480 {
            let scale = 480.0 / max_dimension as f32;
            let width = (img.width() as f32 * scale).round().max(1.0) as u32;
            let height = (img.height() as f32 * scale).round().max(1.0) as u32;
            image::imageops::resize(img, width, height, FilterType::Triangle)
        } else {
            img.clone()
        }
    };
    let working = downscale(query);
    let working_flipped = downscale(&flipped);

    let started = Instant::now();
    for record in records.iter().rev().take(VISUAL_SEARCH_LIMIT) {
        if record_key_mismatch(record.key_hash, key) {
            continue;
        }
        if started.elapsed() > VISUAL_SEARCH_BUDGET {
            break;
        }
        if scan_record(&working, record) || scan_record(&working_flipped, record) {
            return Some(record.text.clone());
        }
    }
    None
}

fn record_key_mismatch(record_key: u64, query_key: u64) -> bool {
    if query_key != 0 {
        record_key != query_key
    } else {
        record_key != 0
    }
}

fn match_direct_hashes(
    query_hashes: &[VisualHash],
    key: u64,
    records: &[VisualRecord],
) -> Option<String> {
    for record in records.iter().rev() {
        if record_key_mismatch(record.key_hash, key) {
            continue;
        }
        if query_hashes.iter().any(|query_hash| {
            record
                .hashes
                .iter()
                .any(|record_hash| hash_similar(query_hash, record_hash))
        }) {
            return Some(record.text.clone());
        }
    }
    None
}

fn scan_record(query: &RgbaImage, record: &VisualRecord) -> bool {
    let query_width = query.width() as f32;
    let query_height = query.height() as f32;
    let aspect = if record.height > 0 {
        record.width as f32 / record.height as f32
    } else {
        1.0
    };
    for scale in [
        1.0f32, 0.9, 0.8, 0.7, 0.6, 0.5, 0.42, 0.35, 0.28, 0.22, 0.18,
    ] {
        let mut width = query_width * scale;
        let mut height = width / aspect;
        if height > query_height * scale {
            height = query_height * scale;
            width = height * aspect;
        }
        if width < 32.0 || height < 32.0 {
            continue;
        }
        let max_x = (query_width - width).max(0.0);
        let max_y = (query_height - height).max(0.0);
        let x_step = (max_x / 6.0).max(1.0);
        let y_step = (max_y / 6.0).max(1.0);
        let mut y = 0.0;
        while y <= max_y + 0.5 {
            let mut x = 0.0;
            while x <= max_x + 0.5 {
                let window = image::imageops::crop_imm(
                    query,
                    x as u32,
                    y as u32,
                    width as u32,
                    height as u32,
                )
                .to_image();
                let dhash = dhash_view(&window);
                // 滑窗用于“大画布/截图里定位整张原图”，仅匹配主全图锚点（前 3 个：100%/80%/60%），
                // 避免拿局部小网格去做数千次笛卡尔积引发假阳性与性能抖动。
                let anchors = &record.hashes[..record.hashes.len().min(3)];
                if anchors
                    .iter()
                    .any(|hash| (dhash ^ hash.dhash).count_ones() <= 10)
                {
                    let hash = hash_view(&window);
                    if anchors
                        .iter()
                        .any(|candidate| hash_similar(&hash, candidate))
                    {
                        return true;
                    }
                }
                x += x_step;
            }
            y += y_step;
        }
    }
    false
}

fn hash_similar(left: &VisualHash, right: &VisualHash) -> bool {
    let is_textured = |h: &VisualHash| {
        let d_ones = h.dhash.count_ones();
        let p_ones = h.phash.count_ones();
        h.phash != 0 && p_ones >= 4 && (4..=60).contains(&d_ones)
    };
    // Flat solid/sky/smooth-gradient regions carry no discriminating identity; reject them.
    if !is_textured(left) || !is_textured(right) {
        return false;
    }

    let d_dist = (left.dhash ^ right.dhash).count_ones();
    let p_dist = (left.phash ^ right.phash).count_ones();
    let has_v = left.vdhash != 0 && right.vdhash != 0;
    let v_dist = if has_v {
        (left.vdhash ^ right.vdhash).count_ones()
    } else {
        0
    };

    // 档位 A：色彩接近（原图、截图重压、轻度曝光/色温偏移）
    let color_dist = color_distance(left.avg_rgb, right.avg_rgb);
    if has_v {
        if d_dist <= 10
            && v_dist <= 10
            && p_dist <= 20
            && (d_dist + v_dist + p_dist) <= 32
            && color_dist <= 950
        {
            return true;
        }
    } else if d_dist <= 10 && p_dist <= 24 && color_dist <= 500 {
        return true;
    }

    // 档位 B：色彩无关强结构匹配（应对 LUT 重度调色、黑白化、风格滤镜、二次创作文字/贴纸叠加）
    if has_v {
        let total = d_dist + v_dist + p_dist;
        if (d_dist <= 7 && v_dist <= 7 && p_dist <= 16 && total <= 24)
            || (d_dist <= 9 && v_dist <= 9 && p_dist <= 14 && total <= 26)
        {
            return true;
        }
    }

    false
}

fn visual_hashes(image: &RgbaImage) -> Vec<VisualHash> {
    let mut hashes = vec![hash_view(image)];
    for fraction in [0.8f32, 0.6] {
        hashes.push(hash_subregion(
            image,
            (1.0 - fraction) * 0.5,
            (1.0 - fraction) * 0.5,
            fraction,
            fraction,
        ));
    }
    hashes
}

/// 增强入库指纹：覆盖全图、中心缩放、四象限、四半幅与 3×3 重叠网格（共 20 个锚点），
/// 抵抗偏心裁切、画幅改比（3:2→1:1/9:16）以及调色/滤镜/局部贴纸二次创作。
fn visual_hashes_robust(image: &RgbaImage) -> Vec<VisualHash> {
    let mut hashes = visual_hashes(image);
    // 4 个 65%×65% 贴角象限
    for (fx, fy) in [(0.0f32, 0.0f32), (0.35, 0.0), (0.0, 0.35), (0.35, 0.35)] {
        hashes.push(hash_subregion(image, fx, fy, 0.65, 0.65));
    }
    // 4 个 65% 半幅（覆盖横切/竖切改画幅）
    for (fx, fy, fw, fh) in [
        (0.0f32, 0.0f32, 0.65f32, 1.0f32),
        (0.35, 0.0, 0.65, 1.0),
        (0.0, 0.0, 1.0, 0.65),
        (0.0, 0.35, 1.0, 0.65),
    ] {
        hashes.push(hash_subregion(image, fx, fy, fw, fh));
    }
    // 3×3 重叠网格（每块 46%×46%，相邻重叠 19%）
    for fy in [0.0f32, 0.27, 0.54] {
        for fx in [0.0f32, 0.27, 0.54] {
            hashes.push(hash_subregion(image, fx, fy, 0.46, 0.46));
        }
    }
    hashes
}

/// 查询侧多尺度指纹：除了整张待检图，还抽取去边中心（抗加白边/加字条）和 2×2 偏心块（抗单侧二次叠加）。
fn visual_hashes_query(image: &RgbaImage) -> Vec<VisualHash> {
    let mut hashes = vec![hash_view(image)];
    for fraction in [0.88f32, 0.75, 0.6] {
        hashes.push(hash_subregion(
            image,
            (1.0 - fraction) * 0.5,
            (1.0 - fraction) * 0.5,
            fraction,
            fraction,
        ));
    }
    for (fx, fy) in [(0.0f32, 0.0f32), (0.28, 0.0), (0.0, 0.28), (0.28, 0.28)] {
        hashes.push(hash_subregion(image, fx, fy, 0.72, 0.72));
    }
    hashes
}

fn hash_subregion(image: &RgbaImage, fx: f32, fy: f32, fw: f32, fh: f32) -> VisualHash {
    let img_w = image.width().max(1);
    let img_h = image.height().max(1);
    let width = ((img_w as f32 * fw).round() as u32).clamp(16.min(img_w), img_w);
    let height = ((img_h as f32 * fh).round() as u32).clamp(16.min(img_h), img_h);
    let x = ((img_w as f32 * fx).round() as u32).min(img_w - width);
    let y = ((img_h as f32 * fy).round() as u32).min(img_h - height);
    hash_view(&image::imageops::crop_imm(image, x, y, width, height).to_image())
}

fn hash_view(view: &RgbaImage) -> VisualHash {
    let gray =
        DynamicImage::ImageRgba8(image::imageops::resize(view, 32, 32, FilterType::Triangle))
            .to_luma8();
    let small_h = image::imageops::resize(&gray, 9, 8, FilterType::Triangle);
    let small_v = image::imageops::resize(&gray, 8, 9, FilterType::Triangle);
    VisualHash {
        dhash: dhash_of(&small_h),
        vdhash: vdhash_of(&small_v),
        phash: phash_of(&gray),
        avg_rgb: average_rgb(view),
    }
}

fn dhash_view(view: &RgbaImage) -> u64 {
    let small = DynamicImage::ImageRgba8(image::imageops::resize(view, 9, 8, FilterType::Triangle))
        .to_luma8();
    dhash_of(&small)
}

fn dhash_of(gray: &GrayImage) -> u64 {
    let mut hash = 0u64;
    for y in 0..8u32 {
        for x in 0..8u32 {
            if gray.get_pixel(x, y)[0] > gray.get_pixel(x + 1, y)[0] {
                hash |= 1u64 << (y * 8 + x);
            }
        }
    }
    hash
}

fn vdhash_of(gray: &GrayImage) -> u64 {
    let mut hash = 0u64;
    for y in 0..8u32 {
        for x in 0..8u32 {
            if gray.get_pixel(x, y)[0] > gray.get_pixel(x, y + 1)[0] {
                hash |= 1u64 << (y * 8 + x);
            }
        }
    }
    hash
}

fn phash_of(gray: &GrayImage) -> u64 {
    let mut luma32 = [0.0f32; 32 * 32];
    for y in 0..32u32 {
        for x in 0..32u32 {
            luma32[(y * 32 + x) as usize] = gray.get_pixel(x, y)[0] as f32;
        }
    }
    crate::vision::phash_32x32(&luma32)
}

fn average_rgb(view: &RgbaImage) -> [u8; 3] {
    let image = image::imageops::resize(view, 8, 8, FilterType::Triangle);
    let mut sums = [0u64; 3];
    for pixel in image.pixels() {
        sums[0] += pixel[0] as u64;
        sums[1] += pixel[1] as u64;
        sums[2] += pixel[2] as u64;
    }
    let count = (image.width() * image.height()).max(1) as u64;
    [
        (sums[0] / count) as u8,
        (sums[1] / count) as u8,
        (sums[2] / count) as u8,
    ]
}

fn color_distance(left: [u8; 3], right: [u8; 3]) -> u32 {
    let dr = left[0] as i32 - right[0] as i32;
    let dg = left[1] as i32 - right[1] as i32;
    let db = left[2] as i32 - right[2] as i32;
    (dr * dr + dg * dg + db * db) as u32
}

fn build_payload(text: &[u8], version: u8) -> Vec<u8> {
    let mut payload = Vec::with_capacity(HEADER_BYTES + text.len() + 4);
    payload.extend_from_slice(MAGIC);
    payload.push(version);
    payload.extend_from_slice(&(text.len() as u32).to_le_bytes());
    payload.extend_from_slice(text);
    payload.extend_from_slice(&crc32(text).to_le_bytes());
    payload
}

fn decode_with_icc(path: &Path) -> Result<(DynamicImage, Option<Vec<u8>>), String> {
    use image::ImageDecoder;
    let file = File::open(path).map_err(|error| format!("无法打开图片：{error}"))?;
    let mut reader = ImageReader::new(BufReader::new(file))
        .with_guessed_format()
        .map_err(|error| format!("无法识别图片格式：{error}"))?;
    let mut limits = Limits::default();
    limits.max_image_width = Some(16_384);
    limits.max_image_height = Some(16_384);
    limits.max_alloc = Some(768 * 1024 * 1024);
    reader.limits(limits);
    let mut decoder = reader
        .into_decoder()
        .map_err(|error| format!("无法解码图片：{error}"))?;
    let icc = decoder.icc_profile().ok().flatten();
    let img =
        DynamicImage::from_decoder(decoder).map_err(|error| format!("无法解码图片：{error}"))?;
    Ok((img, icc))
}

fn decode(path: &Path) -> Result<DynamicImage, String> {
    decode_with_icc(path).map(|(img, _)| img)
}

fn copy_metadata(source: &Path, output: &Path, out_width: u32, out_height: u32) -> bool {
    let Ok(src_bytes) = fs::read(source) else {
        return false;
    };
    let mut cursor = std::io::Cursor::new(&src_bytes);
    let Some(src_ext) = little_exif::filetype::FileExtension::auto_detect(&mut cursor) else {
        return false;
    };
    let Ok(mut metadata) = little_exif::metadata::Metadata::new_from_vec(&src_bytes, src_ext)
    else {
        return false;
    };
    // The pixels were already rotated into display orientation, so update orientation & dimensions.
    metadata.set_tag(little_exif::exif_tag::ExifTag::Orientation(vec![1]));
    metadata.set_tag(little_exif::exif_tag::ExifTag::ExifImageWidth(vec![
        out_width,
    ]));
    metadata.set_tag(little_exif::exif_tag::ExifTag::ExifImageHeight(vec![
        out_height,
    ]));
    if metadata
        .get_tag(&little_exif::exif_tag::ExifTag::ImageWidth(Vec::new()))
        .next()
        .is_some()
    {
        metadata.set_tag(little_exif::exif_tag::ExifTag::ImageWidth(vec![out_width]));
    }
    if metadata
        .get_tag(&little_exif::exif_tag::ExifTag::ImageHeight(Vec::new()))
        .next()
        .is_some()
    {
        metadata.set_tag(little_exif::exif_tag::ExifTag::ImageHeight(vec![
            out_height,
        ]));
    }
    let Ok(mut out_bytes) = fs::read(output) else {
        return false;
    };
    let out_ext = little_exif::filetype::FileExtension::PNG {
        as_zTXt_chunk: false,
    };
    if metadata.write_to_vec(&mut out_bytes, out_ext).is_err() {
        return false;
    }
    fs::write(output, out_bytes).is_ok()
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

struct Geometry {
    width: u32,
    capacity: usize,
    start: u64,
    step: u64,
    key: u64,
}

impl Geometry {
    fn new(width: u32, height: u32, passphrase: &str) -> Self {
        let capacity = (width as u64 * height as u64 * 3) as usize;
        let seed = seed_from(passphrase);
        if capacity == 0 {
            return Self {
                width,
                capacity,
                start: 0,
                step: 1,
                key: seed,
            };
        }
        let start = splitmix64(seed ^ 0x243f_6a88_85a3_08d3) % capacity as u64;
        let mut step = splitmix64(seed ^ 0x1319_8a2e_0370_7344) % capacity as u64;
        if step == 0 {
            step = 1;
        }
        while gcd(step, capacity as u64) != 1 {
            step = step % capacity as u64 + 1;
        }
        Self {
            width,
            capacity,
            start,
            step,
            key: splitmix64(seed ^ 0xa409_3822_299f_31d0),
        }
    }

    fn position(&self, bit_index: usize) -> usize {
        ((self.start + bit_index as u64 * self.step) % self.capacity as u64) as usize
    }
}

fn write_payload(rgba: &mut RgbaImage, payload: &[u8], geometry: &Geometry) {
    let mut key = geometry.key;
    for (bit_index, bit_value) in payload
        .iter()
        .enumerate()
        .flat_map(|(index, byte)| (0..8).map(move |bit| (index * 8 + bit, (byte >> (7 - bit)) & 1)))
    {
        key = splitmix64(key);
        let value = bit_value ^ (key & 1) as u8;
        let position = geometry.position(bit_index);
        let pixel_index = position / 3;
        let channel = position % 3;
        let x = (pixel_index % geometry.width as usize) as u32;
        let y = (pixel_index / geometry.width as usize) as u32;
        let pixel = rgba.get_pixel_mut(x, y);
        pixel[channel] = (pixel[channel] & 0xfe) | value;
    }
}

fn read_payload(rgba: &RgbaImage, payload: &mut [u8], geometry: &Geometry) {
    let mut key = geometry.key;
    for bit_index in 0..payload.len() * 8 {
        key = splitmix64(key);
        let position = geometry.position(bit_index);
        let pixel_index = position / 3;
        let channel = position % 3;
        let x = (pixel_index % geometry.width as usize) as u32;
        let y = (pixel_index / geometry.width as usize) as u32;
        let value = (rgba.get_pixel(x, y)[channel] & 1) ^ (key & 1) as u8;
        payload[bit_index / 8] |= value << (7 - (bit_index % 8));
    }
}

struct TileGeometry {
    start: u64,
    step: u64,
    key: u64,
}

impl TileGeometry {
    fn new(passphrase: &str) -> Self {
        let seed = seed_from(passphrase) ^ 0x517c_c1b7_2722_0a95;
        let cap = TILE_CAPACITY as u64;
        let start = splitmix64(seed ^ 0x243f_6a88_85a3_08d3) % cap;
        let mut step = splitmix64(seed ^ 0x1319_8a2e_0370_7344) % cap;
        if step == 0 {
            step = 1;
        }
        while gcd(step, cap) != 1 {
            step = step % cap + 1;
        }
        Self {
            start,
            step,
            key: splitmix64(seed ^ 0xa409_3822_299f_31d0),
        }
    }

    fn bit_location(&self, bit_index: usize) -> (u32, u32, usize, u8) {
        let position =
            ((self.start + bit_index as u64 * self.step) % TILE_CAPACITY as u64) as usize;
        let pixel_index = position / 3;
        let channel = position % 3;
        let lx = (pixel_index % TILE_SIZE as usize) as u32;
        let ly = (pixel_index / TILE_SIZE as usize) as u32;
        let mask = (splitmix64(self.key ^ (bit_index as u64).wrapping_mul(0x9e37_79b9_7f4a_7c15))
            & 1) as u8;
        (lx, ly, channel, mask)
    }
}

fn write_tiled_payload(rgba: &mut RgbaImage, payload: &[u8], tile: &TileGeometry) {
    let (width, height) = rgba.dimensions();
    let total_bits = payload.len() * 8;
    for bit_index in 0..total_bits {
        let bit_value = (payload[bit_index / 8] >> (7 - (bit_index % 8))) & 1;
        let (lx, ly, channel, mask) = tile.bit_location(bit_index);
        let encoded = bit_value ^ mask;
        let mut y = ly;
        while y < height {
            let mut x = lx;
            while x < width {
                let pixel = rgba.get_pixel_mut(x, y);
                pixel[channel] = (pixel[channel] & 0xfe) | encoded;
                x += TILE_SIZE;
            }
            y += TILE_SIZE;
        }
    }
}

fn sample_tiled_bit(
    rgba: &RgbaImage,
    x0: u32,
    y0: u32,
    channel: usize,
    mask: u8,
    max_samples: usize,
) -> u8 {
    let (width, height) = rgba.dimensions();
    let cols = ((width - 1 - x0) / TILE_SIZE) + 1;
    let rows = ((height - 1 - y0) / TILE_SIZE) + 1;
    let total = (cols * rows) as usize;
    let mut ones = 0usize;
    let mut count = 0usize;
    if total <= max_samples {
        let mut y = y0;
        while y < height {
            let mut x = x0;
            while x < width {
                let bit = (rgba.get_pixel(x, y)[channel] & 1) ^ mask;
                ones += bit as usize;
                count += 1;
                x += TILE_SIZE;
            }
            y += TILE_SIZE;
        }
    } else {
        // 3x3（或均匀 2D）网格采样：覆盖全图所有象限，抗局部贴纸遮挡且杜绝 rows % max_samples == 0 退化到最左列
        let side_r = (max_samples as f32).sqrt().ceil() as usize;
        let side_c = max_samples.div_ceil(side_r);
        let r_cnt = rows as usize;
        let c_cnt = cols as usize;
        for gr in 0..side_r {
            for gc in 0..side_c {
                if count >= max_samples {
                    break;
                }
                let r = ((gr * 2 + 1) * r_cnt / (2 * side_r)).min(r_cnt - 1);
                let c = ((gc * 2 + 1) * c_cnt / (2 * side_c)).min(c_cnt - 1);
                let x = x0 + (c as u32) * TILE_SIZE;
                let y = y0 + (r as u32) * TILE_SIZE;
                let bit = (rgba.get_pixel(x, y)[channel] & 1) ^ mask;
                ones += bit as usize;
                count += 1;
            }
        }
    }
    u8::from(ones * 2 >= count)
}

fn read_tiled_payload(rgba: &RgbaImage, payload: &mut [u8], tile: &TileGeometry, ox: u32, oy: u32) {
    let (width, height) = rgba.dimensions();
    payload.fill(0);
    for bit_index in 0..payload.len() * 8 {
        let (lx, ly, channel, mask) = tile.bit_location(bit_index);
        let x0 = (lx + ox) % TILE_SIZE;
        let y0 = (ly + oy) % TILE_SIZE;
        let mut ones = 0usize;
        let mut total = 0usize;
        let mut y = y0;
        while y < height {
            let mut x = x0;
            while x < width {
                let bit = (rgba.get_pixel(x, y)[channel] & 1) ^ mask;
                ones += bit as usize;
                total += 1;
                x += TILE_SIZE;
            }
            y += TILE_SIZE;
        }
        let value = u8::from(ones * 2 >= total);
        payload[bit_index / 8] |= value << (7 - (bit_index % 8));
    }
}

fn seed_from(passphrase: &str) -> u64 {
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    for byte in passphrase.as_bytes() {
        hash ^= *byte as u64;
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash ^ 0x9e37_79b9_7f4a_7c15
}

fn splitmix64(mut value: u64) -> u64 {
    value = value.wrapping_add(0x9e37_79b9_7f4a_7c15);
    let mut z = value;
    z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    z ^ (z >> 31)
}

fn gcd(mut left: u64, mut right: u64) -> u64 {
    while right != 0 {
        let rest = left % right;
        left = right;
        right = rest;
    }
    left
}

#[derive(Serialize, Deserialize)]
struct IndexFile {
    version: u32,
    records: Vec<VisualRecord>,
}

pub struct WatermarkIndex {
    path: PathBuf,
    records: Vec<VisualRecord>,
    dirty: bool,
}

impl WatermarkIndex {
    pub fn load() -> Self {
        Self::load_from(platform::config_dir().join("watermarks.json"))
    }

    pub fn load_from(path: PathBuf) -> Self {
        let records = read_index(&path);
        Self {
            path,
            records,
            dirty: false,
        }
    }

    pub fn records(&self) -> &[VisualRecord] {
        &self.records
    }

    pub fn add(&mut self, record: VisualRecord) {
        self.records.push(record);
        self.dirty = true;
    }

    pub fn save(&mut self) {
        if !self.dirty {
            return;
        }
        if self.records.len() > MAX_INDEX_RECORDS {
            let excess = self.records.len() - MAX_INDEX_RECORDS;
            self.records.drain(0..excess);
        }
        let index = IndexFile {
            version: INDEX_VERSION,
            records: self.records.clone(),
        };
        let Ok(bytes) = serde_json::to_vec(&index) else {
            return;
        };
        let Some(parent) = self.path.parent() else {
            return;
        };
        if fs::create_dir_all(parent).is_err() {
            return;
        }
        let temporary = self
            .path
            .with_extension(format!("tmp-{}", std::process::id()));
        if fs::write(&temporary, bytes).is_err() {
            return;
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(&temporary, fs::Permissions::from_mode(0o600));
        }
        if fs::rename(&temporary, &self.path).is_ok() {
            self.dirty = false;
        } else {
            let _ = fs::remove_file(&temporary);
        }
    }

    pub fn len(&self) -> usize {
        self.records.len()
    }

    pub fn is_empty(&self) -> bool {
        self.records.is_empty()
    }

    pub fn clear(&mut self) {
        self.records.clear();
        self.dirty = false;
        let _ = fs::remove_file(&self.path);
    }
}

impl Drop for WatermarkIndex {
    fn drop(&mut self) {
        self.save();
    }
}

fn read_index(path: &Path) -> Vec<VisualRecord> {
    let Ok(metadata) = fs::metadata(path) else {
        return Vec::new();
    };
    if metadata.len() > MAX_INDEX_BYTES {
        return Vec::new();
    }
    let Ok(bytes) = fs::read(path) else {
        return Vec::new();
    };
    let Ok(index) = serde_json::from_slice::<IndexFile>(&bytes) else {
        return Vec::new();
    };
    if index.version != INDEX_VERSION {
        return Vec::new();
    }
    index.records
}

fn unix_seconds() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|value| value.as_secs())
        .unwrap_or(0)
}

fn crc32(bytes: &[u8]) -> u32 {
    let mut crc = 0xffff_ffffu32;
    for byte in bytes {
        crc ^= *byte as u32;
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xedb8_8320 & mask);
        }
    }
    !crc
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{ImageBuffer, ImageFormat, Rgb};

    fn sample_png(path: &Path) {
        let image: ImageBuffer<Rgb<u8>, Vec<u8>> = ImageBuffer::from_fn(240, 160, |x, y| {
            Rgb([(x % 255) as u8, (y % 255) as u8, ((x + y) % 255) as u8])
        });
        image.save(path).unwrap();
    }

    #[test]
    fn embeds_and_extracts_lsb_watermark() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("source.png");
        let output = dir.path().join("source.watermarked.png");
        sample_png(&source);
        let before = fs::read(&source).unwrap();
        let outcome = embed(&source, &output, "版权：Exif Studio", "").unwrap();
        assert_eq!(outcome.path, output);
        assert_eq!(fs::read(&source).unwrap(), before);

        let watermark = extract(&output, "").unwrap();
        assert_eq!(watermark.as_deref(), Some("版权：Exif Studio"));
        assert!(extract(&output, "wrong").unwrap().is_none());

        let original = image::open(&source).unwrap().to_rgb8();
        let embedded = image::open(&output).unwrap().to_rgb8();
        assert_eq!(original.dimensions(), embedded.dimensions());
        let mut differences = 0usize;
        for (a, b) in original.pixels().zip(embedded.pixels()) {
            for channel in 0..3 {
                assert!((a[channel] as i32 - b[channel] as i32).abs() <= 1);
                if a[channel] != b[channel] {
                    differences += 1;
                }
            }
        }
        assert!(differences > 0);
    }

    #[test]
    fn png_roundtrip_preserves_pixels() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("roundtrip.png");
        let rgba = RgbaImage::from_fn(240, 160, |x, y| {
            image::Rgba([(x % 255) as u8, (y % 255) as u8, ((x + y) % 255) as u8, 255])
        });
        let mut file = File::create(&path).unwrap();
        DynamicImage::ImageRgba8(rgba.clone())
            .write_to(&mut file, ImageFormat::Png)
            .unwrap();
        drop(file);
        let decoded = image::open(&path).unwrap().to_rgba8();
        assert_eq!(rgba.as_raw(), decoded.as_raw());
    }

    #[test]
    fn in_memory_roundtrip() {
        let mut rgba = RgbaImage::from_fn(240, 160, |x, y| {
            image::Rgba([(x % 255) as u8, (y % 255) as u8, ((x + y) % 255) as u8, 255])
        });
        let payload = build_payload("版权：Exif Studio".as_bytes(), VERSION_V1);
        let geometry = Geometry::new(240, 160, "");
        write_payload(&mut rgba, &payload, &geometry);
        let mut read = vec![0u8; payload.len()];
        read_payload(&rgba, &mut read, &geometry);
        assert_eq!(read, payload);
    }

    #[test]
    fn copies_metadata_and_keeps_watermark() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("meta.png");
        let output = dir.path().join("meta.watermarked.png");
        sample_png(&source);
        let mut metadata = little_exif::metadata::Metadata::new();
        metadata.set_tag(little_exif::exif_tag::ExifTag::Make("TestCam".to_string()));
        metadata.write_to_file(&source).unwrap();

        let outcome = embed(&source, &output, "metadata + watermark", "").unwrap();
        assert!(outcome.metadata_copied);
        assert_eq!(
            extract(&output, "").unwrap().as_deref(),
            Some("metadata + watermark")
        );
        let (info, error) = crate::exif_io::read_image_info(&output);
        assert!(error.is_none(), "error = {error:?}");
        assert_eq!(info.make.as_deref(), Some("TestCam"));
    }

    #[test]
    fn copies_jpeg_metadata_to_png_copy() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("meta.jpg");
        let output = dir.path().join("meta.watermarked.png");
        let image: ImageBuffer<Rgb<u8>, Vec<u8>> =
            ImageBuffer::from_fn(240, 160, |x, y| Rgb([x as u8, y as u8, 90]));
        image.save(&source).unwrap();
        let mut metadata = little_exif::metadata::Metadata::new();
        metadata.set_tag(little_exif::exif_tag::ExifTag::Make("TestCam".to_string()));
        metadata.write_to_file(&source).unwrap();

        let outcome = embed(&source, &output, "jpeg watermark", "").unwrap();
        assert!(outcome.metadata_copied);
        assert_eq!(
            extract(&output, "").unwrap().as_deref(),
            Some("jpeg watermark")
        );
        let (info, error) = crate::exif_io::read_image_info(&output);
        assert!(error.is_none(), "error = {error:?}");
        assert_eq!(info.make.as_deref(), Some("TestCam"));
    }

    #[test]
    fn rejects_oversized_watermark() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("tiny.png");
        let image: ImageBuffer<Rgb<u8>, Vec<u8>> =
            ImageBuffer::from_fn(8, 8, |_, _| Rgb([10, 20, 30]));
        image.save(&source).unwrap();
        let output = dir.path().join("tiny.watermarked.png");
        let result = embed(&source, &output, &"x".repeat(1024), "");
        assert!(result.is_err());
    }

    #[test]
    fn default_output_does_not_overwrite() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("photo.jpg");
        fs::write(&source, b"x").unwrap();
        let first = default_output_path(&source, "watermarked").unwrap();
        fs::create_dir_all(first.parent().unwrap()).unwrap();
        fs::write(&first, b"x").unwrap();
        let second = default_output_path(&source, "watermarked").unwrap();
        assert_ne!(first, second);
        assert!(first.parent().unwrap().ends_with("watermarked"));
        assert!(second.to_string_lossy().contains("watermarked-1"));
        assert!(default_output_path(&source, "../bad").is_err());
    }

    #[test]
    fn finds_watermark_in_recompressed_screenshot() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("source.png");
        let output = dir
            .path()
            .join("watermarked")
            .join("source.watermarked.png");
        let image: ImageBuffer<Rgb<u8>, Vec<u8>> = ImageBuffer::from_fn(320, 200, |x, y| {
            let stripe = ((x / 20) % 2) as u8 * 100;
            Rgb([
                (x as u8).wrapping_add(stripe),
                (y as u8).wrapping_add(40),
                (x as u8 / 3).wrapping_add(y as u8 / 2),
            ])
        });
        image.save(&source).unwrap();
        let outcome = embed(&source, &output, "screenshot robust", "secret").unwrap();

        let mut canvas = RgbaImage::from_pixel(900, 700, image::Rgba([25, 28, 34, 255]));
        let art = image::imageops::resize(
            &image::open(&output).unwrap().to_rgba8(),
            480,
            300,
            FilterType::Triangle,
        );
        image::imageops::replace(&mut canvas, &art, 135, 170);
        // Simulate a window screenshot and a second-generation JPEG upload.
        let screenshot = dir.path().join("screenshot.jpg");
        DynamicImage::ImageRgba8(canvas)
            .save_with_format(&screenshot, ImageFormat::Jpeg)
            .unwrap();

        let records = [outcome.record.clone()];
        let recognized = recognize(&screenshot, "secret", &records).unwrap();
        assert!(
            matches!(recognized, Some(Recognition::Visual(ref text)) if text == "screenshot robust")
        );
        assert!(recognize(&screenshot, "wrong", &records).unwrap().is_none());
    }

    #[test]
    fn visual_index_round_trips() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("watermarks.json");
        let source = dir.path().join("source.png");
        let output = dir.path().join("out.png");
        sample_png(&source);
        let outcome = embed(&source, &output, "index test", "").unwrap();
        {
            let mut index = WatermarkIndex::load_from(path.clone());
            index.add(outcome.record);
            index.save();
        }
        let reloaded = WatermarkIndex::load_from(path);
        assert_eq!(reloaded.len(), 1);
        assert_eq!(reloaded.records()[0].text, "index test");
    }

    fn textured_photo(width: u32, height: u32, seed: u32) -> ImageBuffer<Rgb<u8>, Vec<u8>> {
        ImageBuffer::from_fn(width, height, |x, y| {
            let fx = x as f32 / width as f32;
            let fy = y as f32 / height as f32;
            let s = seed as f32 * 1.37;
            // 多频波纹 + 几何区块，模拟真实摄影构图结构
            let w1 = ((fx * 9.0 + s).sin() * (fy * 7.0 + s * 0.7).cos() * 65.0) + 128.0;
            let w2 = (((fx * 17.0 - fy * 11.0 + s).sin()) * 42.0) + 120.0;
            let block = if ((x + seed * 19) / 48 + (y + seed * 13) / 40) % 3 == 0 {
                38.0
            } else {
                -22.0
            };
            let horizon = if fy > 0.52 + 0.08 * (fx * 5.0 + s).sin() {
                35.0
            } else {
                -30.0
            };
            let r = (w1 + block * 0.8 + horizon * 0.6).clamp(0.0, 255.0) as u8;
            let g = (w2 + block * 0.5 - horizon * 0.4).clamp(0.0, 255.0) as u8;
            let b = (0.6 * w1 + 0.4 * w2 - block * 0.9 + horizon).clamp(0.0, 255.0) as u8;
            Rgb([r, g, b])
        })
    }

    #[test]
    fn extracts_tiled_watermark_from_offcenter_crop() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("photo.png");
        let output = dir.path().join("photo.watermarked.png");
        textured_photo(420, 300, 1).save(&source).unwrap();

        embed(&source, &output, "© Lumina EXIF · 抗裁剪测试", "k9").unwrap();

        // 任意奇数偏移偏心裁切，仅保留约 20% 面积（无须视觉索引，仅靠分块 LSB 即可精准还原）
        let full = image::open(&output).unwrap().to_rgba8();
        let cropped = image::imageops::crop_imm(&full, 173, 97, 145, 118).to_image();
        let crop_path = dir.path().join("cropped.png");
        cropped.save(&crop_path).unwrap();

        assert_eq!(
            extract(&crop_path, "k9").unwrap().as_deref(),
            Some("© Lumina EXIF · 抗裁剪测试")
        );
        assert!(extract(&crop_path, "wrong").unwrap().is_none());
    }

    #[test]
    fn extracts_tiled_watermark_with_secondary_doodle_occlusion() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("photo.png");
        let output = dir.path().join("photo.watermarked.png");
        textured_photo(480, 360, 2).save(&source).unwrap();

        embed(&source, &output, "涂鸦贴纸遮挡抗性验证", "").unwrap();

        // 偏心裁切并在画面上叠加 30% 面积的纯色贴纸/文字块涂抹
        let full = image::open(&output).unwrap().to_rgba8();
        let mut edited = image::imageops::crop_imm(&full, 55, 41, 320, 240).to_image();
        for y in 20..120 {
            for x in 30..210 {
                edited.put_pixel(x, y, image::Rgba([245, 42, 88, 255]));
            }
        }
        let edited_path = dir.path().join("doodled.png");
        edited.save(&edited_path).unwrap();

        assert_eq!(
            extract(&edited_path, "").unwrap().as_deref(),
            Some("涂鸦贴纸遮挡抗性验证")
        );
    }

    #[test]
    fn recognizes_offcenter_cropped_and_color_graded_jpeg() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("photo.png");
        let output = dir.path().join("photo.watermarked.png");
        textured_photo(600, 400, 3).save(&source).unwrap();

        let outcome = embed(&source, &output, "调色+裁切+重压识别", "grade").unwrap();

        // 偏心裁切（右下角 62%×62% 偏一点）+ 重度暖青电影调色 + 对比度拉升 + JPEG 二次压缩
        let full = image::open(&output).unwrap().to_rgba8();
        let mut crop = image::imageops::crop_imm(&full, 200, 130, 385, 258).to_image();
        for px in crop.pixels_mut() {
            let r = ((px[0] as f32 - 128.0) * 1.25 + 158.0).clamp(0.0, 255.0) as u8;
            let g = ((px[1] as f32 - 128.0) * 1.15 + 118.0).clamp(0.0, 255.0) as u8;
            let b = ((px[2] as f32 - 128.0) * 0.85 + 78.0).clamp(0.0, 255.0) as u8;
            *px = image::Rgba([r, g, b, 255]);
        }
        let graded_jpg = dir.path().join("graded_crop.jpg");
        DynamicImage::ImageRgba8(crop)
            .save_with_format(&graded_jpg, ImageFormat::Jpeg)
            .unwrap();

        let records = [outcome.record];
        let matched = recognize(&graded_jpg, "grade", &records).unwrap();
        assert!(
            matches!(matched, Some(Recognition::Visual(ref t)) if t == "调色+裁切+重压识别"),
            "expected visual match, got {matched:?}"
        );
        assert!(recognize(&graded_jpg, "bad", &records).unwrap().is_none());
    }

    #[test]
    fn recognizes_grayscale_and_overlay_secondary_creation_without_false_positives() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("photo.png");
        let output = dir.path().join("photo.watermarked.png");
        textured_photo(540, 360, 7).save(&source).unwrap();

        let outcome = embed(&source, &output, "黑白二创+贴字识别", "").unwrap();

        // 转黑白 + 高反差曲线 + 底部叠条幅 + JPEG 压缩
        let gray = image::open(&output).unwrap().grayscale().to_rgba8();
        let mut remixed = gray;
        for px in remixed.pixels_mut() {
            let v = ((px[0] as f32 - 110.0) * 1.3 + 128.0).clamp(0.0, 255.0) as u8;
            *px = image::Rgba([v, v, v, 255]);
        }
        for y in 318..360 {
            for x in 0..540 {
                remixed.put_pixel(x, y, image::Rgba([18, 18, 22, 255]));
            }
        }
        let remixed_jpg = dir.path().join("bw_remix.jpg");
        DynamicImage::ImageRgba8(remixed)
            .save_with_format(&remixed_jpg, ImageFormat::Jpeg)
            .unwrap();

        let records = [outcome.record];
        let matched = recognize(&remixed_jpg, "", &records).unwrap();
        assert!(
            matches!(matched, Some(Recognition::Visual(ref t)) if t == "黑白二创+贴字识别"),
            "expected visual match on B&W remix, got {matched:?}"
        );

        // 另一张完全不同构图（即使同为上下分界风景结构）的纹理照片绝不能误报
        let other_path = dir.path().join("unrelated.jpg");
        let unrelated: ImageBuffer<Rgb<u8>, Vec<u8>> = ImageBuffer::from_fn(540, 360, |x, y| {
            let fx = x as f32 / 540.0;
            let fy = y as f32 / 360.0;
            let dx = fx - 0.35;
            let dy = fy - 0.42;
            let rings = ((dx * dx + dy * dy).sqrt() * 26.0).sin() * 72.0 + 128.0;
            let diag = if ((x + y * 2) / 36) % 2 == 0 {
                32.0
            } else {
                -28.0
            };
            let horizon = if fy > 0.52 { 35.0 } else { -30.0 };
            Rgb([
                (rings + diag + horizon * 0.5).clamp(0.0, 255.0) as u8,
                (255.0 - rings * 0.7 + diag * 0.4).clamp(0.0, 255.0) as u8,
                (rings * 0.5 - diag + horizon).clamp(0.0, 255.0) as u8,
            ])
        });
        unrelated
            .save_with_format(&other_path, ImageFormat::Jpeg)
            .unwrap();
        assert!(recognize(&other_path, "", &records).unwrap().is_none());
    }

    #[test]
    fn recognizes_mirrored_and_color_graded_remix() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("photo.png");
        let output = dir.path().join("photo.watermarked.png");
        textured_photo(540, 360, 11).save(&source).unwrap();

        let outcome = embed(&source, &output, "镜像翻转+调色二创识别", "m1").unwrap();

        // 水平镜像 + 冷色调滤镜 + 裁掉四周边缘 + JPEG 重压缩
        let full = image::open(&output).unwrap().to_rgba8();
        let flipped = image::imageops::flip_horizontal(&full);
        let mut remixed = image::imageops::crop_imm(&flipped, 32, 24, 470, 310).to_image();
        for px in remixed.pixels_mut() {
            let r = (px[0] as f32 * 0.78).clamp(0.0, 255.0) as u8;
            let g = (px[1] as f32 * 1.05 + 12.0).clamp(0.0, 255.0) as u8;
            let b = (px[2] as f32 * 1.25 + 28.0).clamp(0.0, 255.0) as u8;
            *px = image::Rgba([r, g, b, 255]);
        }
        let remix_path = dir.path().join("mirrored_remix.jpg");
        DynamicImage::ImageRgba8(remixed)
            .save_with_format(&remix_path, ImageFormat::Jpeg)
            .unwrap();

        let records = [outcome.record];
        let matched = recognize(&remix_path, "m1", &records).unwrap();
        assert!(
            matches!(matched, Some(Recognition::Visual(ref t)) if t == "镜像翻转+调色二创识别"),
            "expected mirrored remix match, got {matched:?}"
        );
        assert!(recognize(&remix_path, "wrong", &records).unwrap().is_none());
    }

    #[test]
    fn tiled_lsb_survives_left_edge_strip_when_rows_multiple_of_five() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("h1280.png");
        let output = dir.path().join("h1280.wm.png");
        // 640x1280 => rows = 20 (multiple of 5); previously all 5 prefix samples hit col 0.
        textured_photo(640, 1280, 3).save(&source).unwrap();
        embed(&source, &output, "LEFT_OCCLUDED_OK", "pw").unwrap();

        let mut occluded = image::open(&output).unwrap().to_rgba8();
        for y in 0..1280 {
            for x in 0..64 {
                occluded.put_pixel(x, y, image::Rgba([0, 0, 0, 255]));
            }
        }
        let occluded_path = dir.path().join("occluded.png");
        DynamicImage::ImageRgba8(occluded)
            .save_with_format(&occluded_path, ImageFormat::Png)
            .unwrap();
        assert_eq!(
            extract(&occluded_path, "pw").unwrap().as_deref(),
            Some("LEFT_OCCLUDED_OK")
        );
    }

    #[test]
    fn flat_sky_tiles_do_not_false_match_and_wrong_passphrase_rejected() {
        let a = VisualHash {
            dhash: 0,
            vdhash: 0,
            phash: 0,
            avg_rgb: [120, 160, 220],
        };
        assert!(!hash_similar(&a, &a));

        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("unkeyed.png");
        let output = dir.path().join("unkeyed.wm.png");
        textured_photo(320, 240, 7).save(&source).unwrap();
        let outcome = embed(&source, &output, "NO_KEY_WM", "").unwrap();
        assert_eq!(outcome.record.key_hash, 0);
        // Querying with a wrong passphrase must NOT match an unkeyed visual record.
        assert!(
            recognize(&output, "wrong", &[outcome.record])
                .unwrap()
                .is_none()
        );
    }
}
