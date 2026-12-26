use std::fs::{self, File};
use std::io::BufReader;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use ab_glyph::{Font, FontVec, PxScale, ScaleFont};
use image::imageops::FilterType;
use image::{DynamicImage, ExtendedColorType, ImageFormat, ImageReader, Limits, Rgba, RgbaImage};
use serde::{Deserialize, Serialize};

use crate::i18n;
use crate::model::MediaEntry;
use crate::platform;
use crate::watermark::{self, VisualRecord};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum FrameStyle {
    /// 经典小米/徕卡风格白底参数栏
    #[default]
    ClassicWhite,
    /// 暗房黑金深色底栏（适配夜景与情绪片）
    DarkroomGold,
    /// 原图高斯模糊铺底 + 圆角阴影悬浮主图
    BlurCard,
    /// 四边留白拍立得/胶片风格居中参数框
    PolaroidFilm,
}

impl FrameStyle {
    pub const ALL: [Self; 4] = [
        Self::ClassicWhite,
        Self::DarkroomGold,
        Self::BlurCard,
        Self::PolaroidFilm,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::ClassicWhite => i18n::tr("经典白框（徕卡风）", "Classic White"),
            Self::DarkroomGold => i18n::tr("暗房黑金", "Darkroom Gold"),
            Self::BlurCard => i18n::tr("磨砂模糊卡片", "Blur Card"),
            Self::PolaroidFilm => i18n::tr("胶片留白框", "Polaroid Film"),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum BuiltinBadgeMode {
    /// 按相机品牌自动匹配游戏式原创几何致敬徽章（零真实商标风险）
    #[default]
    AutoParody,
    /// 统一使用 Lumina EXIF 原创双瞳光圈徽章
    LuminaOnly,
    /// 不显示内置徽章（仅显示文字）
    None,
}

impl BuiltinBadgeMode {
    pub const ALL: [Self; 3] = [Self::AutoParody, Self::LuminaOnly, Self::None];

    pub fn label(self) -> &'static str {
        match self {
            Self::AutoParody => i18n::tr(
                "原创致敬徽章（按机身自动）",
                "Original Parody Badges (Auto)",
            ),
            Self::LuminaOnly => i18n::tr("统一白露双瞳标", "Lumina Emblem Only"),
            Self::None => i18n::tr("纯文字（无内置徽章）", "Text Only (No Emblem)"),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BrandLogoRule {
    pub keyword: String,
    pub logo_path: PathBuf,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct FrameLogoSettings {
    /// 开启后：所有内置徽章与品牌映射表全部禁用，所有照片无视相机型号仅使用私有 Logo 图案。
    pub only_private_logo: bool,
    pub private_logo_path: Option<PathBuf>,
    pub builtin_mode: BuiltinBadgeMode,
    pub brand_rules: Vec<BrandLogoRule>,
}

static FRAME_TMP_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
static FRAME_OUT_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[derive(Clone, Debug)]
pub struct FrameMetadata {
    pub make: String,
    pub model: String,
    pub lens: String,
    pub params_line: String,
    pub date_line: String,
    /// True only when real EXIF Make/Model exists (prevents filename stem false brand matches).
    pub has_camera_exif: bool,
}

fn format_frame_date(dt: &chrono::NaiveDateTime) -> String {
    dt.format("%Y.%m.%d %H:%M").to_string()
}

impl FrameMetadata {
    pub fn from_entry(entry: &MediaEntry) -> Self {
        let info = entry.image.as_ref();
        let make = info
            .and_then(|i| i.make.clone())
            .unwrap_or_default()
            .trim()
            .to_string();
        let camera_label = entry.camera_label();
        let has_camera_exif = camera_label.is_some();
        let model = camera_label.unwrap_or_else(|| entry.name.clone());
        let lens = info
            .and_then(|i| i.lens.clone())
            .unwrap_or_default()
            .trim()
            .to_string();
        let params_line = build_params_line(
            info.and_then(|i| i.focal_length),
            info.and_then(|i| i.focal_length_35mm),
            info.and_then(|i| i.f_number),
            info.and_then(|i| i.exposure_time),
            info.and_then(|i| i.iso),
        );
        let date_line = entry
            .taken_at()
            .map(|dt| format_frame_date(&dt))
            .unwrap_or_default();
        Self {
            make,
            model,
            lens,
            params_line,
            date_line,
            has_camera_exif,
        }
    }

    pub fn from_path(path: &Path) -> Self {
        let (info, _) = crate::exif_io::read_image_info(path);
        let make = info.make.clone().unwrap_or_default().trim().to_string();
        let camera_label = info.camera_label();
        let has_camera_exif = camera_label.is_some();
        let model = camera_label.unwrap_or_else(|| {
            path.file_stem()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_else(|| "Lumina EXIF".to_string())
        });
        let lens = info.lens.clone().unwrap_or_default().trim().to_string();
        let params_line = build_params_line(
            info.focal_length,
            info.focal_length_35mm,
            info.f_number,
            info.exposure_time,
            info.iso,
        );
        let date_line = info
            .taken_at
            .map(|dt| format_frame_date(&dt))
            .unwrap_or_default();
        Self {
            make,
            model,
            lens,
            params_line,
            date_line,
            has_camera_exif,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum FrameOutputResolution {
    /// 保持原图完整像素，不做缩放
    #[default]
    Original,
    /// 长边上限 3840px（超清画质兼顾体积）
    Uhd4K,
    /// 长边上限 2560px（适合微信 / QQ / 社媒分享）
    Social2K,
}

impl FrameOutputResolution {
    pub const ALL: [Self; 3] = [Self::Original, Self::Uhd4K, Self::Social2K];

    pub fn max_edge(self) -> Option<u32> {
        match self {
            Self::Original => None,
            Self::Uhd4K => Some(3840),
            Self::Social2K => Some(2560),
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Original => i18n::tr("原图尺寸", "Original"),
            Self::Uhd4K => i18n::tr("4K (3840)", "4K (3840px)"),
            Self::Social2K => i18n::tr("社交高清 (2560)", "Social (2560px)"),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum DualWatermarkFormat {
    /// 无损 PNG（写入 64×64 像素 LSB + 多尺度视觉指纹，可离线无索引提取，但原图体积较大）
    #[default]
    LosslessPng,
    /// 轻量 JPEG（写入本机 v2 抗裁剪/抗转发/抗调色视觉指纹索引，体积轻巧适合分享）
    LightJpeg,
}

impl DualWatermarkFormat {
    pub const ALL: [Self; 2] = [Self::LightJpeg, Self::LosslessPng];

    pub fn label(self) -> &'static str {
        match self {
            Self::LightJpeg => i18n::tr("轻量 JPEG（视觉指纹）", "Light JPEG (Fingerprint)"),
            Self::LosslessPng => i18n::tr("无损 PNG（LSB + 指纹）", "Lossless PNG (LSB)"),
        }
    }
}

#[derive(Clone, Debug)]
pub struct FrameRenderOptions {
    pub style: FrameStyle,
    pub show_lens: bool,
    pub show_date: bool,
    pub custom_tagline: String,
    pub logo: FrameLogoSettings,
    pub output_resolution: FrameOutputResolution,
    pub dual_format: DualWatermarkFormat,
    /// 可选：导出画框时同步嵌入 v2 抗裁剪/抗二创隐写暗水印
    pub embed_invisible_text: String,
    pub embed_invisible_passphrase: String,
    pub embed_robust: bool,
}

impl Default for FrameRenderOptions {
    fn default() -> Self {
        Self {
            style: FrameStyle::ClassicWhite,
            show_lens: true,
            show_date: true,
            custom_tagline: String::new(),
            logo: FrameLogoSettings::default(),
            output_resolution: FrameOutputResolution::Original,
            dual_format: DualWatermarkFormat::LosslessPng,
            embed_invisible_text: String::new(),
            embed_invisible_passphrase: String::new(),
            embed_robust: true,
        }
    }
}

pub struct FrameExportOutcome {
    pub path: PathBuf,
    pub invisible_record: Option<VisualRecord>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ParodyBadge {
    /// 绯红光圈红点标（匹配 Leica / Xiaomi）
    RedDotOptik,
    /// 暖橙 α 曲线方章（匹配 Sony）
    AmberAlpha,
    /// 绯红红圈光学 C 标（匹配 Canon）
    CanonRedRing,
    /// 曜黑钢蓝 L 标（匹配 Panasonic / Lumix）
    LumixSteel,
    /// 明黄斜光 N 棱镜标（匹配 Nikon）
    NikonPrism,
    /// 翠绿胶片齿孔 F 标（匹配 Fujifilm）
    FujiFilm,
    /// 极简北欧中画幅 H 标（匹配 Hasselblad）
    HasselFrame,
    /// 街拍旁轴取景框标（匹配 Ricoh / Pentax / OM System / Olympus / Sigma）
    CompactFinder,
    /// 航拍钛黑斜体流线 D 标（匹配 DJI）
    DjiAero,
    /// 曜黑全景球面黄环标（匹配 Insta360）
    InstaSphere,
    /// 深海四格蓝阶方块标（匹配 GoPro）
    ActionGrid,
    /// 冷钛银品字三摄镜组标（匹配 Apple / iPhone）
    CupertinoOptic,
    /// 暗曜金红光学 X 切芒标（匹配 HUAWEI）
    HuaweiXmage,
    /// 宝蓝棱镜折光 V 标（匹配 vivo / OPPO / OnePlus）
    BlueOptic,
    /// 白露双瞳自家标（默认）
    LuminaDual,
}

impl ParodyBadge {
    pub const ALL: [Self; 15] = [
        Self::RedDotOptik,
        Self::AmberAlpha,
        Self::CanonRedRing,
        Self::LumixSteel,
        Self::NikonPrism,
        Self::FujiFilm,
        Self::HasselFrame,
        Self::CompactFinder,
        Self::DjiAero,
        Self::InstaSphere,
        Self::ActionGrid,
        Self::CupertinoOptic,
        Self::HuaweiXmage,
        Self::BlueOptic,
        Self::LuminaDual,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::RedDotOptik => i18n::tr("红点光学徽章", "Red-Dot Optik Emblem"),
            Self::AmberAlpha => i18n::tr("暖橙 α 徽章", "Amber Alpha Emblem"),
            Self::CanonRedRing => i18n::tr("红圈 C 徽章", "Crimson C-Ring Emblem"),
            Self::LumixSteel => i18n::tr("曜黑 L 徽章", "Obsidian L Emblem"),
            Self::NikonPrism => i18n::tr("明黄棱镜 N 徽章", "Prism Yellow N Emblem"),
            Self::FujiFilm => i18n::tr("胶片齿孔 F 徽章", "Film Sprocket F Emblem"),
            Self::HasselFrame => i18n::tr("中画幅 H 徽章", "Medium-Format H Emblem"),
            Self::CompactFinder => i18n::tr("旁轴取景徽章", "Rangefinder Emblem"),
            Self::DjiAero => i18n::tr("航拍流线 D 徽章", "Aero D Emblem"),
            Self::InstaSphere => i18n::tr("全景光环徽章", "360 Sphere Emblem"),
            Self::ActionGrid => i18n::tr("蓝阶四格徽章", "Action Grid Emblem"),
            Self::CupertinoOptic => i18n::tr("钛银三摄徽章", "Tri-Lens Titanium Emblem"),
            Self::HuaweiXmage => i18n::tr("金红光学 X 徽章", "X-Flare Emblem"),
            Self::BlueOptic => i18n::tr("宝蓝棱镜 V 徽章", "Prism Blue V Emblem"),
            Self::LuminaDual => i18n::tr("白露双瞳徽章", "Lumina Dual-Iris Emblem"),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ResolvedLogo {
    CustomImage(PathBuf),
    Parody(ParodyBadge),
    None,
}

/// 从 EXIF `make` / `model` 中提取规范化相机品牌名（剥离后续机身型号，如 `"SONY ZV-E10M2"` → `"SONY"`）。
pub fn detected_brand_keyword(make: &str, model: &str) -> Option<String> {
    let haystack = format!("{make} {model}").to_ascii_lowercase();
    let known: &[(&[&str], &str)] = &[
        (&["hasselblad"], "Hasselblad"),
        (&["leica"], "Leica"),
        (&["xiaomi", "redmi"], "Xiaomi"),
        (&["sony", "ilce-", "ilme-", "zv-", "dsc-"], "SONY"),
        (&["canon", "eos "], "Canon"),
        (&["panasonic", "lumix", "dc-s", "dc-g", "dmc-"], "Panasonic"),
        (&["nikon"], "Nikon"),
        (&["fujifilm", "fuji"], "FUJIFILM"),
        (&["om digital", "om system", "olympus"], "OM System"),
        (&["ricoh", "pentax"], "RICOH"),
        (&["sigma"], "SIGMA"),
        (&["apple", "iphone"], "Apple"),
        (&["huawei"], "HUAWEI"),
        (&["vivo"], "vivo"),
        (&["oppo", "oneplus"], "OPPO"),
        (&["dji"], "DJI"),
        (&["gopro"], "GoPro"),
        (&["insta360"], "Insta360"),
        (&["samsung"], "Samsung"),
        (&["google", "pixel"], "Google"),
    ];
    for (patterns, canonical) in known {
        if patterns.iter().any(|pat| haystack.contains(pat)) {
            return Some((*canonical).to_string());
        }
    }

    // 未命中常见表时，仅从 EXIF Make 取首个干净的品牌词（去掉 Corp/Inc 等公司后缀）
    let make_trimmed = make.trim();
    if make_trimmed.is_empty() {
        return None;
    }
    let first_token = make_trimmed
        .split(|c: char| c.is_whitespace() || c == ',' || c == '/' || c == '_')
        .find(|tok| {
            let low = tok.to_ascii_lowercase();
            !low.is_empty()
                && !matches!(
                    low.as_str(),
                    "corp" | "corp." | "corporation" | "co." | "ltd" | "ltd." | "inc" | "inc."
                )
        })?;
    Some(first_token.to_string())
}

/// 严格执行三级优先级：
/// 1) 若 `only_private_logo == true`，无视相机品牌与所有映射/内置徽章，仅使用私有 Logo；
/// 2) 否则优先匹配用户自定义的 `brand_rules`（按 EXIF `make` + `model` 关键词）；
/// 3) 最后按 `builtin_mode` 回退到原创几何致敬徽章、自家双瞳标或纯文字。
pub fn resolve_logo(logo: &FrameLogoSettings, make: &str, model: &str) -> ResolvedLogo {
    if logo.only_private_logo {
        return match &logo.private_logo_path {
            Some(path) if path.is_file() => ResolvedLogo::CustomImage(path.clone()),
            _ => ResolvedLogo::None,
        };
    }

    let haystack = format!("{make} {model}").to_ascii_lowercase();
    for rule in &logo.brand_rules {
        let kw = rule.keyword.trim().to_ascii_lowercase();
        if !kw.is_empty() && haystack.contains(&kw) && rule.logo_path.is_file() {
            return ResolvedLogo::CustomImage(rule.logo_path.clone());
        }
    }

    match logo.builtin_mode {
        BuiltinBadgeMode::AutoParody => ResolvedLogo::Parody(parody_badge_for_brand(&haystack)),
        BuiltinBadgeMode::LuminaOnly => ResolvedLogo::Parody(ParodyBadge::LuminaDual),
        BuiltinBadgeMode::None => ResolvedLogo::None,
    }
}

pub fn parody_badge_for_brand(haystack_lower: &str) -> ParodyBadge {
    if haystack_lower.contains("hasselblad") {
        ParodyBadge::HasselFrame
    } else if haystack_lower.contains("leica")
        || haystack_lower.contains("xiaomi")
        || haystack_lower.contains("redmi")
    {
        ParodyBadge::RedDotOptik
    } else if haystack_lower.contains("sony")
        || haystack_lower.contains("ilce-")
        || haystack_lower.contains("ilme-")
        || haystack_lower.contains("zv-")
        || haystack_lower.contains("dsc-")
    {
        ParodyBadge::AmberAlpha
    } else if haystack_lower.contains("canon") || haystack_lower.contains("eos ") {
        ParodyBadge::CanonRedRing
    } else if haystack_lower.contains("panasonic")
        || haystack_lower.contains("lumix")
        || haystack_lower.contains("dc-s")
        || haystack_lower.contains("dc-g")
        || haystack_lower.contains("dmc-")
    {
        ParodyBadge::LumixSteel
    } else if haystack_lower.contains("nikon") {
        ParodyBadge::NikonPrism
    } else if haystack_lower.contains("fuji") {
        ParodyBadge::FujiFilm
    } else if haystack_lower.contains("ricoh")
        || haystack_lower.contains("pentax")
        || haystack_lower.contains("olympus")
        || haystack_lower.contains("om digital")
        || haystack_lower.contains("om system")
        || haystack_lower.contains("sigma")
    {
        ParodyBadge::CompactFinder
    } else if haystack_lower.contains("dji") {
        ParodyBadge::DjiAero
    } else if haystack_lower.contains("insta360") {
        ParodyBadge::InstaSphere
    } else if haystack_lower.contains("gopro") {
        ParodyBadge::ActionGrid
    } else if haystack_lower.contains("apple") || haystack_lower.contains("iphone") {
        ParodyBadge::CupertinoOptic
    } else if haystack_lower.contains("huawei") {
        ParodyBadge::HuaweiXmage
    } else if haystack_lower.contains("vivo")
        || haystack_lower.contains("oppo")
        || haystack_lower.contains("oneplus")
    {
        ParodyBadge::BlueOptic
    } else {
        ParodyBadge::LuminaDual
    }
}

pub fn logos_dir() -> PathBuf {
    platform::config_dir().join("watermark_logos")
}

/// 将用户选择的商标图片校验并托管拷贝到配置目录 `watermark_logos/` 下（统一保存为透明 PNG）。
pub fn import_logo_file(source: &Path, stem_hint: &str) -> Result<PathBuf, String> {
    let img = decode_image(source)?;
    let rgba = img.to_rgba8();
    // 限制最大边长 512px，足够高分渲染且节省磁盘与加载开销
    let max_dim = rgba.width().max(rgba.height());
    let final_rgba = if max_dim > 512 {
        let scale = 512.0 / max_dim as f32;
        let w = (rgba.width() as f32 * scale).round().max(1.0) as u32;
        let h = (rgba.height() as f32 * scale).round().max(1.0) as u32;
        image::imageops::resize(&rgba, w, h, FilterType::Lanczos3)
    } else {
        rgba
    };

    let dir = logos_dir();
    fs::create_dir_all(&dir).map_err(|e| format!("无法创建商标目录：{e}"))?;
    let clean_stem: String = stem_hint
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c.to_ascii_lowercase()
            } else {
                '_'
            }
        })
        .collect();
    let stem = if clean_stem.trim_matches('_').is_empty() {
        "custom_logo".to_string()
    } else {
        clean_stem.trim_matches('_').to_string()
    };
    let mut dest = dir.join(format!("{stem}.png"));
    let mut n = 1u32;
    while dest.exists() {
        dest = dir.join(format!("{stem}_{n}.png"));
        n += 1;
    }
    DynamicImage::ImageRgba8(final_rgba)
        .save_with_format(&dest, ImageFormat::Png)
        .map_err(|e| format!("保存商标图片失败：{e}"))?;
    Ok(dest)
}

pub fn default_frame_output_path(
    source: &Path,
    folder: &str,
    as_png: bool,
) -> Result<PathBuf, String> {
    let folder = watermark::validate_folder_name(folder)?;
    let parent = source.parent().unwrap_or_else(|| Path::new("."));
    let out_dir = parent.join(folder);
    let stem = source
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "photo".to_string());
    let ext = if as_png { "png" } else { "jpg" };
    let mut candidate = out_dir.join(format!("{stem}.framed.{ext}"));
    let mut suffix = 1u32;
    while candidate.exists() {
        candidate = out_dir.join(format!("{stem}.framed-{suffix}.{ext}"));
        suffix += 1;
    }
    Ok(candidate)
}

fn reserve_frame_output_path(source: &Path, folder: &str, as_png: bool) -> Result<PathBuf, String> {
    let _guard = FRAME_OUT_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let folder = watermark::validate_folder_name(folder)?;
    let parent = source.parent().unwrap_or_else(|| Path::new("."));
    let out_dir = parent.join(folder);
    fs::create_dir_all(&out_dir).map_err(|e| format!("无法创建输出目录：{e}"))?;
    let stem = source
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "photo".to_string());
    let ext = if as_png { "png" } else { "jpg" };
    let mut candidate = out_dir.join(format!("{stem}.framed.{ext}"));
    let mut suffix = 1u32;
    loop {
        match fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&candidate)
        {
            Ok(_) => return Ok(candidate),
            Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => {
                candidate = out_dir.join(format!("{stem}.framed-{suffix}.{ext}"));
                suffix += 1;
                if suffix > 10_000 {
                    return Err("同名输出文件过多，已中止".to_string());
                }
            }
            Err(err) => return Err(format!("无法创建输出文件：{err}")),
        }
    }
}

/// 预览专用：先按最大边长缩放原图，再渲染完整画框效果（几十毫秒出预览）。
pub fn render_preview(
    source: &Path,
    meta: &FrameMetadata,
    options: &FrameRenderOptions,
    max_preview_edge: u32,
) -> Result<RgbaImage, String> {
    let orientation = crate::exif_io::read_image_info(source).0.orientation;
    let img = apply_orientation(decode_image(source)?, orientation);
    let (w, h) = (img.width(), img.height());
    let scaled = if w.max(h) > max_preview_edge {
        let ratio = max_preview_edge as f32 / w.max(h) as f32;
        let nw = (w as f32 * ratio).round().max(1.0) as u32;
        let nh = (h as f32 * ratio).round().max(1.0) as u32;
        img.resize_exact(nw, nh, FilterType::Triangle).to_rgba8()
    } else {
        img.to_rgba8()
    };
    Ok(render_frame_image(&scaled, meta, options))
}

/// 完整导出：按所选分辨率渲染 EXIF 画框，并可选同步嵌入 v2 明暗双水印（无损 PNG LSB 或轻量 JPEG 视觉指纹）。
pub fn export_framed(
    source: &Path,
    folder: &str,
    meta: &FrameMetadata,
    options: &FrameRenderOptions,
) -> Result<FrameExportOutcome, String> {
    let embed_text = options.embed_invisible_text.trim();
    let wants_invisible = !embed_text.is_empty();
    let as_png = wants_invisible && options.dual_format == DualWatermarkFormat::LosslessPng;
    let output = reserve_frame_output_path(source, folder, as_png)?;
    let res = export_framed_to_reserved(
        source,
        &output,
        meta,
        options,
        embed_text,
        wants_invisible,
        as_png,
    );
    if res.is_err() {
        let _ = fs::remove_file(&output);
    }
    res
}

fn export_framed_to_reserved(
    source: &Path,
    output: &Path,
    meta: &FrameMetadata,
    options: &FrameRenderOptions,
    embed_text: &str,
    wants_invisible: bool,
    as_png: bool,
) -> Result<FrameExportOutcome, String> {
    let orientation = crate::exif_io::read_image_info(source).0.orientation;
    let (raw_img, icc) = decode_image_with_icc(source)?;
    let decoded = apply_orientation(raw_img, orientation);
    let img = match options.output_resolution.max_edge() {
        Some(limit) if decoded.width().max(decoded.height()) > limit => {
            let ratio = limit as f32 / decoded.width().max(decoded.height()) as f32;
            let nw = (decoded.width() as f32 * ratio).round().max(1.0) as u32;
            let nh = (decoded.height() as f32 * ratio).round().max(1.0) as u32;
            decoded
                .resize_exact(nw, nh, FilterType::Lanczos3)
                .to_rgba8()
        }
        _ => decoded.to_rgba8(),
    };
    let framed = render_frame_image(&img, meta, options);
    let (fw, fh) = framed.dimensions();

    if as_png {
        let outcome = watermark::embed_rgba_to_file_with_icc(
            framed,
            source,
            output,
            embed_text,
            &options.embed_invisible_passphrase,
            options.embed_robust,
            icc.as_deref(),
        )?;
        Ok(FrameExportOutcome {
            path: outcome.path,
            invisible_record: Some(outcome.record),
        })
    } else {
        let seq = FRAME_TMP_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let tmp = output.with_extension(format!("tmp-{}-{seq}", std::process::id()));
        let res = (|| -> Result<(), String> {
            use image::ImageEncoder;
            let mut file = File::create(&tmp).map_err(|e| format!("无法创建输出文件：{e}"))?;
            let mut rgb = Vec::with_capacity((fw as usize) * (fh as usize) * 3);
            for px in framed.pixels() {
                rgb.push(px[0]);
                rgb.push(px[1]);
                rgb.push(px[2]);
            }
            let mut encoder = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut file, 92);
            if let Some(profile) = icc {
                let _ = encoder.set_icc_profile(profile);
            }
            encoder
                .write_image(&rgb, fw, fh, ExtendedColorType::Rgb8)
                .map_err(|e| format!("写入 JPEG 失败：{e}"))?;
            file.sync_all().map_err(|e| format!("同步文件失败：{e}"))?;
            drop(file);
            fs::rename(&tmp, output).map_err(|e| format!("保存文件失败：{e}"))
        })();
        if let Err(err) = res {
            let _ = fs::remove_file(&tmp);
            return Err(err);
        }
        copy_exif_orientation_reset(source, output, fw, fh);
        let invisible_record = if wants_invisible {
            Some(watermark::register_visual_fingerprint_for_rgba(
                &framed,
                output,
                embed_text,
                &options.embed_invisible_passphrase,
                options.embed_robust,
            )?)
        } else {
            None
        };
        Ok(FrameExportOutcome {
            path: output.to_path_buf(),
            invisible_record,
        })
    }
}

pub fn render_frame_image(
    photo: &RgbaImage,
    meta: &FrameMetadata,
    options: &FrameRenderOptions,
) -> RgbaImage {
    let (pw, ph) = photo.dimensions();
    let short_side = pw.min(ph).max(240) as f32;
    let (brand_make, brand_model) = if meta.has_camera_exif {
        (meta.make.as_str(), meta.model.as_str())
    } else {
        ("", "")
    };
    let resolved_logo = resolve_logo(&options.logo, brand_make, brand_model);

    let title_text = if meta.model.trim().is_empty() {
        "Lumina EXIF".to_string()
    } else {
        meta.model.trim().to_string()
    };
    let subtitle_text = if !options.custom_tagline.trim().is_empty() {
        options.custom_tagline.trim().to_string()
    } else if options.show_lens && !meta.lens.trim().is_empty() {
        meta.lens.trim().to_string()
    } else {
        String::new()
    };
    let params_text = if meta.params_line.trim().is_empty() {
        format!("{pw} × {ph}")
    } else {
        meta.params_line.clone()
    };
    let date_text = if options.show_date {
        meta.date_line.clone()
    } else {
        String::new()
    };

    match options.style {
        FrameStyle::ClassicWhite | FrameStyle::DarkroomGold => {
            let is_dark = options.style == FrameStyle::DarkroomGold;
            let bar_h = (short_side * 0.145).round().clamp(52.0, 560.0) as u32;
            let border = (short_side * 0.012).round().clamp(0.0, 48.0) as u32;
            let out_w = pw + border * 2;
            let out_h = ph + border + bar_h;
            let bg = if is_dark {
                Rgba([18, 21, 30, 255])
            } else {
                Rgba([252, 252, 253, 255])
            };
            let fg_primary = if is_dark {
                Rgba([242, 244, 248, 255])
            } else {
                Rgba([22, 24, 30, 255])
            };
            let fg_secondary = if is_dark {
                Rgba([154, 164, 184, 255])
            } else {
                Rgba([116, 122, 134, 255])
            };
            let divider_color = if is_dark {
                Rgba([76, 86, 108, 220])
            } else {
                Rgba([206, 210, 218, 255])
            };

            let mut canvas = RgbaImage::from_pixel(out_w, out_h, bg);
            image::imageops::replace(&mut canvas, photo, border as i64, border as i64);

            draw_footer_bar(
                &mut canvas,
                border,
                border + ph,
                pw,
                bar_h,
                FooterPalette {
                    primary: fg_primary,
                    secondary: fg_secondary,
                    divider: divider_color,
                    dark_bg: is_dark,
                },
                &title_text,
                &subtitle_text,
                &params_text,
                &date_text,
                &resolved_logo,
            );
            canvas
        }
        FrameStyle::BlurCard => {
            let pad_x = (short_side * 0.075).round().clamp(24.0, 320.0) as u32;
            let pad_top = (short_side * 0.068).round().clamp(22.0, 280.0) as u32;
            let bar_h = (short_side * 0.145).round().clamp(52.0, 520.0) as u32;
            let out_w = pw + pad_x * 2;
            let out_h = ph + pad_top + bar_h + (pad_top / 2);

            // 快速高质量模糊铺底：先缩放到低分再高斯模糊并平滑放大
            let tiny_w = (out_w / 10).clamp(64, 180);
            let tiny_h = (out_h / 10).clamp(64, 180);
            let tiny = image::imageops::resize(photo, tiny_w, tiny_h, FilterType::Triangle);
            let blurred_tiny = image::imageops::blur(&tiny, 4.5);
            let mut canvas =
                image::imageops::resize(&blurred_tiny, out_w, out_h, FilterType::Triangle);
            // 柔和暗化压底，确保白色参数文字高对比可读
            for px in canvas.pixels_mut() {
                px[0] = (px[0] as f32 * 0.48 + 8.0) as u8;
                px[1] = (px[1] as f32 * 0.48 + 10.0) as u8;
                px[2] = (px[2] as f32 * 0.50 + 14.0) as u8;
                px[3] = 255;
            }

            let radius = (short_side * 0.022).round().clamp(8.0, 72.0);
            draw_drop_shadow(&mut canvas, pad_x, pad_top, pw, ph, radius);
            blit_rounded_image(&mut canvas, photo, pad_x, pad_top, radius);

            draw_footer_bar(
                &mut canvas,
                pad_x,
                pad_top + ph + (pad_top / 5),
                pw,
                bar_h,
                FooterPalette {
                    primary: Rgba([248, 250, 255, 255]),
                    secondary: Rgba([202, 210, 224, 235]),
                    divider: Rgba([255, 255, 255, 110]),
                    dark_bg: true,
                },
                &title_text,
                &subtitle_text,
                &params_text,
                &date_text,
                &resolved_logo,
            );
            canvas
        }
        FrameStyle::PolaroidFilm => {
            let side = (short_side * 0.055).round().clamp(18.0, 220.0) as u32;
            let bar_h = (short_side * 0.19).round().clamp(68.0, 680.0) as u32;
            let out_w = pw + side * 2;
            let out_h = ph + side + bar_h;
            let bg = Rgba([251, 250, 247, 255]);
            let mut canvas = RgbaImage::from_pixel(out_w, out_h, bg);
            image::imageops::replace(&mut canvas, photo, side as i64, side as i64);

            // 居中极简拍立得排版
            let center_x = out_w as f32 * 0.5;
            let bar_top = (side + ph) as f32;
            let logo_size = (bar_h as f32 * 0.28).clamp(18.0, 140.0) as u32;
            let mut cursor_y = bar_top + bar_h as f32 * 0.16;

            if !matches!(resolved_logo, ResolvedLogo::None) {
                draw_resolved_logo_centered(
                    &mut canvas,
                    &resolved_logo,
                    center_x,
                    cursor_y as i32,
                    logo_size,
                    false,
                );
                cursor_y += logo_size as f32 + bar_h as f32 * 0.09;
            } else {
                cursor_y += bar_h as f32 * 0.06;
            }

            let max_text_w = (out_w as f32 - side as f32 * 2.0).max(40.0);
            let title_px = (bar_h as f32 * 0.18).clamp(13.0, 110.0);
            let sub_px = (bar_h as f32 * 0.125).clamp(10.0, 76.0);
            let line1 = if subtitle_text.is_empty() {
                title_text
            } else {
                format!("{title_text}  ·  {subtitle_text}")
            };
            let (fit_line1, fit_title_px) = fit_text_to_width(&line1, title_px, max_text_w);
            draw_text_centered(
                &mut canvas,
                &fit_line1,
                center_x,
                cursor_y,
                fit_title_px,
                Rgba([24, 26, 32, 255]),
                true,
            );
            cursor_y += fit_title_px * 1.38;
            let line2 = if date_text.is_empty() {
                params_text
            } else {
                format!("{params_text}   |   {date_text}")
            };
            let (fit_line2, fit_sub_px) = fit_text_to_width(&line2, sub_px, max_text_w);
            draw_text_centered(
                &mut canvas,
                &fit_line2,
                center_x,
                cursor_y,
                fit_sub_px,
                Rgba([112, 116, 126, 255]),
                false,
            );
            canvas
        }
    }
}

struct FooterPalette {
    primary: Rgba<u8>,
    secondary: Rgba<u8>,
    divider: Rgba<u8>,
    dark_bg: bool,
}

#[allow(clippy::too_many_arguments)]
fn draw_footer_bar(
    canvas: &mut RgbaImage,
    x0: u32,
    y0: u32,
    width: u32,
    height: u32,
    pal: FooterPalette,
    title: &str,
    subtitle: &str,
    params: &str,
    date: &str,
    logo: &ResolvedLogo,
) {
    let pad = (width as f32 * 0.032).clamp(14.0, 160.0);
    let title_px = (height as f32 * 0.255).clamp(13.0, 128.0);
    let sub_px = (height as f32 * 0.175).clamp(10.0, 86.0);
    let left_x = x0 as f32 + pad;
    let right_edge = (x0 + width) as f32 - pad;
    let gap = (height as f32 * 0.14).clamp(8.0, 56.0);

    // Measure right column first so left text never collides with divider/logo/params on portraits.
    let params_max_w = (width as f32 * 0.48).max(60.0);
    let (fit_params, fit_params_px) = fit_text_to_width(params, title_px * 0.92, params_max_w);
    let (fit_date, fit_date_px) = fit_text_to_width(date, sub_px, params_max_w);
    let params_w = measure_text_width(&fit_params, fit_params_px);
    let date_w = if fit_date.is_empty() {
        0.0
    } else {
        measure_text_width(&fit_date, fit_date_px)
    };
    let right_col_w = params_w.max(date_w);
    let right_col_x = (right_edge - right_col_w).max(left_x + width as f32 * 0.35);

    // Compute logo slot width accurately (handles wide custom wordmarks up to 2.2 * logo_h).
    let logo_h = (height as f32 * 0.44).round().clamp(20.0, 200.0) as u32;
    let logo_draw_w = resolved_logo_width(logo, logo_h);
    let div_w = (height as f32 * 0.015).round().clamp(1.0, 5.0) as i32;
    let div_x = (right_col_x - gap).round() as i32;
    let logo_right_edge = div_x as f32 - gap;
    let show_logo = !matches!(logo, ResolvedLogo::None)
        && (logo_right_edge - logo_draw_w as f32) > left_x + width as f32 * 0.22;

    let left_limit_x = if show_logo {
        logo_right_edge - logo_draw_w as f32 - gap
    } else {
        right_col_x - gap
    };
    let max_left_w = (left_limit_x - left_x).max(40.0);

    let (fit_title, fit_title_px) = fit_text_to_width(title, title_px, max_left_w);
    let (fit_sub, fit_sub_px) = fit_text_to_width(subtitle, sub_px, max_left_w);

    // 左侧：机身（主行）+ 镜头/自定义签名（副行）
    if fit_sub.is_empty() {
        let ty = y0 as f32 + (height as f32 - fit_title_px) * 0.5;
        draw_text_left(
            canvas,
            &fit_title,
            left_x,
            ty,
            fit_title_px,
            pal.primary,
            true,
        );
    } else {
        let block_h = fit_title_px + fit_sub_px * 1.35;
        let top_y = y0 as f32 + (height as f32 - block_h) * 0.5;
        draw_text_left(
            canvas,
            &fit_title,
            left_x,
            top_y,
            fit_title_px,
            pal.primary,
            true,
        );
        draw_text_left(
            canvas,
            &fit_sub,
            left_x,
            top_y + fit_title_px * 1.24,
            fit_sub_px,
            pal.secondary,
            false,
        );
    }

    // 右侧：参数（主行）+ 拍摄时间（副行）
    if fit_date.is_empty() {
        let py = y0 as f32 + (height as f32 - fit_params_px) * 0.5;
        draw_text_left(
            canvas,
            &fit_params,
            right_col_x,
            py,
            fit_params_px,
            pal.primary,
            true,
        );
    } else {
        let block_h = fit_params_px + fit_date_px * 1.35;
        let top_y = y0 as f32 + (height as f32 - block_h) * 0.5;
        draw_text_left(
            canvas,
            &fit_params,
            right_col_x,
            top_y,
            fit_params_px,
            pal.primary,
            true,
        );
        draw_text_left(
            canvas,
            &fit_date,
            right_col_x,
            top_y + fit_params_px * 1.18,
            fit_date_px,
            pal.secondary,
            false,
        );
    }

    // 商标徽章 + 竖直分割线（紧贴右侧参数列左侧）
    if !matches!(logo, ResolvedLogo::None) && show_logo {
        let div_h = (height as f32 * 0.42).round() as i32;
        let div_y0 = y0 as i32 + (height as i32 - div_h) / 2;
        fill_rect(canvas, div_x, div_y0, div_w, div_h, pal.divider);

        let logo_x = (logo_right_edge - logo_h as f32).round() as i32;
        let logo_y = y0 as i32 + (height as i32 - logo_h as i32) / 2;
        draw_resolved_logo(canvas, logo, logo_x, logo_y, logo_h, pal.dark_bg);
    }
}

fn fit_text_to_width(text: &str, base_px: f32, max_width: f32) -> (String, f32) {
    if text.is_empty() || max_width <= 0.0 {
        return (String::new(), base_px);
    }
    let w = measure_text_width(text, base_px);
    if w <= max_width {
        return (text.to_string(), base_px);
    }
    let min_px = (base_px * 0.72).max(10.0);
    let scaled_px = (base_px * (max_width / w)).max(min_px);
    if measure_text_width(text, scaled_px) <= max_width {
        return (text.to_string(), scaled_px);
    }
    let mut chars: Vec<char> = text.chars().collect();
    while !chars.is_empty() {
        chars.pop();
        let candidate = format!("{}…", chars.iter().collect::<String>().trim_end());
        if measure_text_width(&candidate, scaled_px) <= max_width {
            return (candidate, scaled_px);
        }
    }
    ("…".to_string(), scaled_px)
}

fn resolved_logo_width(logo: &ResolvedLogo, size: u32) -> u32 {
    match logo {
        ResolvedLogo::None => 0,
        ResolvedLogo::Parody(_) => size,
        ResolvedLogo::CustomImage(path) => {
            if let Ok((sw, sh)) = image::image_dimensions(path)
                && sw > 0
                && sh > 0
            {
                let max_w = (size as f32 * 2.2) as u32;
                let scale = (size as f32 / sh as f32).min(max_w as f32 / sw as f32);
                (sw as f32 * scale).round().max(1.0) as u32
            } else {
                size
            }
        }
    }
}

fn draw_resolved_logo_centered(
    canvas: &mut RgbaImage,
    logo: &ResolvedLogo,
    center_x: f32,
    y0: i32,
    size: u32,
    dark_bg: bool,
) {
    match logo {
        ResolvedLogo::None => {}
        ResolvedLogo::CustomImage(path) => {
            if let Ok(img) = decode_image(path) {
                let src = img.to_rgba8();
                let (sw, sh) = src.dimensions();
                if sw > 0 && sh > 0 {
                    let max_w = (size as f32 * 2.2) as u32;
                    let scale = (size as f32 / sh as f32).min(max_w as f32 / sw as f32);
                    let dw = (sw as f32 * scale).round().max(1.0) as u32;
                    let dh = (sh as f32 * scale).round().max(1.0) as u32;
                    let resized = image::imageops::resize(&src, dw, dh, FilterType::Lanczos3);
                    let draw_x = (center_x - dw as f32 * 0.5).round() as i32;
                    let draw_y = y0 + (size as i32 - dh as i32) / 2;
                    blit_alpha(canvas, &resized, draw_x, draw_y);
                }
            }
        }
        ResolvedLogo::Parody(badge) => {
            let emblem = render_parody_badge(*badge, size, dark_bg);
            let draw_x = (center_x - size as f32 * 0.5).round() as i32;
            blit_alpha(canvas, &emblem, draw_x, y0);
        }
    }
}

fn draw_resolved_logo(
    canvas: &mut RgbaImage,
    logo: &ResolvedLogo,
    x0: i32,
    y0: i32,
    size: u32,
    dark_bg: bool,
) {
    match logo {
        ResolvedLogo::None => {}
        ResolvedLogo::CustomImage(path) => {
            if let Ok(img) = decode_image(path) {
                let src = img.to_rgba8();
                let (sw, sh) = src.dimensions();
                if sw > 0 && sh > 0 {
                    // 保持宽高比，高度对齐 size（若特别宽则限宽至 2.2 * size）
                    let max_w = (size as f32 * 2.2) as u32;
                    let scale = (size as f32 / sh as f32).min(max_w as f32 / sw as f32);
                    let dw = (sw as f32 * scale).round().max(1.0) as u32;
                    let dh = (sh as f32 * scale).round().max(1.0) as u32;
                    let resized = image::imageops::resize(&src, dw, dh, FilterType::Lanczos3);
                    // 右对齐至 (x0 + size) 槽位，保证离分割线距离恒定
                    let draw_x = x0 + size as i32 - dw as i32;
                    let draw_y = y0 + (size as i32 - dh as i32) / 2;
                    blit_alpha(canvas, &resized, draw_x, draw_y);
                }
            }
        }
        ResolvedLogo::Parody(badge) => {
            let emblem = render_parody_badge(*badge, size, dark_bg);
            blit_alpha(canvas, &emblem, x0, y0);
        }
    }
}

/// 纯 Rust 抗锯齿 SDF 绘制原创游戏风致敬徽章（不抄袭任何注册商标字形或轮廓）。
fn render_parody_badge(badge: ParodyBadge, size: u32, dark_bg: bool) -> RgbaImage {
    let s = size.max(20);
    let mut img = RgbaImage::from_pixel(s, s, Rgba([0, 0, 0, 0]));
    let cx = s as f32 * 0.5;
    let cy = s as f32 * 0.5;
    let r = s as f32 * 0.45;
    // 像素抗锯齿宽度（小尺寸下保持清晰不糊）
    let aa = (1.15f32).min(r * 0.08);
    // 预采样 α 曲线折线点（归一化到 [-1, 1] 坐标系），保证索尼 α 徽章顺滑优雅、绝不出现斜杠 Ø 观感
    let alpha_pts: [(f32, f32); 25] = [
        (0.56, -0.46),
        (0.42, -0.24),
        (0.28, -0.02),
        (0.14, 0.20),
        (-0.02, 0.36),
        (-0.20, 0.44),
        (-0.38, 0.41),
        (-0.52, 0.29),
        (-0.59, 0.11),
        (-0.60, -0.08),
        (-0.54, -0.26),
        (-0.42, -0.39),
        (-0.24, -0.44),
        (-0.05, -0.39),
        (0.11, -0.25),
        (0.23, -0.06),
        (0.32, 0.14),
        (0.40, 0.32),
        (0.49, 0.42),
        (0.58, 0.43),
        (0.64, 0.37),
        (0.66, 0.31),
        (0.66, 0.31),
        (0.66, 0.31),
        (0.66, 0.31),
    ];

    for y in 0..s {
        for x in 0..s {
            let dx = x as f32 + 0.5 - cx;
            let dy = y as f32 + 0.5 - cy;
            let nx = dx / r;
            let ny = dy / r;
            let dist = (dx * dx + dy * dy).sqrt();
            let px = match badge {
                ParodyBadge::RedDotOptik => {
                    // 深红圆底 + 极简白光圈环 + 中心光学亮核（红点光学致敬）
                    let outer = smoothstep(r + aa, r - aa, dist);
                    if outer <= 0.0 {
                        Rgba([0, 0, 0, 0])
                    } else {
                        let ring = smoothstep(r * 0.68, r * 0.60, dist)
                            * smoothstep(r * 0.44, r * 0.52, dist);
                        let dot = smoothstep(r * 0.24, r * 0.16, dist);
                        let top_glint = smoothstep(r * 0.88, r * 0.78, dist)
                            * smoothstep(r * 0.68, r * 0.78, dist)
                            * smoothstep(-0.15, -0.55, ny)
                            * 0.22;
                        let white_mix = (ring + dot + top_glint).clamp(0.0, 1.0);
                        let base = [214.0, 32.0, 44.0];
                        let col = lerp_rgb(base, [252.0, 250.0, 250.0], white_mix);
                        Rgba([
                            col[0] as u8,
                            col[1] as u8,
                            col[2] as u8,
                            (outer * 255.0) as u8,
                        ])
                    }
                }
                ParodyBadge::AmberAlpha => {
                    // 暖橙金圆角方章 + 纯 SDF 丝滑白色 α 曲线（一眼索尼 α，彻底告别 Ø/🚫 观感）
                    let box_d = rounded_box_sdf(dx, dy, r * 0.92, r * 0.92, r * 0.26);
                    let alpha = smoothstep(aa, -aa, box_d);
                    if alpha <= 0.0 {
                        Rgba([0, 0, 0, 0])
                    } else {
                        let d_curve = polyline_sdf(nx, ny, &alpha_pts[..22]) * r;
                        let stroke_half = (r * 0.115).max(1.3);
                        let fg =
                            smoothstep(stroke_half + aa * 0.8, stroke_half - aa * 0.8, d_curve);
                        // 微妙纵向暖橙渐变
                        let grad = ((ny + 1.0) * 0.5).clamp(0.0, 1.0);
                        let bg = lerp_rgb([238.0, 128.0, 34.0], [214.0, 92.0, 24.0], grad);
                        let ink = [255.0, 252.0, 248.0];
                        let col = lerp_rgb(bg, ink, fg);
                        Rgba([
                            col[0] as u8,
                            col[1] as u8,
                            col[2] as u8,
                            (alpha * 255.0) as u8,
                        ])
                    }
                }
                ParodyBadge::CanonRedRing => {
                    // 绯红光学红圈 C 标（大开口锐利 C 环 + 开口内侧银白/绯红折光尖点，无靶心圆点）
                    let outer = smoothstep(r + aa, r - aa, dist);
                    let inner = smoothstep(r * 0.50 - aa, r * 0.50 + aa, dist);
                    let angle = dy.atan2(dx); // [-pi, pi], 右侧为 0
                    let open_gap = smoothstep(0.42, 0.58, angle.abs());
                    let ring_a = outer * inner * open_gap;
                    // 右侧开口处放一枚纤细水平镜头卡口对位小红点（仅占开口中心偏内）
                    let notch_d = ((dx - r * 0.58).powi(2) + dy.powi(2)).sqrt();
                    let notch_a = smoothstep(r * 0.16 + aa * 0.7, r * 0.16 - aa * 0.7, notch_d);
                    let a = (ring_a + notch_a).clamp(0.0, 1.0);
                    if a <= 0.0 {
                        Rgba([0, 0, 0, 0])
                    } else {
                        let col = if notch_a > ring_a && dark_bg {
                            [248.0, 96.0, 98.0]
                        } else {
                            [208.0, 32.0, 44.0]
                        };
                        Rgba([col[0] as u8, col[1] as u8, col[2] as u8, (a * 255.0) as u8])
                    }
                }
                ParodyBadge::LumixSteel => {
                    // 松下/LUMIX 专属：曜黑钢蓝圆角方章 + 干练亮白几何 L + 右上红点（L-Mount 基因）
                    let box_d = rounded_box_sdf(dx, dy, r * 0.92, r * 0.92, r * 0.24);
                    let alpha = smoothstep(aa, -aa, box_d);
                    if alpha <= 0.0 {
                        Rgba([0, 0, 0, 0])
                    } else {
                        let grad = ((ny + 1.0) * 0.5).clamp(0.0, 1.0);
                        let mut col = lerp_rgb([34.0, 44.0, 62.0], [18.0, 24.0, 36.0], grad);
                        // 细银边框，暗底/亮底皆清晰
                        let border = smoothstep(-r * 0.11, -r * 0.02, box_d)
                            * if dark_bg { 0.42 } else { 0.16 };
                        col = lerp_rgb(col, [186.0, 206.0, 232.0], border);

                        // 几何 L：竖笔 + 底横笔
                        let d_vert = segment_sdf(nx, ny, -0.26, -0.44, -0.26, 0.42) * r;
                        let d_horiz = segment_sdf(nx, ny, -0.26, 0.42, 0.34, 0.42) * r;
                        let d_l = d_vert.min(d_horiz);
                        let sw = (r * 0.135).max(1.4);
                        let l_mask = smoothstep(sw + aa * 0.7, sw - aa * 0.7, d_l);
                        col = lerp_rgb(col, [246.0, 250.0, 255.0], l_mask);

                        // 右上精致绯红定位点（象征 L 卡口 / 红标）
                        let dot_d = ((nx - 0.32).powi(2) + (ny + 0.30).powi(2)).sqrt() * r;
                        let dot_m = smoothstep(r * 0.145 + aa * 0.7, r * 0.145 - aa * 0.7, dot_d);
                        col = lerp_rgb(col, [230.0, 52.0, 64.0], dot_m);

                        Rgba([
                            col[0] as u8,
                            col[1] as u8,
                            col[2] as u8,
                            (alpha * 255.0) as u8,
                        ])
                    }
                }
                ParodyBadge::NikonPrism => {
                    // 尼康专属：经典明黄圆角方章 + 锐利炭黑几何 N + 右下光束斜切纹
                    let box_d = rounded_box_sdf(dx, dy, r * 0.92, r * 0.92, r * 0.22);
                    let alpha = smoothstep(aa, -aa, box_d);
                    if alpha <= 0.0 {
                        Rgba([0, 0, 0, 0])
                    } else {
                        let mut col = [244.0, 198.0, 28.0];
                        // 右下微妙浅金斜光带
                        let sheen = smoothstep(0.18, 0.04, (nx + ny - 0.65).abs()) * 0.35;
                        col = lerp_rgb(col, [255.0, 232.0, 118.0], sheen);

                        // 居中炭黑几何 N
                        let d_left = segment_sdf(nx, ny, -0.34, 0.40, -0.34, -0.40) * r;
                        let d_diag = segment_sdf(nx, ny, -0.34, -0.40, 0.34, 0.40) * r;
                        let d_right = segment_sdf(nx, ny, 0.34, 0.40, 0.34, -0.40) * r;
                        let d_n = d_left.min(d_diag).min(d_right);
                        let sw = (r * 0.12).max(1.3);
                        let n_mask = smoothstep(sw + aa * 0.7, sw - aa * 0.7, d_n);
                        col = lerp_rgb(col, [20.0, 22.0, 28.0], n_mask);

                        Rgba([
                            col[0] as u8,
                            col[1] as u8,
                            col[2] as u8,
                            (alpha * 255.0) as u8,
                        ])
                    }
                }
                ParodyBadge::FujiFilm => {
                    // 富士专属：经典祖母绿胶片底 + 上下齿孔微刻 + 居中亮白几何 F
                    let box_d = rounded_box_sdf(dx, dy, r * 0.94, r * 0.84, r * 0.20);
                    let alpha = smoothstep(aa, -aa, box_d);
                    if alpha <= 0.0 {
                        Rgba([0, 0, 0, 0])
                    } else {
                        let mut col = [22.0, 128.0, 92.0];
                        // 顶部与底部精细齿孔
                        let in_sprocket = ny.abs() > 0.62
                            && ny.abs() < 0.74
                            && (((nx + 1.0).rem_euclid(0.44)) > 0.12)
                            && (((nx + 1.0).rem_euclid(0.44)) < 0.30);
                        if in_sprocket {
                            col = lerp_rgb(col, [232.0, 248.0, 240.0], 0.55);
                        }
                        // 居中亮白 F
                        let d_stem = segment_sdf(nx, ny, -0.22, -0.38, -0.22, 0.40) * r;
                        let d_top = segment_sdf(nx, ny, -0.22, -0.38, 0.30, -0.38) * r;
                        let d_mid = segment_sdf(nx, ny, -0.22, 0.02, 0.20, 0.02) * r;
                        let d_f = d_stem.min(d_top).min(d_mid);
                        let sw = (r * 0.115).max(1.3);
                        let f_mask = smoothstep(sw + aa * 0.7, sw - aa * 0.7, d_f);
                        col = lerp_rgb(col, [252.0, 255.0, 253.0], f_mask);

                        Rgba([
                            col[0] as u8,
                            col[1] as u8,
                            col[2] as u8,
                            (alpha * 255.0) as u8,
                        ])
                    }
                }
                ParodyBadge::HasselFrame => {
                    // 哈苏专属：冷银灰/深曜黑方章 + 极简中画幅几何 H
                    let box_d = rounded_box_sdf(dx, dy, r * 0.90, r * 0.90, r * 0.16);
                    let alpha = smoothstep(aa, -aa, box_d);
                    if alpha <= 0.0 {
                        Rgba([0, 0, 0, 0])
                    } else {
                        let mut col = if dark_bg {
                            [30.0, 34.0, 42.0]
                        } else {
                            [28.0, 31.0, 38.0]
                        };
                        let border = smoothstep(-r * 0.12, -r * 0.02, box_d) * 0.45;
                        col = lerp_rgb(col, [210.0, 216.0, 224.0], border);

                        let d_l = segment_sdf(nx, ny, -0.30, -0.42, -0.30, 0.42) * r;
                        let d_r = segment_sdf(nx, ny, 0.30, -0.42, 0.30, 0.42) * r;
                        let d_bar = segment_sdf(nx, ny, -0.30, 0.0, 0.30, 0.0) * r;
                        let d_h = d_l.min(d_r).min(d_bar);
                        let sw = (r * 0.105).max(1.25);
                        let h_mask = smoothstep(sw + aa * 0.7, sw - aa * 0.7, d_h);
                        col = lerp_rgb(col, [242.0, 245.0, 250.0], h_mask);

                        Rgba([
                            col[0] as u8,
                            col[1] as u8,
                            col[2] as u8,
                            (alpha * 255.0) as u8,
                        ])
                    }
                }
                ParodyBadge::CompactFinder => {
                    // 理光/奥林巴斯/OM/适马：冷铁蓝灰方章 + 四角取景框线 + 中心蓝宝石对焦方点
                    let box_d = rounded_box_sdf(dx, dy, r * 0.92, r * 0.84, r * 0.22);
                    let alpha = smoothstep(aa, -aa, box_d);
                    if alpha <= 0.0 {
                        Rgba([0, 0, 0, 0])
                    } else {
                        let mut col = [42.0, 54.0, 74.0];
                        let border = smoothstep(-r * 0.11, -r * 0.02, box_d)
                            * if dark_bg { 0.38 } else { 0.14 };
                        col = lerp_rgb(col, [160.0, 194.0, 240.0], border);

                        // 四角取景框折角
                        let frame_d = rounded_box_sdf(dx, dy, r * 0.56, r * 0.44, r * 0.06).abs();
                        let sw = (r * 0.065).max(1.0);
                        let in_corner = nx.abs() > 0.22 || ny.abs() > 0.18;
                        let corner_m = if in_corner {
                            smoothstep(sw + aa * 0.6, sw - aa * 0.6, frame_d)
                        } else {
                            0.0
                        };
                        col = lerp_rgb(col, [238.0, 244.0, 252.0], corner_m);

                        let focus_d = rounded_box_sdf(dx, dy, r * 0.16, r * 0.16, r * 0.04);
                        let focus_m = smoothstep(aa * 0.7, -aa * 0.7, focus_d);
                        col = lerp_rgb(col, [110.0, 186.0, 255.0], focus_m);

                        Rgba([
                            col[0] as u8,
                            col[1] as u8,
                            col[2] as u8,
                            (alpha * 255.0) as u8,
                        ])
                    }
                }
                ParodyBadge::DjiAero => {
                    // DJI 专属：冷钛曜黑圆角方章 + 细银边 + 前倾流线斜体 D + 右下冷青状态微灯
                    let box_d = rounded_box_sdf(dx, dy, r * 0.92, r * 0.92, r * 0.24);
                    let alpha = smoothstep(aa, -aa, box_d);
                    if alpha <= 0.0 {
                        Rgba([0, 0, 0, 0])
                    } else {
                        let grad = ((ny + 1.0) * 0.5).clamp(0.0, 1.0);
                        let mut col = lerp_rgb([36.0, 42.0, 52.0], [16.0, 20.0, 28.0], grad);
                        let border = smoothstep(-r * 0.11, -r * 0.02, box_d)
                            * if dark_bg { 0.48 } else { 0.18 };
                        col = lerp_rgb(col, [196.0, 210.0, 228.0], border);

                        // 斜体空气动力 D：左竖斜梁 + 上下横臂 + 右侧流线弧（轻微左移给右下状态灯留出呼吸空间）
                        let sx = nx + ny * 0.17 + 0.05; // 向右略微前倾且整体居中偏左
                        let d_spine = segment_sdf(sx, ny, -0.32, -0.38, -0.32, 0.38);
                        let d_top = segment_sdf(sx, ny, -0.32, -0.38, -0.02, -0.38);
                        let d_bot = segment_sdf(sx, ny, -0.32, 0.38, -0.02, 0.38);
                        let arc_cx = -0.02f32;
                        let arc_r = 0.38f32;
                        let d_arc = if sx >= arc_cx {
                            (((sx - arc_cx).powi(2) + ny.powi(2)).sqrt() - arc_r).abs()
                        } else {
                            let to_top = ((sx - arc_cx).powi(2) + (ny + arc_r).powi(2)).sqrt();
                            let to_bot = ((sx - arc_cx).powi(2) + (ny - arc_r).powi(2)).sqrt();
                            to_top.min(to_bot)
                        };
                        let d_shape = d_spine.min(d_top).min(d_bot).min(d_arc) * r;
                        let sw = (r * 0.122).max(1.3);
                        let d_mask = smoothstep(sw + aa * 0.7, sw - aa * 0.7, d_shape);
                        col = lerp_rgb(col, [246.0, 250.0, 255.0], d_mask);

                        // 右下角航拍冷青微光灯（独立成点，与 D 留出舒适间距）
                        let led_d = ((nx - 0.54).powi(2) + (ny - 0.44).powi(2)).sqrt() * r;
                        let led_glow = smoothstep(r * 0.21, r * 0.05, led_d) * 0.45;
                        col = lerp_rgb(col, [68.0, 214.0, 255.0], led_glow);
                        let led_core =
                            smoothstep(r * 0.095 + aa * 0.5, r * 0.095 - aa * 0.5, led_d);
                        col = lerp_rgb(col, [122.0, 234.0, 255.0], led_core);

                        Rgba([
                            col[0] as u8,
                            col[1] as u8,
                            col[2] as u8,
                            (alpha * 255.0) as u8,
                        ])
                    }
                }
                ParodyBadge::InstaSphere => {
                    // Insta360 专属：纯曜黑圆角方章 + 亮黄细边 + 倾斜 360° 全景经纬光环
                    let box_d = rounded_box_sdf(dx, dy, r * 0.92, r * 0.92, r * 0.26);
                    let alpha = smoothstep(aa, -aa, box_d);
                    if alpha <= 0.0 {
                        Rgba([0, 0, 0, 0])
                    } else {
                        let mut col = [18.0, 20.0, 24.0];
                        let border = smoothstep(-r * 0.10, -r * 0.02, box_d)
                            * if dark_bg { 0.65 } else { 0.28 };
                        col = lerp_rgb(col, [246.0, 198.0, 22.0], border);

                        // 球体主轮廓环
                        let sphere_d = (dist - r * 0.48).abs();
                        let sw = (r * 0.078).max(1.1);
                        let ring_m = smoothstep(sw + aa * 0.7, sw - aa * 0.7, sphere_d);
                        col = lerp_rgb(col, [250.0, 252.0, 255.0], ring_m);

                        // 倾斜 -24° 全景赤道椭圆光带（梯度归一化，保证整圈线宽均匀丝滑）
                        let ang = -0.42f32;
                        let rx = nx * ang.cos() - ny * ang.sin();
                        let ry = nx * ang.sin() + ny * ang.cos();
                        let ea = 0.68f32;
                        let eb = 0.24f32;
                        let f_ell = (rx / ea).powi(2) + (ry / eb).powi(2) - 1.0;
                        let grad_len = ((2.0 * rx / (ea * ea)).powi(2)
                            + (2.0 * ry / (eb * eb)).powi(2))
                        .sqrt()
                        .max(1e-4);
                        let ell_d = (f_ell.abs() / grad_len) * r;
                        let ell_sw = (r * 0.064).max(1.0);
                        let ell_m = smoothstep(ell_sw + aa * 0.6, ell_sw - aa * 0.6, ell_d);
                        col = lerp_rgb(col, [248.0, 202.0, 24.0], ell_m);

                        // 中心高亮镜头点
                        let core_m = smoothstep(r * 0.095 + aa * 0.5, r * 0.095 - aa * 0.5, dist);
                        col = lerp_rgb(col, [248.0, 202.0, 24.0], core_m);

                        Rgba([
                            col[0] as u8,
                            col[1] as u8,
                            col[2] as u8,
                            (alpha * 255.0) as u8,
                        ])
                    }
                }
                ParodyBadge::ActionGrid => {
                    // GoPro 专属：深海炭蓝方章 + 四格蓝阶圆角方块阵
                    let box_d = rounded_box_sdf(dx, dy, r * 0.92, r * 0.92, r * 0.22);
                    let alpha = smoothstep(aa, -aa, box_d);
                    if alpha <= 0.0 {
                        Rgba([0, 0, 0, 0])
                    } else {
                        let mut col = [20.0, 32.0, 48.0];
                        let border = smoothstep(-r * 0.10, -r * 0.02, box_d)
                            * if dark_bg { 0.42 } else { 0.14 };
                        col = lerp_rgb(col, [110.0, 198.0, 250.0], border);

                        // 4 个水平排布（微成 2x2 阵）的经典渐浅蓝阶方块
                        let cells: [(f32, f32, [f32; 3]); 4] = [
                            (-0.28, -0.26, [22.0, 126.0, 214.0]),
                            (0.28, -0.26, [52.0, 178.0, 244.0]),
                            (-0.28, 0.26, [120.0, 218.0, 252.0]),
                            (0.28, 0.26, [244.0, 250.0, 255.0]),
                        ];
                        for &(cx_i, cy_i, tint) in &cells {
                            let cd = rounded_box_sdf(
                                (nx - cx_i) * r,
                                (ny - cy_i) * r,
                                r * 0.22,
                                r * 0.20,
                                r * 0.07,
                            );
                            let cm = smoothstep(aa * 0.7, -aa * 0.7, cd);
                            col = lerp_rgb(col, tint, cm);
                        }

                        Rgba([
                            col[0] as u8,
                            col[1] as u8,
                            col[2] as u8,
                            (alpha * 255.0) as u8,
                        ])
                    }
                }
                ParodyBadge::CupertinoOptic => {
                    // Apple / iPhone 专属：冷钛银灰方章 + 精致品字形三摄镜组
                    let box_d = rounded_box_sdf(dx, dy, r * 0.92, r * 0.92, r * 0.26);
                    let alpha = smoothstep(aa, -aa, box_d);
                    if alpha <= 0.0 {
                        Rgba([0, 0, 0, 0])
                    } else {
                        let grad = ((nx + ny + 2.0) * 0.25).clamp(0.0, 1.0);
                        let mut col = lerp_rgb([214.0, 218.0, 224.0], [164.0, 170.0, 180.0], grad);
                        let border = smoothstep(-r * 0.11, -r * 0.02, box_d)
                            * if dark_bg { 0.35 } else { 0.50 };
                        col = lerp_rgb(col, [86.0, 94.0, 108.0], border);

                        // 品字形三摄镜头中心（略微右移实现光学视觉居中）
                        let lenses: [(f32, f32); 3] = [(-0.27, -0.32), (-0.27, 0.32), (0.31, 0.0)];
                        for &(lx, ly) in &lenses {
                            let ld = ((nx - lx).powi(2) + (ny - ly).powi(2)).sqrt() * r;
                            let outer_m = smoothstep(r * 0.28 + aa * 0.6, r * 0.28 - aa * 0.6, ld);
                            col = lerp_rgb(col, [48.0, 52.0, 62.0], outer_m);
                            let inner_m = smoothstep(r * 0.21 + aa * 0.5, r * 0.21 - aa * 0.5, ld);
                            col = lerp_rgb(col, [16.0, 20.0, 30.0], inner_m);
                            let glint_d = ((nx - (lx - 0.06)).powi(2) + (ny - (ly - 0.06)).powi(2))
                                .sqrt()
                                * r;
                            let glint_m = smoothstep(r * 0.085, r * 0.01, glint_d) * 0.85;
                            col = lerp_rgb(col, [104.0, 162.0, 240.0], glint_m);
                        }

                        Rgba([
                            col[0] as u8,
                            col[1] as u8,
                            col[2] as u8,
                            (alpha * 255.0) as u8,
                        ])
                    }
                }
                ParodyBadge::HuaweiXmage => {
                    // HUAWEI 专属：典雅暗曜黑金方章 + 暖金绯红交叉几何 X 切芒
                    let box_d = rounded_box_sdf(dx, dy, r * 0.92, r * 0.92, r * 0.24);
                    let alpha = smoothstep(aa, -aa, box_d);
                    if alpha <= 0.0 {
                        Rgba([0, 0, 0, 0])
                    } else {
                        let grad = ((ny + 1.0) * 0.5).clamp(0.0, 1.0);
                        let mut col = lerp_rgb([28.0, 24.0, 28.0], [16.0, 14.0, 18.0], grad);
                        let border = smoothstep(-r * 0.11, -r * 0.02, box_d)
                            * if dark_bg { 0.52 } else { 0.22 };
                        col = lerp_rgb(col, [216.0, 174.0, 96.0], border);

                        let d_a = segment_sdf(nx, ny, -0.40, -0.42, 0.40, 0.42) * r;
                        let d_b = segment_sdf(nx, ny, 0.40, -0.42, -0.40, 0.42) * r;
                        let sw = (r * 0.105).max(1.25);
                        let m_a = smoothstep(sw + aa * 0.7, sw - aa * 0.7, d_a);
                        let m_b = smoothstep(sw + aa * 0.7, sw - aa * 0.7, d_b);
                        col = lerp_rgb(col, [224.0, 56.0, 66.0], m_a);
                        col = lerp_rgb(col, [238.0, 190.0, 98.0], m_b);

                        // 交叉核心亮白光芒点
                        let core = smoothstep(r * 0.16, r * 0.02, dist) * 0.75;
                        col = lerp_rgb(col, [255.0, 248.0, 232.0], core);

                        Rgba([
                            col[0] as u8,
                            col[1] as u8,
                            col[2] as u8,
                            (alpha * 255.0) as u8,
                        ])
                    }
                }
                ParodyBadge::BlueOptic => {
                    // vivo / OPPO / OnePlus 专属：皇家宝蓝方章 + 精致亮白棱镜 V 折射光路
                    let box_d = rounded_box_sdf(dx, dy, r * 0.92, r * 0.92, r * 0.26);
                    let alpha = smoothstep(aa, -aa, box_d);
                    if alpha <= 0.0 {
                        Rgba([0, 0, 0, 0])
                    } else {
                        let grad = ((ny + 1.0) * 0.5).clamp(0.0, 1.0);
                        let mut col = lerp_rgb([42.0, 108.0, 242.0], [20.0, 68.0, 196.0], grad);
                        let border = smoothstep(-r * 0.10, -r * 0.02, box_d)
                            * if dark_bg { 0.42 } else { 0.14 };
                        col = lerp_rgb(col, [160.0, 206.0, 255.0], border);

                        let d_l = segment_sdf(nx, ny, -0.40, -0.38, 0.0, 0.44) * r;
                        let d_r = segment_sdf(nx, ny, 0.40, -0.38, 0.0, 0.44) * r;
                        let d_v = d_l.min(d_r);
                        let sw = (r * 0.13).max(1.3);
                        let v_mask = smoothstep(sw + aa * 0.7, sw - aa * 0.7, d_v);
                        col = lerp_rgb(col, [248.0, 252.0, 255.0], v_mask);

                        // 底部尖角微弱冰青棱镜折光点缀
                        let tip_d = (nx.powi(2) + (ny - 0.44).powi(2)).sqrt() * r;
                        let tip_glow = smoothstep(r * 0.24, r * 0.06, tip_d) * 0.35;
                        col = lerp_rgb(col, [120.0, 224.0, 255.0], tip_glow);

                        Rgba([
                            col[0] as u8,
                            col[1] as u8,
                            col[2] as u8,
                            (alpha * 255.0) as u8,
                        ])
                    }
                }
                ParodyBadge::LuminaDual => {
                    // 白露双瞳几何光圈：深靛圆角底 + 细银边 + 冰蓝外环 + 暖珀中心瞳
                    let box_d = rounded_box_sdf(dx, dy, r * 0.92, r * 0.92, r * 0.28);
                    let alpha = smoothstep(aa, -aa, box_d);
                    if alpha <= 0.0 {
                        Rgba([0, 0, 0, 0])
                    } else {
                        let ring = smoothstep(r * 0.66, r * 0.58, dist)
                            * smoothstep(r * 0.40, r * 0.48, dist);
                        let pupil = smoothstep(r * 0.28, r * 0.20, dist);
                        let mut col = [22.0f32, 30.0, 46.0];
                        let border = smoothstep(-r * 0.11, -r * 0.02, box_d)
                            * if dark_bg { 0.38 } else { 0.14 };
                        col = lerp_rgb(col, [148.0, 184.0, 242.0], border);
                        col = lerp_rgb(col, [108.0, 168.0, 255.0], ring);
                        col = lerp_rgb(col, [242.0, 184.0, 88.0], pupil);
                        Rgba([
                            col[0] as u8,
                            col[1] as u8,
                            col[2] as u8,
                            (alpha * 255.0) as u8,
                        ])
                    }
                }
            };
            img.put_pixel(x, y, px);
        }
    }
    img
}

fn segment_sdf(px: f32, py: f32, ax: f32, ay: f32, bx: f32, by: f32) -> f32 {
    let pax = px - ax;
    let pay = py - ay;
    let bax = bx - ax;
    let bay = by - ay;
    let denom = bax * bax + bay * bay;
    let h = if denom > 1e-6 {
        ((pax * bax + pay * bay) / denom).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let dx = pax - bax * h;
    let dy = pay - bay * h;
    (dx * dx + dy * dy).sqrt()
}

fn polyline_sdf(px: f32, py: f32, pts: &[(f32, f32)]) -> f32 {
    let mut best = f32::MAX;
    for pair in pts.windows(2) {
        let d = segment_sdf(px, py, pair[0].0, pair[0].1, pair[1].0, pair[1].1);
        if d < best {
            best = d;
        }
    }
    best
}

fn lerp_rgb(a: [f32; 3], b: [f32; 3], t: f32) -> [f32; 3] {
    let t = t.clamp(0.0, 1.0);
    [
        a[0] * (1.0 - t) + b[0] * t,
        a[1] * (1.0 - t) + b[1] * t,
        a[2] * (1.0 - t) + b[2] * t,
    ]
}

fn smoothstep(edge0: f32, edge1: f32, x: f32) -> f32 {
    if (edge1 - edge0).abs() < 1e-6 {
        return if x >= edge1 { 1.0 } else { 0.0 };
    }
    let t = ((x - edge0) / (edge1 - edge0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

fn rounded_box_sdf(dx: f32, dy: f32, bx: f32, by: f32, radius: f32) -> f32 {
    let qx = dx.abs() - bx + radius;
    let qy = dy.abs() - by + radius;
    let outside = (qx.max(0.0).powi(2) + qy.max(0.0).powi(2)).sqrt();
    let inside = qx.max(qy).min(0.0);
    outside + inside - radius
}

fn draw_drop_shadow(canvas: &mut RgbaImage, x0: u32, y0: u32, w: u32, h: u32, radius: f32) {
    let spread = (w.min(h) as f32 * 0.032).clamp(8.0, 44.0) as i32;
    let offset_y = (spread / 3).max(3);
    let min_x = (x0 as i32 - spread).max(0) as u32;
    let min_y = (y0 as i32 - spread).max(0) as u32;
    let max_x = (x0 as i32 + w as i32 + spread).min(canvas.width() as i32) as u32;
    let max_y = (y0 as i32 + h as i32 + spread + offset_y).min(canvas.height() as i32) as u32;
    let r_skip = radius.ceil() as u32 + 2;
    let inner_min_x = x0.saturating_add(r_skip);
    let inner_max_x = x0.saturating_add(w).saturating_sub(r_skip);
    let inner_min_y = y0.saturating_add(r_skip);
    let inner_max_y = y0.saturating_add(h).saturating_sub(r_skip);
    let cx = x0 as f32 + w as f32 * 0.5;
    let cy = y0 as f32 + h as f32 * 0.5 + offset_y as f32;
    let bx = w as f32 * 0.5;
    let by = h as f32 * 0.5;

    for y in min_y..max_y {
        let inside_y = y >= inner_min_y && y < inner_max_y;
        for x in min_x..max_x {
            if inside_y && x >= inner_min_x && x < inner_max_x {
                continue;
            }
            let d = rounded_box_sdf(x as f32 + 0.5 - cx, y as f32 + 0.5 - cy, bx, by, radius);
            if d < spread as f32 {
                let falloff = smoothstep(spread as f32, -(offset_y as f32), d);
                let alpha = (falloff * falloff * 0.46).clamp(0.0, 0.5);
                if alpha > 0.001 {
                    let dst = canvas.get_pixel_mut(x, y);
                    dst[0] = (dst[0] as f32 * (1.0 - alpha)) as u8;
                    dst[1] = (dst[1] as f32 * (1.0 - alpha)) as u8;
                    dst[2] = (dst[2] as f32 * (1.0 - alpha)) as u8;
                }
            }
        }
    }
}

fn blit_rounded_image(canvas: &mut RgbaImage, src: &RgbaImage, x0: u32, y0: u32, radius: f32) {
    let (w, h) = src.dimensions();
    let cx = w as f32 * 0.5;
    let cy = h as f32 * 0.5;
    for y in 0..h {
        let dy_edge = y.min(h - 1 - y) as f32;
        for x in 0..w {
            let dx_edge = x.min(w - 1 - x) as f32;
            let sp = *src.get_pixel(x, y);
            if dx_edge >= radius + 1.0 || dy_edge >= radius + 1.0 {
                canvas.put_pixel(x0 + x, y0 + y, sp);
            } else {
                let d = rounded_box_sdf(x as f32 + 0.5 - cx, y as f32 + 0.5 - cy, cx, cy, radius);
                let cov = smoothstep(0.8, -0.8, d);
                if cov > 0.0 {
                    blend_pixel(canvas.get_pixel_mut(x0 + x, y0 + y), sp, cov);
                }
            }
        }
    }
}

fn blit_alpha(canvas: &mut RgbaImage, src: &RgbaImage, x0: i32, y0: i32) {
    let (cw, ch) = canvas.dimensions();
    let (sw, sh) = src.dimensions();
    for sy in 0..sh {
        let ty = y0 + sy as i32;
        if ty < 0 || ty >= ch as i32 {
            continue;
        }
        for sx in 0..sw {
            let tx = x0 + sx as i32;
            if tx < 0 || tx >= cw as i32 {
                continue;
            }
            let sp = *src.get_pixel(sx, sy);
            let a = sp[3] as f32 / 255.0;
            if a > 0.0 {
                blend_pixel(canvas.get_pixel_mut(tx as u32, ty as u32), sp, a);
            }
        }
    }
}

fn blend_pixel(dst: &mut Rgba<u8>, src: Rgba<u8>, alpha: f32) {
    let a = alpha.clamp(0.0, 1.0);
    dst[0] = (dst[0] as f32 * (1.0 - a) + src[0] as f32 * a).round() as u8;
    dst[1] = (dst[1] as f32 * (1.0 - a) + src[1] as f32 * a).round() as u8;
    dst[2] = (dst[2] as f32 * (1.0 - a) + src[2] as f32 * a).round() as u8;
    dst[3] = 255;
}

fn fill_rect(canvas: &mut RgbaImage, x0: i32, y0: i32, w: i32, h: i32, color: Rgba<u8>) {
    let (cw, ch) = canvas.dimensions();
    let a = color[3] as f32 / 255.0;
    for y in y0.max(0)..(y0 + h).min(ch as i32) {
        for x in x0.max(0)..(x0 + w).min(cw as i32) {
            blend_pixel(canvas.get_pixel_mut(x as u32, y as u32), color, a);
        }
    }
}

static FRAME_FONT: OnceLock<Option<FontVec>> = OnceLock::new();

fn system_font() -> Option<&'static FontVec> {
    FRAME_FONT
        .get_or_init(|| {
            for candidate in platform::cjk_font_candidates() {
                if let Ok(bytes) = fs::read(candidate)
                    && let Ok(font) = FontVec::try_from_vec(bytes)
                {
                    return Some(font);
                }
            }
            const LATIN_FALLBACKS: &[&str] = &[
                "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
                "/usr/share/fonts/truetype/liberation/LiberationSans-Regular.ttf",
                "/usr/share/fonts/truetype/ubuntu/Ubuntu-R.ttf",
                "/usr/share/fonts/truetype/freefont/FreeSans.ttf",
                "/System/Library/Fonts/Helvetica.ttc",
                r"C:\Windows\Fonts\segoeui.ttf",
                r"C:\Windows\Fonts\arial.ttf",
            ];
            for candidate in LATIN_FALLBACKS {
                if let Ok(bytes) = fs::read(candidate)
                    && let Ok(font) = FontVec::try_from_vec(bytes)
                {
                    return Some(font);
                }
            }
            None
        })
        .as_ref()
}

fn measure_text_width(text: &str, px: f32) -> f32 {
    let Some(font) = system_font() else {
        return text.chars().count() as f32 * px * 0.56;
    };
    let scaled = font.as_scaled(PxScale::from(px));
    let mut width = 0.0f32;
    let mut prev = None;
    for ch in text.chars() {
        let gid = scaled.glyph_id(ch);
        if let Some(p) = prev {
            width += scaled.kern(p, gid);
        }
        width += scaled.h_advance(gid);
        prev = Some(gid);
    }
    width
}

fn draw_text_centered(
    canvas: &mut RgbaImage,
    text: &str,
    center_x: f32,
    top_y: f32,
    px: f32,
    color: Rgba<u8>,
    bold: bool,
) {
    let w = measure_text_width(text, px);
    draw_text_left(canvas, text, center_x - w * 0.5, top_y, px, color, bold);
}

fn draw_text_left(
    canvas: &mut RgbaImage,
    text: &str,
    start_x: f32,
    top_y: f32,
    px: f32,
    color: Rgba<u8>,
    bold: bool,
) {
    let Some(font) = system_font() else {
        return;
    };
    let scaled = font.as_scaled(PxScale::from(px));
    let baseline = top_y + scaled.ascent();
    let (cw, ch) = canvas.dimensions();
    let base_alpha = color[3] as f32 / 255.0;
    let offsets: &[f32] = if bold {
        &[0.0, (px * 0.028).clamp(0.4, 1.4)]
    } else {
        &[0.0]
    };

    for &dx_bold in offsets {
        let mut cursor_x = start_x + dx_bold;
        let mut prev = None;
        for ch_char in text.chars() {
            let gid = scaled.glyph_id(ch_char);
            if let Some(p) = prev {
                cursor_x += scaled.kern(p, gid);
            }
            let glyph =
                gid.with_scale_and_position(PxScale::from(px), ab_glyph::point(cursor_x, baseline));
            if let Some(outlined) = font.outline_glyph(glyph) {
                let bounds = outlined.px_bounds();
                outlined.draw(|gx, gy, cov| {
                    let tx = bounds.min.x.floor() as i32 + gx as i32;
                    let ty = bounds.min.y.floor() as i32 + gy as i32;
                    if tx >= 0 && ty >= 0 && (tx as u32) < cw && (ty as u32) < ch {
                        let a = cov * base_alpha * if bold && dx_bold > 0.0 { 0.65 } else { 1.0 };
                        if a > 0.01 {
                            blend_pixel(canvas.get_pixel_mut(tx as u32, ty as u32), color, a);
                        }
                    }
                });
            }
            cursor_x += scaled.h_advance(gid);
            prev = Some(gid);
        }
    }
}

fn build_params_line(
    focal: Option<f64>,
    focal_35: Option<u32>,
    aperture: Option<f64>,
    shutter: Option<f64>,
    iso: Option<u32>,
) -> String {
    let mut parts = Vec::new();
    if let Some(f) = focal.filter(|v| v.is_finite() && *v > 0.0) {
        parts.push(format!("{}mm", trim_zero(f)));
    } else if let Some(f35) = focal_35.filter(|v| *v > 0) {
        parts.push(format!("{f35}mm"));
    }
    if let Some(a) = aperture.filter(|v| v.is_finite() && *v > 0.0) {
        parts.push(format!("f/{}", trim_zero(a)));
    }
    if let Some(t) = shutter.filter(|v| v.is_finite() && *v > 0.0) {
        if t < 0.5 {
            parts.push(format!("1/{}s", (1.0 / t).round() as u32));
        } else {
            parts.push(format!("{}s", trim_zero(t)));
        }
    }
    if let Some(iso_val) = iso.filter(|v| *v > 0) {
        parts.push(format!("ISO {iso_val}"));
    }
    parts.join("  ")
}

fn trim_zero(v: f64) -> String {
    let s = format!("{v:.1}");
    s.trim_end_matches('0').trim_end_matches('.').to_string()
}

fn decode_image_with_icc(path: &Path) -> Result<(DynamicImage, Option<Vec<u8>>), String> {
    use image::ImageDecoder;
    let file = File::open(path).map_err(|e| format!("无法打开图片：{e}"))?;
    let mut reader = ImageReader::new(BufReader::new(file))
        .with_guessed_format()
        .map_err(|e| format!("无法识别图片格式：{e}"))?;
    let mut limits = Limits::default();
    limits.max_image_width = Some(16_384);
    limits.max_image_height = Some(16_384);
    limits.max_alloc = Some(768 * 1024 * 1024);
    reader.limits(limits);
    let mut decoder = reader
        .into_decoder()
        .map_err(|e| format!("无法解码图片：{e}"))?;
    let icc = decoder.icc_profile().ok().flatten();
    let img = DynamicImage::from_decoder(decoder).map_err(|e| format!("无法解码图片：{e}"))?;
    Ok((img, icc))
}

fn decode_image(path: &Path) -> Result<DynamicImage, String> {
    decode_image_with_icc(path).map(|(img, _)| img)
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

fn copy_exif_orientation_reset(source: &Path, output: &Path, out_width: u32, out_height: u32) {
    let Ok(src_bytes) = fs::read(source) else {
        return;
    };
    let mut cursor = std::io::Cursor::new(&src_bytes);
    let Some(src_ext) = little_exif::filetype::FileExtension::auto_detect(&mut cursor) else {
        return;
    };
    let Ok(mut metadata) = little_exif::metadata::Metadata::new_from_vec(&src_bytes, src_ext)
    else {
        return;
    };
    metadata.set_tag(little_exif::exif_tag::ExifTag::Orientation(vec![1]));
    metadata.set_tag(little_exif::exif_tag::ExifTag::ExifImageWidth(vec![
        out_width,
    ]));
    metadata.set_tag(little_exif::exif_tag::ExifTag::ExifImageHeight(vec![
        out_height,
    ]));
    if let Ok(mut out_bytes) = fs::read(output) {
        let mut out_cursor = std::io::Cursor::new(&out_bytes);
        if let Some(out_ext) = little_exif::filetype::FileExtension::auto_detect(&mut out_cursor)
            && metadata.write_to_vec(&mut out_bytes, out_ext).is_ok()
        {
            let _ = fs::write(output, out_bytes);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{ImageBuffer, Rgb};

    #[test]
    fn private_logo_mode_overrides_all_brands_and_rules() {
        let dir = tempfile::tempdir().unwrap();
        let priv_logo = dir.path().join("private.png");
        let brand_logo = dir.path().join("sony.png");
        RgbaImage::from_pixel(32, 32, Rgba([255, 0, 0, 255]))
            .save(&priv_logo)
            .unwrap();
        RgbaImage::from_pixel(32, 32, Rgba([0, 255, 0, 255]))
            .save(&brand_logo)
            .unwrap();

        let mut cfg = FrameLogoSettings {
            only_private_logo: true,
            private_logo_path: Some(priv_logo.clone()),
            builtin_mode: BuiltinBadgeMode::AutoParody,
            brand_rules: vec![BrandLogoRule {
                keyword: "SONY".to_string(),
                logo_path: brand_logo.clone(),
            }],
        };
        assert_eq!(
            resolve_logo(&cfg, "SONY", "ILCE-7M4"),
            ResolvedLogo::CustomImage(priv_logo)
        );

        // 关闭私有独占后，命中品牌规则；未命中时回退至原创致敬徽章
        cfg.only_private_logo = false;
        assert_eq!(
            resolve_logo(&cfg, "SONY", "ILCE-7M4"),
            ResolvedLogo::CustomImage(brand_logo)
        );
        assert_eq!(
            resolve_logo(&cfg, "LEICA", "Q3"),
            ResolvedLogo::Parody(ParodyBadge::RedDotOptik)
        );
        assert_eq!(
            resolve_logo(&cfg, "FUJIFILM", "X-T5"),
            ResolvedLogo::Parody(ParodyBadge::FujiFilm)
        );
        assert_eq!(
            resolve_logo(&cfg, "Panasonic", "DC-S1"),
            ResolvedLogo::Parody(ParodyBadge::LumixSteel)
        );
        assert_eq!(
            resolve_logo(&cfg, "Canon", "Canon EOS 80D"),
            ResolvedLogo::Parody(ParodyBadge::CanonRedRing)
        );
        assert_eq!(
            resolve_logo(&cfg, "DJI", "FC8482"),
            ResolvedLogo::Parody(ParodyBadge::DjiAero)
        );
        assert_eq!(
            resolve_logo(&cfg, "Insta360", "X4"),
            ResolvedLogo::Parody(ParodyBadge::InstaSphere)
        );
        assert_eq!(
            resolve_logo(&cfg, "GoPro", "HERO12 Black"),
            ResolvedLogo::Parody(ParodyBadge::ActionGrid)
        );
        assert_eq!(
            resolve_logo(&cfg, "Apple", "iPhone 16 Pro"),
            ResolvedLogo::Parody(ParodyBadge::CupertinoOptic)
        );
        assert_eq!(
            resolve_logo(&cfg, "HUAWEI", "Pura 70 Ultra"),
            ResolvedLogo::Parody(ParodyBadge::HuaweiXmage)
        );
        assert_eq!(
            resolve_logo(&cfg, "vivo", "X200 Ultra"),
            ResolvedLogo::Parody(ParodyBadge::BlueOptic)
        );
        assert_ne!(
            resolve_logo(&cfg, "Panasonic", "DC-S1"),
            resolve_logo(&cfg, "Canon", "Canon EOS 80D")
        );
    }

    #[test]
    fn brand_extraction_strips_model_suffixes_and_renders_badge_sheet() {
        assert_eq!(
            detected_brand_keyword("", "Panasonic DC-S1").as_deref(),
            Some("Panasonic")
        );
        assert_eq!(
            detected_brand_keyword("SONY", "SONY ZV-E10M2").as_deref(),
            Some("SONY")
        );
        assert_eq!(
            detected_brand_keyword("Canon", "Canon EOS 80D").as_deref(),
            Some("Canon")
        );
        assert_eq!(
            detected_brand_keyword("", "ILCE-7M4").as_deref(),
            Some("SONY")
        );
        assert_eq!(
            detected_brand_keyword("NIKON CORPORATION", "NIKON Z 8").as_deref(),
            Some("Nikon")
        );
        assert_eq!(
            detected_brand_keyword("Hasselblad", "X2D 100C").as_deref(),
            Some("Hasselblad")
        );
        assert_eq!(
            detected_brand_keyword("Phase One", "IQ4 150MP").as_deref(),
            Some("Phase")
        );
        assert_eq!(detected_brand_keyword("", "IMG_0001.JPG"), None);

        // 支持通过环境变量导出 15 套徽章带标签浅/暗双底全景审图
        if let Ok(dump_dir) = std::env::var("LUMINA_DUMP_BADGES") {
            let _ = fs::create_dir_all(&dump_dir);
            let cols = 5u32;
            let rows = 3u32;
            let pad = 16u32;
            let card_w = 224u32;
            let card_h = 196u32;
            let badge_sz = 64u32;
            let total_w = pad + cols * (card_w + pad);
            let total_h = pad + rows * (card_h + pad);
            let mut sheet = RgbaImage::from_pixel(total_w, total_h, Rgba([229, 233, 240, 255]));

            let captions: &[&str] = &[
                "01  Leica / Xiaomi",
                "02  SONY  (Alpha)",
                "03  Canon  (Red Ring)",
                "04  Panasonic  (L)",
                "05  Nikon  (Prism N)",
                "06  FUJIFILM  (F)",
                "07  Hasselblad  (H)",
                "08  RICOH / OM / SIGMA",
                "09  DJI  (Aero D)  *",
                "10  Insta360  (360)  *",
                "11  GoPro  (Grid)  *",
                "12  Apple  (Tri-Lens)  *",
                "13  HUAWEI  (X)  *",
                "14  vivo / OPPO  (V)  *",
                "15  Lumina  (Default)",
            ];

            for (idx, badge) in ParodyBadge::ALL.iter().enumerate() {
                let col = (idx as u32) % cols;
                let row = (idx as u32) / cols;
                let cx0 = (pad + col * (card_w + pad)) as i32;
                let cy0 = (pad + row * (card_h + pad)) as i32;

                // 卡片上半浅底（y: 0..84）、下半暗底（y: 84..168）、底栏文字（y: 168..196）
                fill_rect(
                    &mut sheet,
                    cx0,
                    cy0,
                    card_w as i32,
                    84,
                    Rgba([248, 249, 252, 255]),
                );
                fill_rect(
                    &mut sheet,
                    cx0,
                    cy0 + 84,
                    card_w as i32,
                    84,
                    Rgba([19, 23, 34, 255]),
                );
                fill_rect(
                    &mut sheet,
                    cx0,
                    cy0 + 168,
                    card_w as i32,
                    28,
                    Rgba([242, 244, 248, 255]),
                );

                let light = render_parody_badge(*badge, badge_sz, false);
                let dark = render_parody_badge(*badge, badge_sz, true);
                let bx = cx0 + ((card_w - badge_sz) / 2) as i32;
                blit_alpha(&mut sheet, &light, bx, cy0 + 10);
                blit_alpha(&mut sheet, &dark, bx, cy0 + 84 + 10);

                draw_text_centered(
                    &mut sheet,
                    captions[idx],
                    cx0 as f32 + card_w as f32 * 0.5,
                    cy0 as f32 + 175.0,
                    12.5,
                    Rgba([30, 36, 48, 255]),
                    true,
                );
            }
            let _ = sheet.save(Path::new(&dump_dir).join("badge_gallery.png"));
        }
    }

    #[test]
    fn renders_all_four_frame_styles_and_embeds_invisible_watermark() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("shot.jpg");
        let img: ImageBuffer<Rgb<u8>, Vec<u8>> = ImageBuffer::from_fn(480, 320, |x, y| {
            Rgb([(x % 255) as u8, (y % 255) as u8, ((x + y) % 255) as u8])
        });
        img.save(&source).unwrap();

        let meta = FrameMetadata {
            make: "LEICA".to_string(),
            model: "LEICA Q3".to_string(),
            lens: "SUMMILUX 28mm f/1.7".to_string(),
            params_line: "28mm  f/1.7  1/1000s  ISO 100".to_string(),
            date_line: "2026.12.15 17:00".to_string(),
            has_camera_exif: true,
        };

        for style in FrameStyle::ALL {
            let opts = FrameRenderOptions {
                style,
                ..FrameRenderOptions::default()
            };
            let rendered = render_preview(&source, &meta, &opts, 480).unwrap();
            assert!(rendered.height() > 320);
            if let Ok(dump_dir) = std::env::var("LUMINA_DUMP_FRAMES") {
                let _ = fs::create_dir_all(&dump_dir);
                let out = Path::new(&dump_dir).join(format!("{style:?}.png"));
                let _ = rendered.save(out);
            }
        }

        // 验证明暗双水印联动：画框导出同时嵌入 v2 隐写水印并能原样提取
        let dual_opts = FrameRenderOptions {
            style: FrameStyle::ClassicWhite,
            embed_invisible_text: "Lumina Dual Watermark".to_string(),
            embed_invisible_passphrase: "dual".to_string(),
            embed_robust: true,
            ..FrameRenderOptions::default()
        };
        let exported = export_framed(&source, "framed", &meta, &dual_opts).unwrap();
        assert!(exported.path.exists());
        assert!(exported.invisible_record.is_some());
        assert_eq!(
            watermark::extract(&exported.path, "dual")
                .unwrap()
                .as_deref(),
            Some("Lumina Dual Watermark")
        );

        // 验证轻量 JPEG 双水印 + 社交高清分辨率档位：产出 .jpg 且视觉指纹可直接溯源
        let light_opts = FrameRenderOptions {
            style: FrameStyle::BlurCard,
            output_resolution: FrameOutputResolution::Social2K,
            dual_format: DualWatermarkFormat::LightJpeg,
            embed_invisible_text: "Lumina Light Dual".to_string(),
            embed_invisible_passphrase: String::new(),
            embed_robust: true,
            ..FrameRenderOptions::default()
        };
        let light_out = export_framed(&source, "framed", &meta, &light_opts).unwrap();
        assert_eq!(
            light_out.path.extension().and_then(|e| e.to_str()),
            Some("jpg")
        );
        let rec = light_out
            .invisible_record
            .expect("should produce visual fingerprint");
        let matched = watermark::recognize(&light_out.path, "", &[rec]).unwrap();
        match matched {
            Some(watermark::Recognition::Visual(hit)) => {
                assert_eq!(hit, "Lumina Light Dual");
            }
            other => panic!("expected Visual recognition hit, got {other:?}"),
        }

        // Filename stem "apple_pie.png" without camera EXIF must NOT match Apple badge.
        let apple_path = dir.path().join("apple_pie.png");
        RgbaImage::from_pixel(320, 240, Rgba([80, 120, 160, 255]))
            .save(&apple_path)
            .unwrap();
        let apple_meta = FrameMetadata::from_path(&apple_path);
        assert!(!apple_meta.has_camera_exif);
        let rendered_apple = render_preview(
            &apple_path,
            &apple_meta,
            &FrameRenderOptions::default(),
            320,
        )
        .unwrap();
        assert!(rendered_apple.height() > 240);

        // Concurrent same-stem exports (.jpg and .png) must produce distinct files without collision.
        let jpg_src = dir.path().join("DSC0001.jpg");
        let png_src = dir.path().join("DSC0001.png");
        img.save(&jpg_src).unwrap();
        img.save(&png_src).unwrap();
        let opts = FrameRenderOptions::default();
        let (r1, r2) = std::thread::scope(|s| {
            let h1 = s.spawn(|| export_framed(&jpg_src, "framed_conc", &meta, &opts));
            let h2 = s.spawn(|| export_framed(&png_src, "framed_conc", &meta, &opts));
            (h1.join().unwrap().unwrap(), h2.join().unwrap().unwrap())
        });
        assert_ne!(r1.path, r2.path);
        assert!(r1.path.exists() && r2.path.exists());
    }

    #[test]
    fn blur_card_drop_shadow_is_monotonic_without_hollow_gap() {
        let mut canvas = RgbaImage::from_pixel(240, 200, Rgba([160, 160, 160, 255]));
        draw_drop_shadow(&mut canvas, 40, 30, 160, 100, 12.0);

        let edge_r = canvas.get_pixel(120, 130)[0];
        assert!(
            edge_r < 120,
            "紧贴照片底边处应有最深柔和阴影，不应出现未压暗空隙，实际 R={edge_r}"
        );
        for y in 130..169 {
            let cur = canvas.get_pixel(120, y)[0];
            let next = canvas.get_pixel(120, y + 1)[0];
            assert!(
                next >= cur,
                "底边阴影应向外单调渐亮（y={y}: {cur} -> y={}: {next}）",
                y + 1
            );
        }
        assert_eq!(canvas.get_pixel(120, 169)[0], 160);
    }
}
