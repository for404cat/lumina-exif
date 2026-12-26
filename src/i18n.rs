use std::sync::atomic::{AtomicU8, Ordering};

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Language {
    #[default]
    ZhCn,
    En,
}

impl Language {
    pub const ALL: [Self; 2] = [Self::ZhCn, Self::En];

    pub fn code(self) -> &'static str {
        match self {
            Self::ZhCn => "zh-CN",
            Self::En => "en",
        }
    }

    pub fn native_name(self) -> &'static str {
        match self {
            Self::ZhCn => "简体中文",
            Self::En => "English",
        }
    }

    pub fn short_label(self) -> &'static str {
        match self {
            Self::ZhCn => "中",
            Self::En => "EN",
        }
    }

    pub fn toggle(self) -> Self {
        match self {
            Self::ZhCn => Self::En,
            Self::En => Self::ZhCn,
        }
    }

    pub fn window_title(self) -> &'static str {
        match self {
            Self::ZhCn => "Lumina EXIF · 白露影像台",
            Self::En => "Lumina EXIF",
        }
    }

    pub fn from_arg(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "zh" | "zh-cn" | "zh_cn" | "cn" | "chinese" => Some(Self::ZhCn),
            "en" | "en-us" | "en_us" | "en-gb" | "english" => Some(Self::En),
            _ => None,
        }
    }

    fn to_u8(self) -> u8 {
        match self {
            Self::ZhCn => 0,
            Self::En => 1,
        }
    }

    fn from_u8(v: u8) -> Self {
        match v {
            1 => Self::En,
            _ => Self::ZhCn,
        }
    }
}

static ACTIVE_LANG: AtomicU8 = AtomicU8::new(0);

#[inline]
pub fn current() -> Language {
    Language::from_u8(ACTIVE_LANG.load(Ordering::Relaxed))
}

#[inline]
pub fn set(lang: Language) {
    ACTIVE_LANG.store(lang.to_u8(), Ordering::Relaxed);
}

#[inline]
pub fn is_en() -> bool {
    current() == Language::En
}

#[inline]
pub fn tr<'a>(zh: &'a str, en: &'a str) -> &'a str {
    match current() {
        Language::ZhCn => zh,
        Language::En => en,
    }
}

pub fn translate_brand(brand: &str) -> &str {
    if !is_en() {
        return brand;
    }
    match brand {
        "小蚁" => "YI",
        "永诺" => "Yongnuo",
        "其他" => "Other",
        other => other,
    }
}

pub fn translate_exif_group(name: &str) -> &str {
    translate_exif_group_for(current(), name)
}

pub fn translate_exif_group_for(lang: Language, name: &str) -> &str {
    if lang != Language::En {
        return name;
    }
    match name {
        "基本与设备" => "Camera & Device",
        "拍摄参数" => "Exposure & Optics",
        "位置信息" => "GPS & Location",
        "兼容信息" => "Interoperability",
        "文件信息" => "File Info",
        "视频信息" => "Video Info",
        "视频概要" => "Video Summary",
        "容器标签" => "Container Tags",
        "容器元数据标签" => "Container Metadata Tags",
        other => other,
    }
}

pub fn translate_exif_label(label: &str) -> &str {
    translate_exif_label_for(current(), label)
}

