use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Instant;

use eframe::egui::{
    self, Align, Align2, Button, Color32, FontId, Frame, Id, Label, Layout, Margin, Rect, RichText,
    ScrollArea, Sense, Stroke, TextEdit, Ui, Vec2,
};

use crate::cache::file_key;
use crate::catalog::RatingCatalog;
use crate::exif_io::{ExifField, ExifGroup};
use crate::i18n;
use crate::model::{
    MediaEntry, MediaKind, format_fps, format_friendly_datetime, format_friendly_local,
};
use crate::settings::{DuplicateSort, PhotoSort};
use crate::vision;
use crate::widgets;

use super::tab::{DuplicateKindFilter, FolderTab, KindFilter};

pub const DUPLICATES_PAGE_SIZE: usize = 20;

pub fn entry_key(entry: &MediaEntry, variant: u32) -> u64 {
    file_key(&entry.path, entry.size, entry.modified_ns(), variant)
}

pub fn same_folder(left: &Path, right: &Path) -> bool {
    let normalize = |path: &Path| {
        let text = path.to_string_lossy().replace('/', "\\");
        text.trim_end_matches('\\').to_string()
    };
    let left = normalize(left);
    let right = normalize(right);
    if cfg!(windows) {
        left.eq_ignore_ascii_case(&right)
    } else {
        left == right
    }
}

pub fn folder_title(path: &Path) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().to_string())
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| path.display().to_string())
}

pub fn can_thumbnail(entry: &MediaEntry) -> bool {
    match entry.kind {
        MediaKind::Video => crate::model::is_video_extension(&entry.ext),
        MediaKind::Image => is_previewable(&entry.ext),
    }
}

pub fn is_previewable(ext: &str) -> bool {
    matches!(
        ext,
        "jpg" | "jpeg" | "png" | "tif" | "tiff" | "webp" | "bmp" | "gif"
    )
}

pub fn is_raw_label(label: &str) -> bool {
    label.starts_with("Tag(")
}

pub fn token_hint(token: &str) -> String {
    if token.is_empty() {
        i18n::tr(
            "未生成（保存时自动生成）",
            "Not generated (auto-created on save)",
        )
        .to_string()
    } else if token.len() > 22 {
        format!("{}…{}", &token[..10], &token[token.len() - 6..])
    } else {
        token.to_string()
    }
}

pub fn default_collapsed_groups() -> HashSet<String> {
    [
        "基本与设备",
        "拍摄参数",
        "位置信息",
        "兼容信息",
        "视频概要",
        "容器元数据标签",
    ]
    .into_iter()
    .map(ToString::to_string)
    .collect()
}

pub fn entry_time_seconds(entry: &MediaEntry) -> i64 {
    entry
        .taken_at()
        .map(|value| value.and_utc().timestamp())
        .or_else(|| {
            entry
                .modified
                .map(|value| value.naive_local().and_utc().timestamp())
        })
        .unwrap_or(i64::MIN)
}

fn path_in_hidden_subfolder(
    path: &Path,
    root: &Path,
    quarantine: &str,
    watermark: &str,
    framed: &str,
) -> bool {
    let Ok(rel) = path.strip_prefix(root) else {
        return false;
    };
    let Some(parent) = rel.parent() else {
        return false;
    };
    for comp in parent.components() {
        if let std::path::Component::Normal(name) = comp {
            let text = name.to_string_lossy();
            let matches_hidden = if cfg!(windows) {
                (!quarantine.is_empty() && text.eq_ignore_ascii_case(quarantine))
                    || (!watermark.is_empty() && text.eq_ignore_ascii_case(watermark))
                    || (!framed.is_empty() && text.eq_ignore_ascii_case(framed))
            } else {
                (!quarantine.is_empty() && text == quarantine)
                    || (!watermark.is_empty() && text == watermark)
                    || (!framed.is_empty() && text == framed)
            };
            if matches_hidden {
                return true;
            }
        }
    }
    false
}

pub fn entry_pixels(entry: &MediaEntry) -> u64 {
    let (width, height) = match entry.kind {
        MediaKind::Image => entry
            .image
            .as_ref()
            .map(|info| (info.width, info.height))
            .unwrap_or((None, None)),
        MediaKind::Video => entry
            .video
            .as_ref()
            .map(|info| (info.width, info.height))
            .unwrap_or((None, None)),
    };
    match (width, height) {
        (Some(width), Some(height)) => width as u64 * height as u64,
        _ => 0,
    }
}

pub fn refresh_filter(
    tab: &mut FolderTab,
    ratings: &RatingCatalog,
    sort: PhotoSort,
    hidden_subfolders: Option<(&str, &str, &str)>,
) {
    let query = tab.search.trim().to_lowercase();
    let root = tab.folder.clone();
    tab.filtered = tab
        .entries
        .iter()
        .enumerate()
        .filter(|(_, entry)| {
            if let Some((quarantine, watermark, framed)) = hidden_subfolders
                && path_in_hidden_subfolder(&entry.path, &root, quarantine, watermark, framed)
            {
                return false;
            }
            if tab.kind_filter == KindFilter::Images && entry.kind != MediaKind::Image {
                return false;
            }
            if tab.kind_filter == KindFilter::Videos && entry.kind != MediaKind::Video {
                return false;
            }
            if tab.favorites_only {
                let auto = tab
                    .vision_report
                    .as_ref()
                    .is_some_and(|report| report.preferred.contains(&entry.path));
                if !ratings.is_favorite(&entry.path, auto) {
                    return false;
                }
            }
            if let Some(folder) = &tab.folder_filter
                && entry.path.parent() != Some(folder.as_path())
            {
                return false;
            }
            if let Some(date_filter) = tab.date_filter
                && !date_filter.matches(entry)
            {
                return false;
            }
            if query.is_empty() {
                return true;
            }
            if entry.name.to_lowercase().contains(&query)
                || entry.path.to_string_lossy().to_lowercase().contains(&query)
            {
                return true;
            }
            if entry
                .camera_label()
                .map(|camera| camera.to_lowercase().contains(&query))
                .unwrap_or(false)
            {
                return true;
            }
            if let Some(info) = &entry.image
                && info
                    .lens
                    .as_ref()
                    .map(|lens| lens.to_lowercase().contains(&query))
                    .unwrap_or(false)
            {
                return true;
            }
            if let Some(video) = &entry.video {
                let codec_match = video
                    .codec
                    .as_ref()
                    .map(|codec| codec.to_lowercase().contains(&query))
                    .unwrap_or(false);
                let container_match = video
                    .container
                    .as_ref()
                    .map(|container| container.to_lowercase().contains(&query))
                    .unwrap_or(false);
                if codec_match || container_match {
                    return true;
                }
            }
            false
        })
        .map(|(index, _)| index)
        .collect();

    let entries = &tab.entries;
    match sort {
        PhotoSort::Filename => {
            tab.filtered_time_range = None;
        }
        PhotoSort::TakenTime => {
            tab.filtered.sort_by_cached_key(|&index| {
                let entry = &entries[index];
                (
                    std::cmp::Reverse(entry_time_seconds(entry)),
                    entry.name.to_lowercase(),
                )
            });
            let mut range: Option<(i64, i64)> = None;
            for &index in &tab.filtered {
                let time = entry_time_seconds(&entries[index]);
                if time == i64::MIN {
                    continue;
                }
                range = Some(match range {
                    None => (time, time),
                    Some((min, max)) => (min.min(time), max.max(time)),
                });
            }
            tab.filtered_time_range = range;
        }
        PhotoSort::Resolution => {
            tab.filtered.sort_by_cached_key(|&index| {
                let entry = &entries[index];
                (
                    std::cmp::Reverse(entry_pixels(entry)),
                    entry.name.to_lowercase(),
                )
            });
            tab.filtered_time_range = None;
        }
    }
    tab.last_filter_refresh = Instant::now();
    tab.filter_dirty = false;
}

