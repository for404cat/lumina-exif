use std::fs::{self, File};
use std::io::BufReader;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use ab_glyph::{Font, FontVec, PxScale, ScaleFont};
use image::imageops::FilterType;
use image::{DynamicImage, ImageFormat, ImageReader, Limits, Rgba, RgbaImage};
use serde::{Deserialize, Serialize};

use crate::i18n;
use crate::model::{MediaEntry, format_friendly_datetime};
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

#[derive(Clone, Debug)]
pub struct FrameMetadata {
    pub make: String,
    pub model: String,
    pub lens: String,
    pub params_line: String,
    pub date_line: String,
}

impl FrameMetadata {
    pub fn from_entry(entry: &MediaEntry) -> Self {
        let info = entry.image.as_ref();
        let make = info
            .and_then(|i| i.make.clone())
            .unwrap_or_default()
            .trim()
            .to_string();
        let model = entry.camera_label().unwrap_or_else(|| entry.name.clone());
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
            .map(|dt| format_friendly_datetime(&dt))
            .unwrap_or_default();
        Self {
            make,
            model,
            lens,
            params_line,
            date_line,
        }
    }

    pub fn from_path(path: &Path) -> Self {
        let (info, _) = crate::exif_io::read_image_info(path);
        let make = info.make.clone().unwrap_or_default().trim().to_string();
        let model = match (info.make.as_deref(), info.model.as_deref()) {
            (Some(mk), Some(md)) if md.to_lowercase().contains(&mk.to_lowercase()) => {
                md.trim().to_string()
            }
            (Some(mk), Some(md)) => format!("{} {}", mk.trim(), md.trim()),
            (None, Some(md)) => md.trim().to_string(),
            (Some(mk), None) => mk.trim().to_string(),
            (None, None) => path
                .file_stem()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_else(|| "Lumina EXIF".to_string()),
        };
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
            .map(|dt| format_friendly_datetime(&dt))
            .unwrap_or_default();
        Self {
            make,
            model,
            lens,
            params_line,
            date_line,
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
    /// 红点双环光圈致敬标（匹配 Leica / Xiaomi）
    RedDotOptik,
    /// 暖珀棱镜方章（匹配 Sony）
    AmberAlpha,
    /// 绯红双弧光圈（匹配 Canon / Panasonic / Lumix）
    CrimsonArc,
    /// 明黄五棱镜切角（匹配 Nikon / Hasselblad）
    PrismYellow,
    /// 胶片齿孔窗格（匹配 Fujifilm / Ricoh / Olympus）
    FilmSprocket,
    /// 白露双瞳自家标（默认）
    LuminaDual,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ResolvedLogo {
    CustomImage(PathBuf),
    Parody(ParodyBadge),
    None,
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
    if haystack_lower.contains("leica") || haystack_lower.contains("xiaomi") {
        ParodyBadge::RedDotOptik
    } else if haystack_lower.contains("sony") {
        ParodyBadge::AmberAlpha
    } else if haystack_lower.contains("canon")
        || haystack_lower.contains("panasonic")
        || haystack_lower.contains("lumix")
    {
        ParodyBadge::CrimsonArc
    } else if haystack_lower.contains("nikon") || haystack_lower.contains("hasselblad") {
        ParodyBadge::PrismYellow
    } else if haystack_lower.contains("fuji")
        || haystack_lower.contains("ricoh")
        || haystack_lower.contains("olympus")
        || haystack_lower.contains("om ")
    {
        ParodyBadge::FilmSprocket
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

/// 完整导出：渲染全分辨率 EXIF 画框，并可选同步嵌入 v2 抗裁剪/抗调色隐写暗水印。
pub fn export_framed(
    source: &Path,
    folder: &str,
    meta: &FrameMetadata,
    options: &FrameRenderOptions,
) -> Result<FrameExportOutcome, String> {
    let embed_text = options.embed_invisible_text.trim();
    let wants_invisible = !embed_text.is_empty();
    let output = default_frame_output_path(source, folder, wants_invisible)?;
    let orientation = crate::exif_io::read_image_info(source).0.orientation;
    let img = apply_orientation(decode_image(source)?, orientation).to_rgba8();
    let framed = render_frame_image(&img, meta, options);

    let Some(parent) = output.parent() else {
        return Err("输出路径没有父目录".to_string());
    };
    fs::create_dir_all(parent).map_err(|e| format!("无法创建输出目录：{e}"))?;

    if wants_invisible {
        let raw_tmp = output.with_extension(format!("raw-tmp-{}.png", std::process::id()));
        let write_res = DynamicImage::ImageRgba8(framed)
            .save_with_format(&raw_tmp, ImageFormat::Png)
            .map_err(|e| format!("无法写入画框缓存 PNG：{e}"));
        if let Err(err) = write_res {
            let _ = fs::remove_file(&raw_tmp);
            return Err(err);
        }
        let embed_res = watermark::embed_with_options(
            &raw_tmp,
            &output,
            embed_text,
            &options.embed_invisible_passphrase,
            options.embed_robust,
        );
        let _ = fs::remove_file(&raw_tmp);
        let outcome = embed_res?;
        copy_exif_orientation_reset(source, &output);
        Ok(FrameExportOutcome {
            path: outcome.path,
            invisible_record: Some(outcome.record),
        })
    } else {
        let tmp = output.with_extension(format!("tmp-{}", std::process::id()));
        let res = (|| -> Result<(), String> {
            let mut file = File::create(&tmp).map_err(|e| format!("无法创建输出文件：{e}"))?;
            let rgb = DynamicImage::ImageRgba8(framed).to_rgb8();
            let mut encoder = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut file, 95);
            encoder
                .encode_image(&rgb)
                .map_err(|e| format!("写入 JPEG 失败：{e}"))?;
            file.sync_all().map_err(|e| format!("同步文件失败：{e}"))?;
            fs::rename(&tmp, &output).map_err(|e| format!("保存文件失败：{e}"))
        })();
        if let Err(err) = res {
            let _ = fs::remove_file(&tmp);
            return Err(err);
        }
        copy_exif_orientation_reset(source, &output);
        Ok(FrameExportOutcome {
            path: output,
            invisible_record: None,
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
    let resolved_logo = resolve_logo(&options.logo, &meta.make, &meta.model);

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
                let lx = (center_x - logo_size as f32 * 0.5).round() as i32;
                draw_resolved_logo(
                    &mut canvas,
                    &resolved_logo,
                    lx,
                    cursor_y as i32,
                    logo_size,
                    false,
                );
                cursor_y += logo_size as f32 + bar_h as f32 * 0.09;
            } else {
                cursor_y += bar_h as f32 * 0.06;
            }

            let title_px = (bar_h as f32 * 0.18).clamp(13.0, 110.0);
            let sub_px = (bar_h as f32 * 0.125).clamp(10.0, 76.0);
            let line1 = if subtitle_text.is_empty() {
                title_text
            } else {
                format!("{title_text}  ·  {subtitle_text}")
            };
            draw_text_centered(
                &mut canvas,
                &line1,
                center_x,
                cursor_y,
                title_px,
                Rgba([24, 26, 32, 255]),
                true,
            );
            cursor_y += title_px * 1.38;
            let line2 = if date_text.is_empty() {
                params_text
            } else {
                format!("{params_text}   |   {date_text}")
            };
            draw_text_centered(
                &mut canvas,
                &line2,
                center_x,
                cursor_y,
                sub_px,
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

    // 左侧：机身（主行）+ 镜头/自定义签名（副行）
    let left_x = x0 as f32 + pad;
    if subtitle.is_empty() {
        let ty = y0 as f32 + (height as f32 - title_px) * 0.5;
        draw_text_left(canvas, title, left_x, ty, title_px, pal.primary, true);
    } else {
        let block_h = title_px + sub_px * 1.35;
        let top_y = y0 as f32 + (height as f32 - block_h) * 0.5;
        draw_text_left(canvas, title, left_x, top_y, title_px, pal.primary, true);
        draw_text_left(
            canvas,
            subtitle,
            left_x,
            top_y + title_px * 1.24,
            sub_px,
            pal.secondary,
            false,
        );
    }

    // 右侧：参数（主行）+ 拍摄时间（副行），以及参数左侧的竖分割线 + 商标徽章
    let right_edge = (x0 + width) as f32 - pad;
    let params_w = measure_text_width(params, title_px * 0.92);
    let date_w = if date.is_empty() {
        0.0
    } else {
        measure_text_width(date, sub_px)
    };
    let right_col_w = params_w.max(date_w);
    let right_col_x = (right_edge - right_col_w).max(left_x + width as f32 * 0.35);

    if date.is_empty() {
        let py = y0 as f32 + (height as f32 - title_px * 0.92) * 0.5;
        draw_text_left(
            canvas,
            params,
            right_col_x,
            py,
            title_px * 0.92,
            pal.primary,
            true,
        );
    } else {
        let block_h = title_px * 0.92 + sub_px * 1.35;
        let top_y = y0 as f32 + (height as f32 - block_h) * 0.5;
        draw_text_left(
            canvas,
            params,
            right_col_x,
            top_y,
            title_px * 0.92,
            pal.primary,
            true,
        );
        draw_text_left(
            canvas,
            date,
            right_col_x,
            top_y + title_px * 1.18,
            sub_px,
            pal.secondary,
            false,
        );
    }

    // 商标徽章 + 竖直分割线（紧贴右侧参数列左侧）
    if !matches!(logo, ResolvedLogo::None) {
        let gap = (height as f32 * 0.14).clamp(8.0, 56.0);
        let div_x = (right_col_x - gap).round() as i32;
        let div_h = (height as f32 * 0.42).round() as i32;
        let div_y0 = y0 as i32 + (height as i32 - div_h) / 2;
        let div_w = (height as f32 * 0.015).round().clamp(1.0, 5.0) as i32;
        fill_rect(canvas, div_x, div_y0, div_w, div_h, pal.divider);

        let logo_h = (height as f32 * 0.44).round().clamp(20.0, 200.0) as u32;
        let logo_x = (div_x as f32 - gap - logo_h as f32).round() as i32;
        let logo_y = y0 as i32 + (height as i32 - logo_h as i32) / 2;
        if logo_x > (left_x + width as f32 * 0.25) as i32 {
            draw_resolved_logo(canvas, logo, logo_x, logo_y, logo_h, pal.dark_bg);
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
    let s = size.max(16);
    let mut img = RgbaImage::from_pixel(s, s, Rgba([0, 0, 0, 0]));
    let cx = s as f32 * 0.5;
    let cy = s as f32 * 0.5;
    let r = s as f32 * 0.45;

    for y in 0..s {
        for x in 0..s {
            let dx = x as f32 + 0.5 - cx;
            let dy = y as f32 + 0.5 - cy;
            let dist = (dx * dx + dy * dy).sqrt();
            let px = match badge {
                ParodyBadge::RedDotOptik => {
                    // 深红圆底 + 极简白光圈双切环 + 中心微点（一眼意会红点光学）
                    let outer = smoothstep(r + 0.8, r - 0.8, dist);
                    if outer <= 0.0 {
                        Rgba([0, 0, 0, 0])
                    } else {
                        let ring = smoothstep(r * 0.72, r * 0.64, dist)
                            * smoothstep(r * 0.44, r * 0.52, dist);
                        let dot = smoothstep(r * 0.24, r * 0.16, dist);
                        let notch = if dx.abs() < r * 0.08 && dy < 0.0 {
                            0.0
                        } else {
                            1.0
                        };
                        let white_mix = ((ring * notch) + dot).clamp(0.0, 1.0);
                        let base = [212.0, 34.0, 46.0];
                        Rgba([
                            (base[0] * (1.0 - white_mix) + 250.0 * white_mix) as u8,
                            (base[1] * (1.0 - white_mix) + 248.0 * white_mix) as u8,
                            (base[2] * (1.0 - white_mix) + 248.0 * white_mix) as u8,
                            (outer * 255.0) as u8,
                        ])
                    }
                }
                ParodyBadge::AmberAlpha => {
                    // 暖琥珀圆角方章 + 斜切光路双线
                    let box_d = rounded_box_sdf(dx, dy, r * 0.88, r * 0.88, r * 0.26);
                    let alpha = smoothstep(0.8, -0.8, box_d);
                    if alpha <= 0.0 {
                        Rgba([0, 0, 0, 0])
                    } else {
                        let ring = smoothstep(r * 0.52, r * 0.44, dist)
                            * smoothstep(r * 0.24, r * 0.32, dist);
                        let slash = smoothstep(r * 0.13, r * 0.06, (dx * 0.72 + dy * 0.72).abs())
                            * smoothstep(r * 0.62, r * 0.52, dist);
                        let fg = (ring + slash).clamp(0.0, 1.0);
                        let bg = [226.0, 134.0, 38.0];
                        let ink = if dark_bg {
                            [20.0f32, 22.0, 30.0]
                        } else {
                            [255.0f32, 255.0, 255.0]
                        };
                        Rgba([
                            (bg[0] * (1.0 - fg) + ink[0] * fg) as u8,
                            (bg[1] * (1.0 - fg) + ink[1] * fg) as u8,
                            (bg[2] * (1.0 - fg) + ink[2] * fg) as u8,
                            (alpha * 255.0) as u8,
                        ])
                    }
                }
                ParodyBadge::CrimsonArc => {
                    // 绯红双弧不闭合光圈环
                    let outer = smoothstep(r + 0.8, r - 0.8, dist);
                    let inner = smoothstep(r * 0.52, r * 0.60, dist);
                    let gap = if dx > 0.0 && dy.abs() < r * 0.28 {
                        0.0
                    } else {
                        1.0
                    };
                    let core = smoothstep(r * 0.30, r * 0.22, dist);
                    let a = ((outer * inner * gap) + core).clamp(0.0, 1.0);
                    Rgba([208, 42, 54, (a * 255.0) as u8])
                }
                ParodyBadge::PrismYellow => {
                    // 琥珀黄菱形五棱镜几何标
                    let manhattan = dx.abs() + dy.abs();
                    let diamond = smoothstep(r * 1.18, r * 1.06, manhattan);
                    if diamond <= 0.0 {
                        Rgba([0, 0, 0, 0])
                    } else {
                        let stripe = if (dx - dy * 0.45).abs() < r * 0.14 {
                            1.0
                        } else {
                            0.0
                        };
                        let bg = [238.0, 192.0, 36.0];
                        let ink = [26.0, 28.0, 34.0];
                        Rgba([
                            (bg[0] * (1.0 - stripe) + ink[0] * stripe) as u8,
                            (bg[1] * (1.0 - stripe) + ink[1] * stripe) as u8,
                            (bg[2] * (1.0 - stripe) + ink[2] * stripe) as u8,
                            (diamond * 255.0) as u8,
                        ])
                    }
                }
                ParodyBadge::FilmSprocket => {
                    // 胶片齿孔窗格标（炭黑/祖母绿）
                    let box_d = rounded_box_sdf(dx, dy, r * 0.92, r * 0.72, r * 0.16);
                    let alpha = smoothstep(0.8, -0.8, box_d);
                    if alpha <= 0.0 {
                        Rgba([0, 0, 0, 0])
                    } else {
                        let win_d = rounded_box_sdf(dx, dy, r * 0.50, r * 0.36, r * 0.08);
                        let is_window = smoothstep(0.6, -0.6, win_d);
                        let sprocket = dy.abs() > r * 0.48
                            && dy.abs() < r * 0.62
                            && (((dx + r).rem_euclid(r * 0.42)) < r * 0.22);
                        let accent = if is_window > 0.5 || sprocket {
                            1.0
                        } else {
                            0.0
                        };
                        let bg = [28.0, 132.0, 96.0];
                        let fg = [248.0, 250.0, 248.0];
                        Rgba([
                            (bg[0] * (1.0 - accent) + fg[0] * accent) as u8,
                            (bg[1] * (1.0 - accent) + fg[1] * accent) as u8,
                            (bg[2] * (1.0 - accent) + fg[2] * accent) as u8,
                            (alpha * 255.0) as u8,
                        ])
                    }
                }
                ParodyBadge::LuminaDual => {
                    // 白露双瞳几何光圈：深靛圆角底 + 冰蓝外环 + 暖珀中心瞳
                    let box_d = rounded_box_sdf(dx, dy, r * 0.92, r * 0.92, r * 0.28);
                    let alpha = smoothstep(0.8, -0.8, box_d);
                    if alpha <= 0.0 {
                        Rgba([0, 0, 0, 0])
                    } else {
                        let ring = smoothstep(r * 0.66, r * 0.58, dist)
                            * smoothstep(r * 0.40, r * 0.48, dist);
                        let pupil = smoothstep(r * 0.28, r * 0.20, dist);
                        let mut col = [22.0f32, 30.0, 46.0];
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
    let min_y = (y0 as i32 - spread + offset_y).max(0) as u32;
    let max_x = (x0 as i32 + w as i32 + spread).min(canvas.width() as i32) as u32;
    let max_y = (y0 as i32 + h as i32 + spread + offset_y).min(canvas.height() as i32) as u32;
    let cx = x0 as f32 + w as f32 * 0.5;
    let cy = y0 as f32 + h as f32 * 0.5 + offset_y as f32;
    let bx = w as f32 * 0.5;
    let by = h as f32 * 0.5;

    for y in min_y..max_y {
        for x in min_x..max_x {
            let d = rounded_box_sdf(x as f32 - cx, y as f32 - cy, bx, by, radius);
            if d > 0.0 && d < spread as f32 {
                let falloff = 1.0 - (d / spread as f32);
                let alpha = (falloff * falloff * 0.42).clamp(0.0, 0.5);
                let dst = canvas.get_pixel_mut(x, y);
                dst[0] = (dst[0] as f32 * (1.0 - alpha)) as u8;
                dst[1] = (dst[1] as f32 * (1.0 - alpha)) as u8;
                dst[2] = (dst[2] as f32 * (1.0 - alpha)) as u8;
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
    if let Some(f) = focal {
        parts.push(format!("{}mm", trim_zero(f)));
    } else if let Some(f35) = focal_35 {
        parts.push(format!("{f35}mm"));
    }
    if let Some(a) = aperture {
        parts.push(format!("f/{}", trim_zero(a)));
    }
    if let Some(t) = shutter
        && t > 0.0
    {
        if t < 0.5 {
            parts.push(format!("1/{}s", (1.0 / t).round() as u32));
        } else {
            parts.push(format!("{}s", trim_zero(t)));
        }
    }
    if let Some(iso_val) = iso {
        parts.push(format!("ISO{iso_val}"));
    }
    parts.join("  ")
}

fn trim_zero(v: f64) -> String {
    let s = format!("{v:.1}");
    s.trim_end_matches('0').trim_end_matches('.').to_string()
}

fn decode_image(path: &Path) -> Result<DynamicImage, String> {
    let file = File::open(path).map_err(|e| format!("无法打开图片：{e}"))?;
    let mut reader = ImageReader::new(BufReader::new(file))
        .with_guessed_format()
        .map_err(|e| format!("无法识别图片格式：{e}"))?;
    let mut limits = Limits::default();
    limits.max_image_width = Some(16_384);
    limits.max_image_height = Some(16_384);
    limits.max_alloc = Some(768 * 1024 * 1024);
    reader.limits(limits);
    reader.decode().map_err(|e| format!("无法解码图片：{e}"))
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

fn copy_exif_orientation_reset(source: &Path, output: &Path) {
    if let Ok(mut metadata) = little_exif::metadata::Metadata::new_from_path(source) {
        metadata.set_tag(little_exif::exif_tag::ExifTag::Orientation(vec![1]));
        let _ = metadata.write_to_file(output);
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
            ResolvedLogo::Parody(ParodyBadge::FilmSprocket)
        );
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
            params_line: "28mm  f/1.7  1/1000s  ISO100".to_string(),
            date_line: "2026.12.15 17:00".to_string(),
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
    }
}