pub fn translate_exif_label_for(lang: Language, label: &str) -> &str {
    if lang != Language::En {
        return label;
    }
    match label {
        "品牌" => "Make",
        "型号" => "Model",
        "镜头品牌" => "Lens Make",
        "镜头型号" => "Lens Model",
        "镜头参数" => "Lens Spec",
        "镜头序列号" => "Lens Serial",
        "机身序列号" => "Body Serial",
        "相机所有者" => "Camera Owner",
        "图像描述" => "Description",
        "作者" => "Artist",
        "版权" => "Copyright",
        "软件" => "Software",
        "修改时间" => "Modified",
        "拍摄时间" => "Date Taken",
        "数字化时间" => "Digitized",
        "时区" => "Time Zone",
        "快门速度" => "Shutter Speed",
        "光圈" => "Aperture",
        "光圈值" => "Aperture Value",
        "最大光圈" => "Max Aperture",
        "快门速度值" => "Shutter Speed Value",
        "ISO 速度" => "ISO Speed",
        "曝光程序" => "Exposure Program",
        "曝光模式" => "Exposure Mode",
        "曝光补偿" => "Exposure Bias",
        "测光模式" => "Metering Mode",
        "闪光灯" => "Flash",
        "焦距" => "Focal Length",
        "35mm 等效焦距" => "35mm Equivalent",
        "白平衡" => "White Balance",
        "光源" => "Light Source",
        "场景类型" => "Scene Capture",
        "对比度" => "Contrast",
        "饱和度" => "Saturation",
        "锐度" => "Sharpness",
        "数码变焦" => "Digital Zoom",
        "主体距离" => "Subject Distance",
        "方向" => "Orientation",
        "分辨率单位" => "Resolution Unit",
        "水平分辨率" => "X Resolution",
        "垂直分辨率" => "Y Resolution",
        "色彩空间" => "Color Space",
        "像素宽度" => "Pixel Width",
        "像素高度" => "Pixel Height",
        "图像宽度" => "Image Width",
        "图像高度" => "Image Height",
        "位深" => "Bit Depth",
        "压缩方式" => "Compression",
        "色彩模式" => "Color Model",
        "纬度" => "Latitude",
        "经度" => "Longitude",
        "海拔" => "Altitude",
        "海拔参考" => "Altitude Ref",
        "GPS 版本" => "GPS Version",
        "GPS 时间" => "GPS Time",
        "GPS 日期" => "GPS Date",
        "拍摄方向" => "Direction",
        "速度" => "Speed",
        "定位方式" => "Processing Method",
        "EXIF 版本" => "EXIF Version",
        "Flashpix 版本" => "Flashpix Version",
        "用户备注" => "User Comment",
        "图像唯一 ID" => "Unique Image ID",
        "互操作性索引" => "Interop Index",
        "文件名" => "Filename",
        "路径" => "Path",
        "格式" => "Format",
        "文件大小" => "File Size",
        "分辨率" => "Resolution",
        "时长" => "Duration",
        "帧率" => "Frame Rate",
        "编码" => "Codec",
        "编码格式" => "Video Codec",
        "容器" => "Container",
        "封装格式" => "Container Format",
        "快门" => "Shutter",
        "音频编码" => "Audio Codec",
        "平均码率" => "Bitrate",
        "设备" => "Device",
        "设备品牌" => "Device Make",
        "设备型号" => "Device Model",
        "编码软件" => "Encoder",
        "类别" => "Category",
        "标题" => "Title",
        "备注" => "Comment",
        "安卓版本" => "Android Version",
        "拍摄帧率" => "Capture FPS",
        "创建时间" => "Created",
        "GPS 坐标" => "GPS",
        other => other,
    }
}

pub fn translate_preferred_reason(reason: &str) -> String {
    translate_preferred_reason_for(current(), reason)
}

pub fn translate_preferred_reason_for(lang: Language, reason: &str) -> String {
    if lang != Language::En {
        return reason.to_string();
    }
    reason
        .split(" · ")
        .map(|part| match part.trim() {
            "文件内容完全一致" => "Byte-identical file",
            "分辨率更高" => "Higher resolution",
            "对焦更锐利" => "Sharper focus",
            "曝光更均衡" => "Balanced exposure",
            "压缩保留更多细节" => "Higher detail retention",
            "综合画质最佳" => "Best overall quality",
            other => other,
        })
        .collect::<Vec<_>>()
        .join(" · ")
}

/// 将已缓存的中文友好日期字符串在英文模式下实时转为英文星期格式。
pub fn translate_datetime_display(value: &str) -> String {
    translate_datetime_display_for(current(), value)
}

pub fn translate_datetime_display_for(lang: Language, value: &str) -> String {
    if lang != Language::En || !value.contains("星期") {
        return value.to_string();
    }
    let mut out = value.to_string();
    for (zh, en) in [
        ("（星期一）", " (Mon) "),
        ("（星期二）", " (Tue) "),
        ("（星期三）", " (Wed) "),
        ("（星期四）", " (Thu) "),
        ("（星期五）", " (Fri) "),
        ("（星期六）", " (Sat) "),
        ("（星期日）", " (Sun) "),
    ] {
        if out.contains(zh) {
            out = out.replace(zh, en);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_language_args() {
        assert_eq!(Language::from_arg("en"), Some(Language::En));
        assert_eq!(Language::from_arg("EN-US"), Some(Language::En));
        assert_eq!(Language::from_arg("zh-CN"), Some(Language::ZhCn));
        assert_eq!(Language::from_arg("fr"), None);
    }

    #[test]
    fn translates_exif_and_reasons_in_english() {
        assert_eq!(
            translate_exif_group_for(Language::En, "基本与设备"),
            "Camera & Device"
        );
        assert_eq!(
            translate_exif_label_for(Language::En, "快门速度"),
            "Shutter Speed"
        );
        assert_eq!(
            translate_preferred_reason_for(Language::En, "分辨率更高 · 对焦更锐利"),
            "Higher resolution · Sharper focus"
        );
        assert_eq!(
            translate_datetime_display_for(Language::En, "2024.05.18（星期六）18:42"),
            "2024.05.18 (Sat) 18:42"
        );
    }
}