pub fn folder_groups(
    tab: &FolderTab,
    hidden_subfolders: Option<(&str, &str, &str)>,
) -> Vec<(PathBuf, String, usize)> {
    if !tab.recursive {
        return Vec::new();
    }
    let mut counts: BTreeMap<PathBuf, usize> = BTreeMap::new();
    for entry in &tab.entries {
        if let Some((quarantine, watermark, framed)) = hidden_subfolders
            && path_in_hidden_subfolder(&entry.path, &tab.folder, quarantine, watermark, framed)
        {
            continue;
        }
        if let Some(parent) = entry.path.parent() {
            *counts.entry(parent.to_path_buf()).or_insert(0) += 1;
        }
    }
    if counts.len() <= 1 {
        return Vec::new();
    }
    let mut groups: Vec<(PathBuf, String, usize)> = counts
        .into_iter()
        .map(|(path, count)| {
            let label = short_folder_label(&tab.folder, &path);
            (path, label, count)
        })
        .collect();
    groups.sort_by(|left, right| {
        let left_root = left.0.as_path() == tab.folder.as_path();
        let right_root = right.0.as_path() == tab.folder.as_path();
        right_root
            .cmp(&left_root)
            .then_with(|| left.1.to_lowercase().cmp(&right.1.to_lowercase()))
    });
    groups
}

fn short_folder_label(root: &Path, folder: &Path) -> String {
    let relative = folder.strip_prefix(root).unwrap_or(folder);
    let parts: Vec<String> = relative
        .components()
        .filter_map(|component| match component {
            std::path::Component::Normal(value) => Some(value.to_string_lossy().into_owned()),
            _ => None,
        })
        .collect();
    match parts.last() {
        Some(last) => last.clone(),
        None => i18n::tr("根目录", "Root").to_string(),
    }
}

pub fn show_folder_group_chips(
    ui: &mut Ui,
    tab: &mut FolderTab,
    groups: &[(PathBuf, String, usize)],
) {
    let p = widgets::palette(ui);
    let selected = groups
        .iter()
        .position(|(path, _, _)| tab.folder_filter.as_deref() == Some(path.as_path()));
    let mut ordered = Vec::with_capacity(groups.len());
    if let Some(index) = selected {
        ordered.push(&groups[index]);
    }
    for (index, group) in groups.iter().enumerate() {
        if Some(index) != selected {
            ordered.push(group);
        }
    }

    let expanded = tab.folder_groups_expanded;
    let max_chips = if expanded {
        ordered.len()
    } else {
        5.min(ordered.len())
    };
    let hidden = ordered.len().saturating_sub(max_chips);

    let mut render = |ui: &mut Ui| {
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = Vec2::new(4.0, 4.0);
            if folder_chip(
                ui,
                i18n::tr("全部目录", "All Folders"),
                tab.folder_filter.is_none(),
            )
            .clicked()
            {
                tab.folder_filter = None;
                tab.filter_dirty = true;
                tab.reset_list_scroll = true;
            }
            for (path, label, count) in ordered.iter().take(max_chips) {
                let is_sel = tab.folder_filter.as_deref() == Some(path.as_path());
                let text = format!("{} {count}", widgets::truncate(label, 12));
                let tooltip = path
                    .strip_prefix(&tab.folder)
                    .unwrap_or(path)
                    .display()
                    .to_string();
                if folder_chip(ui, &text, is_sel).hover_tip(tooltip).clicked() && !is_sel {
                    tab.folder_filter = Some(path.clone());
                    tab.filter_dirty = true;
                    tab.reset_list_scroll = true;
                }
            }
            if hidden > 0 {
                let more = ui.add(
                    Button::new(
                        RichText::new(if i18n::is_en() {
                            format!("+{hidden} more")
                        } else {
                            format!("+{hidden} 更多")
                        })
                        .size(10.5)
                        .color(p.ice),
                    )
                    .fill(widgets::color_soft(p.ice, if p.dark { 20 } else { 14 }))
                    .stroke(Stroke::NONE)
                    .corner_radius(6)
                    .min_size(Vec2::new(0.0, 22.0)),
                );
                if more.hovered() {
                    ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                }
                if more.clicked() {
                    tab.folder_groups_expanded = true;
                }
            } else if expanded && ordered.len() > 5 {
                let less = ui.add(
                    Button::new(
                        RichText::new(i18n::tr("收起", "Less"))
                            .size(10.5)
                            .color(p.ice),
                    )
                    .fill(widgets::color_soft(p.ice, if p.dark { 20 } else { 14 }))
                    .stroke(Stroke::NONE)
                    .corner_radius(6)
                    .min_size(Vec2::new(0.0, 22.0)),
                );
                if less.hovered() {
                    ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                }
                if less.clicked() {
                    tab.folder_groups_expanded = false;
                }
            }
        });
    };

    if expanded {
        ScrollArea::vertical()
            .id_salt(("folder-chips-scroll", tab.id))
            .max_height(110.0)
            .auto_shrink([false, true])
            .show(ui, render);
    } else {
        render(ui);
    }
}

fn folder_chip(ui: &mut Ui, label: &str, selected: bool) -> egui::Response {
    let p = widgets::palette(ui);
    let resp = ui.add(
        Button::new(
            RichText::new(label)
                .size(10.5)
                .color(if selected { p.ice } else { p.muted }),
        )
        .fill(if selected {
            widgets::color_soft(p.ice, if p.dark { 26 } else { 18 })
        } else {
            p.surface_soft
        })
        .stroke(Stroke::new(
            0.8,
            if selected {
                widgets::color_soft(p.ice, 125)
            } else {
                p.border
            },
        ))
        .corner_radius(6)
        .min_size(Vec2::new(0.0, 22.0)),
    );
    if resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    resp
}

pub fn friendly_media_error(error: &str) -> String {
    let lower = error.to_lowercase();
    let damaged = [
        "unknown image format",
        "format error",
        "decode",
        "decoding",
        "illegal",
        "unexpected end",
        "truncated",
        "corrupt",
        "broken",
        "invalid",
        "malformed",
        "unsupported",
    ];
    if damaged.iter().any(|keyword| lower.contains(keyword)) {
        return i18n::tr(
            "照片文件可能已损坏，或该格式暂不支持",
            "Image file appears corrupted or format is unsupported",
        )
        .to_string();
    }
    if lower.contains("network")
        || lower.contains("path was not found")
        || lower.contains("unreachable")
        || lower.contains("共享")
    {
        return i18n::tr(
            "无法访问网络共享，请检查连接后重试",
            "Cannot reach network share — check connection and retry",
        )
        .to_string();
    }
    if lower.contains("permission") || lower.contains("access is denied") || lower.contains("拒绝")
    {
        return i18n::tr(
            "没有读取该文件的权限",
            "Permission denied reading this file",
        )
        .to_string();
    }
    if lower.contains("not found") || lower.contains("找不到") || lower.contains("已移动") {
        return i18n::tr(
            "文件已被移动、重命名或无法访问",
            "File was moved, renamed, or is unavailable",
        )
        .to_string();
    }
    if !i18n::is_en()
        && error
            .chars()
            .any(|value| ('\u{4e00}'..='\u{9fff}').contains(&value))
    {
        return error.to_string();
    }
    i18n::tr(
        "无法读取该文件，文件可能已损坏或暂时不可用",
        "Unable to read file — it may be damaged or unavailable",
    )
    .to_string()
}

