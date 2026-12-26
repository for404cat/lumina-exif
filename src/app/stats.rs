use std::collections::BTreeMap;
use std::path::PathBuf;
use std::time::Duration;

use eframe::egui::{
    self, Align, Align2, Frame, Id, Label, Layout, Margin, Order, Rect, RichText, ScrollArea,
    Sense, Stroke, StrokeKind, Ui, Vec2,
};

use crate::i18n;
use crate::map_picker::{self, MapService, MapViewState};
use crate::model::{MediaEntry, format_bytes, format_duration, trim_float};
use crate::settings::ThemeMode;
use crate::stats::{self, GpsCluster, Stats};
use crate::thumbs::ImageJob;
use crate::widgets::{self, BarInteraction};

use super::helpers::{can_thumbnail, entry_key};
use super::tab::{DateScopeFilter, FolderTab, StatsBarKey};
use super::{ExifStudioApp, MAX_THUMB_INFLIGHT, THUMB_LARGE_SIZE, THUMB_LARGE_VARIANT};

impl ExifStudioApp {
    pub(super) fn central_stats(&mut self, ui: &mut Ui, tab: &mut FolderTab) {
        if tab.stats_dirty || tab.stats.is_none() {
            tab.stats = Some(Stats::compute(&tab.entries));
            tab.stats_dirty = false;
        }
        let mut export_csv = false;
        let mut export_json = false;
        let mut open_session: Option<DateScopeFilter> = None;
        let mut hovered_bar: Option<(StatsBarKey, Rect)> = None;
        let mut clicked_bar: Option<(StatsBarKey, Rect)> = None;
        let mut bar_anchors: Vec<(StatsBarKey, Rect)> = Vec::new();
        let hover_preview_enabled = self.settings.stats_bar_hover_preview;
        if !hover_preview_enabled {
            tab.stats_bar_hover = None;
            tab.stats_bar_pinned = None;
        }
        let theme = self.settings.theme;
        if let Some(stats) = tab.stats.as_ref() {
            show_stats_view(
                ui,
                stats,
                tab.id,
                tab.scanning,
                theme,
                hover_preview_enabled,
                &mut self.map_service,
                &mut tab.stats_map,
                &mut tab.stats_map_sig,
                &mut tab.stats_map_selected,
                &mut tab.stats_clusters_wheel_armed,
                &mut tab.stats_clusters_hover_at,
                &mut export_csv,
                &mut export_json,
                &mut open_session,
                &mut hovered_bar,
                &mut clicked_bar,
                &mut bar_anchors,
            );
        }
        if let Some(filter) = open_session {
            self.request_date_session(tab.id, filter);
        }
        if hover_preview_enabled && let Some(stats) = tab.stats.as_ref() {
            let now = ui.ctx().input(|i| i.time);
            if let Some((key, _)) = clicked_bar {
                tab.stats_bar_pinned = if tab.stats_bar_pinned == Some(key) {
                    None
                } else {
                    Some(key)
                };
            } else if ui.ctx().input(|i| i.key_pressed(egui::Key::Escape))
                || (ui.ctx().input(|i| i.pointer.primary_clicked()) && hovered_bar.is_none())
            {
                tab.stats_bar_pinned = None;
            }
            if let Some((key, _)) = hovered_bar {
                match tab.stats_bar_hover {
                    Some((prev_key, _)) if prev_key == key => {}
                    _ => {
                        tab.stats_bar_hover = Some((key, now));
                    }
                }
            } else {
                tab.stats_bar_hover = None;
            }

            const BAR_HOVER_DELAY_SECS: f64 = 0.45;
            let active_key: Option<StatsBarKey> = tab.stats_bar_pinned.or_else(|| {
                let (key, entered) = tab.stats_bar_hover?;
                if now - entered >= BAR_HOVER_DELAY_SECS {
                    Some(key)
                } else {
                    ui.ctx().request_repaint_after(Duration::from_millis(80));
                    None
                }
            });

            if !self.modal_open()
                && let Some(key) = active_key
                && let Some((_, anchor_rect)) = bar_anchors.iter().find(|(k, _)| *k == key)
            {
                let (title, count, sample_path): (String, usize, Option<&PathBuf>) = match key {
                    StatsBarKey::Year(year) => (
                        DateScopeFilter::Year(year).label(),
                        stats.years.get(&year).copied().unwrap_or(0),
                        stats.year_samples.get(&year),
                    ),
                    StatsBarKey::Month(month) => {
                        let idx = month.saturating_sub(1).min(11) as usize;
                        (
                            DateScopeFilter::Month(month).label(),
                            stats.months[idx],
                            stats.month_samples[idx].as_ref(),
                        )
                    }
                };
                if let Some(sample_path) = sample_path {
                    let sample_entry = tab.entry_by_path(sample_path).cloned();
                    let thumb_key = sample_entry
                        .as_ref()
                        .map(|e| entry_key(e, THUMB_LARGE_VARIANT));
                    let texture = thumb_key.and_then(|k| self.thumb_textures.get(&k));
                    let thumb_failed = thumb_key.is_some_and(|k| self.thumb_failed.contains(&k));
                    if let (Some(e), Some(k)) = (sample_entry.as_ref(), thumb_key)
                        && texture.is_none()
                        && can_thumbnail(e)
                        && self.thumb_pending.len() < MAX_THUMB_INFLIGHT
                        && !self.thumb_pending.contains(&k)
                        && !self.thumb_failed.contains(&k)
                    {
                        let orient = e.image.as_ref().map(|i| i.orientation).unwrap_or(1);
                        self.thumb_pending.insert(k);
                        self.thumbs.request(ImageJob {
                            path: e.path.clone(),
                            max_size: THUMB_LARGE_SIZE,
                            orientation: orient,
                            cache_key: k,
                        });
                    }
                    let sample_name = sample_entry
                        .as_ref()
                        .map(|e| e.name.as_str())
                        .or_else(|| sample_path.file_name().and_then(|n| n.to_str()))
                        .unwrap_or("");
                    show_stats_bar_preview_popup(
                        ui.ctx(),
                        tab.id,
                        *anchor_rect,
                        &title,
                        count,
                        sample_name,
                        texture,
                        thumb_failed,
                    );
                }
            }
        }
        if export_csv || export_json {
            let ext = if export_csv { "csv" } else { "json" };
            let name = format!("folder-manifest.{ext}");
            if let Some(output) = rfd::FileDialog::new()
                .set_title(i18n::tr(
                    "导出当前文件夹元数据清单",
                    "Export Folder Metadata Manifest",
                ))
                .set_file_name(&name)
                .save_file()
            {
                let items: Vec<MediaEntry> = tab.entries.clone();
                self.start_manifest_export_task(items, false, export_csv, output);
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn show_stats_view(
    ui: &mut Ui,
    stats: &Stats,
    tab_id: u64,
    scanning: bool,
    theme: ThemeMode,
    hover_preview_enabled: bool,
    map_service: &mut MapService,
    stats_map: &mut MapViewState,
    stats_map_sig: &mut u64,
    stats_map_selected: &mut Option<usize>,
    clusters_wheel_armed: &mut bool,
    clusters_hover_at: &mut Option<f64>,
    export_csv: &mut bool,
    export_json: &mut bool,
    open_session: &mut Option<DateScopeFilter>,
    hovered_bar: &mut Option<(StatsBarKey, Rect)>,
    clicked_bar: &mut Option<(StatsBarKey, Rect)>,
    bar_anchors: &mut Vec<(StatsBarKey, Rect)>,
) {
    let p = widgets::palette(ui);
    ScrollArea::vertical()
        .id_salt(("stats-scroll", tab_id))
        .auto_shrink([false, false])
        .show(ui, |ui| {
            // 顶部极简标题栏
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new(i18n::tr("影像统计", "Media Analytics"))
                                .size(22.0)
                                .strong()
                                .color(p.text),
                        );
                        ui.add_space(6.0);
                        widgets::pill(
                            ui,
                            &if i18n::is_en() {
                                format!("{} media files", stats.images + stats.videos)
                            } else {
                                format!("{} 个媒体文件", stats.images + stats.videos)
                            },
                            p.ice,
                        );
                        if stats.errors > 0 {
                            widgets::pill(
                                ui,
                                &if i18n::is_en() {
                                    format!("{} read errors", stats.errors)
                                } else {
                                    format!("{} 解析异常", stats.errors)
                                },
                                p.red,
                            );
                        }
                        if scanning {
                            widgets::spinner(ui, 13.0);
                        }
                    });
                    ui.label(
                        RichText::new(i18n::tr(
                            "基于本地 EXIF 与视频容器元数据实时聚合，不写入数据库",
                            "Live aggregation from local EXIF and video containers — no database created",
                        ))
                        .size(11.0)
                        .color(p.coffee),
                    );
                });
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    if stats.images + stats.videos > 0 {
                        if widgets::btn_secondary(ui, i18n::tr("导出 JSON", "Export JSON"))
                            .clicked()
                        {
                            *export_json = true;
                        }
                        if widgets::btn_tinted(ui, i18n::tr("导出 CSV", "Export CSV"), p.teal)
                            .clicked()
                        {
                            *export_csv = true;
                        }
                    }
                });
            });
            ui.add_space(14.0);

            let total_files = stats.images + stats.videos;
            if total_files == 0 {
                ui.add_space(60.0);
                widgets::card(ui, |ui| {
                    widgets::empty_hint(
                        ui,
                        if scanning {
                            i18n::tr("正在等待可统计的媒体文件…", "Waiting for media files…")
                        } else {
                            i18n::tr(
                                "当前文件夹还没有可统计的媒体文件",
                                "No media files found in this folder",
                            )
                        },
                    );
                });
                return;
            }

            let span_sub = match (stats.years.keys().next(), stats.years.keys().next_back()) {
                (Some(first), Some(last)) if first == last => {
                    if i18n::is_en() {
                        format!("Shot in {first}")
                    } else {
                        format!("{first} 年拍摄")
                    }
                }
                (Some(first), Some(last)) => {
                    if i18n::is_en() {
                        format!("Span {first} – {last}")
                    } else {
                        format!("跨度 {first} – {last}")
                    }
                }
                _ => i18n::tr("无 EXIF 拍摄年份", "No capture date").to_string(),
            };
            let video_sub = if stats.video_seconds > 0.0 {
                format!(
                    "{} {}",
                    i18n::tr("总时长", "Total duration"),
                    format_duration(stats.video_seconds)
                )
            } else {
                i18n::tr("无视频时长数据", "No duration data").to_string()
            };
            let total_bytes = stats.image_bytes + stats.video_bytes;
            let avg_size = format_bytes(total_bytes / total_files.max(1) as u64);
            let gps_pct = (stats.gps_count as f64 * 100.0 / total_files as f64).round() as usize;

            // 顶部 4 格高质感 KPI
            ui.columns(4, |columns| {
                widgets::metric_tile(
                    &mut columns[0],
                    i18n::tr("照片数量", "Photos"),
                    &stats.images.to_string(),
                    &span_sub,
                    p.ice,
                );
                widgets::metric_tile(
                    &mut columns[1],
                    i18n::tr("视频数量", "Videos"),
                    &stats.videos.to_string(),
                    &video_sub,
                    p.amber,
                );
                widgets::metric_tile(
                    &mut columns[2],
                    i18n::tr("媒体总占用", "Total Size"),
                    &format_bytes(total_bytes),
                    &if i18n::is_en() {
                        format!("Avg {avg_size} / file")
                    } else {
                        format!("单文件均重 {avg_size}")
                    },
                    p.teal,
                );
                widgets::metric_tile(
                    &mut columns[3],
                    i18n::tr("包含 GPS 定位", "Geotagged"),
                    &stats.gps_count.to_string(),
                    &if i18n::is_en() {
                        format!("{gps_pct}% of all files")
                    } else {
                        format!("占总文件 {gps_pct}%")
                    },
                    p.green,
                );
            });

            ui.add_space(14.0);

            // 时间分布 + 器材与格式构成（双列最短列自动归位补齐，避免小文件夹出现大片空洞）
            let year_keys: Vec<i32> = if stats.years.len() <= 2 {
                stats.years.keys().rev().copied().collect()
            } else {
                stats.years.keys().copied().collect()
            };
            let format_rows = stats::sorted_counts(&stats.formats, 8);
            let model_rows = stats::sorted_counts(&stats.models, 8);
            let make_rows = stats::sorted_counts(&stats.makes, 8);
            let lens_rows = stats::sorted_counts(&stats.lenses, 8);
            let res_rows = stats::sorted_counts(&stats.image_resolutions, 6);

            let masonry = plan_stats_masonry(&[
                (
                    StatsCardId::Years,
                    estimate_years_card_height(stats.years.len()),
                ),
                (StatsCardId::Months, MONTHS_CARD_HEIGHT),
                (
                    StatsCardId::Formats,
                    estimate_bar_card_height(format_rows.len()),
                ),
                (
                    StatsCardId::Models,
                    estimate_bar_card_height(model_rows.len()),
                ),
                (
                    StatsCardId::Makes,
                    estimate_bar_card_height(make_rows.len()),
                ),
                (
                    StatsCardId::Lenses,
                    estimate_bar_card_height(lens_rows.len()),
                ),
                (
                    StatsCardId::Resolutions,
                    estimate_bar_card_height(res_rows.len()),
                ),
            ]);

            let mut render_card = |ui: &mut Ui, id: StatsCardId| match id {
                StatsCardId::Years => {
                    let missing = stats
                        .images
                        .saturating_sub(stats.years.values().copied().sum::<usize>());
                    let base_hint = if hover_preview_enabled {
                        i18n::tr(
                            "双击开新会话 · 单击/悬停预览",
                            "Double-click to open · Click/hover preview",
                        )
                    } else {
                        i18n::tr(
                            "按 EXIF 拍摄时间 · 双击开新会话",
                            "By EXIF date · Double-click to open",
                        )
                    };
                    let hint = if missing > 0 {
                        if i18n::is_en() {
                            format!("{base_hint} · {missing} undated")
                        } else {
                            format!("{base_hint} · {missing} 张无拍摄日期")
                        }
                    } else {
                        base_hint.to_string()
                    };
                    stats_card(
                        ui,
                        i18n::tr("拍摄年份分布", "Shots by Year"),
                        &hint,
                        |ui| {
                            let inter = render_years_adaptive_interactive(
                                ui,
                                &stats.years,
                                p.amber,
                                !hover_preview_enabled,
                                true,
                            );
                            for (idx, r) in inter.rects.iter().copied().enumerate() {
                                if let Some(&y) = year_keys.get(idx) {
                                    bar_anchors.push((StatsBarKey::Year(y), r));
                                }
                            }
                            if let Some(idx) = inter.double_clicked
                                && let Some(&y) = year_keys.get(idx)
                            {
                                *open_session = Some(DateScopeFilter::Year(y));
                            }
                            if let Some((idx, r)) = inter.clicked
                                && let Some(&y) = year_keys.get(idx)
                            {
                                *clicked_bar = Some((StatsBarKey::Year(y), r));
                            }
                            if let Some((idx, r)) = inter.hovered
                                && let Some(&y) = year_keys.get(idx)
                            {
                                *hovered_bar = Some((StatsBarKey::Year(y), r));
                            }
                        },
                    );
                }
                StatsCardId::Months => {
                    stats_card(
                        ui,
                        i18n::tr("月度拍摄节奏", "Monthly Cadence"),
                        if hover_preview_enabled {
                            i18n::tr(
                                "全年 1–12 月 · 双击开新会话",
                                "Jan–Dec · Double-click to open",
                            )
                        } else {
                            i18n::tr(
                                "全年 1–12 月聚合 · 双击开新会话",
                                "Jan–Dec · Double-click to open",
                            )
                        },
                        |ui| {
                            let inter = widgets::months_chart_interactive(
                                ui,
                                &stats.months,
                                p.ice,
                                !hover_preview_enabled,
                            );
                            for (idx, r) in inter.rects.iter().copied().enumerate() {
                                bar_anchors.push((StatsBarKey::Month((idx + 1) as u32), r));
                            }
                            if let Some(idx) = inter.double_clicked {
                                *open_session = Some(DateScopeFilter::Month((idx + 1) as u32));
                            }
                            if let Some((idx, r)) = inter.clicked {
                                *clicked_bar = Some((StatsBarKey::Month((idx + 1) as u32), r));
                            }
                            if let Some((idx, r)) = inter.hovered {
                                *hovered_bar = Some((StatsBarKey::Month((idx + 1) as u32), r));
                            }
                        },
                    );
                }
                StatsCardId::Formats => {
                    stats_card(ui, i18n::tr("文件格式构成", "File Formats"), "", |ui| {
                        widgets::bar_rows(ui, &format_rows, p.ice);
                    });
                }
                StatsCardId::Models => {
                    stats_card(
                        ui,
                        i18n::tr("相机型号 Top", "Top Camera Models"),
                        "",
                        |ui| {
                            widgets::bar_rows(ui, &model_rows, p.amber);
                        },
                    );
                }
                StatsCardId::Makes => {
                    stats_card(
                        ui,
                        i18n::tr("相机品牌 Top", "Top Camera Makes"),
                        "",
                        |ui| {
                            widgets::bar_rows(ui, &make_rows, p.teal);
                        },
                    );
                }
                StatsCardId::Lenses => {
                    stats_card(ui, i18n::tr("镜头 Top", "Top Lenses"), "", |ui| {
                        widgets::bar_rows(ui, &lens_rows, p.green);
                    });
                }
                StatsCardId::Resolutions => {
                    stats_card(
                        ui,
                        i18n::tr("常用分辨率 Top", "Top Resolutions"),
                        "",
                        |ui| {
                            widgets::bar_rows(ui, &res_rows, p.coffee);
                        },
                    );
                }
            };

            ui.columns(2, |columns| {
                for (i, &id) in masonry.left.iter().enumerate() {
                    if i > 0 {
                        columns[0].add_space(STATS_CARD_GAP);
                    }
                    render_card(&mut columns[0], id);
                }
                for (i, &id) in masonry.right.iter().enumerate() {
                    if i > 0 {
                        columns[1].add_space(STATS_CARD_GAP);
                    }
                    render_card(&mut columns[1], id);
                }
            });
            if let Some(tail) = masonry.full_width_tail {
                ui.add_space(STATS_CARD_GAP);
                render_card(ui, tail);
            }

            ui.add_space(14.0);

            // 曝光三角分布
            stats_card(
                ui,
                i18n::tr("曝光参数分布", "Exposure Distribution"),
                i18n::tr("ISO · 光圈 · 焦段", "ISO · Aperture · Focal Length"),
                |ui| {
                    exposure_section(ui, stats);
                },
            );

            ui.add_space(14.0);

            // 地理足迹分布（直接接入开源地图引擎，展示真实底图与可点击足迹聚点）
            let shown_clusters = stats.gps_clusters.len();
            let total_clusters = stats.total_gps_clusters.max(shown_clusters);
            stats_card(
                ui,
                i18n::tr("地理位置分布", "GPS Footprints"),
                &if total_clusters > shown_clusters {
                    if i18n::is_en() {
                        format!(
                            "{} geotagged · top {shown_clusters} / {total_clusters} clusters",
                            stats.gps_count
                        )
                    } else {
                        format!(
                            "{} 个文件带坐标 · 前 {shown_clusters} / {total_clusters} 处拍摄足迹",
                            stats.gps_count
                        )
                    }
                } else if i18n::is_en() {
                    format!("{} geotagged · {total_clusters} cluster(s)", stats.gps_count)
                } else {
                    format!("{} 个文件带坐标 · {total_clusters} 处拍摄足迹", stats.gps_count)
                },
                |ui| {
                    gps_footprint_section(
                        ui,
                        stats,
                        theme,
                        map_service,
                        stats_map,
                        stats_map_sig,
                        stats_map_selected,
                        clusters_wheel_armed,
                        clusters_hover_at,
                    );
                },
            );

            if stats.videos > 0 {
                ui.add_space(14.0);
                stats_card(ui, i18n::tr("视频专项概览", "Video Overview"), "", |ui| {
                    video_stats_section(ui, stats);
                });
            }
            ui.add_space(24.0);
        });
}

