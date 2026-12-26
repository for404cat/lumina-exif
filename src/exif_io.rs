use std::fs::{self, File};
use std::io::BufReader;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use chrono::{Local, NaiveDateTime};
use exif::{Context, Field, In, Reader, Tag, Value};
use little_exif::endian::Endian;
use little_exif::exif_tag::ExifTag;
use little_exif::filetype::FileExtension;
use little_exif::ifd::ExifTagGroup;
use little_exif::metadata::Metadata;
use little_exif::rational::uR64;

use crate::model::{ImageInfo, format_datetime, format_friendly_datetime, trim_float};

static WRITE_TMP_SEQ: AtomicU64 = AtomicU64::new(1);

#[derive(Clone, Debug, Default)]
pub struct ExifField {
    pub label: String,
    pub value: String,
}

#[derive(Clone, Debug, Default)]
pub struct ExifGroup {
    pub name: String,
    pub fields: Vec<ExifField>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct EditFields {
    pub description: String,
    pub artist: String,
    pub copyright: String,
    pub software: String,
    pub make: String,
    pub model: String,
    pub lens_make: String,
    pub lens_model: String,
    pub date_time_original: String,
    pub offset_time_original: String,
    pub user_comment: String,
    pub iso: String,
    pub f_number: String,
    pub exposure_time: String,
    pub focal_length: String,
    pub focal_length_35mm: String,
    pub orientation: u16,
    pub gps_latitude: String,
    pub gps_longitude: String,
    pub gps_altitude: String,
}

pub fn read_image_info(path: &Path) -> (ImageInfo, Option<String>) {
    let mut info = ImageInfo::default();
    let mut error = None;

    let exif = match read_exif(path) {
        Ok(exif) => Some(exif),
        Err(err) => {
            if !err.contains("No Exif data found") {
                error = Some(err);
            }
            None
        }
    };

    if let Some(exif) = &exif {
        info.has_exif = exif.fields().len() > 0;
        info.make = find_ascii(exif, Tag::Make);
        info.model = find_ascii(exif, Tag::Model);
        info.lens = find_ascii(exif, Tag::LensModel)
            .or_else(|| find_makernote_lens(exif, info.make.as_deref()));
        info.iso = find_uint(exif, Tag::PhotographicSensitivity)
            .or_else(|| find_uint(exif, Tag::ISOSpeed));
        info.f_number = find_rational(exif, Tag::FNumber);
        info.exposure_time = find_rational(exif, Tag::ExposureTime);
        info.focal_length = find_rational(exif, Tag::FocalLength);
        info.focal_length_35mm = find_uint(exif, Tag::FocalLengthIn35mmFilm);
        info.orientation = find_uint(exif, Tag::Orientation)
            .filter(|v| (1..=8).contains(v))
            .map(|v| v as u16)
            .unwrap_or(1);
        info.gps = find_gps(exif);
        info.taken_at = find_ascii(exif, Tag::DateTimeOriginal)
            .as_deref()
            .and_then(parse_exif_datetime);
        info.width = find_uint(exif, Tag::PixelXDimension)
            .or_else(|| find_uint(exif, Tag::ImageWidth))
            .filter(|&v| v > 0);
        info.height = find_uint(exif, Tag::PixelYDimension)
            .or_else(|| find_uint(exif, Tag::ImageLength))
            .filter(|&v| v > 0);
    }

    // kamadak-exif 无法读取 PNG 等容器中由 little_exif 写入的 EXIF，退回读取可编辑字段。
    if !info.has_exif
        && supports_editable_fallback(path)
        && let Ok(fields) = read_editable(path)
        && editable_has_content(&fields)
    {
        apply_editable_info(&mut info, &fields);
        error = None;
    }

    if (info.width.is_none() || info.height.is_none())
        && let Ok((w, h)) = image::image_dimensions(path)
    {
        info.width = Some(w);
        info.height = Some(h);
    }

    (info, error)
}

pub fn read_image_details(path: &Path) -> Result<Vec<ExifGroup>, String> {
    let (groups, error) = match read_exif(path) {
        Ok(exif) => (groups_from_exif(&exif), None),
        Err(err) => (Vec::new(), Some(err)),
    };
    if !groups.is_empty() {
        return Ok(groups);
    }
    if let Ok(fields) = read_editable(path) {
        let groups = groups_from_editable(&fields);
        if !groups.is_empty() {
            return Ok(groups);
        }
    }
    match error {
        Some(err) => Err(err),
        None => Ok(groups),
    }
}

fn groups_from_exif(exif: &exif::Exif) -> Vec<ExifGroup> {
    let mut base = Vec::new();
    let mut shooting = Vec::new();
    let mut location = Vec::new();
    let mut interop = Vec::new();
    let mut has_lens_model = false;

    for field in exif.fields() {
        if field.ifd_num == In::THUMBNAIL || is_noise_tag(field.tag) {
            continue;
        }
        let Some(value) = field_text(field, exif) else {
            continue;
        };
        if field.tag == Tag::LensModel {
            has_lens_model = true;
        }
        let tag_name = field.tag.to_string();
        let label = tag_label(&tag_name);
        let item = ExifField {
            label: label.to_string(),
            value: friendly_datetime_value(label, value),
        };
        match field.tag.context() {
            Context::Tiff => base.push(item),
            Context::Exif => shooting.push(item),
            Context::Gps => location.push(item),
            Context::Interop => interop.push(item),
            _ => base.push(item),
        }
    }

    if !has_lens_model
        && let Some(lens) = find_makernote_lens(exif, find_ascii(exif, Tag::Make).as_deref())
    {
        shooting.push(ExifField {
            label: "镜头型号".to_string(),
            value: lens,
        });
    }

    let mut groups = Vec::new();
    for (name, fields) in [
        ("基本与设备", base),
        ("拍摄参数", shooting),
        ("位置信息", location),
        ("兼容信息", interop),
    ] {
        if !fields.is_empty() {
            groups.push(ExifGroup {
                name: name.to_string(),
                fields,
            });
        }
    }
    groups
}

fn friendly_datetime_value(label: &str, value: String) -> String {
    if !matches!(label, "拍摄时间" | "数字化时间" | "修改时间") {
        return value;
    }
    NaiveDateTime::parse_from_str(value.trim(), "%Y:%m:%d %H:%M:%S")
        .or_else(|_| NaiveDateTime::parse_from_str(value.trim(), "%Y-%m-%d %H:%M:%S"))
        .map(|parsed| format_friendly_datetime(&parsed))
        .unwrap_or(value)
}

fn field_text(field: &Field, exif: &exif::Exif) -> Option<String> {
    if let Value::Ascii(parts) = &field.value {
        let text = parts
            .iter()
            .filter_map(|bytes| {
                let value = String::from_utf8_lossy(bytes);
                let value = value.trim_matches('\0').trim();
                (!value.is_empty()).then(|| value.to_string())
            })
            .collect::<Vec<_>>()
            .join(", ");
        return (!text.is_empty()).then_some(text);
    }
    let value = field.display_value().with_unit(exif).to_string();
    let value = value.trim().trim_end_matches('\0').trim();
    (!value.is_empty()).then(|| value.to_string())
}

fn editable_has_content(fields: &EditFields) -> bool {
    fields.orientation != 1
        || [
            &fields.description,
            &fields.artist,
            &fields.copyright,
            &fields.software,
            &fields.make,
            &fields.model,
            &fields.lens_make,
            &fields.lens_model,
            &fields.date_time_original,
            &fields.user_comment,
            &fields.iso,
            &fields.f_number,
            &fields.exposure_time,
            &fields.focal_length,
            &fields.focal_length_35mm,
            &fields.gps_latitude,
            &fields.gps_longitude,
            &fields.gps_altitude,
        ]
        .iter()
        .any(|value| !value.trim().is_empty())
}

fn apply_editable_info(info: &mut ImageInfo, fields: &EditFields) {
    info.has_exif = true;
    let text = |value: &str| {
        let value = value.trim();
        (!value.is_empty()).then(|| value.to_string())
    };
    info.make = text(&fields.make);
    info.model = text(&fields.model);
    info.lens = text(&fields.lens_model).or_else(|| text(&fields.lens_make));
    info.iso = fields.iso.trim().parse().ok();
    info.f_number = parse_number(fields.f_number.trim()).ok();
    info.exposure_time = parse_exposure(fields.exposure_time.trim()).ok();
    info.focal_length = parse_number(fields.focal_length.trim()).ok();
    info.focal_length_35mm = fields.focal_length_35mm.trim().parse().ok();
    if (1..=8).contains(&fields.orientation) {
        info.orientation = fields.orientation;
    }
    info.taken_at = parse_exif_datetime(&fields.date_time_original);
    let lat = parse_number(fields.gps_latitude.trim()).ok();
    let lon = parse_number(fields.gps_longitude.trim()).ok();
    if let (Some(lat), Some(lon)) = (lat, lon) {
        info.gps = Some((lat, lon));
    }
}

fn groups_from_editable(fields: &EditFields) -> Vec<ExifGroup> {
    if !editable_has_content(fields) {
        return Vec::new();
    }
    let mut base = Vec::new();
    let mut shooting = Vec::new();
    let mut location = Vec::new();
    let push = |group: &mut Vec<ExifField>, label: &str, value: &str| {
        let value = value.trim();
        if !value.is_empty() {
            group.push(ExifField {
                label: label.to_string(),
                value: value.to_string(),
            });
        }
    };

    push(&mut base, "图像描述", &fields.description);
    push(&mut base, "作者", &fields.artist);
    push(&mut base, "版权", &fields.copyright);
    push(&mut base, "软件", &fields.software);
    push(&mut base, "品牌", &fields.make);
    push(&mut base, "型号", &fields.model);
    push(&mut base, "镜头品牌", &fields.lens_make);
    push(&mut base, "镜头型号", &fields.lens_model);
    if fields.orientation != 1 {
        push(&mut base, "方向", &fields.orientation.to_string());
    }

    push(
        &mut shooting,
        "拍摄时间",
        &friendly_datetime_value("拍摄时间", fields.date_time_original.clone()),
    );
    push(&mut shooting, "时区", &fields.offset_time_original);
    push(&mut shooting, "用户备注", &fields.user_comment);
    push(&mut shooting, "感光度", &fields.iso);
    if let Ok(value) = parse_number(fields.f_number.trim()) {
        push(
            &mut shooting,
            "光圈",
            &format!("f/{}", trim_float(value, 1)),
        );
    }
    push(&mut shooting, "快门速度", &fields.exposure_time);
    if let Ok(value) = parse_number(fields.focal_length.trim()) {
        push(
            &mut shooting,
            "焦距",
            &format!("{} mm", trim_float(value, 1)),
        );
    }
    push(&mut shooting, "35mm 等效焦距", &fields.focal_length_35mm);

    push(&mut location, "纬度", &fields.gps_latitude);
    push(&mut location, "经度", &fields.gps_longitude);
    if let Ok(value) = parse_number(fields.gps_altitude.trim()) {
        push(
            &mut location,
            "海拔",
            &format!("{} m", trim_float(value, 1)),
        );
    }

    let mut groups = Vec::new();
    for (name, fields) in [
        ("基本与设备", base),
        ("拍摄参数", shooting),
        ("位置信息", location),
    ] {
        if !fields.is_empty() {
            groups.push(ExifGroup {
                name: name.to_string(),
                fields,
            });
        }
    }
    groups
}

fn read_exif(path: &Path) -> Result<exif::Exif, String> {
    let file = File::open(path).map_err(|e| format!("无法打开文件：{e}"))?;
    let mut reader = BufReader::new(file);
    Reader::new()
        .continue_on_error(true)
        .read_from_container(&mut reader)
        .or_else(|e| e.distill_partial_result(|_| {}))
        .map_err(|e| format!("未找到可读取的 EXIF：{e}"))
}

fn supports_editable_fallback(path: &Path) -> bool {
    let extension = path
        .extension()
        .map(|value| value.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    matches!(
        extension.as_str(),
        "png" | "webp" | "heic" | "heif" | "hif" | "avif" | "jxl"
    )
}

/// 相机 JPEG 通常内嵌一张 160–1024px 的预览图，缩略图列表优先复用它，
/// 避免为每张小图完整解码 2000 万像素的原始文件。
pub fn read_embedded_thumbnail(path: &Path) -> Option<Vec<u8>> {
    read_embedded_thumbnail_with_orientation(path).map(|(bytes, _)| bytes)
}

/// 返回内嵌 IFD1 缩略图字节及 IFD1 自身的 Orientation（若存在）。
pub fn read_embedded_thumbnail_with_orientation(path: &Path) -> Option<(Vec<u8>, Option<u16>)> {
    let exif = read_exif(path).ok()?;
    let offset = exif
        .get_field(Tag::JPEGInterchangeFormat, In::THUMBNAIL)?
        .value
        .get_uint(0)? as usize;
    let length = exif
        .get_field(Tag::JPEGInterchangeFormatLength, In::THUMBNAIL)?
        .value
        .get_uint(0)? as usize;
    if length == 0 || length > 4 * 1024 * 1024 {
        return None;
    }
    let bytes = exif
        .buf()
        .get(offset..offset.checked_add(length)?)
        .map(|bytes| bytes.to_vec())?;
    let thumb_orientation = exif
        .get_field(Tag::Orientation, In::THUMBNAIL)
        .and_then(|f| f.value.get_uint(0))
        .filter(|v| (1..=8).contains(v))
        .map(|v| v as u16);
    Some((bytes, thumb_orientation))
}

fn find_field(exif: &exif::Exif, tag: Tag) -> Option<&Field> {
    exif.fields()
        .find(|f| f.tag == tag && f.ifd_num == In::PRIMARY)
}

fn find_ascii(exif: &exif::Exif, tag: Tag) -> Option<String> {
    let field = find_field(exif, tag)?;
    ascii_value(field)
}

pub fn make_has_makernote_lens_fallback(make: Option<&str>) -> bool {
    make.is_some_and(|raw| {
        let lower = raw.to_ascii_lowercase();
        lower.contains("panasonic") || lower.contains("leica") || lower.contains("canon")
    })
}

fn find_makernote_lens(exif: &exif::Exif, make: Option<&str>) -> Option<String> {
    let tiff_buf = exif.buf();
    let little_endian = match tiff_buf.get(0..2) {
        Some(b"II") => true,
        Some(b"MM") => false,
        _ => return None,
    };
    let field = find_field(exif, Tag::MakerNote)?;
    let Value::Undefined(bytes, _) = &field.value else {
        return None;
    };
    if bytes.starts_with(b"Panasonic\0\0\0") && bytes.len() >= 14 {
        read_ifd_ascii_tag(&bytes[12..], tiff_buf, little_endian, 0x0051)
    } else if make.is_some_and(|m| m.to_ascii_lowercase().contains("canon")) {
        read_ifd_ascii_tag(bytes, tiff_buf, little_endian, 0x0095)
    } else {
        None
    }
}

fn read_ifd_ascii_tag(
    ifd: &[u8],
    tiff_buf: &[u8],
    little_endian: bool,
    target_tag: u16,
) -> Option<String> {
    let read_u16 = |slice: &[u8], off: usize| -> Option<u16> {
        let bytes: [u8; 2] = slice.get(off..off + 2)?.try_into().ok()?;
        Some(if little_endian {
            u16::from_le_bytes(bytes)
        } else {
            u16::from_be_bytes(bytes)
        })
    };
    let read_u32 = |slice: &[u8], off: usize| -> Option<u32> {
        let bytes: [u8; 4] = slice.get(off..off + 4)?.try_into().ok()?;
        Some(if little_endian {
            u32::from_le_bytes(bytes)
        } else {
            u32::from_be_bytes(bytes)
        })
    };
    let count = read_u16(ifd, 0)? as usize;
    if count > 512 {
        return None;
    }
    let table_end = 2usize.checked_add(count.checked_mul(12)?)?;
    if table_end > ifd.len() {
        return None;
    }
    for i in 0..count {
        let entry_off = 2 + i * 12;
        let entry = ifd.get(entry_off..entry_off + 12)?;
        let tag = read_u16(entry, 0)?;
        let typ = read_u16(entry, 2)?;
        let val_count = read_u32(entry, 4)? as usize;
        if tag != target_tag || typ != 2 || val_count == 0 {
            continue;
        }
        let raw = if val_count <= 4 {
            entry.get(8..8 + val_count)?
        } else {
            if val_count > 256 {
                return None;
            }
            let data_off = read_u32(entry, 8)? as usize;
            let end = data_off.checked_add(val_count)?;
            tiff_buf.get(data_off..end)?
        };
        let trimmed_bytes = raw.split(|b| *b == 0).next().unwrap_or(raw);
        let text = String::from_utf8_lossy(trimmed_bytes);
        let text = text.trim();
        if text.is_empty() || text.chars().any(|c| c.is_control()) {
            return None;
        }
        let upper = text.to_ascii_uppercase();
        if matches!(upper.as_str(), "N/A" | "NO-LENS" | "NONE" | "UNKNOWN") {
            return None;
        }
        return Some(text.to_string());
    }
    None
}

fn ascii_value(field: &Field) -> Option<String> {
    match &field.value {
        Value::Ascii(parts) => parts.first().and_then(|bytes| {
            let text = String::from_utf8_lossy(bytes);
            let text = text.trim_matches('\0').trim();
            if text.is_empty() {
                None
            } else {
                Some(text.to_string())
            }
        }),
        _ => None,
    }
}

fn find_uint(exif: &exif::Exif, tag: Tag) -> Option<u32> {
    find_field(exif, tag)?.value.get_uint(0)
}

fn find_rational(exif: &exif::Exif, tag: Tag) -> Option<f64> {
    let field = find_field(exif, tag)?;
    match &field.value {
        Value::Rational(values) => values
            .first()
            .filter(|v| v.denom != 0)
            .map(|v| v.to_f64())
            .filter(|v| v.is_finite()),
        _ => field.value.get_uint(0).map(f64::from),
    }
}

fn find_gps(exif: &exif::Exif) -> Option<(f64, f64)> {
    let lat = gps_coordinate(exif, Tag::GPSLatitude, Tag::GPSLatitudeRef, 90.0)?;
    let lon = gps_coordinate(exif, Tag::GPSLongitude, Tag::GPSLongitudeRef, 180.0)?;
    Some((lat, lon))
}

fn gps_coordinate(exif: &exif::Exif, coord: Tag, reference: Tag, max_abs: f64) -> Option<f64> {
    let field = find_field(exif, coord)?;
    let values = match &field.value {
        Value::Rational(values) if values.len() >= 3 => values,
        _ => return None,
    };
    if values[0].denom == 0 || values[1].denom == 0 || values[2].denom == 0 {
        return None;
    }
    let degrees = values[0].to_f64() + values[1].to_f64() / 60.0 + values[2].to_f64() / 3600.0;
    if !degrees.is_finite() || degrees < 0.0 || degrees > max_abs {
        return None;
    }
    let ref_text = find_ascii(exif, reference).unwrap_or_default();
    let ref_char = ref_text.trim().to_ascii_uppercase().chars().next();
    if ref_char.is_none() && degrees == 0.0 {
        return None;
    }
    let sign = match ref_char {
        Some('S') | Some('W') => -1.0,
        _ => 1.0,
    };
    Some(degrees * sign)
}

fn is_noise_tag(tag: Tag) -> bool {
    matches!(
        tag,
        Tag::StripOffsets
            | Tag::StripByteCounts
            | Tag::RowsPerStrip
            | Tag::JPEGInterchangeFormat
            | Tag::JPEGInterchangeFormatLength
    )
}

fn tag_label(name: &str) -> &str {
    match name {
        "Make" => "品牌",
        "Model" => "型号",
        "LensMake" => "镜头品牌",
        "LensModel" => "镜头型号",
        "LensInfo" => "镜头参数",
        "LensSerialNumber" => "镜头序列号",
        "SerialNumber" => "机身序列号",
        "OwnerName" => "相机所有者",
        "ImageDescription" => "图像描述",
        "Artist" => "作者",
        "Copyright" => "版权",
        "Software" => "软件",
        "DateTime" => "修改时间",
        "DateTimeOriginal" => "拍摄时间",
        "DateTimeDigitized" => "数字化时间",
        "OffsetTimeOriginal" => "时区",
        "ExposureTime" => "快门速度",
        "FNumber" => "光圈",
        "ApertureValue" => "光圈值",
        "MaxApertureValue" => "最大光圈",
        "ShutterSpeedValue" => "快门速度值",
        "ISO" => "ISO",
        "ISOSpeed" => "ISO 速度",
        "PhotographicSensitivity" => "ISO",
        "ExposureProgram" => "曝光程序",
        "ExposureMode" => "曝光模式",
        "ExposureBiasValue" => "曝光补偿",
        "MeteringMode" => "测光模式",
        "Flash" => "闪光灯",
        "FocalLength" => "焦距",
        "FocalLengthIn35mmFilm" => "35mm 等效焦距",
        "WhiteBalance" => "白平衡",
        "LightSource" => "光源",
        "SceneCaptureType" => "场景类型",
        "Contrast" => "对比度",
        "Saturation" => "饱和度",
        "Sharpness" => "锐度",
        "DigitalZoomRatio" => "数码变焦",
        "SubjectDistance" => "主体距离",
        "Orientation" => "方向",
        "ResolutionUnit" => "分辨率单位",
        "XResolution" => "水平分辨率",
        "YResolution" => "垂直分辨率",
        "ColorSpace" => "色彩空间",
        "PixelXDimension" => "像素宽度",
        "PixelYDimension" => "像素高度",
        "ImageWidth" => "图像宽度",
        "ImageHeight" => "图像高度",
        "BitsPerSample" => "位深",
        "Compression" => "压缩方式",
        "ColorModel" => "色彩模式",
        "GPSLatitude" => "纬度",
        "GPSLongitude" => "经度",
        "GPSAltitude" => "海拔",
        "GPSAltitudeRef" => "海拔参考",
        "GPSVersionID" => "GPS 版本",
        "GPSTimeStamp" => "GPS 时间",
        "GPSDateStamp" => "GPS 日期",
        "GPSImgDirection" => "拍摄方向",
        "GPSSpeed" => "速度",
        "GPSProcessingMethod" => "定位方式",
        "ExifVersion" => "EXIF 版本",
        "FlashpixVersion" => "Flashpix 版本",
        "UserComment" => "用户备注",
        "ImageUniqueID" => "图像唯一 ID",
        "InteroperabilityIndex" => "互操作性索引",
        other => other,
    }
}

fn detect_file_extension(path: &Path, bytes: &[u8]) -> Result<FileExtension, String> {
    let mut cursor = std::io::Cursor::new(bytes);
    if let Some(detected) = FileExtension::auto_detect(&mut cursor) {
        return Ok(match detected {
            FileExtension::PNG { .. } => FileExtension::PNG {
                as_zTXt_chunk: false,
            },
            other => other,
        });
    }
    let ext = path
        .extension()
        .map(|s| s.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    match ext.as_str() {
        "jpg" | "jpeg" => Ok(FileExtension::JPEG),
        "png" => Ok(FileExtension::PNG {
            as_zTXt_chunk: false,
        }),
        "tif" | "tiff" => Ok(FileExtension::TIFF),
        "webp" => Ok(FileExtension::WEBP),
        "heic" | "heif" | "hif" | "avif" => Ok(FileExtension::HEIF),
        "jxl" => Ok(FileExtension::JXL),
        _ => Err(format!("不支持的图片格式：{ext}")),
    }
}

fn load_metadata_from_bytes(
    path: &Path,
    bytes: &[u8],
) -> Result<(Metadata, FileExtension), String> {
    let file_ext = detect_file_extension(path, bytes)?;
    if matches!(file_ext, FileExtension::NAKED_JXL) {
        return Ok((Metadata::new(), file_ext));
    }
    let buf = bytes.to_vec();
    match Metadata::new_from_vec(&buf, file_ext) {
        Ok(meta) => Ok((meta, file_ext)),
        Err(error) if is_missing_metadata(&error) => Ok((Metadata::new(), file_ext)),
        Err(error) => Err(format!("无法解析 EXIF：{error}")),
    }
}

fn load_metadata(path: &Path) -> Result<Metadata, String> {
    let bytes = fs::read(path).map_err(|e| format!("无法读取文件：{e}"))?;
    load_metadata_from_bytes(path, &bytes).map(|(meta, _)| meta)
}

fn is_missing_metadata(error: &std::io::Error) -> bool {
    let text = error.to_string();
    [
        "No EXIF data found",
        "No metadata found",
        "No EXIF item found",
        "No meta box found",
        "No iinf box found",
        "No iloc box found",
        "Expected first chunk of WebP",
        "No EXIF chunk according to VP8X",
        "Simple JXL codestream",
    ]
    .iter()
    .any(|marker| text.contains(marker))
        || error.kind() == std::io::ErrorKind::UnexpectedEof
}

pub fn read_editable(path: &Path) -> Result<EditFields, String> {
    let meta = load_metadata(path)?;
    let mut fields = EditFields {
        orientation: 1,
        ..Default::default()
    };

    fields.description = string_tag(&meta, &ExifTag::ImageDescription(String::new()));
    fields.artist = string_tag(&meta, &ExifTag::Artist(String::new()));
    fields.copyright = string_tag(&meta, &ExifTag::Copyright(String::new()));
    fields.software = string_tag(&meta, &ExifTag::Software(String::new()));
    fields.make = string_tag(&meta, &ExifTag::Make(String::new()));
    fields.model = string_tag(&meta, &ExifTag::Model(String::new()));
    fields.lens_make = string_tag(&meta, &ExifTag::LensMake(String::new()));
    fields.lens_model = string_tag(&meta, &ExifTag::LensModel(String::new()));
    if fields.lens_model.trim().is_empty()
        && let Ok(exif) = read_exif(path)
        && let Some(lens) = find_makernote_lens(
            &exif,
            (!fields.make.trim().is_empty()).then_some(fields.make.as_str()),
        )
    {
        fields.lens_model = lens;
    }
    fields.date_time_original = string_tag(&meta, &ExifTag::DateTimeOriginal(String::new()));
    fields.offset_time_original = string_tag(&meta, &ExifTag::OffsetTimeOriginal(String::new()));
    fields.user_comment = user_comment_tag(&meta);

    if let Some(v) = u16_tag(&meta, &ExifTag::ISO(Vec::new())).and_then(|v| v.first().copied()) {
        fields.iso = v.to_string();
    } else if let Some(v) =
        u32_tag(&meta, &ExifTag::ISOSpeed(Vec::new())).and_then(|v| v.first().copied())
    {
        fields.iso = v.to_string();
    }
    if let Some(v) =
        rational_tag(&meta, &ExifTag::FNumber(Vec::new())).and_then(|v| v.into_iter().next())
    {
        let f = f64::from(v);
        if f.is_finite() {
            fields.f_number = trim_float(f, 2);
        }
    }
    if let Some(v) =
        rational_tag(&meta, &ExifTag::ExposureTime(Vec::new())).and_then(|v| v.into_iter().next())
    {
        let seconds = f64::from(v);
        if seconds.is_finite() && seconds > 0.0 {
            fields.exposure_time = format_editable_exposure(seconds);
        }
    }
    if let Some(v) =
        rational_tag(&meta, &ExifTag::FocalLength(Vec::new())).and_then(|v| v.into_iter().next())
    {
        let fl = f64::from(v);
        if fl.is_finite() {
            fields.focal_length = trim_float(fl, 2);
        }
    }
    if let Some(v) = u16_tag(&meta, &ExifTag::FocalLengthIn35mmFormat(Vec::new()))
        .and_then(|v| v.first().copied())
    {
        fields.focal_length_35mm = v.to_string();
    }
    if let Some(v) =
        u16_tag(&meta, &ExifTag::Orientation(Vec::new())).and_then(|v| v.first().copied())
        && (1..=8).contains(&v)
    {
        fields.orientation = v;
    }

    let lat = rational_tag(&meta, &ExifTag::GPSLatitude(Vec::new()));
    let lat_ref = string_tag(&meta, &ExifTag::GPSLatitudeRef(String::new()));
    if let Some(values) = lat
        && values.len() >= 3
        && let Some(mut value) = dms_to_decimal(&values)
    {
        if lat_ref.trim().to_ascii_uppercase().starts_with('S') {
            value = -value;
        }
        if value.is_finite()
            && (-90.0..=90.0).contains(&value)
            && (!lat_ref.trim().is_empty() || value != 0.0)
        {
            fields.gps_latitude = trim_float(value, 6);
        }
    }
    let lon = rational_tag(&meta, &ExifTag::GPSLongitude(Vec::new()));
    let lon_ref = string_tag(&meta, &ExifTag::GPSLongitudeRef(String::new()));
    if let Some(values) = lon
        && values.len() >= 3
        && let Some(mut value) = dms_to_decimal(&values)
    {
        if lon_ref.trim().to_ascii_uppercase().starts_with('W') {
            value = -value;
        }
        if value.is_finite()
            && (-180.0..=180.0).contains(&value)
            && (!lon_ref.trim().is_empty() || value != 0.0)
        {
            fields.gps_longitude = trim_float(value, 6);
        }
    }
    if let Some(values) = rational_tag(&meta, &ExifTag::GPSAltitude(Vec::new()))
        && let Some(v) = values.into_iter().next()
    {
        let mut meters = f64::from(v);
        let below = u8_tag(&meta, &ExifTag::GPSAltitudeRef(Vec::new()))
            .and_then(|v| v.first().copied())
            .unwrap_or(0)
            == 1;
        if below {
            meters = -meters;
        }
        fields.gps_altitude = trim_float(meters, 1);
    }

    Ok(fields)
}

pub struct SaveOutcome {
    pub backup: Option<PathBuf>,
}

fn format_editable_exposure(seconds: f64) -> String {
    if seconds > 0.0 && seconds < 1.0 {
        let inv = 1.0 / seconds;
        let denom = inv.round();
        if denom >= 2.0 && (inv - denom).abs() < 1e-3 {
            return format!("1/{}", denom as u64);
        }
        return trim_float(seconds, 4);
    }
    trim_float(seconds, 3)
}

fn create_backup_copy(path: &Path) -> Result<PathBuf, String> {
    let file_name = path
        .file_name()
        .map(|v| v.to_string_lossy().to_string())
        .unwrap_or_else(|| "image".to_string());
    let stamp = Local::now().format("%Y%m%d-%H%M%S");
    let mut backup_path = path.with_file_name(format!("{file_name}.{stamp}.bak"));
    let mut index = 1;
    while backup_path.exists() {
        backup_path = path.with_file_name(format!("{file_name}.{stamp}-{index}.bak"));
        index += 1;
    }
    fs::copy(path, &backup_path).map_err(|e| format!("创建备份失败：{e}"))?;
    Ok(backup_path)
}

fn write_bytes_atomically(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let seq = WRITE_TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let file_name = path
        .file_name()
        .map(|v| v.to_string_lossy().to_string())
        .unwrap_or_else(|| "image".to_string());
    let tmp = path.with_file_name(format!(
        "{file_name}.lumina-tmp-{}-{seq}",
        std::process::id()
    ));
    let write_res = (|| -> Result<(), String> {
        let mut file = File::create(&tmp).map_err(|e| format!("无法创建临时文件：{e}"))?;
        std::io::Write::write_all(&mut file, bytes)
            .map_err(|e| format!("写入临时文件失败：{e}"))?;
        file.sync_all()
            .map_err(|e| format!("同步临时文件失败：{e}"))?;
        drop(file);
        fs::rename(&tmp, path).map_err(|e| format!("替换目标文件失败：{e}"))
    })();
    if let Err(err) = write_res {
        let _ = fs::remove_file(&tmp);
        return Err(err);
    }
    Ok(())
}

fn has_relocatable_makernote(meta: &Metadata) -> bool {
    let Some(ExifTag::MakerNote(bytes)) = meta.get_tag(&ExifTag::MakerNote(Vec::new())).next()
    else {
        return false;
    };
    if bytes.starts_with(b"Panasonic\0\0\0") {
        return true;
    }
    let make = string_tag(meta, &ExifTag::Make(String::new())).to_ascii_lowercase();
    make.contains("canon") || make.contains("olympus") || make.contains("sony")
}

fn preserve_lens_and_drop_unsafe_makernote(
    path: &Path,
    meta: &mut Metadata,
    allow_lens_fill: bool,
) {
    if !has_relocatable_makernote(meta) {
        return;
    }
    if allow_lens_fill
        && string_tag(meta, &ExifTag::LensModel(String::new()))
            .trim()
            .is_empty()
        && let Ok(exif) = read_exif(path)
        && let Some(lens) = find_makernote_lens(
            &exif,
            Some(&string_tag(meta, &ExifTag::Make(String::new()))),
        )
    {
        meta.set_tag(ExifTag::LensModel(lens));
    }
    // little_exif relocates IFD offsets without patching TIFF-relative MakerNote pointers.
    meta.remove_tag_by_hex_group(0x927c, ExifTagGroup::EXIF);
}

fn finalize_and_write_metadata(
    path: &Path,
    mut file_bytes: Vec<u8>,
    file_ext: FileExtension,
    meta: &Metadata,
    make_backup: bool,
    already_stripped: bool,
) -> Result<SaveOutcome, String> {
    if matches!(file_ext, FileExtension::NAKED_JXL) {
        return Err("裸 JXL 码流不支持写入 EXIF 容器元数据".to_string());
    }
    if matches!(file_ext, FileExtension::WEBP) && file_bytes.len() % 2 != 0 {
        return Err("WebP 文件长度为奇数，不符合 RIFF 对齐要求，已取消写入".to_string());
    }
    let has_tags = meta.into_iter().count() > 0;
    if has_tags {
        if matches!(file_ext, FileExtension::JPEG) {
            let encoded = meta.encode().map_err(|e| format!("编码 EXIF 失败：{e}"))?;
            if encoded.len() > 65_527 {
                return Err("EXIF 数据超过 JPEG APP1 64KB 上限，已取消写入以防损坏文件".to_string());
            }
        }
        meta.write_to_vec(&mut file_bytes, file_ext)
            .map_err(|e| format!("写入 EXIF 失败：{e}"))?;
    } else if !already_stripped
        && let Err(err) = Metadata::clear_metadata(&mut file_bytes, file_ext)
        && !is_missing_metadata(&err)
    {
        return Err(format!("清空 EXIF 失败：{err}"));
    }
    let backup = if make_backup {
        Some(create_backup_copy(path)?)
    } else {
        None
    };
    if let Err(err) = write_bytes_atomically(path, &file_bytes) {
        if let Some(bak) = &backup {
            return Err(format!("{err}（备份保存在 {}）", bak.display()));
        }
        return Err(err);
    }
    Ok(SaveOutcome { backup })
}

pub fn save_edits(
    path: &Path,
    fields: &EditFields,
    make_backup: bool,
) -> Result<SaveOutcome, String> {
    save_edits_with_baseline(path, fields, None, make_backup)
}

pub fn save_edits_with_baseline(
    path: &Path,
    fields: &EditFields,
    baseline: Option<&EditFields>,
    make_backup: bool,
) -> Result<SaveOutcome, String> {
    let file_bytes = fs::read(path).map_err(|e| format!("无法读取原文件：{e}"))?;
    let (mut meta, file_ext) = load_metadata_from_bytes(path, &file_bytes)
        .map_err(|e| format!("无法读取现有 EXIF，已取消写入：{e}"))?;

    if (&meta).into_iter().count() == 0
        && let Ok(groups) = read_image_details(path)
        && groups.iter().any(|g| !g.fields.is_empty())
    {
        return Err("该文件的 EXIF 结构无法被安全解析，已取消写入以避免损坏数据。".to_string());
    }

    validate_fields(fields)?;

    let changed = |pick: fn(&EditFields) -> &String| -> bool {
        baseline.is_none_or(|orig| pick(fields) != pick(orig))
    };

    if changed(|f| &f.description) {
        set_or_remove_string(&mut meta, fields.description.trim(), |v| {
            ExifTag::ImageDescription(v)
        });
    }
    if changed(|f| &f.artist) {
        set_or_remove_string(&mut meta, fields.artist.trim(), ExifTag::Artist);
    }
    if changed(|f| &f.copyright) {
        set_or_remove_string(&mut meta, fields.copyright.trim(), ExifTag::Copyright);
    }
    if changed(|f| &f.software) {
        set_or_remove_string(&mut meta, fields.software.trim(), ExifTag::Software);
    }
    if changed(|f| &f.make) {
        set_or_remove_string(&mut meta, fields.make.trim(), ExifTag::Make);
    }
    if changed(|f| &f.model) {
        set_or_remove_string(&mut meta, fields.model.trim(), ExifTag::Model);
    }
    if changed(|f| &f.lens_make) {
        set_or_remove_string(&mut meta, fields.lens_make.trim(), ExifTag::LensMake);
    }
    let lens_model_changed = changed(|f| &f.lens_model);
    if lens_model_changed {
        set_or_remove_string(&mut meta, fields.lens_model.trim(), ExifTag::LensModel);
    }
    if changed(|f| &f.date_time_original) {
        let dt = fields.date_time_original.trim();
        set_or_remove_string(&mut meta, dt, ExifTag::DateTimeOriginal);
        if dt.is_empty() {
            meta.remove_tag(ExifTag::CreateDate(String::new()));
        } else {
            meta.set_tag(ExifTag::CreateDate(dt.to_string()));
            if meta
                .get_tag(&ExifTag::ModifyDate(String::new()))
                .next()
                .is_some()
            {
                meta.set_tag(ExifTag::ModifyDate(dt.to_string()));
            }
        }
    }
    if changed(|f| &f.offset_time_original) {
        let tz = fields.offset_time_original.trim();
        set_or_remove_string(&mut meta, tz, ExifTag::OffsetTimeOriginal);
        if tz.is_empty() {
            meta.remove_tag(ExifTag::OffsetTimeDigitized(String::new()));
            meta.remove_tag(ExifTag::OffsetTime(String::new()));
        } else {
            if meta
                .get_tag(&ExifTag::OffsetTimeDigitized(String::new()))
                .next()
                .is_some()
            {
                meta.set_tag(ExifTag::OffsetTimeDigitized(tz.to_string()));
            }
            if meta
                .get_tag(&ExifTag::OffsetTime(String::new()))
                .next()
                .is_some()
            {
                meta.set_tag(ExifTag::OffsetTime(tz.to_string()));
            }
        }
    }

    if changed(|f| &f.user_comment) {
        let text = fields.user_comment.trim();
        if text.is_empty() {
            meta.remove_tag(ExifTag::UserComment(Vec::new()));
        } else if text.is_ascii() {
            let mut raw = b"ASCII\0\0\0".to_vec();
            raw.extend_from_slice(text.as_bytes());
            meta.set_tag(ExifTag::UserComment(raw));
        } else {
            let mut raw = b"UNICODE\0".to_vec();
            let big = meta.get_endian() == Endian::Big;
            for code_unit in text.encode_utf16() {
                if big {
                    raw.extend_from_slice(&code_unit.to_be_bytes());
                } else {
                    raw.extend_from_slice(&code_unit.to_le_bytes());
                }
            }
            meta.set_tag(ExifTag::UserComment(raw));
        }
    }

    if changed(|f| &f.iso) {
        if fields.iso.trim().is_empty() {
            meta.remove_tag(ExifTag::ISO(Vec::new()));
            meta.remove_tag(ExifTag::ISOSpeed(Vec::new()));
        } else {
            let iso: u32 = fields
                .iso
                .trim()
                .parse()
                .map_err(|_| "ISO 必须是正整数".to_string())?;
            if let Ok(iso16) = u16::try_from(iso) {
                meta.set_tag(ExifTag::ISO(vec![iso16]));
            } else {
                meta.set_tag(ExifTag::ISO(vec![u16::MAX]));
                meta.set_tag(ExifTag::ISOSpeed(vec![iso]));
                meta.set_tag(ExifTag::RecommendedExposureIndex(vec![iso]));
            }
        }
    }

    if changed(|f| &f.f_number) {
        set_or_remove_rational(&mut meta, fields.f_number.trim(), ExifTag::FNumber)?;
    }
    if changed(|f| &f.exposure_time) {
        set_exposure(&mut meta, fields.exposure_time.trim())?;
    }
    if changed(|f| &f.focal_length) {
        set_or_remove_rational(&mut meta, fields.focal_length.trim(), ExifTag::FocalLength)?;
    }

    if changed(|f| &f.focal_length_35mm) {
        if fields.focal_length_35mm.trim().is_empty() {
            meta.remove_tag(ExifTag::FocalLengthIn35mmFormat(Vec::new()));
        } else {
            let value: u16 = fields
                .focal_length_35mm
                .trim()
                .parse()
                .map_err(|_| "35mm 等效焦距必须是整数".to_string())?;
            meta.set_tag(ExifTag::FocalLengthIn35mmFormat(vec![value]));
        }
    }

    if baseline.is_none_or(|orig| fields.orientation != orig.orientation) {
        if fields.orientation == 0 {
            meta.remove_tag(ExifTag::Orientation(Vec::new()));
        } else {
            meta.set_tag(ExifTag::Orientation(vec![fields.orientation]));
        }
    }

    let gps_changed = baseline.is_none_or(|orig| {
        fields.gps_latitude != orig.gps_latitude
            || fields.gps_longitude != orig.gps_longitude
            || fields.gps_altitude != orig.gps_altitude
    });
    if gps_changed {
        set_gps(
            &mut meta,
            fields.gps_latitude.trim(),
            fields.gps_longitude.trim(),
            fields.gps_altitude.trim(),
        )?;
    }

    preserve_lens_and_drop_unsafe_makernote(path, &mut meta, !lens_model_changed);
    finalize_and_write_metadata(path, file_bytes, file_ext, &meta, make_backup, false)
}

/// 真正全量隐私脱敏：清除 EXIF/GPS/MakerNote/IFD1 缩略图/序列号/时间/XMP/IPTC/COM/PNG 文本块，
/// 仅保留渲染必需的方向、尺寸、分辨率、色彩空间与 ICC Profile，并原子写回。
pub fn strip_all_privacy(path: &Path, make_backup: bool) -> Result<SaveOutcome, String> {
    let mut file_bytes = fs::read(path).map_err(|e| format!("无法读取原文件：{e}"))?;
    let (old_meta, file_ext) = load_metadata_from_bytes(path, &file_bytes).unwrap_or_else(|_| {
        (
            Metadata::new(),
            detect_file_extension(path, &file_bytes).unwrap_or(FileExtension::JPEG),
        )
    });

    let mut clean_meta = Metadata::new();
    for tag in [
        ExifTag::Orientation(Vec::new()),
        ExifTag::ColorSpace(Vec::new()),
        ExifTag::ExifImageWidth(Vec::new()),
        ExifTag::ExifImageHeight(Vec::new()),
        ExifTag::XResolution(Vec::new()),
        ExifTag::YResolution(Vec::new()),
        ExifTag::ResolutionUnit(Vec::new()),
    ] {
        if let Some(val) = old_meta.get_tag(&tag).next().cloned() {
            clean_meta.set_tag(val);
        }
    }
    // Fallback to kamadak-exif for Orientation when an earlier APP1 (e.g. XMP) hid EXIF from little_exif.
    if clean_meta
        .get_tag(&ExifTag::Orientation(Vec::new()))
        .next()
        .is_none()
        && let Ok(exif) = read_exif(path)
        && let Some(orient) = find_uint(&exif, Tag::Orientation).filter(|v| (1..=8).contains(v))
    {
        clean_meta.set_tag(ExifTag::Orientation(vec![orient as u16]));
    }

    match file_ext {
        FileExtension::JPEG => {
            file_bytes = strip_jpeg_metadata_segments(&file_bytes)?;
        }
        FileExtension::PNG { .. } => {
            file_bytes = strip_png_metadata_chunks(&file_bytes)?;
        }
        other => {
            let _ = Metadata::clear_metadata(&mut file_bytes, other);
        }
    }

    finalize_and_write_metadata(path, file_bytes, file_ext, &clean_meta, make_backup, true)
}

fn strip_jpeg_metadata_segments(bytes: &[u8]) -> Result<Vec<u8>, String> {
    if bytes.len() < 4 || bytes[0] != 0xFF || bytes[1] != 0xD8 {
        return Err("不是有效的 JPEG 文件".to_string());
    }
    let mut out = Vec::with_capacity(bytes.len());
    out.extend_from_slice(&bytes[..2]);
    let mut pos = 2usize;
    while pos < bytes.len() {
        if bytes[pos] != 0xFF {
            out.extend_from_slice(&bytes[pos..]);
            break;
        }
        let mut marker_pos = pos;
        while marker_pos < bytes.len() && bytes[marker_pos] == 0xFF {
            marker_pos += 1;
        }
        if marker_pos >= bytes.len() {
            out.extend_from_slice(&bytes[pos..]);
            break;
        }
        let marker = bytes[marker_pos];
        // Start of Scan / End of Image: copy rest verbatim.
        if marker == 0xDA || marker == 0xD9 {
            out.extend_from_slice(&bytes[pos..]);
            break;
        }
        // Standalone markers (TEM, RST0..7, SOI)
        if marker == 0x01 || (0xD0..=0xD8).contains(&marker) {
            out.extend_from_slice(&bytes[pos..=marker_pos]);
            pos = marker_pos + 1;
            continue;
        }
        if marker_pos + 2 >= bytes.len() {
            out.extend_from_slice(&bytes[pos..]);
            break;
        }
        let seg_len = u16::from_be_bytes([bytes[marker_pos + 1], bytes[marker_pos + 2]]) as usize;
        let seg_end = marker_pos + 1 + seg_len;
        if seg_len < 2 || seg_end > bytes.len() {
            out.extend_from_slice(&bytes[pos..]);
            break;
        }
        // Strip APP1 (EXIF/XMP), APP12 (Ducky/Photoshop), APP13 (IPTC/IRB), COM (0xFE).
        // Preserve APP0 (JFIF), APP2 (ICC_PROFILE), DQT, DHT, SOF*, DRI, etc.
        let strip = matches!(marker, 0xE1 | 0xEC | 0xED | 0xFE);
        if !strip {
            out.extend_from_slice(&bytes[pos..seg_end]);
        }
        pos = seg_end;
    }
    Ok(out)
}

fn strip_png_metadata_chunks(bytes: &[u8]) -> Result<Vec<u8>, String> {
    const PNG_SIG: [u8; 8] = [0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A];
    if bytes.len() < 8 || bytes[..8] != PNG_SIG {
        return Err("不是有效的 PNG 文件".to_string());
    }
    let mut out = Vec::with_capacity(bytes.len());
    out.extend_from_slice(&PNG_SIG);
    let mut pos = 8usize;
    while pos + 12 <= bytes.len() {
        let len = u32::from_be_bytes([bytes[pos], bytes[pos + 1], bytes[pos + 2], bytes[pos + 3]])
            as usize;
        let chunk_type = &bytes[pos + 4..pos + 8];
        let Some(end) = pos.checked_add(12 + len) else {
            return Err("PNG 块长度溢出".to_string());
        };
        if end > bytes.len() {
            return Err("PNG 文件已截断".to_string());
        }
        let strip = matches!(chunk_type, b"eXIf" | b"tEXt" | b"iTXt" | b"zTXt");
        if !strip {
            out.extend_from_slice(&bytes[pos..end]);
        }
        pos = end;
        if chunk_type == b"IEND" {
            break;
        }
    }
    Ok(out)
}

fn validate_fields(fields: &EditFields) -> Result<(), String> {
    if !fields.iso.trim().is_empty() {
        fields
            .iso
            .trim()
            .parse::<u32>()
            .map_err(|_| "ISO 必须是正整数".to_string())?;
    }
    if !fields.f_number.trim().is_empty() {
        let v = parse_number(fields.f_number.trim().trim_start_matches("f/"))
            .map_err(|_| "光圈必须是有效数字".to_string())?;
        if !v.is_finite() || !(0.0..=128.0).contains(&v) {
            return Err("光圈值应在 0–128 之间".to_string());
        }
    }
    if !fields.exposure_time.trim().is_empty() {
        let v = parse_exposure(fields.exposure_time.trim())?;
        if !v.is_finite() || v <= 0.0 {
            return Err("快门速度必须大于 0".to_string());
        }
    }
    if !fields.focal_length.trim().is_empty() {
        let v = parse_number(fields.focal_length.trim())
            .map_err(|_| "焦距必须是有效数字".to_string())?;
        if !v.is_finite() || !(0.0..=10000.0).contains(&v) {
            return Err("焦距超出合理范围".to_string());
        }
    }
    if !fields.focal_length_35mm.trim().is_empty() {
        fields
            .focal_length_35mm
            .trim()
            .parse::<u16>()
            .map_err(|_| "35mm 等效焦距必须是整数".to_string())?;
    }
    if !fields.date_time_original.trim().is_empty() {
        NaiveDateTime::parse_from_str(fields.date_time_original.trim(), "%Y:%m:%d %H:%M:%S")
            .map_err(|_| "拍摄时间格式应为 YYYY:MM:DD HH:MM:SS".to_string())?;
    }
    if fields.orientation > 8 {
        return Err("方向必须是 1–8".to_string());
    }
    let lat = fields.gps_latitude.trim();
    let lon = fields.gps_longitude.trim();
    if lat.is_empty() != lon.is_empty() {
        return Err("纬度和经度需要同时填写或同时留空".to_string());
    }
    if !lat.is_empty() {
        let lat_value = parse_number(lat).map_err(|_| "纬度必须是十进制数字".to_string())?;
        let lon_value = parse_number(lon).map_err(|_| "经度必须是十进制数字".to_string())?;
        if !lat_value.is_finite() || !(-90.0..=90.0).contains(&lat_value) {
            return Err("纬度应在 -90 到 90 之间".to_string());
        }
        if !lon_value.is_finite() || !(-180.0..=180.0).contains(&lon_value) {
            return Err("经度应在 -180 到 180 之间".to_string());
        }
    }
    if !fields.gps_altitude.trim().is_empty() {
        let alt = parse_number(fields.gps_altitude.trim())
            .map_err(|_| "海拔必须是有效数字".to_string())?;
        if !alt.is_finite() {
            return Err("海拔必须是有效数字".to_string());
        }
    }
    Ok(())
}

fn string_tag(meta: &Metadata, tag: &ExifTag) -> String {
    match meta.get_tag(tag).next() {
        Some(ExifTag::Artist(v))
        | Some(ExifTag::Copyright(v))
        | Some(ExifTag::ImageDescription(v))
        | Some(ExifTag::Software(v))
        | Some(ExifTag::Make(v))
        | Some(ExifTag::Model(v))
        | Some(ExifTag::LensMake(v))
        | Some(ExifTag::LensModel(v))
        | Some(ExifTag::DateTimeOriginal(v))
        | Some(ExifTag::OffsetTimeOriginal(v))
        | Some(ExifTag::GPSLatitudeRef(v))
        | Some(ExifTag::GPSLongitudeRef(v)) => v.trim_matches('\0').trim().to_string(),
        _ => String::new(),
    }
}

fn user_comment_tag(meta: &Metadata) -> String {
    match meta.get_tag(&ExifTag::UserComment(Vec::new())).next() {
        Some(ExifTag::UserComment(raw)) => {
            if raw.len() >= 8 && &raw[..8] == b"UNICODE\0" {
                let body = &raw[8..];
                let (slice, big_endian) = if body.starts_with(&[0xFE, 0xFF]) {
                    (&body[2..], true)
                } else if body.starts_with(&[0xFF, 0xFE]) {
                    (&body[2..], false)
                } else {
                    (body, meta.get_endian() == Endian::Big)
                };
                let units: Vec<u16> = slice
                    .chunks_exact(2)
                    .map(|c| {
                        if big_endian {
                            u16::from_be_bytes([c[0], c[1]])
                        } else {
                            u16::from_le_bytes([c[0], c[1]])
                        }
                    })
                    .collect();
                return String::from_utf16_lossy(&units)
                    .trim_matches('\0')
                    .trim()
                    .to_string();
            }
            let body = if raw.len() >= 8 && &raw[..8] == b"ASCII\0\0\0" {
                &raw[8..]
            } else {
                raw.as_slice()
            };
            String::from_utf8_lossy(body)
                .trim_matches('\0')
                .trim()
                .to_string()
        }
        _ => String::new(),
    }
}

fn u16_tag(meta: &Metadata, tag: &ExifTag) -> Option<Vec<u16>> {
    match meta.get_tag(tag).next() {
        Some(ExifTag::ISO(v))
        | Some(ExifTag::Orientation(v))
        | Some(ExifTag::FocalLengthIn35mmFormat(v)) => Some(v.clone()),
        _ => None,
    }
}

fn u32_tag(meta: &Metadata, tag: &ExifTag) -> Option<Vec<u32>> {
    match meta.get_tag(tag).next() {
        Some(ExifTag::ISOSpeed(v)) | Some(ExifTag::RecommendedExposureIndex(v)) => Some(v.clone()),
        _ => None,
    }
}

fn u8_tag(meta: &Metadata, tag: &ExifTag) -> Option<Vec<u8>> {
    match meta.get_tag(tag).next() {
        Some(ExifTag::GPSAltitudeRef(v)) | Some(ExifTag::GPSVersionID(v)) => Some(v.clone()),
        _ => None,
    }
}

fn rational_tag(meta: &Metadata, tag: &ExifTag) -> Option<Vec<uR64>> {
    match meta.get_tag(tag).next() {
        Some(ExifTag::FNumber(v))
        | Some(ExifTag::ExposureTime(v))
        | Some(ExifTag::FocalLength(v))
        | Some(ExifTag::GPSLatitude(v))
        | Some(ExifTag::GPSLongitude(v))
        | Some(ExifTag::GPSAltitude(v)) => Some(v.clone()),
        _ => None,
    }
}

fn set_or_remove_string<F>(meta: &mut Metadata, value: &str, ctor: F)
where
    F: Fn(String) -> ExifTag,
{
    if value.is_empty() {
        meta.remove_tag(ctor(String::new()));
    } else {
        meta.set_tag(ctor(value.to_string()));
    }
}

fn set_or_remove_rational<F>(meta: &mut Metadata, value: &str, ctor: F) -> Result<(), String>
where
    F: Fn(Vec<uR64>) -> ExifTag,
{
    if value.is_empty() {
        meta.remove_tag(ctor(Vec::new()));
        return Ok(());
    }
    let number = parse_number(value.trim_start_matches("f/"))
        .map_err(|_| format!("“{value}”不是有效的数字"))?;
    meta.set_tag(ctor(vec![uR64::from(number)]));
    Ok(())
}

fn set_exposure(meta: &mut Metadata, value: &str) -> Result<(), String> {
    if value.is_empty() {
        meta.remove_tag(ExifTag::ExposureTime(Vec::new()));
        return Ok(());
    }
    let seconds = parse_exposure(value)?;
    meta.set_tag(ExifTag::ExposureTime(vec![uR64::from(seconds)]));
    Ok(())
}

fn parse_exposure(value: &str) -> Result<f64, String> {
    if let Some((num, denom)) = value.split_once('/') {
        let num: f64 = num
            .trim()
            .parse()
            .map_err(|_| "快门速度格式应为 1/125 或秒数".to_string())?;
        let denom: f64 = denom
            .trim()
            .parse()
            .map_err(|_| "快门速度格式应为 1/125 或秒数".to_string())?;
        if !num.is_finite() || !denom.is_finite() || denom <= 0.0 || num <= 0.0 {
            return Err("快门速度必须大于 0".to_string());
        }
        Ok(num / denom)
    } else {
        let seconds: f64 = value
            .trim_end_matches('s')
            .trim()
            .parse()
            .map_err(|_| "快门速度格式应为 1/125 或秒数".to_string())?;
        if !seconds.is_finite() || seconds <= 0.0 {
            return Err("快门速度必须大于 0".to_string());
        }
        Ok(seconds)
    }
}

fn parse_number(value: &str) -> Result<f64, std::num::ParseFloatError> {
    value.trim().parse()
}

fn dms_to_decimal(values: &[uR64]) -> Option<f64> {
    if values[0].nominator == 0 && values[0].denominator == 0 {
        return None;
    }
    if values[0].denominator == 0 || values[1].denominator == 0 || values[2].denominator == 0 {
        return None;
    }
    let val = f64::from(values[0].clone())
        + f64::from(values[1].clone()) / 60.0
        + f64::from(values[2].clone()) / 3600.0;
    val.is_finite().then_some(val)
}

fn decimal_to_dms(value: f64) -> Vec<uR64> {
    let value = value.abs();
    let degrees = value.floor();
    let minutes_full = (value - degrees) * 60.0;
    let minutes = minutes_full.floor();
    let seconds = (minutes_full - minutes) * 60.0;
    vec![
        uR64::from(degrees),
        uR64::from(minutes),
        uR64::from(seconds),
    ]
}

fn set_gps(meta: &mut Metadata, lat: &str, lon: &str, altitude: &str) -> Result<(), String> {
    if lat.is_empty() && lon.is_empty() {
        let gps_tags: Vec<u16> = meta
            .get_ifd(ExifTagGroup::GPS, 0)
            .map(|ifd| ifd.get_tags().iter().map(ExifTag::as_u16).collect())
            .unwrap_or_default();
        for hex in gps_tags {
            meta.remove_tag_by_hex_group(hex, ExifTagGroup::GPS);
        }
        // Explicitly remove altitude/position tags in case multiple GPS IFDs exist.
        for tag in [
            ExifTag::GPSVersionID(Vec::new()),
            ExifTag::GPSLatitude(Vec::new()),
            ExifTag::GPSLatitudeRef(String::new()),
            ExifTag::GPSLongitude(Vec::new()),
            ExifTag::GPSLongitudeRef(String::new()),
            ExifTag::GPSAltitude(Vec::new()),
            ExifTag::GPSAltitudeRef(Vec::new()),
            ExifTag::GPSTimeStamp(Vec::new()),
            ExifTag::GPSDateStamp(String::new()),
            ExifTag::GPSImgDirection(Vec::new()),
            ExifTag::GPSImgDirectionRef(String::new()),
            ExifTag::GPSDestLatitude(Vec::new()),
            ExifTag::GPSDestLatitudeRef(String::new()),
            ExifTag::GPSDestLongitude(Vec::new()),
            ExifTag::GPSDestLongitudeRef(String::new()),
            ExifTag::GPSAreaInformation(Vec::new()),
            ExifTag::GPSProcessingMethod(Vec::new()),
            ExifTag::GPSSpeed(Vec::new()),
            ExifTag::GPSSpeedRef(String::new()),
        ] {
            meta.remove_tag(tag);
        }
        meta.remove_tag(ExifTag::GPSInfo(Vec::new()));
    } else {
        let lat_value: f64 = parse_number(lat).map_err(|_| "纬度格式无效".to_string())?;
        let lon_value: f64 = parse_number(lon).map_err(|_| "经度格式无效".to_string())?;
        meta.set_tag(ExifTag::GPSVersionID(vec![2, 3, 0, 0]));
        meta.set_tag(ExifTag::GPSLatitudeRef(
            if lat_value >= 0.0 { "N" } else { "S" }.to_string(),
        ));
        meta.set_tag(ExifTag::GPSLatitude(decimal_to_dms(lat_value)));
        meta.set_tag(ExifTag::GPSLongitudeRef(
            if lon_value >= 0.0 { "E" } else { "W" }.to_string(),
        ));
        meta.set_tag(ExifTag::GPSLongitude(decimal_to_dms(lon_value)));
    }

    if altitude.is_empty() {
        meta.remove_tag(ExifTag::GPSAltitude(Vec::new()));
        meta.remove_tag(ExifTag::GPSAltitudeRef(Vec::new()));
    } else {
        let meters: f64 = parse_number(altitude).map_err(|_| "海拔格式无效".to_string())?;
        meta.set_tag(ExifTag::GPSAltitudeRef(vec![if meters < 0.0 {
            1
        } else {
            0
        }]));
        meta.set_tag(ExifTag::GPSAltitude(vec![uR64::from(meters.abs())]));
    }
    Ok(())
}

fn parse_exif_datetime(text: &str) -> Option<NaiveDateTime> {
    let text = text.trim().trim_matches('\0');
    NaiveDateTime::parse_from_str(text, "%Y:%m:%d %H:%M:%S")
        .or_else(|_| NaiveDateTime::parse_from_str(text, "%Y-%m-%d %H:%M:%S"))
        .ok()
}

/// Reads orientation + a compact summary for video-less preview fallbacks.
pub fn image_exif_summary(info: &ImageInfo) -> String {
    let mut parts = Vec::new();
    if let Some(camera) = info.camera_label() {
        parts.push(camera);
    }
    if let Some(at) = info.taken_at {
        parts.push(format_datetime(&at));
    }
    if let Some(exposure) = info.exposure_label() {
        parts.push(exposure);
    }
    parts.join(" · ")
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{ImageBuffer, Rgb};

    fn sample_jpeg(dir: &Path) -> PathBuf {
        let path = dir.join("sample.jpg");
        let image: ImageBuffer<Rgb<u8>, Vec<u8>> =
            ImageBuffer::from_fn(16, 12, |x, y| Rgb([(x * 10) as u8, (y * 15) as u8, 120]));
        image.save(&path).unwrap();
        path
    }

    fn full_fields() -> EditFields {
        EditFields {
            description: "Sunset over the river".into(),
            artist: "Ada".into(),
            copyright: "2026 Ada".into(),
            software: "Exif Studio".into(),
            make: "TestCam".into(),
            model: "X1".into(),
            lens_make: "TestOptics".into(),
            lens_model: "35mm F2".into(),
            date_time_original: "2026:10:22 10:30:00".into(),
            offset_time_original: "+08:00".into(),
            user_comment: "hello".into(),
            iso: "200".into(),
            f_number: "2.8".into(),
            exposure_time: "1/125".into(),
            focal_length: "35".into(),
            focal_length_35mm: "52".into(),
            orientation: 6,
            gps_latitude: "31.2304".into(),
            gps_longitude: "121.4737".into(),
            gps_altitude: "12.5".into(),
        }
    }

    #[test]
    fn adds_exif_to_fresh_jpeg() {
        let dir = tempfile::tempdir().unwrap();
        let path = sample_jpeg(dir.path());

        let editable = read_editable(&path).unwrap();
        assert_eq!(editable.orientation, 1);

        let outcome = save_edits(&path, &full_fields(), true).unwrap();
        assert!(outcome.backup.as_deref().is_some_and(Path::exists));

        let loaded = read_editable(&path).unwrap();
        assert_eq!(loaded.description, "Sunset over the river");
        assert_eq!(loaded.artist, "Ada");
        assert_eq!(loaded.make, "TestCam");
        assert_eq!(loaded.iso, "200");
        assert_eq!(loaded.orientation, 6);
        assert_eq!(loaded.date_time_original, "2026:10:22 10:30:00");
        let lat: f64 = loaded.gps_latitude.parse().unwrap();
        let lon: f64 = loaded.gps_longitude.parse().unwrap();
        assert!((lat - 31.2304).abs() < 1e-4, "lat = {lat}");
        assert!((lon - 121.4737).abs() < 1e-4, "lon = {lon}");
        assert_eq!(loaded.gps_altitude, "12.5");

        let (info, error) = read_image_info(&path);
        assert!(error.is_none());
        assert!(info.has_exif);
        assert_eq!(info.make.as_deref(), Some("TestCam"));
        assert_eq!(info.model.as_deref(), Some("X1"));
        assert_eq!(info.iso, Some(200));
        assert_eq!(info.width, Some(16));
        assert_eq!(info.height, Some(12));

        let groups = read_image_details(&path).unwrap();
        let base = groups
            .iter()
            .find(|g| g.name == "基本与设备")
            .expect("缺少基本与设备分组");
        let field = |label: &str| {
            base.fields
                .iter()
                .find(|field| field.label == label)
                .map(|field| field.value.as_str())
        };
        assert_eq!(field("品牌"), Some("TestCam"));
        assert_eq!(field("作者"), Some("Ada"));
        assert_eq!(field("版权"), Some("2026 Ada"));
        assert!(
            groups
                .iter()
                .any(|g| g.name == "拍摄参数" && !g.fields.is_empty())
        );
        assert!(
            groups
                .iter()
                .any(|g| g.name == "位置信息" && !g.fields.is_empty())
        );
    }

    #[test]
    fn formats_datetime_labels_for_display() {
        assert_eq!(
            friendly_datetime_value("拍摄时间", "2025:08:18 16:54:55".to_string()),
            "2025.08.18（星期一）16:54"
        );
        assert_eq!(
            friendly_datetime_value("时区", "+08:00".to_string()),
            "+08:00"
        );
    }

    #[test]
    fn skips_empty_ascii_identity_tags() {
        let dir = tempfile::tempdir().unwrap();
        let path = sample_jpeg(dir.path());
        let mut meta = Metadata::new();
        meta.set_tag(ExifTag::Make("TestCam".to_string()));
        meta.set_tag(ExifTag::Artist(String::new()));
        meta.set_tag(ExifTag::Copyright(String::new()));
        meta.write_to_file(&path).unwrap();

        let groups = read_image_details(&path).unwrap();
        let base = groups
            .iter()
            .find(|g| g.name == "基本与设备")
            .expect("缺少基本与设备分组");
        assert!(
            !base
                .fields
                .iter()
                .any(|field| field.label == "作者" || field.label == "版权")
        );
        assert!(
            base.fields
                .iter()
                .any(|field| field.label == "品牌" && field.value == "TestCam")
        );
    }

    #[test]
    fn reads_png_metadata_via_little_exif_fallback() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sample.png");
        let image: ImageBuffer<Rgb<u8>, Vec<u8>> =
            ImageBuffer::from_fn(16, 12, |x, y| Rgb([(x * 10) as u8, (y * 15) as u8, 90]));
        image.save(&path).unwrap();

        save_edits(&path, &full_fields(), false).unwrap();

        let (info, error) = read_image_info(&path);
        assert!(error.is_none(), "error = {error:?}");
        assert!(info.has_exif);
        assert_eq!(info.make.as_deref(), Some("TestCam"));
        assert_eq!(info.model.as_deref(), Some("X1"));
        assert_eq!(info.lens.as_deref(), Some("35mm F2"));
        assert_eq!(info.iso, Some(200));
        assert_eq!(info.f_number, Some(2.8));
        assert!((info.exposure_time.unwrap() - 1.0 / 125.0).abs() < 1e-9);
        assert_eq!(info.focal_length, Some(35.0));
        assert_eq!(info.focal_length_35mm, Some(52));
        assert_eq!(info.orientation, 6);
        assert_eq!(info.width, Some(16));
        assert_eq!(info.height, Some(12));
        assert_eq!(
            info.taken_at.map(|v| v.to_string()),
            Some("2026-10-22 10:30:00".to_string())
        );
        let (lat, lon) = info.gps.unwrap();
        assert!((lat - 31.2304).abs() < 1e-4);
        assert!((lon - 121.4737).abs() < 1e-4);

        let groups = read_image_details(&path).unwrap();
        assert!(
            groups
                .iter()
                .any(|g| g.name == "基本与设备" && !g.fields.is_empty())
        );
        assert!(
            groups
                .iter()
                .any(|g| g.name == "拍摄参数" && !g.fields.is_empty())
        );
        assert!(
            groups
                .iter()
                .any(|g| g.name == "位置信息" && !g.fields.is_empty())
        );
    }

    #[test]
    fn clears_fields_when_left_empty() {
        let dir = tempfile::tempdir().unwrap();
        let path = sample_jpeg(dir.path());
        save_edits(&path, &full_fields(), false).unwrap();

        let mut cleared = read_editable(&path).unwrap();
        cleared.description.clear();
        cleared.artist.clear();
        cleared.user_comment.clear();
        cleared.iso.clear();
        cleared.gps_latitude.clear();
        cleared.gps_longitude.clear();
        cleared.gps_altitude.clear();
        save_edits(&path, &cleared, false).unwrap();

        let loaded = read_editable(&path).unwrap();
        assert!(loaded.description.is_empty());
        assert!(loaded.artist.is_empty());
        assert!(loaded.user_comment.is_empty());
        assert!(loaded.iso.is_empty());
        assert!(loaded.gps_latitude.is_empty());
        assert!(loaded.gps_longitude.is_empty());
        assert!(loaded.gps_altitude.is_empty());
        assert_eq!(loaded.make, "TestCam");
    }

    #[test]
    fn rejects_invalid_fields() {
        let dir = tempfile::tempdir().unwrap();
        let path = sample_jpeg(dir.path());

        let mut fields = full_fields();
        fields.gps_longitude.clear();
        assert!(save_edits(&path, &fields, false).is_err());

        let mut fields = full_fields();
        fields.iso = "abc".into();
        assert!(save_edits(&path, &fields, false).is_err());

        let mut fields = full_fields();
        fields.orientation = 9;
        assert!(save_edits(&path, &fields, false).is_err());
    }

    fn build_panasonic_makernote_jpeg(path: &Path, lens_value: &str) {
        let base_path = path.with_extension("base.jpg");
        let image: ImageBuffer<Rgb<u8>, Vec<u8>> =
            ImageBuffer::from_fn(8, 8, |x, y| Rgb([(x * 20) as u8, (y * 20) as u8, 80]));
        image.save(&base_path).unwrap();
        let jpeg_bytes = fs::read(&base_path).unwrap();
        let _ = fs::remove_file(&base_path);

        let make = b"Panasonic\0";
        let lens_bytes = lens_value.as_bytes();
        let lens_count = lens_bytes.len() as u32;

        // TIFF little-endian layout (offsets relative to TIFF start):
        // 0..8:   header ("II", 42, IFD0 offset = 8)
        // 8..38:  IFD0 (2 entries: Make=0x010F, ExifIFDPointer=0x8769) + next IFD (0)
        // 38..48: Make ASCII data ("Panasonic\0")
        // 48..66: ExifIFD (1 entry: MakerNote=0x927C) + next IFD (0)
        // 66..:   MakerNote = b"Panasonic\0\0\0" (12) + IFD (1 entry: 0x0051) (2+12+4=18)
        // 96..:   lens ASCII data
        let mn_offset: u32 = 66;
        let mn_header = b"Panasonic\0\0\0";
        let lens_offset: u32 = mn_offset + mn_header.len() as u32 + 18;
        let mn_len: u32 = mn_header.len() as u32 + 18;

        let mut tiff = Vec::new();
        tiff.extend_from_slice(b"II");
        tiff.extend_from_slice(&42u16.to_le_bytes());
        tiff.extend_from_slice(&8u32.to_le_bytes());

        // IFD0: 2 entries
        tiff.extend_from_slice(&2u16.to_le_bytes());
        // Make (0x010F), ASCII (2), len 10, offset 38
        tiff.extend_from_slice(&0x010Fu16.to_le_bytes());
        tiff.extend_from_slice(&2u16.to_le_bytes());
        tiff.extend_from_slice(&(make.len() as u32).to_le_bytes());
        tiff.extend_from_slice(&38u32.to_le_bytes());
        // ExifIFDPointer (0x8769), LONG (4), count 1, offset 48
        tiff.extend_from_slice(&0x8769u16.to_le_bytes());
        tiff.extend_from_slice(&4u16.to_le_bytes());
        tiff.extend_from_slice(&1u32.to_le_bytes());
        tiff.extend_from_slice(&48u32.to_le_bytes());
        // Next IFD = 0
        tiff.extend_from_slice(&0u32.to_le_bytes());
        assert_eq!(tiff.len(), 38);

        tiff.extend_from_slice(make);
        assert_eq!(tiff.len(), 48);

        // ExifIFD: 1 entry (MakerNote 0x927C, UNDEFINED 7)
        tiff.extend_from_slice(&1u16.to_le_bytes());
        tiff.extend_from_slice(&0x927Cu16.to_le_bytes());
        tiff.extend_from_slice(&7u16.to_le_bytes());
        tiff.extend_from_slice(&mn_len.to_le_bytes());
        tiff.extend_from_slice(&mn_offset.to_le_bytes());
        tiff.extend_from_slice(&0u32.to_le_bytes());
        assert_eq!(tiff.len(), mn_offset as usize);

        // Panasonic MakerNote
        tiff.extend_from_slice(mn_header);
        tiff.extend_from_slice(&1u16.to_le_bytes());
        // Tag 0x0051 (LensType), ASCII (2)
        tiff.extend_from_slice(&0x0051u16.to_le_bytes());
        tiff.extend_from_slice(&2u16.to_le_bytes());
        tiff.extend_from_slice(&lens_count.to_le_bytes());
        tiff.extend_from_slice(&lens_offset.to_le_bytes());
        tiff.extend_from_slice(&0u32.to_le_bytes());
        assert_eq!(tiff.len(), lens_offset as usize);

        tiff.extend_from_slice(lens_bytes);

        let mut app1_payload = Vec::with_capacity(6 + tiff.len());
        app1_payload.extend_from_slice(b"Exif\0\0");
        app1_payload.extend_from_slice(&tiff);
        let app1_len = (app1_payload.len() + 2) as u16;

        let mut out = Vec::with_capacity(jpeg_bytes.len() + app1_payload.len() + 4);
        out.extend_from_slice(&jpeg_bytes[..2]); // SOI
        out.extend_from_slice(&[0xFF, 0xE1]); // APP1
        out.extend_from_slice(&app1_len.to_be_bytes());
        out.extend_from_slice(&app1_payload);
        out.extend_from_slice(&jpeg_bytes[2..]);
        fs::write(path, out).unwrap();
    }

    #[test]
    fn reads_panasonic_makernote_lens_when_standard_lens_model_missing() {
        let dir = tempfile::tempdir().unwrap();
        let valid_path = dir.path().join("pana_valid.jpg");
        build_panasonic_makernote_jpeg(&valid_path, "LUMIX S 20-60/F3.5-5.6     \0");

        let (info, error) = read_image_info(&valid_path);
        assert!(error.is_none(), "error = {error:?}");
        assert_eq!(info.make.as_deref(), Some("Panasonic"));
        assert_eq!(info.lens.as_deref(), Some("LUMIX S 20-60/F3.5-5.6"));

        let groups = read_image_details(&valid_path).unwrap();
        let shooting = groups
            .iter()
            .find(|g| g.name == "拍摄参数")
            .expect("缺少拍摄参数分组");
        assert!(
            shooting
                .fields
                .iter()
                .any(|f| f.label == "镜头型号" && f.value == "LUMIX S 20-60/F3.5-5.6")
        );

        let editable = read_editable(&valid_path).unwrap();
        assert_eq!(editable.lens_model, "LUMIX S 20-60/F3.5-5.6");

        let placeholder_path = dir.path().join("pana_nolens.jpg");
        build_panasonic_makernote_jpeg(&placeholder_path, "NO-LENS\0");
        let (placeholder_info, error) = read_image_info(&placeholder_path);
        assert!(error.is_none(), "error = {error:?}");
        assert_eq!(placeholder_info.lens, None);
    }

    #[test]
    fn preserves_exposure_and_aperture_precision_and_strips_privacy() {
        let dir = tempfile::tempdir().unwrap();
        let path = sample_jpeg(dir.path());
        let mut fields = full_fields();
        fields.exposure_time = "0.8".into();
        fields.f_number = "0.95".into();
        fields.user_comment = "白露测试".into();
        save_edits(&path, &fields, false).unwrap();

        let loaded = read_editable(&path).unwrap();
        assert_eq!(loaded.exposure_time, "0.8");
        assert_eq!(loaded.f_number, "0.95");
        assert_eq!(loaded.user_comment, "白露测试");

        // Unrelated edit with baseline must leave exposure/aperture untouched.
        let mut edited = loaded.clone();
        edited.artist = "Xi".into();
        save_edits_with_baseline(&path, &edited, Some(&loaded), false).unwrap();
        let after = read_editable(&path).unwrap();
        assert_eq!(after.artist, "Xi");
        assert_eq!(after.exposure_time, "0.8");
        assert_eq!(after.f_number, "0.95");
        assert_eq!(after.user_comment, "白露测试");

        // Inject synthetic XMP APP1 + COM segment and verify strip_all_privacy wipes them
        // while keeping Orientation and no trailing bytes after EOI.
        let raw = fs::read(&path).unwrap();
        let xmp = b"http://ns.adobe.com/xap/1.0/\0<x:xmpmeta>gps:31.23</x:xmpmeta>";
        let com = b"secret comment";
        let mut polluted = Vec::new();
        polluted.extend_from_slice(&raw[..2]);
        polluted.extend_from_slice(&[0xFF, 0xE1]);
        polluted.extend_from_slice(&((xmp.len() + 2) as u16).to_be_bytes());
        polluted.extend_from_slice(xmp);
        polluted.extend_from_slice(&[0xFF, 0xFE]);
        polluted.extend_from_slice(&((com.len() + 2) as u16).to_be_bytes());
        polluted.extend_from_slice(com);
        polluted.extend_from_slice(&raw[2..]);
        fs::write(&path, &polluted).unwrap();

        strip_all_privacy(&path, false).unwrap();
        let cleaned_bytes = fs::read(&path).unwrap();
        assert!(!cleaned_bytes.windows(10).any(|w| w == b"x:xmpmeta>"));
        assert!(!cleaned_bytes.windows(14).any(|w| w == b"secret comment"));
        assert!(cleaned_bytes.len() < polluted.len());
        assert_eq!(&cleaned_bytes[cleaned_bytes.len() - 2..], &[0xFF, 0xD9]);
        let scrubbed = read_editable(&path).unwrap();
        assert!(scrubbed.artist.is_empty());
        assert!(scrubbed.make.is_empty());
        assert!(scrubbed.gps_latitude.is_empty());
        assert_eq!(scrubbed.orientation, 6);
    }

    #[test]
    fn rejects_nan_and_negative_denom_in_validation() {
        let dir = tempfile::tempdir().unwrap();
        let path = sample_jpeg(dir.path());
        let mut fields = full_fields();
        fields.exposure_time = "1/-125".into();
        assert!(save_edits(&path, &fields, false).is_err());

        let mut fields = full_fields();
        fields.gps_altitude = "NaN".into();
        assert!(save_edits(&path, &fields, false).is_err());

        let mut fields = full_fields();
        fields.f_number = "inf".into();
        assert!(save_edits(&path, &fields, false).is_err());
    }

    #[test]
    #[ignore = "需要本机 F:\\157_PANA\\PANA0366.JPG 实拍松下 DC-S1 原图（只读）"]
    fn live_panasonic_dc_s1_reads_makernote_lens() {
        let path = Path::new(r"F:\157_PANA\PANA0366.JPG");
        let (info, error) = read_image_info(path);
        assert!(error.is_none(), "error = {error:?}");
        assert_eq!(info.make.as_deref(), Some("Panasonic"));
        assert_eq!(info.model.as_deref(), Some("DC-S1"));
        assert_eq!(info.lens.as_deref(), Some("LUMIX S 20-60/F3.5-5.6"));
    }
}