pub fn duplicates_total_pages(group_count: usize) -> usize {
    group_count.div_ceil(DUPLICATES_PAGE_SIZE).max(1)
}

pub fn rebuild_duplicate_view(
    tab: &mut FolderTab,
    sort: DuplicateSort,
    kind_filter: DuplicateKindFilter,
) {
    if tab.vision_report.is_some() && tab.entry_index_dirty {
        tab.rebuild_entry_index();
    }
    let Some(report) = tab.vision_report.as_ref() else {
        tab.duplicate_order.clear();
        tab.duplicate_group_times.clear();
        tab.duplicate_group_pixels.clear();
        tab.duplicate_time_range = None;
        tab.duplicate_order_revision = tab.duplicates_revision;
        tab.duplicate_order_sort = sort;
        tab.duplicate_order_kind = kind_filter;
        return;
    };
    let entries = &tab.entries;
    let lookup = &tab.entry_index;
    let mut times = Vec::with_capacity(report.groups.len());
    let mut pixels = Vec::with_capacity(report.groups.len());
    for group in &report.groups {
        let mut best_time = i64::MIN;
        let mut best_pixels = 0u64;
        for path in &group.paths {
            if let Some(&index) = lookup.get(path)
                && let Some(entry) = entries.get(index)
            {
                best_time = best_time.max(entry_time_seconds(entry));
                best_pixels = best_pixels.max(entry_pixels(entry));
            }
        }
        times.push(best_time);
        pixels.push(best_pixels);
    }

    let mut order: Vec<usize> = report
        .groups
        .iter()
        .enumerate()
        .filter(|(_, group)| kind_filter.matches(group.kind))
        .map(|(idx, _)| idx)
        .collect();

    order.sort_by(|&left, &right| {
        let count = report.groups[right]
            .items
            .len()
            .cmp(&report.groups[left].items.len());
        let reclaimable = report.groups[right]
            .reclaimable_bytes
            .cmp(&report.groups[left].reclaimable_bytes);
        let sim = report.groups[right]
            .similarity
            .cmp(&report.groups[left].similarity);
        match sort {
            DuplicateSort::Count => count
                .then(reclaimable)
                .then(sim)
                .then_with(|| times[right].cmp(&times[left])),
            DuplicateSort::Reclaimable => reclaimable
                .then(count)
                .then(sim)
                .then_with(|| times[right].cmp(&times[left])),
            DuplicateSort::Similarity => sim
                .then(count)
                .then(reclaimable)
                .then_with(|| times[right].cmp(&times[left])),
            DuplicateSort::TakenTime => times[right]
                .cmp(&times[left])
                .then(count)
                .then_with(|| pixels[right].cmp(&pixels[left])),
            DuplicateSort::Resolution => pixels[right]
                .cmp(&pixels[left])
                .then(count)
                .then_with(|| times[right].cmp(&times[left])),
        }
        .then_with(|| {
            report.groups[left]
                .preferred
                .cmp(&report.groups[right].preferred)
        })
    });

    let mut range: Option<(i64, i64)> = None;
    for &idx in &order {
        let time = times[idx];
        if time == i64::MIN {
            continue;
        }
        range = Some(match range {
            None => (time, time),
            Some((min, max)) => (min.min(time), max.max(time)),
        });
    }
    if sort == DuplicateSort::TakenTime
        && let Some(range) = range
        && let Some(&group) = order.first()
        && let Some(&time) = times.get(group)
        && time != i64::MIN
    {
        tab.duplicates_time_cursor = time_fraction(time, range);
    }

    let visible_count = order.len();
    tab.duplicate_group_times = times;
    tab.duplicate_group_pixels = pixels;
    tab.duplicate_time_range = range;
    tab.duplicate_order = order;
    tab.duplicate_order_revision = tab.duplicates_revision;
    tab.duplicate_order_sort = sort;
    tab.duplicate_order_kind = kind_filter;
    let pages = duplicates_total_pages(visible_count);
    tab.duplicates_page = tab.duplicates_page.min(pages.saturating_sub(1));
    if tab.duplicates_start >= visible_count {
        tab.duplicates_start = visible_count.saturating_sub(1);
    }
}

pub fn quarantine_files(
    root: &Path,
    subfolder: &str,
    paths: &[PathBuf],
) -> (PathBuf, Vec<PathBuf>, Vec<(PathBuf, String)>) {
    let dest_root = root.join(subfolder);
    let mut moved = Vec::new();
    let mut failed = Vec::new();
    if let Err(error) = fs::create_dir_all(&dest_root) {
        for p in paths {
            failed.push((p.clone(), format!("无法创建隔离目录：{error}")));
        }
        return (dest_root, moved, failed);
    }

    for src in paths {
        if !src.exists() {
            failed.push((src.clone(), "文件不存在".to_string()));
            continue;
        }
        let target = unique_quarantine_target(root, &dest_root, src);
        if let Some(parent) = target.parent()
            && let Err(error) = fs::create_dir_all(parent)
        {
            failed.push((src.clone(), format!("无法创建目标子目录：{error}")));
            continue;
        }
        match fs::rename(src, &target) {
            Ok(()) => moved.push(src.clone()),
            Err(_) => match fs::copy(src, &target).and_then(|_| fs::remove_file(src)) {
                Ok(()) => moved.push(src.clone()),
                Err(error) => {
                    let _ = fs::remove_file(&target);
                    failed.push((src.clone(), format!("移动失败：{error}")));
                }
            },
        }
    }
    (dest_root, moved, failed)
}

fn unique_quarantine_target(root: &Path, dest_root: &Path, src: &Path) -> PathBuf {
    let rel = src
        .strip_prefix(root)
        .ok()
        .filter(|p| !p.as_os_str().is_empty());
    let base_target = match rel {
        Some(relative) => dest_root.join(relative),
        None => dest_root.join(src.file_name().unwrap_or_default()),
    };
    if !base_target.exists() {
        return base_target;
    }
    let stem = base_target
        .file_stem()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_else(|| "file".to_string());
    let ext = base_target
        .extension()
        .map(|e| e.to_string_lossy().to_string());
    let parent = base_target.parent().unwrap_or(dest_root);
    for counter in 1..10_000u32 {
        let name = match &ext {
            Some(ext) => format!("{stem}_{counter}.{ext}"),
            None => format!("{stem}_{counter}"),
        };
        let candidate = parent.join(name);
        if !candidate.exists() {
            return candidate;
        }
    }
    base_target
}