const STATS_CARD_GAP: f32 = 12.0;
const MONTHS_CARD_HEIGHT: f32 = 226.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum StatsCardId {
    Years,
    Months,
    Formats,
    Models,
    Makes,
    Lenses,
    Resolutions,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct StatsMasonryPlan {
    left: Vec<StatsCardId>,
    right: Vec<StatsCardId>,
    full_width_tail: Option<StatsCardId>,
}

fn estimate_years_card_height(count: usize) -> f32 {
    match count {
        0 => 92.0,
        1..=2 => 68.0 + count as f32 * 30.0,
        _ => 226.0,
    }
}

fn estimate_bar_card_height(count: usize) -> f32 {
    match count {
        0 => 92.0,
        _ => 68.0 + count as f32 * 26.0,
    }
}

fn plan_stats_masonry(items: &[(StatsCardId, f32)]) -> StatsMasonryPlan {
    let mut plan = StatsMasonryPlan::default();
    let mut left_h = 0.0_f32;
    let mut right_h = 0.0_f32;

    let height_of = |id: StatsCardId| {
        items
            .iter()
            .find(|(item_id, _)| *item_id == id)
            .map(|(_, h)| *h)
            .unwrap_or(0.0)
    };
    let push_left = |plan: &mut StatsMasonryPlan, left_h: &mut f32, id: StatsCardId, h: f32| {
        if !plan.left.is_empty() {
            *left_h += STATS_CARD_GAP;
        }
        plan.left.push(id);
        *left_h += h;
    };
    let push_right = |plan: &mut StatsMasonryPlan, right_h: &mut f32, id: StatsCardId, h: f32| {
        if !plan.right.is_empty() {
            *right_h += STATS_CARD_GAP;
        }
        plan.right.push(id);
        *right_h += h;
    };

    // 固定将年份分布锚定左上、月度节奏锚定右上，其余卡片按最短列贪心自动补齐
    for &(id, h) in items {
        if id == StatsCardId::Years {
            push_left(&mut plan, &mut left_h, id, h);
        } else if id == StatsCardId::Months {
            push_right(&mut plan, &mut right_h, id, h);
        }
    }
    for &(id, h) in items {
        if matches!(id, StatsCardId::Years | StatsCardId::Months) {
            continue;
        }
        if left_h <= right_h {
            push_left(&mut plan, &mut left_h, id, h);
        } else {
            push_right(&mut plan, &mut right_h, id, h);
        }
    }

    let diff = (left_h - right_h).abs();
    if diff > 110.0 {
        let left_taller = left_h > right_h;
        let col = if left_taller { &plan.left } else { &plan.right };
        if col.len() >= 2
            && let Some(&last_id) = col.last()
            && last_id != StatsCardId::Months
        {
            let last_h = height_of(last_id) + STATS_CARD_GAP;
            let (new_left, new_right) = if left_taller {
                ((left_h - last_h).max(0.0), right_h)
            } else {
                (left_h, (right_h - last_h).max(0.0))
            };
            if diff - (new_left - new_right).abs() >= 40.0 {
                if left_taller {
                    plan.left.pop();
                } else {
                    plan.right.pop();
                }
                plan.full_width_tail = Some(last_id);
            }
        }
    }

    plan
}

fn stats_card(ui: &mut Ui, title: &str, hint: &str, add: impl FnOnce(&mut Ui)) {
    widgets::card(ui, |ui| {
        widgets::section_header(ui, title, hint);
        add(ui);
    });
}

fn exposure_section(ui: &mut Ui, stats: &Stats) {
    let p = widgets::palette(ui);
    let iso_data: Vec<(String, usize)> = top_numeric_counts(&stats.isos, 8)
        .into_iter()
        .map(|(value, count)| (format!("ISO {value}"), count))
        .collect();
    let aperture_data: Vec<(String, usize)> = top_numeric_counts(&stats.apertures, 8)
        .into_iter()
        .map(|(value, count)| {
            let text = format!("f/{}", trim_float(value as f64 / 10.0, 1));
            (text, count)
        })
        .collect();
    ui.columns(3, |columns| {
        Frame::new()
            .inner_margin(Margin {
                left: 0,
                right: 10,
                top: 0,
                bottom: 0,
            })
            .show(&mut columns[0], |ui| {
                ui.label(
                    RichText::new(i18n::tr("ISO 感光度", "ISO"))
                        .size(11.5)
                        .strong()
                        .color(p.coffee),
                );
                ui.add_space(6.0);
                widgets::bar_rows(ui, &iso_data, p.teal);
            });
        Frame::new()
            .inner_margin(Margin::symmetric(10, 0))
            .stroke(Stroke::NONE)
            .show(&mut columns[1], |ui| {
                let r = ui.max_rect();
                ui.painter().line_segment(
                    [
                        eframe::egui::pos2(r.left() - 10.0, r.top() + 2.0),
                        eframe::egui::pos2(r.left() - 10.0, r.bottom() - 2.0),
                    ],
                    Stroke::new(1.0, p.border),
                );
                ui.label(
                    RichText::new(i18n::tr("光圈", "Aperture"))
                        .size(11.5)
                        .strong()
                        .color(p.coffee),
                );
                ui.add_space(6.0);
                widgets::bar_rows(ui, &aperture_data, p.amber);
            });
        Frame::new()
            .inner_margin(Margin {
                left: 10,
                right: 0,
                top: 0,
                bottom: 0,
            })
            .show(&mut columns[2], |ui| {
                let r = ui.max_rect();
                ui.painter().line_segment(
                    [
                        eframe::egui::pos2(r.left() - 10.0, r.top() + 2.0),
                        eframe::egui::pos2(r.left() - 10.0, r.bottom() - 2.0),
                    ],
                    Stroke::new(1.0, p.border),
                );
                ui.label(
                    RichText::new(i18n::tr("焦段", "Focal Length"))
                        .size(11.5)
                        .strong()
                        .color(p.coffee),
                );
                ui.add_space(6.0);
                widgets::bar_rows(ui, &stats.focal_bins, p.ice);
            });
    });
}

fn render_years_adaptive(ui: &mut Ui, years: &BTreeMap<i32, usize>, color: egui::Color32) {
    let _ = render_years_adaptive_interactive(ui, years, color, true, false);
}

fn render_years_adaptive_interactive(
    ui: &mut Ui,
    years: &BTreeMap<i32, usize>,
    color: egui::Color32,
    show_default_tooltip: bool,
    interactive: bool,
) -> BarInteraction {
    let mut out = BarInteraction::default();
    if years.is_empty() {
        widgets::empty_hint(ui, i18n::tr("暂无拍摄年份数据", "No capture year data"));
        return out;
    }
    // 只有 1–2 个年份时改用紧凑横向进度条，照片年份保留悬停/单击预览与双击开新会话
    if years.len() <= 2 {
        let p = widgets::palette(ui);
        let max = years.values().copied().max().unwrap_or(1).max(1);
        let total: usize = years.values().copied().sum::<usize>().max(1);
        for (idx, (y, count)) in years.iter().rev().enumerate() {
            let label = if i18n::is_en() {
                y.to_string()
            } else {
                format!("{y} 年")
            };
            let pct = (*count as f64 * 100.0 / total as f64).round() as usize;
            let row_w = ui.available_width();
            let (rect, resp) = ui.allocate_exact_size(
                Vec2::new(row_w, 26.0),
                if interactive {
                    Sense::click()
                } else {
                    Sense::hover()
                },
            );
            let hovered = resp.hovered();
            if hovered && interactive {
                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                ui.painter().rect_filled(rect, 6, p.surface_hover);
            }
            ui.painter().text(
                egui::pos2(rect.left() + 6.0, rect.center().y),
                Align2::LEFT_CENTER,
                &label,
                egui::FontId::proportional(11.5),
                if hovered && interactive {
                    p.text
                } else {
                    p.muted
                },
            );
            let bar_left = rect.left() + 72.0;
            let bar_right = (rect.right() - 88.0).max(bar_left + 40.0);
            let bar_bg = Rect::from_min_max(
                egui::pos2(bar_left, rect.center().y - 4.0),
                egui::pos2(bar_right, rect.center().y + 4.0),
            );
            ui.painter().rect_filled(bar_bg, 4, p.surface_soft);
            let fill_w = (bar_bg.width() * (*count as f32 / max as f32)).max(6.0);
            ui.painter().rect_filled(
                Rect::from_min_size(bar_bg.min, Vec2::new(fill_w, bar_bg.height())),
                4,
                color,
            );
            ui.painter().text(
                egui::pos2(rect.right() - 6.0, rect.center().y),
                Align2::RIGHT_CENTER,
                format!("{count} · {pct}%"),
                egui::FontId::monospace(10.5),
                p.muted,
            );
            if interactive && resp.double_clicked() {
                out.double_clicked = Some(idx);
            } else if interactive && resp.clicked() {
                out.clicked = Some((idx, rect));
            }
            out.rects.push(rect);
            if hovered {
                out.hovered = Some((idx, rect));
                if show_default_tooltip {
                    resp.on_hover_text(if interactive {
                        if i18n::is_en() {
                            format!("{label}\n{count} photo(s) · Double-click to open session")
                        } else {
                            format!("{label}\n{count} 张照片 · 双击新开会话查看")
                        }
                    } else if i18n::is_en() {
                        format!("{label}\n{count} video(s)")
                    } else {
                        format!("{label}\n{count} 条视频")
                    });
                }
            }
            ui.add_space(4.0);
        }
        out
    } else {
        widgets::years_chart_interactive(ui, years, color, show_default_tooltip)
    }
}

#[allow(clippy::too_many_arguments)]
fn show_stats_bar_preview_popup(
    ctx: &egui::Context,
    tab_id: u64,
    anchor_rect: Rect,
    title: &str,
    count: usize,
    sample_name: &str,
    texture: Option<&egui::TextureHandle>,
    thumb_failed: bool,
) {
    let p = widgets::palette_for(if ctx.theme() == egui::Theme::Dark {
        ThemeMode::Dark
    } else {
        ThemeMode::Light
    });
    let card_w = 220.0;
    let card_h = 182.0;
    let screen = ctx.content_rect().shrink(12.0);
    let x = (anchor_rect.center().x - card_w * 0.5)
        .clamp(screen.left(), (screen.right() - card_w).max(screen.left()));
    let y = if anchor_rect.top() - card_h - 12.0 >= screen.top() {
        anchor_rect.top() - card_h - 12.0
    } else {
        (anchor_rect.bottom() + 10.0).min((screen.bottom() - card_h).max(screen.top()))
    };
    egui::Area::new(Id::unique(("stats-bar-preview", tab_id)))
        .order(Order::Foreground)
        .fixed_pos(egui::pos2(x, y))
        .interactable(false)
        .show(ctx, |ui| {
            Frame::new()
                .fill(p.surface_solid)
                .stroke(Stroke::new(1.0, p.border_strong))
                .corner_radius(10)
                .inner_margin(Margin::same(8))
                .show(ui, |ui| {
                    ui.set_width(card_w - 16.0);
                    let img_size = Vec2::new(card_w - 16.0, 122.0);
                    let (img_rect, _) = ui.allocate_exact_size(img_size, Sense::hover());
                    ui.painter().rect_filled(img_rect, 7, p.media_well);
                    if let Some(tex) = texture {
                        let ts = tex.size_vec2();
                        let scale = (img_rect.width() / ts.x.max(1.0))
                            .min(img_rect.height() / ts.y.max(1.0));
                        let fitted = Rect::from_center_size(img_rect.center(), ts * scale);
                        widgets::paint_rounded_image(
                            &ui.painter().with_clip_rect(img_rect),
                            fitted,
                            tex.id(),
                            6,
                        );
                    } else if thumb_failed {
                        ui.painter().text(
                            img_rect.center(),
                            Align2::CENTER_CENTER,
                            i18n::tr("预览不可用", "Preview unavailable"),
                            egui::FontId::proportional(11.0),
                            p.coffee,
                        );
                    } else {
                        ui.painter().text(
                            img_rect.center(),
                            Align2::CENTER_CENTER,
                            i18n::tr("正在加载预览…", "Loading preview…"),
                            egui::FontId::proportional(11.0),
                            p.muted,
                        );
                    }
                    ui.add_space(5.0);
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new(format!("{title} · {count}"))
                                .size(11.5)
                                .strong()
                                .color(p.text),
                        );
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            ui.label(
                                RichText::new(i18n::tr("双击开会话", "Dbl-click"))
                                    .size(9.5)
                                    .color(p.amber),
                            );
                        });
                    });
                    ui.add(
                        Label::new(RichText::new(sample_name).size(10.0).color(p.coffee))
                            .truncate(),
                    );
                });
        });
}

