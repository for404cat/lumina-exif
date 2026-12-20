use std::collections::BTreeMap;

use eframe::egui::{
    self, Align, Frame, Layout, Margin, RichText, ScrollArea, Sense, Stroke, StrokeKind, Ui, Vec2,
};

use crate::i18n;
use crate::map_picker::{self, MapService, MapViewState};
use crate::model::{MediaEntry, format_bytes, format_duration, trim_float};
use crate::settings::ThemeMode;
use crate::stats::{self, GpsCluster, Stats};
use crate::widgets;

use super::helpers::{export_manifest_csv, export_manifest_json};
use super::tab::FolderTab;
use super::{ExifStudioApp, ToastKind};

impl ExifStudioApp {
    pub(super) fn central_stats(&mut self, ui: &mut Ui, tab: &mut FolderTab) {
        if tab.stats_dirty || tab.stats.is_none() {
            tab.stats = Some(Stats::compute(&tab.entries));
            tab.stats_dirty = false;
        }
        let mut export_csv = false;
        let mut export_json = false;
        let theme = self.settings.theme;
        if let Some(stats) = tab.stats.as_ref() {
            show_stats_view(
                ui,
                stats,
                tab.id,
                tab.scanning,
                theme,
                &mut self.map_service,
                &mut tab.stats_map,
                &mut tab.stats_map_sig,
                &mut tab.stats_map_selected,
                &mut export_csv,
                &mut export_json,
            );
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
                let refs: Vec<&MediaEntry> = tab.entries.iter().collect();
                let res = if export_csv {
                    export_manifest_csv(&refs, false, &output)
                } else {
                    export_manifest_json(&refs, false, &output)
                };
                match res {
                    Ok(count) => self.set_toast(
                        ToastKind::Success,
                        if i18n::is_en() {
                            format!("Exported {count} records to {}", output.display())
                        } else {
                            format!("已导出 {count} 条记录到 {}", output.display())
                        },
                    ),
                    Err(err) => self.set_toast(ToastKind::Error, err),
                }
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
    map_service: &mut MapService,
    stats_map: &mut MapViewState,
    stats_map_sig: &mut u64,
    stats_map_selected: &mut Option<usize>,
    export_csv: &mut bool,
    export_json: &mut bool,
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

            // 中部核心时间分布（左：年份分布  右：月份柱图；单/双年份用清晰横向比例条，跨多年用柱状图）
            ui.columns(2, |columns| {
                stats_card(
                    &mut columns[0],
                    i18n::tr("拍摄年份分布", "Shots by Year"),
                    i18n::tr("按 EXIF 拍摄时间", "By EXIF Date Taken"),
                    |ui| {
                        render_years_adaptive(ui, &stats.years, p.amber);
                    },
                );
                stats_card(
                    &mut columns[1],
                    i18n::tr("月度拍摄节奏", "Monthly Cadence"),
                    i18n::tr("全年 1–12 月聚合", "Aggregated Jan–Dec"),
                    |ui| {
                        widgets::months_chart(ui, &stats.months, p.ice);
                    },
                );
            });

            ui.add_space(14.0);

            // 器材与格式构成（左右双列，留白均衡）
            ui.columns(2, |columns| {
                let left = &mut columns[0];
                stats_card(left, i18n::tr("文件格式构成", "File Formats"), "", |ui| {
                    widgets::bar_rows(ui, &stats::sorted_counts(&stats.formats, 8), p.ice);
                });
                left.add_space(12.0);
                stats_card(left, i18n::tr("相机品牌 Top", "Top Camera Makes"), "", |ui| {
                    widgets::bar_rows(ui, &stats::sorted_counts(&stats.makes, 8), p.teal);
                });
                left.add_space(12.0);
                stats_card(
                    left,
                    i18n::tr("常用分辨率 Top", "Top Resolutions"),
                    "",
                    |ui| {
                        widgets::bar_rows(
                            ui,
                            &stats::sorted_counts(&stats.image_resolutions, 6),
                            p.coffee,
                        );
                    },
                );

                let right = &mut columns[1];
                stats_card(right, i18n::tr("相机型号 Top", "Top Camera Models"), "", |ui| {
                    widgets::bar_rows(ui, &stats::sorted_counts(&stats.models, 8), p.amber);
                });
                right.add_space(12.0);
                stats_card(right, i18n::tr("镜头 Top", "Top Lenses"), "", |ui| {
                    widgets::bar_rows(ui, &stats::sorted_counts(&stats.lenses, 8), p.green);
                });
            });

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
            stats_card(
                ui,
                i18n::tr("地理位置分布", "GPS Footprints"),
                &if i18n::is_en() {
                    format!(
                        "{} geotagged · {} cluster(s)",
                        stats.gps_count,
                        stats.gps_clusters.len()
                    )
                } else {
                    format!(
                        "{} 个文件带坐标 · {} 处拍摄足迹",
                        stats.gps_count,
                        stats.gps_clusters.len()
                    )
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
    if years.is_empty() {
        widgets::empty_hint(ui, i18n::tr("暂无拍摄年份数据", "No capture year data"));
        return;
    }
    // 只有 1–2 个年份时改用紧凑横向进度条，避免在画布中央竖起一根孤单的抽象柱子
    if years.len() <= 2 {
        let rows: Vec<(String, usize)> = years
            .iter()
            .rev()
            .map(|(y, c)| {
                let label = if i18n::is_en() {
                    y.to_string()
                } else {
                    format!("{y} 年")
                };
                (label, *c)
            })
            .collect();
        widgets::bar_rows(ui, &rows, color);
    } else {
        widgets::years_chart(ui, years, color);
    }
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

fn gps_footprint_section(
    ui: &mut Ui,
    stats: &Stats,
    theme: ThemeMode,
    map_service: &mut MapService,
    stats_map: &mut MapViewState,
    stats_map_sig: &mut u64,
    stats_map_selected: &mut Option<usize>,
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

        // 右栏：可点击足迹聚点排行（点击即在左侧地图中飞跃定位）
        ui.allocate_ui_with_layout(
            Vec2::new(list_w, map_h),
            Layout::top_down(Align::Min),
            |ui| {
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new(i18n::tr("拍摄聚点", "Footprint Clusters"))
                            .size(11.5)
                            .strong()
                            .color(p.text),
                    );
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.label(
                            RichText::new(i18n::tr("点击定位", "Click to locate"))
                                .size(10.0)
                                .color(p.coffee),
                        );
                    });
                });
                ui.add_space(6.0);
                ScrollArea::vertical()
                    .id_salt("stats-gps-clusters")
                    .max_height(map_h - 24.0)
                    .auto_shrink([false, false])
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
    let has_makes = !stats.video_makes.is_empty();
    let has_years = !stats.video_years.is_empty();
    ui.columns(2, |columns| {
        columns[0].label(
            RichText::new(i18n::tr("视频编码", "Video Codecs"))
                .size(11.5)
                .strong()
                .color(p.coffee),
        );
        columns[0].add_space(4.0);
        widgets::bar_rows(
            &mut columns[0],
            &stats::sorted_counts(&stats.video_codecs, 8),
            p.ice,
        );

        if has_years {
            columns[0].add_space(12.0);
            columns[0].label(
                RichText::new(i18n::tr("视频拍摄年份", "Video Capture Years"))
                    .size(11.5)
                    .strong()
                    .color(p.coffee),
            );
            columns[0].add_space(4.0);
            render_years_adaptive(&mut columns[0], &stats.video_years, p.teal);
        }

        if has_makes {
            columns[0].add_space(12.0);
            columns[0].label(
                RichText::new(i18n::tr("拍摄设备", "Video Devices"))
                    .size(11.5)
                    .strong()
                    .color(p.coffee),
            );
            columns[0].add_space(4.0);
            widgets::bar_rows(
                &mut columns[0],
                &stats::sorted_counts(&stats.video_makes, 6),
                p.green,
            );
        }

        columns[1].label(
            RichText::new(i18n::tr("视频分辨率", "Video Resolutions"))
                .size(11.5)
                .strong()
                .color(p.coffee),
        );
        columns[1].add_space(4.0);
        widgets::bar_rows(
            &mut columns[1],
            &stats::sorted_counts(&stats.video_resolutions, 8),
            p.amber,
        );
    });
}

fn top_numeric_counts(map: &BTreeMap<u32, usize>, limit: usize) -> Vec<(u32, usize)> {
    let mut values: Vec<(u32, usize)> = map.iter().map(|(key, value)| (*key, *value)).collect();
    values.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    values.truncate(limit);
    values.sort_by_key(|(key, _)| *key);
    values
}