pub fn export_manifest_csv_with_progress(
    entries: &[&MediaEntry],
    include_sha256: bool,
    output: &Path,
    done: Option<&std::sync::atomic::AtomicUsize>,
    cancel: Option<&std::sync::atomic::AtomicBool>,
) -> Result<usize, String> {
    let mut lines = String::new();
    lines.push_str(if include_sha256 {
        "name,path,kind,format,size_bytes,resolution,taken_at,camera,lens,exposure,gps_lat,gps_lon,sha256\n"
    } else {
        "name,path,kind,format,size_bytes,resolution,taken_at,camera,lens,exposure,gps_lat,gps_lon\n"
    });

    for entry in entries {
        if cancel.is_some_and(|c| c.load(std::sync::atomic::Ordering::Relaxed)) {
            return Err(i18n::tr("导出已取消", "Export cancelled").to_string());
        }
        let resolution = entry.resolution_label().unwrap_or_default();
        let taken_at = entry
            .taken_at()
            .map(|dt| dt.format("%Y-%m-%d %H:%M:%S").to_string())
            .unwrap_or_default();
        let camera = entry.camera_label().unwrap_or_default();
        let lens = entry
            .image
            .as_ref()
            .and_then(|img| img.lens.clone())
            .unwrap_or_default();
        let exposure = entry
            .image
            .as_ref()
            .and_then(|img| img.exposure_label())
            .unwrap_or_default();
        let gps = match entry.kind {
            MediaKind::Image => entry.image.as_ref().and_then(|i| i.gps),
            MediaKind::Video => entry.video.as_ref().and_then(|v| v.gps),
        };
        let lat = gps.map(|g| format!("{:.6}", g.0)).unwrap_or_default();
        let lon = gps.map(|g| format!("{:.6}", g.1)).unwrap_or_default();

        let mut fields = vec![
            csv_escape(&entry.name),
            csv_escape(&entry.path.display().to_string()),
            csv_escape(entry.kind.label()),
            csv_escape(&entry.format_label()),
            entry.size.to_string(),
            csv_escape(&resolution),
            csv_escape(&taken_at),
            csv_escape(&camera),
            csv_escape(&lens),
            csv_escape(&exposure),
            lat,
            lon,
        ];
        if include_sha256 {
            let hash = vision::sha256_file(&entry.path)
                .map(|digest| vision::sha256_hex(&digest))
                .unwrap_or_default();
            fields.push(hash);
        }
        lines.push_str(&fields.join(","));
        lines.push('\n');
        if let Some(d) = done {
            d.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        }
    }

    fs::write(output, lines.as_bytes()).map_err(|error| {
        format!(
            "{}{error}",
            i18n::tr("写入 CSV 失败：", "Failed to write CSV: ")
        )
    })?;
    Ok(entries.len())
}

pub fn export_manifest_json_with_progress(
    entries: &[&MediaEntry],
    include_sha256: bool,
    output: &Path,
    done: Option<&std::sync::atomic::AtomicUsize>,
    cancel: Option<&std::sync::atomic::AtomicBool>,
) -> Result<usize, String> {
    let mut rows = Vec::with_capacity(entries.len());
    for entry in entries {
        if cancel.is_some_and(|c| c.load(std::sync::atomic::Ordering::Relaxed)) {
            return Err(i18n::tr("导出已取消", "Export cancelled").to_string());
        }
        let gps = match entry.kind {
            MediaKind::Image => entry.image.as_ref().and_then(|i| i.gps),
            MediaKind::Video => entry.video.as_ref().and_then(|v| v.gps),
        };
        let sha256 = if include_sha256 {
            vision::sha256_file(&entry.path)
                .ok()
                .map(|d| vision::sha256_hex(&d))
        } else {
            None
        };
        rows.push(serde_json::json!({
            "name": entry.name,
            "path": entry.path.display().to_string(),
            "kind": entry.kind.label(),
            "format": entry.format_label(),
            "size_bytes": entry.size,
            "resolution": entry.resolution_label(),
            "taken_at": entry.taken_at().map(|dt| dt.format("%Y-%m-%d %H:%M:%S").to_string()),
            "camera": entry.camera_label(),
            "lens": entry.image.as_ref().and_then(|img| img.lens.clone()),
            "exposure": entry.image.as_ref().and_then(|img| img.exposure_label()),
            "gps": gps.map(|(lat, lon)| serde_json::json!({ "lat": lat, "lon": lon })),
            "sha256": sha256,
        }));
        if let Some(d) = done {
            d.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        }
    }
    let json = serde_json::to_vec_pretty(&rows).map_err(|error| {
        format!(
            "{}{error}",
            i18n::tr("序列化 JSON 失败：", "Failed to serialize JSON: ")
        )
    })?;
    fs::write(output, json).map_err(|error| {
        format!(
            "{}{error}",
            i18n::tr("写入 JSON 失败：", "Failed to write JSON: ")
        )
    })?;
    Ok(entries.len())
}

fn csv_escape(value: &str) -> String {
    if value.contains([',', '"', '\n', '\r']) {
        format!("\"{}\"", value.replace('"', "\"\""))
    } else {
        value.to_string()
    }
}

pub fn time_fraction(seconds: i64, range: (i64, i64)) -> f32 {
    if range.1 <= range.0 {
        return 1.0;
    }
    ((seconds.saturating_sub(range.0)) as f64 / (range.1 - range.0) as f64).clamp(0.0, 1.0) as f32
}

pub fn format_timeline_date(seconds: i64, with_day: bool) -> String {
    let Some(value) = chrono::DateTime::from_timestamp(seconds, 0) else {
        return "—".to_string();
    };
    if with_day {
        value.format("%Y.%m.%d").to_string()
    } else {
        value.format("%Y.%m").to_string()
    }
}

pub fn nearest_time_index(order: &[usize], times: &[i64], target: i64) -> Option<usize> {
    order
        .iter()
        .enumerate()
        .filter(|(_, group)| times.get(**group).is_some_and(|time| *time != i64::MIN))
        .min_by_key(|(_, group)| times[**group].abs_diff(target))
        .map(|(index, _)| index)
}