fn gps_clusters_signature(clusters: &[GpsCluster]) -> u64 {
    let mut h = 0xcbf2_9ce4_8422_2325u64;
    for c in clusters {
        h ^= c.count as u64;
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
        h ^= c.lat.to_bits();
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
        h ^= c.lon.to_bits();
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    h
}

fn update_embedded_scroll_guard(
    ctx: &egui::Context,
    rect: Rect,
    armed: &mut bool,
    hover_at: &mut Option<f64>,
) -> bool {
    const DWELL_SECS: f64 = 1.5;
    let pointer_in = ctx
        .input(|i| i.pointer.hover_pos())
        .is_some_and(|pos| rect.contains(pos));
    let now = ctx.input(|i| i.time);
    if !pointer_in {
        *armed = false;
        *hover_at = None;
    } else if ctx.input(|i| i.pointer.primary_pressed()) {
        *armed = true;
    } else if !*armed {
        let scrolling_now = ctx.input(|i| {
            i.raw
                .events
                .iter()
                .any(|e| matches!(e, egui::Event::MouseWheel { .. }))
        });
        if scrolling_now {
            *hover_at = Some(now);
        } else {
            let entered = *hover_at.get_or_insert(now);
            if now - entered >= DWELL_SECS {
                *armed = true;
            } else {
                ctx.request_repaint_after(Duration::from_millis(120));
            }
        }
    }
    *armed
}

#[allow(clippy::too_many_arguments)]
fn gps_footprint_section(
    ui: &mut Ui,
    stats: &Stats,
    theme: ThemeMode,
    map_service: &mut MapService,
    stats_map: &mut MapViewState,
    stats_map_sig: &mut u64,
    stats_map_selected: &mut Option<usize>,
    clusters_wheel_armed: &mut bool,
    clusters_hover_at: &mut Option<f64>,
) {
    if stats.gps_clusters.is_empty() {
        widgets::empty_hint(
            ui,
            i18n::tr(
                "这些文件中没有 GPS 位置信息",
                "No GPS coordinates in this folder",
            ),
        );
        return;
    }

    let p = widgets::palette(ui);
    stats_map.sync_theme(theme);

    let total_w = ui.available_width().max(480.0);
    let gap = 14.0;
    let map_w = (total_w * 0.62).clamp(320.0, total_w - 220.0);
    let list_w = (total_w - map_w - gap).max(200.0);
    let map_h = 276.0;

    let sig = gps_clusters_signature(&stats.gps_clusters);
    if *stats_map_sig != sig {
        let pts: Vec<(f64, f64)> = stats.gps_clusters.iter().map(|c| (c.lat, c.lon)).collect();
        stats_map.fit_points(&pts, map_w, map_h);
        *stats_map_sig = sig;
        *stats_map_selected = None;
    }
    if stats_map_selected.is_some_and(|i| i >= stats.gps_clusters.len()) {
        *stats_map_selected = None;
    }

    let total_gps = stats.gps_count.max(1);
    let max_cluster = stats
        .gps_clusters
        .iter()
        .map(|c| c.count)
        .max()
        .unwrap_or(1)
        .max(1);

    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = 0.0;

        // 左栏：开源互动摄影足迹地图
        ui.allocate_ui_with_layout(
            Vec2::new(map_w, map_h),
            Layout::top_down(Align::Min),
            |ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                if let Some(clicked_idx) = map_picker::render_footprint_map(
                    ui,
                    map_service,
                    stats_map,
                    &stats.gps_clusters,
                    *stats_map_selected,
                    map_h,
                ) {
                    *stats_map_selected = Some(clicked_idx);
                    if let Some(c) = stats.gps_clusters.get(clicked_idx) {
                        let target_zoom = stats_map.zoom.max(10.5);
                        stats_map.jump_to(c.lat, c.lon, Some(target_zoom));
                    }
                }
            },
        );

        ui.add_space(gap);

        // 右栏：可点击足迹聚点排行（点击即在左侧地图中飞跃定位；默认放行外层滚轮，点击或静止停留 1.5s 才解锁内部滚动）
        ui.allocate_ui_with_layout(
            Vec2::new(list_w, map_h),
            Layout::top_down(Align::Min),
            |ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                let list_rect = Rect::from_min_size(ui.cursor().min, Vec2::new(list_w, map_h));
                let list_scroll_armed = update_embedded_scroll_guard(
                    ui.ctx(),
                    list_rect,
                    clusters_wheel_armed,
                    clusters_hover_at,
                );
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new(i18n::tr("拍摄聚点", "Footprint Clusters"))
                            .size(11.5)
                            .strong()
                            .color(p.text),
                    );
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let (hint_text, hint_col) = if list_scroll_armed {
                            (
                                i18n::tr("点击定位 · 滚轮已启用", "Click · Scroll active"),
                                p.ice,
                            )
                        } else {
                            (
                                i18n::tr(
                                    "点击定位 · 停留 1.5s 滚动",
                                    "Click · Hover 1.5s to scroll",
                                ),
                                p.coffee,
                            )
                        };
                        ui.label(RichText::new(hint_text).size(10.0).color(hint_col));
                    });
                });
                ui.add_space(6.0);
                ScrollArea::vertical()
                    .id_salt("stats-gps-clusters")
                    .max_height(map_h - 24.0)
                    .auto_shrink([false, false])
                    .scroll_source(egui::scroll_area::ScrollSource {
                        mouse_wheel: list_scroll_armed,
                        ..Default::default()
                    })
                    .show(ui, |ui| {
                        for (idx, cluster) in stats.gps_clusters.iter().enumerate() {
                            let selected = *stats_map_selected == Some(idx);
                            let pct =
                                (cluster.count as f64 * 100.0 / total_gps as f64).round() as usize;
                            let frac = cluster.count as f32 / max_cluster as f32;
                            let row_w = ui.available_width();
                            let (row_rect, resp) =
                                ui.allocate_exact_size(Vec2::new(row_w, 38.0), Sense::click());
                            let hovered = resp.hovered();
                            if hovered {
                                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                            }
                            let bg = if selected {
                                widgets::color_soft(p.amber, if p.dark { 34 } else { 26 })
                            } else if hovered {
                                p.surface_hover
                            } else {
                                p.surface_soft
                            };
                            let border = if selected {
                                p.amber
                            } else if hovered {
                                p.border_strong
                            } else {
                                p.border
                            };
                            ui.painter().rect_filled(row_rect, 7, bg);
                            ui.painter().rect_stroke(
                                row_rect,
                                7,
                                Stroke::new(1.0, border),
                                StrokeKind::Inside,
                            );

                            let top_y = row_rect.top() + 12.0;
                            ui.painter().text(
                                egui::pos2(row_rect.left() + 10.0, top_y),
                                egui::Align2::LEFT_CENTER,
                                &cluster.label,
                                egui::FontId::monospace(11.0),
                                if selected { p.amber } else { p.text },
                            );
                            ui.painter().text(
                                egui::pos2(row_rect.right() - 10.0, top_y),
                                egui::Align2::RIGHT_CENTER,
                                format!("{} · {pct}%", cluster.count),
                                egui::FontId::monospace(10.5),
                                p.muted,
                            );

                            let bar_rect = egui::Rect::from_min_max(
                                egui::pos2(row_rect.left() + 10.0, row_rect.bottom() - 10.0),
                                egui::pos2(row_rect.right() - 10.0, row_rect.bottom() - 5.0),
                            );
                            ui.painter().rect_filled(bar_rect, 3, p.border);
                            let fill_w = (bar_rect.width() * frac).max(6.0);
                            let fill_rect = egui::Rect::from_min_size(
                                bar_rect.min,
                                Vec2::new(fill_w, bar_rect.height()),
                            );
                            ui.painter().rect_filled(
                                fill_rect,
                                3,
                                if selected { p.amber } else { p.teal },
                            );

                            if resp.clicked() {
                                *stats_map_selected = Some(idx);
                                stats_map.jump_to(cluster.lat, cluster.lon, Some(11.5));
                            }
                            ui.add_space(5.0);
                        }
                    });
            },
        );
    });
}