pub fn timeline_axis(
    ui: &mut Ui,
    range: (i64, i64),
    cursor: &mut f32,
    aria_label: &str,
) -> Option<i64> {
    let p = widgets::palette(ui);
    let width = ui.available_width().max(160.0);
    let compact = width < 420.0;
    let height = if compact { 46.0 } else { 52.0 };
    let (rect, response) =
        ui.allocate_exact_size(Vec2::new(width, height), Sense::click_and_drag());
    response.widget_info(|| egui::WidgetInfo::slider(true, *cursor as f64, aria_label));
    let inset = if compact { 20.0 } else { 26.0 };
    let track = Rect::from_min_max(
        egui::pos2(rect.left() + inset, rect.top() + 23.0),
        egui::pos2(rect.right() - inset, rect.top() + 27.0),
    );
    let painter = ui.painter().with_clip_rect(rect);
    painter.rect_filled(track, 3, p.surface_soft);
    let last_tick = if compact { 2 } else { 4 };
    for step in 0..=last_tick {
        let fraction = step as f32 / last_tick as f32;
        let x = egui::lerp(track.left()..=track.right(), fraction);
        let seconds = range.0 + ((range.1 - range.0) as f64 * fraction as f64).round() as i64;
        painter.line_segment(
            [
                egui::pos2(x, track.top() - 2.5),
                egui::pos2(x, track.bottom() + 2.5),
            ],
            Stroke::new(1.0, p.border_strong),
        );
        let (text_x, text_align) = if step == 0 {
            (rect.left() + 2.0, Align2::LEFT_BOTTOM)
        } else if step == last_tick {
            (rect.right() - 2.0, Align2::RIGHT_BOTTOM)
        } else {
            (x, Align2::CENTER_BOTTOM)
        };
        painter.text(
            egui::pos2(text_x, rect.bottom() - 3.0),
            text_align,
            format_timeline_date(seconds, false),
            FontId::monospace(9.5),
            p.coffee,
        );
    }
    if let Some(position) = response.interact_pointer_pos()
        && (response.dragged() || response.clicked())
    {
        *cursor = ((position.x - track.left()) / track.width().max(1.0)).clamp(0.0, 1.0);
    }
    let fraction = cursor.clamp(0.0, 1.0);
    let x = egui::lerp(track.left()..=track.right(), fraction);
    painter.circle_filled(egui::pos2(x, track.center().y), 5.5, p.amber);
    let seconds = range.0 + ((range.1 - range.0) as f64 * fraction as f64).round() as i64;
    let label = format_timeline_date(seconds, true);
    let label_width = 72.0;
    let label_rect = Rect::from_center_size(
        egui::pos2(
            x.clamp(
                rect.left() + label_width * 0.5,
                rect.right() - label_width * 0.5,
            ),
            track.top() - 11.0,
        ),
        Vec2::new(label_width, 16.0),
    );
    painter.rect_filled(
        label_rect,
        8,
        widgets::color_soft(p.amber, if p.dark { 34 } else { 26 }),
    );
    painter.text(
        label_rect.center(),
        Align2::CENTER_CENTER,
        label,
        FontId::monospace(9.5),
        p.amber,
    );
    if response.hovered() || response.dragged() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    if response.drag_stopped() || response.clicked() {
        Some(seconds)
    } else {
        None
    }
}

pub fn duplicate_time_axis(
    ui: &mut Ui,
    order: &[usize],
    times: &[i64],
    range: (i64, i64),
    cursor: &mut f32,
) -> Option<usize> {
    let seconds = timeline_axis(
        ui,
        range,
        cursor,
        i18n::tr("查重时间轴", "Duplicate timeline"),
    )?;
    nearest_time_index(order, times, seconds)
}

pub fn browse_time_axis(ui: &mut Ui, tab: &mut FolderTab) -> Option<usize> {
    let range = tab.filtered_time_range?;
    let seconds = timeline_axis(
        ui,
        range,
        &mut tab.browse_time_cursor,
        i18n::tr("照片时间轴", "Photo timeline"),
    )?;
    let entries = &tab.entries;
    let mut best: Option<(usize, u64)> = None;
    for (position, &index) in tab.filtered.iter().enumerate() {
        let time = entry_time_seconds(&entries[index]);
        if time == i64::MIN {
            continue;
        }
        let distance = time.abs_diff(seconds);
        if best.is_none_or(|(_, previous)| distance < previous) {
            best = Some((position, distance));
        }
    }
    best.map(|(position, _)| position)
}

pub fn go_duplicates_page(tab: &mut FolderTab, target: usize, total_pages: usize) {
    let last = total_pages.saturating_sub(1);
    let now = Instant::now();
    if target > last {
        tab.duplicates_scroll_top = true;
        tab.duplicates_notice = Some((
            i18n::tr("已经是最后一页", "Already on the last page").to_string(),
            now,
        ));
        return;
    }
    if target == tab.duplicates_page {
        tab.duplicates_scroll_top = true;
        tab.duplicates_notice = Some((
            if target == 0 {
                i18n::tr("已经是第一页", "Already on the first page").to_string()
            } else {
                i18n::tr("已在当前页", "Already on this page").to_string()
            },
            now,
        ));
        return;
    }
    tab.duplicates_page = target;
    tab.duplicates_scroll_top = true;
    tab.duplicates_notice = Some((
        if i18n::is_en() {
            format!("Page {} / {}", target + 1, total_pages)
        } else {
            format!("第 {} / {} 页", target + 1, total_pages)
        },
        now,
    ));
}

pub fn group_value<'a>(group: &'a ExifGroup, label: &str) -> Option<&'a str> {
    group
        .fields
        .iter()
        .find(|field| field.label == label)
        .map(|field| field.value.as_str())
}

pub fn collapsed_summary(
    group_name: &str,
    entry: &MediaEntry,
    group: &ExifGroup,
) -> Vec<(String, String)> {
    let value = |label: &str| {
        group_value(group, label)
            .filter(|value| meaningful_summary_value(value))
            .map(ToString::to_string)
    };
    let resolution = || {
        entry
            .resolution_label()
            .filter(|value| meaningful_summary_value(value))
    };
    let items: Vec<(&str, Option<String>)> = match group_name {
        "基本与设备" => vec![
            ("品牌", value("品牌")),
            ("型号", value("型号")),
            ("分辨率", resolution()),
            ("作者", value("作者")),
            ("版权", value("版权")),
        ],
        "拍摄参数" => vec![
            ("拍摄时间", value("拍摄时间")),
            ("光圈", value("光圈")),
            ("快门", value("快门速度")),
            ("焦距", value("焦距")),
            ("ISO", value("ISO")),
        ],
        "位置信息" => vec![
            ("纬度", value("纬度")),
            ("经度", value("经度")),
            ("海拔", value("海拔")),
        ],
        "视频概要" => vec![
            ("编码格式", value("编码格式")),
            ("封装格式", value("封装格式")),
            ("帧率", value("帧率")),
            ("分辨率", value("分辨率")),
        ],
        _ => Vec::new(),
    };
    items
        .into_iter()
        .filter_map(|(label, value)| value.map(|value| (label.to_string(), value)))
        .collect()
}

fn meaningful_summary_value(value: &str) -> bool {
    let value = value.trim();
    let normalized = value.trim_matches('"').trim().to_lowercase();
    !matches!(
        normalized.as_str(),
        "" | "null" | "(null)" | "none" | "n/a" | "unknown" | "未知" | "—" | "-"
    )
}

pub fn show_details_pending(ui: &mut Ui, loading: bool) {
    let p = widgets::palette(ui);
    widgets::card(ui, |ui| {
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            if loading {
                widgets::spinner(ui, 15.0);
            }
            let message = if loading {
                i18n::tr("正在读取文件元数据…", "Loading file metadata…")
            } else {
                i18n::tr(
                    "没有可显示的文件元数据",
                    "No metadata available for this file",
                )
            };
            ui.label(RichText::new(message).size(12.5).color(p.muted));
        });
        ui.add_space(6.0);
    });
}

pub fn show_summary_line(ui: &mut Ui, fields: &[(String, String)]) {
    if fields.is_empty() {
        return;
    }
    let p = widgets::palette(ui);
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        for (label, value) in fields {
            let label_disp = i18n::translate_exif_label(label);
            let value_disp = i18n::translate_datetime_display(value);
            ui.label(RichText::new(label_disp).size(10.5).color(p.coffee));
            let response = ui.add(Label::new(
                RichText::new(widgets::truncate(&value_disp, 32))
                    .size(12.0)
                    .color(p.text),
            ));
            if value_disp.chars().count() > 32 {
                response.hover_tip(value_disp);
            }
            ui.add_space(10.0);
        }
    });
}

pub fn show_quick_facts(ui: &mut Ui, entry: &MediaEntry) {
    let facts: Vec<(&str, String)> = match entry.kind {
        MediaKind::Image => {
            let info = entry.image.as_ref();
            vec![
                (
                    i18n::tr("相机", "Camera"),
                    info.and_then(|item| item.camera_label())
                        .unwrap_or_else(|| "—".to_string()),
                ),
                (
                    i18n::tr("镜头", "Lens"),
                    info.and_then(|item| item.lens.clone())
                        .filter(|value| !value.trim().is_empty())
                        .unwrap_or_else(|| "—".to_string()),
                ),
                (
                    i18n::tr("曝光", "Exposure"),
                    info.and_then(|item| item.exposure_label())
                        .unwrap_or_else(|| "—".to_string()),
                ),
                (
                    i18n::tr("拍摄时间", "Date Taken"),
                    info.and_then(|item| item.taken_at)
                        .map(|value| format_friendly_datetime(&value))
                        .unwrap_or_else(|| "—".to_string()),
                ),
            ]
        }
        MediaKind::Video => {
            let info = entry.video.as_ref();
            vec![
                (
                    i18n::tr("编码格式", "Codec"),
                    info.and_then(|item| item.codec.clone())
                        .unwrap_or_else(|| "—".to_string()),
                ),
                (
                    i18n::tr("封装格式", "Container"),
                    info.and_then(|item| item.container.clone())
                        .unwrap_or_else(|| "—".to_string()),
                ),
                (
                    i18n::tr("帧率", "Frame Rate"),
                    info.and_then(|item| item.fps)
                        .map(format_fps)
                        .unwrap_or_else(|| "—".to_string()),
                ),
                (
                    i18n::tr("分辨率", "Resolution"),
                    info.and_then(|item| item.resolution_label())
                        .unwrap_or_else(|| "—".to_string()),
                ),
            ]
        }
    };

    let cols = if ui.available_width() < 600.0 { 2 } else { 4 };
    if cols == 4 {
        ui.columns(4, |columns| {
            for (column, (label, value)) in columns.iter_mut().zip(facts.iter()) {
                fact_card(column, label, value);
            }
        });
    } else {
        ui.columns(2, |columns| {
            fact_card(&mut columns[0], facts[0].0, &facts[0].1);
            columns[0].add_space(6.0);
            fact_card(&mut columns[0], facts[2].0, &facts[2].1);
            fact_card(&mut columns[1], facts[1].0, &facts[1].1);
            columns[1].add_space(6.0);
            fact_card(&mut columns[1], facts[3].0, &facts[3].1);
        });
    }
}

fn fact_card(ui: &mut Ui, label: &str, value: &str) {
    let p = widgets::palette(ui);
    widgets::card_compact(ui, |ui| {
        ui.set_min_height(40.0);
        ui.label(RichText::new(label).size(10.5).color(p.coffee));
        ui.add_space(2.0);
        ui.add(Label::new(RichText::new(value).size(12.5).color(p.text)).truncate())
            .hover_tip(value);
    });
}

pub fn show_video_placeholder(
    ui: &mut Ui,
    entry: &MediaEntry,
    texture: Option<&egui::TextureHandle>,
    loading: bool,
    error: Option<&str>,
) -> bool {
    let p = widgets::palette(ui);
    let width = ui.available_width().max(160.0);
    let aspect = texture
        .map(|texture| {
            let size = texture.size_vec2();
            (size.x / size.y.max(1.0)).clamp(0.6, 2.6)
        })
        .unwrap_or(16.0 / 9.0);
    let height = (width / aspect).clamp(180.0, 380.0);
    let (rect, response) = ui.allocate_exact_size(Vec2::new(width, height), Sense::click());
    let painter = ui.painter().clone().with_clip_rect(rect);
    painter.rect_filled(rect, 10, p.media_well);

    if let Some(texture) = texture {
        let texture_size = texture.size_vec2();
        let scale =
            (rect.width() / texture_size.x.max(1.0)).min(rect.height() / texture_size.y.max(1.0));
        let fitted = Rect::from_center_size(rect.center(), texture_size * scale);
        widgets::paint_rounded_image(&painter, fitted, texture.id(), 8);
    }

    let shade = Rect::from_min_max(
        egui::pos2(rect.left(), rect.bottom() - 68.0),
        rect.right_bottom(),
    );
    painter.rect_filled(shade, 10, Color32::from_rgba_unmultiplied(8, 10, 16, 195));

    let center = rect.center();
    let hover = ui.ctx().animate_bool_with_time(
        Id::unique(("video-play", ui.scope_id(), &entry.path)),
        response.hovered(),
        0.14,
    );
    painter.circle_filled(
        center,
        28.0 + hover * 3.0,
        Color32::from_rgba_unmultiplied(10, 14, 22, 215),
    );
    painter.circle_stroke(
        center,
        28.0 + hover * 3.0,
        Stroke::new(1.2 + hover * 0.6, widgets::color_soft(p.amber, 175)),
    );
    let triangle = vec![
        center + Vec2::new(-4.0, -8.0),
        center + Vec2::new(-4.0, 8.0),
        center + Vec2::new(9.0, 0.0),
    ];
    painter.add(egui::Shape::convex_polygon(triangle, p.amber, Stroke::NONE));

    let mut first = Vec::new();
    if let Some(video) = &entry.video {
        if let Some(codec) = &video.codec {
            first.push(codec.clone());
        }
        if let Some(container) = &video.container {
            first.push(container.clone());
        }
    }
    if first.is_empty() {
        first.push(entry.format_label());
    }
    let mut second = Vec::new();
    if let Some(video) = &entry.video {
        if let Some(duration) = video.duration_label() {
            second.push(duration);
        }
        if let Some(resolution) = video.resolution_label() {
            second.push(resolution);
        }
        if let Some(fps) = video.fps {
            second.push(format_fps(fps));
        }
    }
    painter.text(
        rect.left_bottom() + Vec2::new(14.0, -32.0),
        Align2::LEFT_BOTTOM,
        first.join(" · "),
        FontId::proportional(12.5),
        Color32::from_rgb(236, 240, 248),
    );
    if !second.is_empty() {
        painter.text(
            rect.left_bottom() + Vec2::new(14.0, -14.0),
            Align2::LEFT_BOTTOM,
            second.join(" · "),
            FontId::proportional(10.5),
            Color32::from_rgb(165, 176, 196),
        );
    }
    painter.text(
        rect.right_bottom() + Vec2::new(-14.0, -22.0),
        Align2::RIGHT_CENTER,
        i18n::tr("点击用系统播放器打开", "Click to open in system player"),
        FontId::proportional(10.5),
        if response.hovered() {
            p.amber
        } else {
            Color32::from_rgb(165, 176, 196)
        },
    );

    if texture.is_none() && loading {
        ui.put(
            Rect::from_center_size(center + Vec2::new(0.0, 44.0), Vec2::splat(18.0)),
            egui::Spinner::new().size(16.0),
        );
    } else if let Some(error) = error {
        painter.text(
            center + Vec2::new(0.0, 56.0),
            Align2::CENTER_CENTER,
            widgets::truncate(&friendly_media_error(error), 60),
            FontId::proportional(10.5),
            Color32::from_rgb(175, 185, 200),
        );
    }

    if response.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    response.clicked()
}