fn video_stats_section(ui: &mut Ui, stats: &Stats) {
    let p = widgets::palette(ui);
    ui.horizontal(|ui| {
        widgets::pill(
            ui,
            &format!(
                "{} {}",
                i18n::tr("总时长", "Total duration"),
                format_duration(stats.video_seconds)
            ),
            p.teal,
        );
        widgets::pill(
            ui,
            &if i18n::is_en() {
                format!("{} videos", stats.videos)
            } else {
                format!("共 {} 条视频", stats.videos)
            },
            p.amber,
        );
    });
    ui.add_space(10.0);
    let codecs = stats::sorted_counts(&stats.video_codecs, 8);
    let resolutions = stats::sorted_counts(&stats.video_resolutions, 8);
    let makes = stats::sorted_counts(&stats.video_makes, 6);
    let has_makes = !makes.is_empty();
    let has_years = !stats.video_years.is_empty();

    let mut left_h = estimate_bar_card_height(codecs.len());
    let mut right_h = estimate_bar_card_height(resolutions.len());
    let years_in_left = if has_years {
        let in_left = left_h <= right_h;
        let h = if stats.video_years.len() <= 2 {
            28.0 + stats.video_years.len() as f32 * 30.0
        } else {
            190.0
        };
        if in_left {
            left_h += 12.0 + h;
        } else {
            right_h += 12.0 + h;
        }
        Some(in_left)
    } else {
        None
    };
    let makes_in_left = if has_makes {
        let in_left = left_h <= right_h;
        Some(in_left)
    } else {
        None
    };

    ui.columns(2, |columns| {
        let render_years = |ui: &mut Ui| {
            ui.add_space(12.0);
            ui.label(
                RichText::new(i18n::tr("视频拍摄年份", "Video Capture Years"))
                    .size(11.5)
                    .strong()
                    .color(p.coffee),
            );
            ui.add_space(4.0);
            render_years_adaptive(ui, &stats.video_years, p.teal);
        };
        let render_makes = |ui: &mut Ui| {
            ui.add_space(12.0);
            ui.label(
                RichText::new(i18n::tr("拍摄设备", "Video Devices"))
                    .size(11.5)
                    .strong()
                    .color(p.coffee),
            );
            ui.add_space(4.0);
            widgets::bar_rows(ui, &makes, p.green);
        };

        columns[0].label(
            RichText::new(i18n::tr("视频编码", "Video Codecs"))
                .size(11.5)
                .strong()
                .color(p.coffee),
        );
        columns[0].add_space(4.0);
        widgets::bar_rows(&mut columns[0], &codecs, p.ice);

        if years_in_left == Some(true) {
            render_years(&mut columns[0]);
        }
        if makes_in_left == Some(true) {
            render_makes(&mut columns[0]);
        }

        columns[1].label(
            RichText::new(i18n::tr("视频分辨率", "Video Resolutions"))
                .size(11.5)
                .strong()
                .color(p.coffee),
        );
        columns[1].add_space(4.0);
        widgets::bar_rows(&mut columns[1], &resolutions, p.amber);

        if years_in_left == Some(false) {
            render_years(&mut columns[1]);
        }
        if makes_in_left == Some(false) {
            render_makes(&mut columns[1]);
        }
    });
}