pub fn build_info_text(entry: &MediaEntry, groups: &[ExifGroup], show_raw: bool) -> String {
    let mut text = String::new();
    text.push_str(&format!(
        "{}: {}\n",
        i18n::tr("文件名", "Filename"),
        entry.name
    ));
    text.push_str(&format!(
        "{}: {}\n",
        i18n::tr("路径", "Path"),
        entry.path.display()
    ));
    text.push_str(&format!(
        "{}: {} · {}\n",
        i18n::tr("类型", "Type"),
        entry.kind.label(),
        entry.format_label()
    ));
    text.push_str(&format!(
        "{}: {}\n",
        i18n::tr("大小", "Size"),
        entry.size_label()
    ));
    if let Some(modified) = entry.modified {
        text.push_str(&format!(
            "{}: {}\n",
            i18n::tr("修改时间", "Modified"),
            format_friendly_local(&modified)
        ));
    }
    if let Some(resolution) = entry.resolution_label() {
        text.push_str(&format!(
            "{}: {resolution}\n",
            i18n::tr("尺寸", "Dimensions")
        ));
    }
    if let Some(at) = entry.taken_at() {
        text.push_str(&format!(
            "{}: {}\n",
            i18n::tr("拍摄/创建时间", "Date Taken"),
            format_friendly_datetime(&at)
        ));
    }
    for group in groups {
        let fields: Vec<&ExifField> = group
            .fields
            .iter()
            .filter(|field| show_raw || !is_raw_label(&field.label))
            .collect();
        if fields.is_empty() {
            continue;
        }
        text.push_str(&format!(
            "\n[{}]\n",
            i18n::translate_exif_group(&group.name)
        ));
        for field in fields {
            text.push_str(&format!(
                "{}: {}\n",
                i18n::translate_exif_label(&field.label),
                i18n::translate_datetime_display(&field.value)
            ));
        }
    }
    text
}

pub fn field_label(ui: &mut Ui, label: &str, optional: bool) {
    let p = widgets::palette(ui);
    ui.horizontal(|ui| {
        ui.label(RichText::new(label).size(11.5).strong().color(p.muted));
        if optional {
            ui.label(
                RichText::new(i18n::tr("选填", "Optional"))
                    .size(9.5)
                    .color(p.coffee),
            );
        }
    });
}

pub fn labeled_field(ui: &mut Ui, label: &str, optional: bool, hint: &str, value: &mut String) {
    field_label(ui, label, optional);
    ui.add(
        TextEdit::singleline(value)
            .hint_text(hint)
            .desired_width(f32::INFINITY)
            .margin(Vec2::new(8.0, 5.0)),
    );
    ui.add_space(6.0);
}

pub fn unit_field(
    ui: &mut Ui,
    label: &str,
    prefix: Option<&str>,
    suffix: Option<&str>,
    hint: &str,
    value: &mut String,
) {
    let p = widgets::palette(ui);
    field_label(ui, label, false);
    ui.horizontal(|ui| {
        if let Some(prefix) = prefix {
            ui.label(RichText::new(prefix).size(12.0).color(p.muted));
        }
        let reserve = suffix.map_or(0.0, |_| 26.0) + prefix.map_or(0.0, |_| 26.0);
        let width = (ui.available_width() - reserve).clamp(64.0, 240.0);
        ui.add(
            TextEdit::singleline(value)
                .hint_text(hint)
                .desired_width(width)
                .margin(Vec2::new(8.0, 5.0)),
        );
        if let Some(suffix) = suffix {
            ui.label(RichText::new(suffix).size(12.0).color(p.muted));
        }
    });
    ui.add_space(6.0);
}

fn parse_exif_datetime(value: &str) -> Option<chrono::NaiveDateTime> {
    let value = value.trim();
    [
        "%Y:%m:%d %H:%M:%S",
        "%Y-%m-%d %H:%M:%S",
        "%Y/%m/%d %H:%M:%S",
    ]
    .iter()
    .find_map(|format| chrono::NaiveDateTime::parse_from_str(value, format).ok())
}

fn days_in_month(year: i32, month: u32) -> u32 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if (year % 4 == 0 && year % 100 != 0) || year % 400 == 0 => 29,
        2 => 28,
        _ => 31,
    }
}

pub fn datetime_field(ui: &mut Ui, value: &mut String) {
    let p = widgets::palette(ui);
    field_label(ui, i18n::tr("拍摄时间", "Date Taken"), false);
    if value.trim().is_empty() {
        ui.horizontal(|ui| {
            ui.label(
                RichText::new(i18n::tr("尚未设置", "Not set"))
                    .size(12.0)
                    .color(p.muted),
            );
            if widgets::btn_secondary(ui, i18n::tr("+ 添加拍摄时间", "+ Set Date Taken")).clicked()
            {
                *value = chrono::Local::now().format("%Y:%m:%d %H:%M:%S").to_string();
            }
        });
        ui.add_space(6.0);
        return;
    }
    let Some(parsed) = parse_exif_datetime(value) else {
        ui.add(
            TextEdit::singleline(value)
                .hint_text("YYYY:MM:DD HH:MM:SS")
                .desired_width(f32::INFINITY),
        );
        ui.label(
            RichText::new(i18n::tr(
                "当前值不是标准 EXIF 时间格式，修改后请保持 YYYY:MM:DD HH:MM:SS。",
                "Non-standard EXIF date format — use YYYY:MM:DD HH:MM:SS when editing.",
            ))
            .size(10.0)
            .color(p.amber),
        );
        ui.add_space(6.0);
        return;
    };
    use chrono::{Datelike, Timelike};
    let (mut year, mut month, mut day) = (parsed.year(), parsed.month(), parsed.day());
    let (mut hour, mut minute, mut second) = (parsed.hour(), parsed.minute(), parsed.second());
    let changed = ui
        .horizontal_wrapped(|ui| {
            let y = ui.add(
                egui::DragValue::new(&mut year)
                    .range(1970..=2100)
                    .speed(1.0)
                    .suffix(i18n::tr(" 年", " Y")),
            );
            let m = ui.add(
                egui::DragValue::new(&mut month)
                    .range(1..=12)
                    .speed(0.2)
                    .suffix(i18n::tr(" 月", " M")),
            );
            let d = ui.add(
                egui::DragValue::new(&mut day)
                    .range(1..=days_in_month(year, month))
                    .speed(0.2)
                    .suffix(i18n::tr(" 日", " D")),
            );
            ui.add_space(6.0);
            let h = ui.add(
                egui::DragValue::new(&mut hour)
                    .range(0..=23)
                    .speed(0.2)
                    .suffix(i18n::tr(" 时", " h")),
            );
            let min = ui.add(
                egui::DragValue::new(&mut minute)
                    .range(0..=59)
                    .speed(0.2)
                    .suffix(i18n::tr(" 分", " m")),
            );
            let s = ui.add(
                egui::DragValue::new(&mut second)
                    .range(0..=59)
                    .speed(0.2)
                    .suffix(i18n::tr(" 秒", " s")),
            );
            y.changed() || m.changed() || d.changed() || h.changed() || min.changed() || s.changed()
        })
        .inner;
    if changed {
        day = day.min(days_in_month(year, month));
        *value = format!("{year:04}:{month:02}:{day:02} {hour:02}:{minute:02}:{second:02}");
        ui.ctx().request_repaint();
    }
    ui.add_space(6.0);
}