fn top_numeric_counts(map: &BTreeMap<u32, usize>, limit: usize) -> Vec<(u32, usize)> {
    let mut values: Vec<(u32, usize)> = map.iter().map(|(key, value)| (*key, *value)).collect();
    values.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    values.truncate(limit);
    values.sort_by_key(|(key, _)| *key);
    values
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clusters_scroll_guard_passes_wheel_to_parent_until_armed() {
        let ctx = egui::Context::default();
        let mut armed = false;
        let mut hover_at: Option<f64> = None;
        let mut inner_center = egui::Pos2::ZERO;

        let run_frame = |mut raw: egui::RawInput,
                         armed: &mut bool,
                         hover_at: &mut Option<f64>,
                         center: &mut egui::Pos2|
         -> (f32, f32) {
            raw.screen_rect = Some(Rect::from_min_size(
                egui::Pos2::ZERO,
                Vec2::new(800.0, 500.0),
            ));
            let mut outer_y = 0.0;
            let mut inner_y = 0.0;
            let mut out = ctx.run_ui(raw, |root| {
                egui::CentralPanel::default().show(root, |ui| {
                    let outer = ScrollArea::vertical()
                        .id_salt("outer-stats-scroll-test")
                        .show(ui, |ui| {
                            let list_rect =
                                Rect::from_min_size(ui.cursor().min, Vec2::new(260.0, 220.0));
                            *center = list_rect.center();
                            let scroll_armed =
                                update_embedded_scroll_guard(ui.ctx(), list_rect, armed, hover_at);
                            let inner = ScrollArea::vertical()
                                .id_salt("inner-clusters-scroll-test")
                                .max_height(220.0)
                                .auto_shrink([false, false])
                                .scroll_source(egui::scroll_area::ScrollSource {
                                    mouse_wheel: scroll_armed,
                                    ..Default::default()
                                })
                                .show(ui, |ui| {
                                    ui.add_space(900.0);
                                });
                            inner_y = inner.state.clamped_offset().y;
                            ui.add_space(1200.0);
                        });
                    outer_y = outer.state.clamped_offset().y;
                });
            });
            out.textures_delta.clear();
            (outer_y, inner_y)
        };

        // Frame 1: layout
        run_frame(
            egui::RawInput {
                time: Some(0.0),
                ..Default::default()
            },
            &mut armed,
            &mut hover_at,
            &mut inner_center,
        );

        // Frame 2: immediately scroll over cluster list -> passes through to outer
        let mut r1 = egui::RawInput {
            time: Some(0.1),
            ..Default::default()
        };
        r1.events.push(egui::Event::PointerMoved(inner_center));
        r1.events.push(egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: Vec2::new(0.0, -80.0),
            modifiers: egui::Modifiers::NONE,
            phase: egui::TouchPhase::Move,
            source: egui::MouseWheelSource::Unknown,
        });
        let (outer_unarmed, inner_unarmed) =
            run_frame(r1, &mut armed, &mut hover_at, &mut inner_center);
        assert!(!armed, "刚滑入滚动时聚点栏不应劫持滚轮");
        assert!(outer_unarmed > 0.0, "未解锁时外层统计页应正常滚动");
        assert!(
            inner_unarmed.abs() < 0.01,
            "未解锁时内部聚点栏不应滚动，实际={inner_unarmed}"
        );

        // Frame 3 & 4: dwell 1.6s without scrolling -> arms inner scrolling
        let mut r2a = egui::RawInput {
            time: Some(0.25),
            ..Default::default()
        };
        r2a.events.push(egui::Event::PointerMoved(inner_center));
        run_frame(r2a, &mut armed, &mut hover_at, &mut inner_center);
        let mut r2b = egui::RawInput {
            time: Some(1.9),
            ..Default::default()
        };
        r2b.events.push(egui::Event::PointerMoved(inner_center));
        run_frame(r2b, &mut armed, &mut hover_at, &mut inner_center);
        assert!(armed, "静止停留满 1.5s 后应解锁聚点栏内部滚动");

        // Frame 5: scroll while armed -> inner scrolls
        let mut r3 = egui::RawInput {
            time: Some(2.0),
            ..Default::default()
        };
        r3.events.push(egui::Event::PointerMoved(inner_center));
        r3.events.push(egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: Vec2::new(0.0, -80.0),
            modifiers: egui::Modifiers::NONE,
            phase: egui::TouchPhase::Move,
            source: egui::MouseWheelSource::Unknown,
        });
        let (_, inner_armed) = run_frame(r3, &mut armed, &mut hover_at, &mut inner_center);
        assert!(
            inner_armed > 0.0,
            "解锁后滚轮应驱动聚点栏内部滚动，实际={inner_armed}"
        );

        // Frame 6: leave -> disarms
        let mut r4 = egui::RawInput {
            time: Some(2.1),
            ..Default::default()
        };
        r4.events
            .push(egui::Event::PointerMoved(egui::Pos2::new(700.0, 480.0)));
        run_frame(r4, &mut armed, &mut hover_at, &mut inner_center);
        assert!(!armed, "指针移出聚点栏后应自动释放滚轮");

        // Frame 7: click inside -> arms immediately
        let mut r5 = egui::RawInput {
            time: Some(2.2),
            ..Default::default()
        };
        r5.events.push(egui::Event::PointerMoved(inner_center));
        r5.events.push(egui::Event::PointerButton {
            pos: inner_center,
            button: egui::PointerButton::Primary,
            pressed: true,
            modifiers: egui::Modifiers::NONE,
        });
        r5.events.push(egui::Event::PointerButton {
            pos: inner_center,
            button: egui::PointerButton::Primary,
            pressed: false,
            modifiers: egui::Modifiers::NONE,
        });
        run_frame(r5, &mut armed, &mut hover_at, &mut inner_center);
        assert!(armed, "点击聚点栏任意位置后应立即解锁滚轮");
    }

    #[test]
    fn masonry_plan_balances_sparse_and_dense_stats_without_large_gaps() {
        let count_all = |plan: &StatsMasonryPlan| -> usize {
            plan.left.len() + plan.right.len() + usize::from(plan.full_width_tail.is_some())
        };
        let contains = |plan: &StatsMasonryPlan, id: StatsCardId| {
            plan.left.contains(&id) || plan.right.contains(&id) || plan.full_width_tail == Some(id)
        };

        // 157_PANA 类稀疏场景：仅 1 个年份，Formats 应自动顶到 Years 下方补齐左上空洞
        let sparse = plan_stats_masonry(&[
            (StatsCardId::Years, estimate_years_card_height(1)),
            (StatsCardId::Months, MONTHS_CARD_HEIGHT),
            (StatsCardId::Formats, estimate_bar_card_height(3)),
            (StatsCardId::Models, estimate_bar_card_height(2)),
            (StatsCardId::Makes, estimate_bar_card_height(2)),
            (StatsCardId::Lenses, estimate_bar_card_height(1)),
            (StatsCardId::Resolutions, estimate_bar_card_height(2)),
        ]);
        assert_eq!(count_all(&sparse), 7);
        assert_eq!(sparse.left.first(), Some(&StatsCardId::Years));
        assert_eq!(sparse.left.get(1), Some(&StatsCardId::Formats));
        assert_eq!(sparse.right.first(), Some(&StatsCardId::Months));

        // 极度偏斜场景：左列塞入高卡导致差值 > 110 且弹出末卡显著改善平衡 -> 触发 full_width_tail
        let skewed = plan_stats_masonry(&[
            (StatsCardId::Years, estimate_years_card_height(1)),
            (StatsCardId::Months, MONTHS_CARD_HEIGHT),
            (StatsCardId::Formats, 120.0),
            (StatsCardId::Models, 120.0),
            (StatsCardId::Makes, 226.0),
            (StatsCardId::Lenses, 100.0),
            (StatsCardId::Resolutions, 224.0),
        ]);
        assert_eq!(count_all(&skewed), 7);
        assert_eq!(skewed.full_width_tail, Some(StatsCardId::Resolutions));

        // 密集多年份场景：全部 7 张卡片均仅出现一次
        let dense = plan_stats_masonry(&[
            (StatsCardId::Years, estimate_years_card_height(6)),
            (StatsCardId::Months, MONTHS_CARD_HEIGHT),
            (StatsCardId::Formats, estimate_bar_card_height(6)),
            (StatsCardId::Models, estimate_bar_card_height(8)),
            (StatsCardId::Makes, estimate_bar_card_height(5)),
            (StatsCardId::Lenses, estimate_bar_card_height(8)),
            (StatsCardId::Resolutions, estimate_bar_card_height(6)),
        ]);
        assert_eq!(count_all(&dense), 7);
        for id in [
            StatsCardId::Years,
            StatsCardId::Months,
            StatsCardId::Formats,
            StatsCardId::Models,
            StatsCardId::Makes,
            StatsCardId::Lenses,
            StatsCardId::Resolutions,
        ] {
            assert!(contains(&dense, id), "缺少卡片 {id:?}");
        }
    }
}