pub fn info_row(ui: &mut Ui, label: &str, value: &str) {
    let p = widgets::palette(ui);
    ui.horizontal_top(|ui| {
        ui.allocate_ui_with_layout(
            Vec2::new(116.0, 19.0),
            Layout::left_to_right(Align::Min),
            |ui| {
                ui.label(RichText::new(label).size(11.5).color(p.coffee));
            },
        );
        ui.add(
            Label::new(RichText::new(value).size(12.5).color(p.text))
                .wrap()
                .selectable(true),
        );
    });
    ui.add_space(2.5);
}

pub fn warning_card(ui: &mut Ui, title: &str, message: &str) {
    let p = widgets::palette(ui);
    Frame::new()
        .fill(widgets::color_soft(p.red, if p.dark { 22 } else { 16 }))
        .stroke(Stroke::new(1.0, widgets::color_soft(p.red, 86)))
        .corner_radius(10)
        .inner_margin(Margin::symmetric(12, 9))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(RichText::new(title).size(12.5).strong().color(p.red));
            ui.add_space(2.0);
            ui.add(Label::new(RichText::new(message).size(11.5).color(p.muted)).wrap());
        });
}

pub fn tab_button(ui: &mut Ui, text: &str, selected: bool) -> egui::Response {
    tab_button_enabled(ui, text, selected, true)
}

pub fn tab_button_enabled(
    ui: &mut Ui,
    text: &str,
    selected: bool,
    enabled: bool,
) -> egui::Response {
    let p = widgets::palette(ui);
    let response = ui.add_enabled(
        enabled,
        Button::new(
            RichText::new(text)
                .size(12.0)
                .color(if selected { p.ice } else { p.muted }),
        )
        .fill(if selected {
            widgets::color_soft(p.ice, if p.dark { 24 } else { 18 })
        } else {
            p.surface_soft
        })
        .stroke(Stroke::new(
            1.0,
            if selected {
                widgets::color_soft(p.ice, if p.dark { 125 } else { 105 })
            } else {
                p.border
            },
        ))
        .corner_radius(8)
        .min_size(Vec2::new(0.0, widgets::BTN_HEIGHT)),
    );
    if enabled && response.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    response
}

pub fn orientation_options() -> Vec<(u16, &'static str)> {
    vec![
        (1, i18n::tr("1 · 正常", "1 · Normal")),
        (2, i18n::tr("2 · 水平翻转", "2 · Flip Horizontal")),
        (3, i18n::tr("3 · 旋转 180°", "3 · Rotate 180°")),
        (4, i18n::tr("4 · 垂直翻转", "4 · Flip Vertical")),
        (5, i18n::tr("5 · 转置", "5 · Transpose")),
        (6, i18n::tr("6 · 顺时针 90°", "6 · Rotate 90° CW")),
        (7, i18n::tr("7 · 反转置", "7 · Transverse")),
        (8, i18n::tr("8 · 逆时针 90°", "8 · Rotate 90° CCW")),
        (0, i18n::tr("未设置（移除方向标签）", "Unset (Remove Tag)")),
    ]
}

pub fn orientation_label(value: u16) -> &'static str {
    orientation_options()
        .into_iter()
        .find(|(option, _)| *option == value)
        .map(|(_, label)| label)
        .unwrap_or_else(|| i18n::tr("1 · 正常", "1 · Normal"))
}

pub trait HoverTipExt {
    fn hover_tip(self, text: impl Into<egui::WidgetText>) -> Self;
}

impl HoverTipExt for egui::Response {
    fn hover_tip(self, text: impl Into<egui::WidgetText>) -> Self {
        let suppressed = self.ctx.data(|data| {
            data.get_temp::<bool>(Id::unique("exif-modal-open"))
                .unwrap_or(false)
        });
        if suppressed {
            self
        } else {
            self.on_hover_text(text)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn timeline_fraction_and_nearest_index() {
        assert!((time_fraction(200, (100, 300)) - 0.5).abs() < f32::EPSILON);
        assert_eq!(time_fraction(50, (100, 300)), 0.0);
        assert_eq!(time_fraction(400, (100, 300)), 1.0);
        let order = [2, 0, 1];
        let times = [100, 300, 200];
        assert_eq!(nearest_time_index(&order, &times, 210), Some(0));
        assert_eq!(nearest_time_index(&order, &times, 299), Some(2));
        assert_eq!(format_timeline_date(0, true), "1970.01.01");
    }

    #[test]
    fn damaged_image_errors_are_friendly() {
        let message = friendly_media_error(
            "无法解码预览：Format error decoding Jpeg: Error parsing image. Illegal start byte",
        );
        assert_eq!(message, "照片文件可能已损坏，或该格式暂不支持");
        assert_eq!(
            friendly_media_error("未找到可读取的 EXIF: Unknown image format"),
            "照片文件可能已损坏，或该格式暂不支持"
        );
        assert_eq!(
            friendly_media_error("此格式暂不支持内置预览，但 EXIF 信息仍可查看。"),
            "此格式暂不支持内置预览，但 EXIF 信息仍可查看。"
        );
    }

    #[test]
    fn quarantine_moves_safely_without_overwriting() {
        let dir = tempfile::tempdir().unwrap();
        let f1 = dir.path().join("dup.jpg");
        let existing_dir = dir.path().join("_exif_studio_duplicates");
        fs::create_dir_all(&existing_dir).unwrap();
        let existing = existing_dir.join("dup.jpg");
        fs::write(&f1, b"new-dup").unwrap();
        fs::write(&existing, b"old-dup").unwrap();

        let (dest, moved, failed) = quarantine_files(
            dir.path(),
            "_exif_studio_duplicates",
            std::slice::from_ref(&f1),
        );
        assert!(failed.is_empty());
        assert_eq!(moved, vec![f1.clone()]);
        assert!(!f1.exists());
        assert_eq!(fs::read(&existing).unwrap(), b"old-dup");
        assert_eq!(fs::read(dest.join("dup_1.jpg")).unwrap(), b"new-dup");
    }

    #[test]
    fn hides_only_quarantine_and_watermark_subfolders() {
        let root = Path::new("D:/photos");
        assert!(path_in_hidden_subfolder(
            Path::new("D:/photos/_exif_studio_duplicates/a.jpg"),
            root,
            "_exif_studio_duplicates",
            "watermarked",
            "framed"
        ));
        assert!(path_in_hidden_subfolder(
            Path::new("D:/photos/trip/watermarked/b.png"),
            root,
            "_exif_studio_duplicates",
            "watermarked",
            "framed"
        ));
        assert!(path_in_hidden_subfolder(
            Path::new("D:/photos/framed/d.jpg"),
            root,
            "_exif_studio_duplicates",
            "watermarked",
            "framed"
        ));
        assert!(!path_in_hidden_subfolder(
            Path::new("D:/photos/watermarked.png"),
            root,
            "_exif_studio_duplicates",
            "watermarked",
            "framed"
        ));
        assert!(!path_in_hidden_subfolder(
            Path::new("D:/photos/trip/c.jpg"),
            root,
            "_exif_studio_duplicates",
            "watermarked",
            "framed"
        ));
    }
}
