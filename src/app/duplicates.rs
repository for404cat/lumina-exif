use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use eframe::egui::{
    self, Align, Align2, Button, Color32, ComboBox, FontId, Id, Label, Layout, Order, ProgressBar,
    Rect, RichText, ScrollArea, Sense, Stroke, TextEdit, Ui, Vec2,
};

use crate::catalog::RatingCatalog;
use crate::i18n;
use crate::model::{MediaEntry, format_bytes, format_friendly_datetime};
use crate::platform;
use crate::settings::{DuplicateSort, DuplicatesLayout};
use crate::thumbs::ImageJob;
use crate::vision::{DuplicateGroup, DuplicateItem, DuplicateKind, DuplicateSensitivity};
use crate::widgets;

use super::helpers::{
    DUPLICATES_PAGE_SIZE, HoverTipExt, can_thumbnail, duplicate_time_axis, duplicates_total_pages,
    entry_key, format_timeline_date, go_duplicates_page, rebuild_duplicate_view, time_fraction,
};
use super::tab::{
    DUPLICATES_WATERFALL_CHUNK, DeleteRequest, DuplicateCompare, DuplicateKindFilter, FolderTab,
    QuarantineRequest, ViewTab,
};
use super::{
    ExifStudioApp, GRID_SPACING, MAX_THUMB_INFLIGHT, THUMB_LARGE_SIZE, THUMB_LARGE_VARIANT,
};

const GROUP_PREVIEW_LIMIT: usize = 12;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExactDuplicateScope {
    SameFolder,
    CrossFolder,
    Mixed,
}

impl ExactDuplicateScope {
    fn label(self) -> &'static str {
        match self {
            Self::SameFolder => i18n::tr("同文件夹内重复内容", "Same-folder duplicate"),
            Self::CrossFolder => i18n::tr("异地复制重复内容", "Cross-folder copy"),
            Self::Mixed => i18n::tr("同目录 + 异地重复", "Same & cross-folder"),
        }
    }
}

pub fn classify_exact_duplicate_scope(items: &[DuplicateItem]) -> ExactDuplicateScope {
    let mut distinct_parents: HashSet<&Path> = HashSet::new();
    for item in items {
        let parent = item.path.parent().unwrap_or_else(|| Path::new(""));
        distinct_parents.insert(parent);
    }
    if distinct_parents.len() <= 1 {
        ExactDuplicateScope::SameFolder
    } else if distinct_parents.len() == items.len() {
        ExactDuplicateScope::CrossFolder
    } else {
        ExactDuplicateScope::Mixed
    }
}

fn relative_parent_label(path: &Path, root: &Path) -> String {
    let parent = path.parent().unwrap_or_else(|| Path::new(""));
    if parent == root {
        return i18n::tr("根目录", "Root").to_string();
    }
    if let Ok(rel) = parent.strip_prefix(root) {
        let text = rel.to_string_lossy().replace('\\', "/");
        if text.is_empty() {
            return i18n::tr("根目录", "Root").to_string();
        }
        return text;
    }
    parent.to_string_lossy().into_owned()
}

fn exact_duplicate_folders_summary(items: &[DuplicateItem], root: &Path) -> String {
    let mut seen: HashSet<String> = HashSet::new();
    let mut ordered: Vec<String> = Vec::new();
    for item in items {
        let rel = relative_parent_label(&item.path, root);
        if seen.insert(rel.clone()) {
            ordered.push(rel);
        }
    }
    if ordered.len() > 4 {
        let extra = ordered.len() - 4;
        ordered.truncate(4);
        if i18n::is_en() {
            ordered.push(format!("… and {extra} more folder(s)"));
        } else {
            ordered.push(format!("… 另有 {extra} 个目录"));
        }
    }
    let header = if i18n::is_en() {
        "Folders containing identical copies:\n"
    } else {
        "包含完全一致副本的目录：\n"
    };
    format!("{header}{}", ordered.join("\n"))
}

struct DuplicateRenderCtx<'a> {
    root_folder: &'a Path,
    entries: &'a [MediaEntry],
    entry_index: &'a std::collections::HashMap<PathBuf, usize>,
    textures: &'a std::collections::HashMap<u64, egui::TextureHandle>,
    pending: &'a HashSet<u64>,
    failed: &'a HashSet<u64>,
    ratings: &'a RatingCatalog,
    auto_preferred: &'a HashSet<PathBuf>,
    focused: Option<(usize, usize)>,
}

#[derive(Default)]
struct DuplicateActions {
    star_toggle: Option<PathBuf>,
    focus_item: Option<(usize, usize)>,
    enter_compare: Option<(usize, usize)>,
    reveal_in_browse: Option<PathBuf>,
    reveal_in_os: Option<PathBuf>,
    quarantine_group: Option<(Vec<PathBuf>, u64, String)>,
    needed: Vec<(u64, PathBuf, u16, u32)>,
    visible_keys: HashSet<u64>,
}

impl ExifStudioApp {
    pub(super) fn central_duplicates(&mut self, ui: &mut Ui, tab: &mut FolderTab) {
        if let Some(report) = &tab.vision_report
            && report.sensitivity != self.settings.duplicates_sensitivity
        {
            let sens = self.settings.duplicates_sensitivity;
            tab.vision_report = Some(report.recluster(sens));
            tab.favorites_dirty = true;
            tab.filter_dirty = true;
            tab.duplicate_focused = None;
            tab.duplicate_compare = None;
            tab.touch_duplicates();
        }
        let sort_choice = self.settings.duplicates_sort;
        let kind_filter = tab.duplicate_kind_filter;
        if tab.duplicate_order_revision != tab.duplicates_revision
            || tab.duplicate_order_sort != sort_choice
            || tab.duplicate_order_kind != kind_filter
        {
            rebuild_duplicate_view(tab, sort_choice, kind_filter);
        }
        // 如果已进入沉浸式全幅画质对比工作台，则直接渲染对比工作台（非突脸弹窗！）
        if tab.duplicate_compare.is_some() {
            self.show_duplicate_compare_workspace(ui, tab);
            return;
        }
        self.show_duplicate_list_view(ui, tab);
    }

    fn show_duplicate_list_view(&mut self, ui: &mut Ui, tab: &mut FolderTab) {
        let p = widgets::palette(ui);
        let mut restart = false;
        let mut cancel = false;
        let mut start_analysis = false;
        let mut run_auto_cull = false;
        let mut page_target: Option<usize> = None;
        let mut autoload = false;
        let mut load_all = false;
        let mut quarantine_all = false;
        let mut actions = DuplicateActions::default();

        let now = ui.ctx().input(|input| input.time);
        if !tab.scanning && !tab.vision_attempted {
            if tab.vision_start_at <= 0.0 {
                tab.vision_start_at = now + 0.12;
            } else if now >= tab.vision_start_at {
                start_analysis = true;
            }
        }

        let mut layout = self.settings.duplicates_layout;
        let mut sensitivity = self.settings.duplicates_sensitivity;
        let mut sort_choice = self.settings.duplicates_sort;
        let mut kind_filter = tab.duplicate_kind_filter;

        if tab.duplicate_order_revision != tab.duplicates_revision
            || tab.duplicate_order_sort != sort_choice
            || tab.duplicate_order_kind != kind_filter
        {
            rebuild_duplicate_view(tab, sort_choice, kind_filter);
        }

        let visible_count = tab.duplicate_order.len();
        let total_pages = duplicates_total_pages(visible_count);
        let page = tab.duplicates_page.min(total_pages.saturating_sub(1));
        tab.duplicates_page = page;
        let scroll_top = std::mem::take(&mut tab.duplicates_scroll_top);

        let notice = tab
            .duplicates_notice
            .as_ref()
            .filter(|(_, created)| created.elapsed() < Duration::from_millis(2400))
            .map(|(text, created)| (text.clone(), created.elapsed().as_secs_f32()));

        let auto_preferred = tab
            .vision_report
            .as_ref()
            .map(|report| report.preferred.clone())
            .unwrap_or_default();
        let entry_index = tab.entry_index.clone();
        let render_ctx = DuplicateRenderCtx {
            root_folder: &tab.folder,
            entries: &tab.entries,
            entry_index: entry_index.as_ref(),
            textures: &self.thumb_textures,
            pending: &self.thumb_pending,
            failed: &self.thumb_failed,
            ratings: &self.ratings,
            auto_preferred: auto_preferred.as_ref(),
            focused: tab.duplicate_focused,
        };

        let start = if layout == DuplicatesLayout::Waterfall {
            tab.duplicates_start.min(visible_count.saturating_sub(1))
        } else {
            page * DUPLICATES_PAGE_SIZE
        };
        let waterfall_loaded = tab
            .duplicates_loaded
            .min(visible_count.saturating_sub(start));
        let waterfall_end = start + waterfall_loaded;
        let more_waterfall = layout == DuplicatesLayout::Waterfall && waterfall_end < visible_count;

        let mut timeline_target: Option<(usize, i64)> = None;
        if sort_choice == DuplicateSort::TakenTime
            && visible_count > 0
            && tab.duplicates_cursor_anchor != (page, start)
        {
            let top = if layout == DuplicatesLayout::Waterfall {
                start
            } else {
                page * DUPLICATES_PAGE_SIZE
            };
            if let Some(&group) = tab.duplicate_order.get(top)
                && let Some(&time) = tab.duplicate_group_times.get(group)
                && time != i64::MIN
                && let Some(range) = tab.duplicate_time_range
            {
                tab.duplicates_time_cursor = time_fraction(time, range);
            }
            tab.duplicates_cursor_anchor = (page, start);
        }

        let infinite_waterfall = self.settings.duplicates_infinite_waterfall;
        let mut measured_heights: Vec<(usize, f32)> = Vec::new();
        let mut new_width_sig: Option<u32> = None;
        let mut scroll_area = ScrollArea::vertical()
            .id_salt(("duplicates-scroll", tab.id))
            .auto_shrink([false, false]);
        if scroll_top {
            tab.duplicates_scroll_anim = None;
            scroll_area = scroll_area.vertical_scroll_offset(0.0);
        } else if let Some((start_off, start_t)) = tab.duplicates_scroll_anim {
            let interrupted = ui.ctx().input(|i| {
                i.pointer.primary_down()
                    || i.raw
                        .events
                        .iter()
                        .any(|e| matches!(e, egui::Event::MouseWheel { .. }))
            });
            if interrupted {
                tab.duplicates_scroll_anim = None;
            } else {
                const SCROLL_TOP_ANIM_SECS: f64 = 0.28;
                let t = ((now - start_t) / SCROLL_TOP_ANIM_SECS).clamp(0.0, 1.0) as f32;
                let ease = 1.0 - (1.0 - t).powi(3);
                let target_y = (start_off * (1.0 - ease)).max(0.0);
                scroll_area = scroll_area.vertical_scroll_offset(target_y);
                if t >= 1.0 {
                    tab.duplicates_scroll_anim = None;
                } else {
                    ui.ctx().request_repaint();
                }
            }
        }

        let scroll_out = scroll_area.show(ui, |ui| {
            // 顶部极简标题与操作
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.label(
                        RichText::new(i18n::tr(
                            "照片查重与画质优选",
                            "Duplicate Detection & Quality Picks",
                        ))
                        .size(22.0)
                        .strong()
                        .color(p.text),
                    );
                    ui.label(
                        RichText::new(i18n::tr(
                            "SHA-256 精确匹配 · DCT pHash + 双轴 dHash + 空间色彩 · 单击预选，双击或点「高清对比」进入对比台",
                            "SHA-256 exact match · DCT pHash + H/V dHash + YCbCr grid · Click to focus, double-click or press HD Compare",
                        ))
                        .size(11.0)
                        .color(p.coffee),
                    );
                });
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if tab.vision.is_some() {
                        if ui.button(i18n::tr("取消分析", "Cancel")).clicked() {
                            cancel = true;
                        }
                    } else if ui.button(i18n::tr("重新分析", "Re-analyze")).clicked() {
                        restart = true;
                    }
                    if tab.vision_report.is_some()
                        && widgets::btn_tinted(
                            ui,
                            i18n::tr("基础自动选片", "Basic Auto-Cull"),
                            p.ice,
                        )
                        .hover_tip(i18n::tr(
                            "零依赖纯 Rust 质检：基于 5-ROI 锐度、高光/暗部裁切与连拍分组，自动标出推荐/疑似糊片/过曝/欠曝（与外部 AI 插件共用注解层，不删原图）",
                            "Zero-dep quality cull: marks burst picks, soft focus, and clipped highlights/shadows into the shared annotation layer",
                        ))
                        .clicked()
                    {
                        run_auto_cull = true;
                    }
                    if let Some(report) = &tab.vision_report
                        && !report.groups.is_empty()
                        && ui
                            .add_enabled(
                                visible_count > 0,
                                Button::new(
                                    RichText::new(i18n::tr("清理全部非优选", "Clean Non-Best"))
                                        .size(12.0)
                                        .color(if visible_count > 0 {
                                            p.on_accent
                                        } else {
                                            p.muted
                                        }),
                                )
                                .fill(if visible_count > 0 {
                                    p.amber
                                } else {
                                    p.surface_soft
                                })
                                .stroke(Stroke::NONE),
                            )
                            .hover_tip(i18n::tr(
                                "将每组中非优选照片安全移入隔离文件夹（不会永久删除，手动星标自动保护）",
                                "Move non-best photos across visible groups into quarantine (starred items are protected)",
                            ))
                            .clicked()
                    {
                        quarantine_all = true;
                    }
                });
            });

            ui.add_space(10.0);

            // 控制条：严格度 + 类型 + 排序 + 排版
            widgets::card_compact(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = Vec2::new(6.0, 6.0);
                    ui.label(
                        RichText::new(i18n::tr("严格度", "Sensitivity"))
                            .size(11.0)
                            .color(p.coffee),
                    );
                    for preset in DuplicateSensitivity::ALL {
                        if widgets::segment_chip(ui, preset.label(), sensitivity == preset)
                            .hover_tip(preset.description())
                            .clicked()
                        {
                            sensitivity = preset;
                        }
                    }
                    ui.add_space(8.0);
                    ui.label(
                        RichText::new(i18n::tr("类型", "Match"))
                            .size(11.0)
                            .color(p.coffee),
                    );
                    if widgets::segment_chip(
                        ui,
                        i18n::tr("全部", "All"),
                        kind_filter == DuplicateKindFilter::All,
                    )
                    .clicked()
                    {
                        kind_filter = DuplicateKindFilter::All;
                    }
                    if widgets::segment_chip(
                        ui,
                        i18n::tr("完全重复", "Exact"),
                        kind_filter == DuplicateKindFilter::ExactOnly,
                    )
                    .clicked()
                    {
                        kind_filter = DuplicateKindFilter::ExactOnly;
                    }
                    if widgets::segment_chip(
                        ui,
                        i18n::tr("近似/连拍", "Similar"),
                        kind_filter == DuplicateKindFilter::PerceptualOnly,
                    )
                    .clicked()
                    {
                        kind_filter = DuplicateKindFilter::PerceptualOnly;
                    }
                    ui.add_space(8.0);
                    ui.label(
                        RichText::new(i18n::tr("排序", "Sort"))
                            .size(11.0)
                            .color(p.coffee),
                    );
                    ComboBox::from_id_salt(("duplicates-sort", tab.id))
                        .selected_text(sort_choice.label())
                        .width(156.0)
                        .show_ui(ui, |ui| {
                            for option in DuplicateSort::ALL {
                                ui.selectable_value(&mut sort_choice, option, option.label());
                            }
                        });
                    ui.add_space(6.0);
                    if widgets::segment_chip(
                        ui,
                        i18n::tr("分页", "Paged"),
                        layout == DuplicatesLayout::Paged,
                    )
                    .clicked()
                    {
                        layout = DuplicatesLayout::Paged;
                    }
                    if widgets::segment_chip(
                        ui,
                        i18n::tr("瀑布流", "Waterfall"),
                        layout == DuplicatesLayout::Waterfall,
                    )
                    .clicked()
                    {
                        layout = DuplicatesLayout::Waterfall;
                    }
                });

                if sort_choice == DuplicateSort::TakenTime
                    && visible_count > 0
                    && let Some(range) = tab.duplicate_time_range
                {
                    ui.add_space(4.0);
                    if let Some(target) = duplicate_time_axis(
                        ui,
                        &tab.duplicate_order,
                        &tab.duplicate_group_times,
                        range,
                        &mut tab.duplicates_time_cursor,
                    ) {
                        let seconds = tab
                            .duplicate_order
                            .get(target)
                            .and_then(|group| tab.duplicate_group_times.get(*group))
                            .copied()
                            .unwrap_or(range.1);
                        timeline_target = Some((target, seconds));
                    }
                }
            });

            ui.add_space(12.0);

            if tab.scanning {
                widgets::card_compact(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new(i18n::tr(
                                "● 文件夹仍在扫描，完成后自动开始多维感知分析",
                                "● Folder scan in progress — visual analysis will start automatically once done",
                            ))
                            .size(12.0)
                            .color(p.muted),
                        );
                    });
                });
            } else if let Some((done, total)) = tab.vision_progress {
                widgets::card_compact(ui, |ui| {
                    let pct = (done as f64 * 100.0 / total.max(1) as f64).clamp(0.0, 100.0);
                    ui.label(
                        RichText::new(if i18n::is_en() {
                            format!(
                                "Computing full-res sharpness, DCT pHash & color grid: {done} / {total} ({pct:.1}%)"
                            )
                        } else {
                            format!(
                                "正在计算全分辨率锐度、DCT pHash 与色彩指纹：{done} / {total}（{pct:.1}%）"
                            )
                        })
                        .size(12.0)
                        .color(p.text),
                    );
                    ui.add_space(6.0);
                    ui.add(
                        ProgressBar::new(done as f32 / total.max(1) as f32)
                            .desired_height(5.0)
                            .fill(p.ice)
                            .animate(true),
                    );
                });
            } else if let Some(error) = &tab.vision_error {
                widgets::card_compact(ui, |ui| {
                    ui.label(RichText::new(error).size(12.0).color(p.muted));
                });
            } else if let Some(report) = &tab.vision_report {
                let dup_files: usize = report
                    .groups
                    .iter()
                    .map(|g| g.items.len().saturating_sub(1))
                    .sum();
                ui.columns(4, |columns| {
                    widgets::metric_tile(
                        &mut columns[0],
                        i18n::tr("相似组", "Similar Groups"),
                        &report.groups.len().to_string(),
                        &if i18n::is_en() {
                            format!("Showing {visible_count} groups")
                        } else {
                            format!("当前筛选显示 {visible_count} 组")
                        },
                        p.amber,
                    );
                    widgets::metric_tile(
                        &mut columns[1],
                        i18n::tr("完全重复组", "Exact Matches"),
                        &report.exact_group_count.to_string(),
                        &if i18n::is_en() {
                            format!("{dup_files} redundant copies")
                        } else {
                            format!("冗余副本共 {dup_files} 张")
                        },
                        p.green,
                    );
                    widgets::metric_tile(
                        &mut columns[2],
                        i18n::tr("预计可省空间", "Reclaimable"),
                        &format_bytes(report.reclaimable_bytes),
                        i18n::tr("仅保留每组最优照片", "Keeping the best frame per group"),
                        p.ice,
                    );
                    widgets::metric_tile(
                        &mut columns[3],
                        i18n::tr("已分析图片", "Analyzed"),
                        &report.analyzed.to_string(),
                        &if i18n::is_en() {
                            format!("{} failed · {}", report.failed, report.sensitivity.label())
                        } else {
                            format!("失败 {} 张 · {}", report.failed, report.sensitivity.label())
                        },
                        p.teal,
                    );
                });

                if visible_count == 0 {
                    ui.add_space(12.0);
                    widgets::card(ui, |ui| {
                        ui.vertical_centered(|ui| {
                            ui.add_space(14.0);
                            ui.label(
                                RichText::new(if report.groups.is_empty() {
                                    i18n::tr(
                                        "当前严格度下未发现重复或相似照片",
                                        "No duplicates or similar bursts at this sensitivity",
                                    )
                                } else {
                                    i18n::tr(
                                        "当前类型筛选下没有匹配的相似组",
                                        "No groups match the current filter",
                                    )
                                })
                                .size(14.5)
                                .strong()
                                .color(p.text),
                            );
                            ui.add_space(4.0);
                            ui.label(
                                RichText::new(i18n::tr(
                                    "可切换上方「严格度」（如改为「宽松」），无需重新解码即可即时重聚。",
                                    "Switch Sensitivity above (e.g. Loose) to re-cluster instantly without re-decoding.",
                                ))
                                .size(11.5)
                                .color(p.muted),
                            );
                            ui.add_space(14.0);
                        });
                    });
                }
            } else if tab.vision_attempted {
                widgets::card_compact(ui, |ui| {
                    ui.label(
                        RichText::new(i18n::tr(
                            "视觉分析尚未运行，点击右上角「重新分析」开始。",
                            "Visual analysis hasn't run yet — click Re-analyze above to start.",
                        ))
                        .size(12.0)
                        .color(p.muted),
                    );
                });
            } else {
                widgets::card_compact(ui, |ui| {
                    ui.label(
                        RichText::new(i18n::tr("● 正在准备视觉分析…", "● Preparing visual analysis…"))
                            .size(12.0)
                            .color(p.muted),
                    );
                });
            }

            let Some(report) = &tab.vision_report else {
                ui.add_space(20.0);
                return;
            };
            if visible_count == 0 {
                ui.add_space(20.0);
                return;
            }

            if layout == DuplicatesLayout::Paged {
                if total_pages > 1 {
                    ui.add_space(10.0);
                    show_pagination_bar(
                        ui,
                        tab.id,
                        page,
                        total_pages,
                        visible_count,
                        &mut tab.duplicates_page_input,
                        &mut page_target,
                        false,
                    );
                }
                let end = (start + DUPLICATES_PAGE_SIZE).min(visible_count);
                for display_index in start..end {
                    let Some(&group_idx) = tab.duplicate_order.get(display_index) else {
                        continue;
                    };
                    let Some(group) = report.groups.get(group_idx) else {
                        continue;
                    };
                    ui.add_space(12.0);
                    duplicate_group_card(
                        ui,
                        group,
                        group_idx,
                        display_index,
                        172.0,
                        116.0,
                        &render_ctx,
                        &mut actions,
                    );
                }
                if total_pages > 1 {
                    ui.add_space(14.0);
                    show_pagination_bar(
                        ui,
                        tab.id,
                        page,
                        total_pages,
                        visible_count,
                        &mut tab.duplicates_page_input,
                        &mut page_target,
                        true,
                    );
                }
                ui.add_space(22.0);
            } else {
                let tile_width = 148.0;
                let tile_height = 100.0;
                let col_w = ((ui.available_width() - 12.0) * 0.5).max(200.0);
                let width_sig = col_w.round() as u32;
                let heights_ref = if tab.duplicates_waterfall_width_sig == width_sig {
                    Some(&tab.duplicates_waterfall_heights)
                } else {
                    new_width_sig = Some(width_sig);
                    None
                };
                let mut left: Vec<(&DuplicateGroup, usize, usize)> = Vec::new();
                let mut right: Vec<(&DuplicateGroup, usize, usize)> = Vec::new();
                for display_index in start..waterfall_end {
                    let Some(&group_idx) = tab.duplicate_order.get(display_index) else {
                        continue;
                    };
                    let Some(group) = report.groups.get(group_idx) else {
                        continue;
                    };
                    if left.len() <= right.len() {
                        left.push((group, group_idx, display_index));
                    } else {
                        right.push((group, group_idx, display_index));
                    }
                }
                ui.add_space(12.0);
                // 视口虚拟化裁剪：只渲染当前可视区 ±480px 内的分组卡片，一次性加载数千组也不卡帧
                ui.columns(2, |columns| {
                    for (col_idx, items) in [left, right].into_iter().enumerate() {
                        let col_ui = &mut columns[col_idx];
                        let clip = col_ui.clip_rect();
                        let vis_top = clip.top() - 480.0;
                        let vis_bot = clip.bottom() + 480.0;
                        for (group, group_idx, display_index) in items {
                            let est_h = heights_ref
                                .and_then(|m| m.get(&group_idx).copied())
                                .unwrap_or_else(|| {
                                    estimate_group_card_height(group, col_w, tile_width, tile_height)
                                });
                            let top_y = col_ui.cursor().top();
                            if top_y + est_h < vis_top || top_y > vis_bot {
                                col_ui.allocate_space(Vec2::new(col_w, est_h));
                            } else {
                                duplicate_group_card(
                                    col_ui,
                                    group,
                                    group_idx,
                                    display_index,
                                    tile_width,
                                    tile_height,
                                    &render_ctx,
                                    &mut actions,
                                );
                                let actual_h = (col_ui.cursor().top() - top_y).max(60.0);
                                measured_heights.push((group_idx, actual_h));
                            }
                            col_ui.add_space(12.0);
                        }
                    }
                });
                if more_waterfall {
                    ui.add_space(8.0);
                    let remaining = visible_count - waterfall_end;
                    ui.vertical_centered(|ui| {
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 8.0;
                            if ui
                                .add(
                                    Button::new(if i18n::is_en() {
                                        format!("Load more ({remaining} remaining)")
                                    } else {
                                        format!("加载更多（剩余 {remaining} 组）")
                                    })
                                    .fill(p.surface_soft)
                                    .stroke(Stroke::new(1.0, p.border))
                                    .corner_radius(8),
                                )
                                .clicked()
                            {
                                autoload = true;
                            }
                            if widgets::btn_tinted(
                                ui,
                                i18n::tr("加载剩余全部", "Load All Remaining"),
                                p.ice,
                            )
                            .hover_tip(i18n::tr(
                                "基于视口虚拟化裁剪，展开全部剩余组仍保持流畅",
                                "Uses viewport virtualization so thousands of groups stay smooth",
                            ))
                            .clicked()
                            {
                                load_all = true;
                            }
                        });
                        if infinite_waterfall {
                            ui.add_space(3.0);
                            ui.label(
                                RichText::new(i18n::tr(
                                    "无限瀑布流已开启 · 滚至底部自动续载",
                                    "Infinite scroll active · auto-loads near bottom",
                                ))
                                .size(10.0)
                                .color(p.coffee),
                            );
                        }
                    });
                }
                ui.add_space(22.0);
            }
        });

        if let Some(sig) = new_width_sig {
            tab.duplicates_waterfall_heights.clear();
            tab.duplicates_waterfall_width_sig = sig;
        }
        for (group_idx, h) in measured_heights {
            tab.duplicates_waterfall_heights.insert(group_idx, h);
        }

        // 无限瀑布流触底自动续载
        if infinite_waterfall
            && more_waterfall
            && scroll_out.content_size.y > 0.0
            && scroll_out.state.clamped_offset().y + scroll_out.inner_rect.height()
                >= scroll_out.content_size.y - 360.0
        {
            autoload = true;
            ui.ctx().request_repaint();
        }

        // 双列瀑布流右下角悬浮「回到顶部」按钮（淡入上浮显隐 + cubic ease-out 平滑回顶，滚轮/拖拽即打断）
        let show_btt =
            layout == DuplicatesLayout::Waterfall && scroll_out.state.clamped_offset().y >= 420.0;
        let btt_vis =
            ui.ctx()
                .animate_bool_with_time(Id::unique(("dup-btt-vis", tab.id)), show_btt, 0.18);
        if btt_vis > 0.01 && !self.modal_open() {
            let slide_y = (1.0 - btt_vis) * 10.0;
            let base_pos = scroll_out.inner_rect.right_bottom() - Vec2::new(56.0, 52.0 - slide_y);
            egui::Area::new(Id::unique(("dup-back-to-top", tab.id)))
                .order(Order::Foreground)
                .fixed_pos(base_pos)
                .interactable(show_btt)
                .show(ui.ctx(), |ui| {
                    ui.set_opacity(btt_vis);
                    let (btn_rect, resp) =
                        ui.allocate_exact_size(Vec2::splat(40.0), Sense::click());
                    let hovered = resp.hovered() && show_btt;
                    if hovered {
                        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                    }
                    let draw_rect = if hovered {
                        btn_rect.translate(Vec2::new(0.0, -1.5))
                    } else {
                        btn_rect
                    };
                    ui.painter().rect_filled(
                        draw_rect,
                        12,
                        if hovered {
                            p.surface_hover
                        } else {
                            p.acrylic_surface
                        },
                    );
                    ui.painter().rect_stroke(
                        draw_rect,
                        12,
                        Stroke::new(1.2, if hovered { p.ice } else { p.border_strong }),
                        egui::StrokeKind::Inside,
                    );
                    let c = draw_rect.center();
                    let arrow_col = if hovered { p.ice } else { p.text };
                    let stroke = Stroke::new(2.0, arrow_col);
                    ui.painter().line_segment(
                        [egui::pos2(c.x, c.y + 7.5), egui::pos2(c.x, c.y - 6.5)],
                        stroke,
                    );
                    ui.painter().line_segment(
                        [egui::pos2(c.x - 5.5, c.y - 1.5), egui::pos2(c.x, c.y - 7.0)],
                        stroke,
                    );
                    ui.painter().line_segment(
                        [egui::pos2(c.x + 5.5, c.y - 1.5), egui::pos2(c.x, c.y - 7.0)],
                        stroke,
                    );
                    if show_btt
                        && resp
                            .on_hover_text(i18n::tr("回到顶部", "Back to top"))
                            .clicked()
                    {
                        let cur = scroll_out.state.clamped_offset().y.min(2600.0);
                        tab.duplicates_start = 0;
                        tab.duplicates_scroll_anim = Some((cur, now));
                        ui.ctx().request_repaint();
                    }
                });
        }

        if let Some((text, elapsed)) = &notice
            && !self.modal_open()
        {
            let opacity =
                (elapsed / 0.12).clamp(0.0, 1.0) * ((2.4 - elapsed) / 0.35).clamp(0.0, 1.0);
            let rect = ui.max_rect();
            egui::Area::new(Id::unique("duplicates-notice"))
                .order(Order::Foreground)
                .fixed_pos(egui::pos2(rect.center().x - 84.0, rect.bottom() - 46.0))
                .interactable(false)
                .show(ui.ctx(), |ui| {
                    ui.set_opacity(opacity);
                    widgets::pill(ui, text, p.ice);
                });
            ui.ctx().request_repaint_after(Duration::from_millis(33));
        }

        // 状态更新
        if sensitivity != self.settings.duplicates_sensitivity {
            self.settings.duplicates_sensitivity = sensitivity;
            self.settings_draft.duplicates_sensitivity = sensitivity;
            self.save_settings();
            if let Some(report) = &tab.vision_report {
                let updated = report.recluster(sensitivity);
                let count = updated.groups.len();
                tab.vision_report = Some(updated);
                tab.favorites_dirty = true;
                tab.filter_dirty = true;
                tab.duplicate_focused = None;
                tab.duplicate_compare = None;
                tab.touch_duplicates();
                tab.duplicates_notice = Some((
                    if i18n::is_en() {
                        format!("{} · {count} groups", sensitivity.label())
                    } else {
                        format!("已切换「{}」· {count} 个相似组", sensitivity.label())
                    },
                    Instant::now(),
                ));
            }
            ui.ctx().request_repaint();
        }
        if layout != self.settings.duplicates_layout {
            self.settings.duplicates_layout = layout;
            self.settings_draft.duplicates_layout = layout;
            self.save_settings();
            tab.duplicates_page = 0;
            tab.duplicates_start = 0;
            tab.duplicates_loaded = DUPLICATES_WATERFALL_CHUNK;
            tab.duplicates_scroll_top = true;
        }
        if kind_filter != tab.duplicate_kind_filter {
            tab.duplicate_kind_filter = kind_filter;
            tab.touch_duplicates();
        }
        if sort_choice != self.settings.duplicates_sort {
            self.settings.duplicates_sort = sort_choice;
            self.settings_draft.duplicates_sort = sort_choice;
            self.save_settings();
            tab.touch_duplicates();
            tab.duplicates_notice = Some((
                if i18n::is_en() {
                    format!("Sorted by {}", sort_choice.label())
                } else {
                    format!("已按{}排序", sort_choice.label())
                },
                Instant::now(),
            ));
        }
        if let Some(target) = page_target {
            go_duplicates_page(tab, target, total_pages);
        }
        if let Some((target, seconds)) = timeline_target {
            let date = format_timeline_date(seconds, true);
            if layout == DuplicatesLayout::Paged {
                let target_page =
                    (target / DUPLICATES_PAGE_SIZE).min(total_pages.saturating_sub(1));
                go_duplicates_page(tab, target_page, total_pages);
            } else {
                tab.duplicates_start = target.min(visible_count.saturating_sub(1));
                tab.duplicates_loaded = DUPLICATES_WATERFALL_CHUNK.min(visible_count);
                tab.duplicates_scroll_top = true;
            }
            if let Some(range) = tab.duplicate_time_range {
                tab.duplicates_time_cursor = time_fraction(seconds, range);
            }
            tab.duplicates_notice = Some((
                if i18n::is_en() {
                    format!("Jumped to {date}")
                } else {
                    format!("已跳转到 {date}")
                },
                Instant::now(),
            ));
        }
        if load_all {
            tab.duplicates_loaded = visible_count.saturating_sub(tab.duplicates_start).max(1);
        } else if autoload {
            tab.duplicates_loaded = (tab.duplicates_loaded + DUPLICATES_WATERFALL_CHUNK)
                .min(visible_count.saturating_sub(tab.duplicates_start).max(1));
        }
        if start_analysis {
            self.start_vision(tab);
        }
        if cancel {
            self.cancel_vision(tab);
        }
        if run_auto_cull {
            self.run_basic_auto_cull(tab);
        }
        if restart {
            tab.duplicates_page = 0;
            tab.duplicates_loaded = DUPLICATES_WATERFALL_CHUNK;
            tab.duplicates_scroll_top = true;
            self.restart_vision(tab);
            tab.vision_start_at = now;
        }
        if quarantine_all && let Some(report) = &tab.vision_report {
            let mut paths = Vec::new();
            let mut total_bytes = 0u64;
            let mut protected_stars = 0usize;
            for &group_idx in &tab.duplicate_order {
                if let Some(group) = report.groups.get(group_idx) {
                    for item in group.items.iter().skip(1) {
                        if self.ratings.manual_state(&item.path) == Some(true) {
                            protected_stars += 1;
                            continue;
                        }
                        paths.push(item.path.clone());
                        total_bytes = total_bytes.saturating_add(item.file_size);
                    }
                }
            }
            if paths.is_empty() {
                self.set_toast(
                    super::ToastKind::Info,
                    if protected_stars > 0 {
                        if i18n::is_en() {
                            format!("All {protected_stars} non-best photo(s) are manually starred and protected")
                        } else {
                            format!("全部 {protected_stars} 张非优选照片均为手动星标，已跳过保护")
                        }
                    } else {
                        i18n::tr("没有可移出的非优选照片", "No non-best photos to quarantine")
                            .to_string()
                    },
                );
            } else {
                let title = if protected_stars > 0 {
                    if i18n::is_en() {
                        format!("Quarantine Non-Best ({protected_stars} starred kept)")
                    } else {
                        format!("清理非优选照片（已保护 {protected_stars} 张星标）")
                    }
                } else {
                    i18n::tr("清理全部非优选照片", "Quarantine All Non-Best Photos").to_string()
                };
                self.pending_quarantine = Some(QuarantineRequest {
                    tab_id: tab.id,
                    paths,
                    total_bytes,
                    title,
                });
            }
        }
        if let Some((raw_paths, _bytes, title)) = actions.quarantine_group {
            let mut paths = Vec::new();
            let mut total_bytes = 0u64;
            let mut protected_stars = 0usize;
            for path in raw_paths {
                if self.ratings.manual_state(&path) == Some(true) {
                    protected_stars += 1;
                    continue;
                }
                if let Some(entry) = tab.entry_by_path(&path) {
                    total_bytes = total_bytes.saturating_add(entry.size);
                }
                paths.push(path);
            }
            if paths.is_empty() {
                self.set_toast(
                    super::ToastKind::Info,
                    if protected_stars > 0 {
                        if i18n::is_en() {
                            format!("All {protected_stars} non-best photo(s) in this group are manually starred and protected")
                        } else {
                            format!("本组 {protected_stars} 张非优选照片均为手动星标，已跳过保护")
                        }
                    } else {
                        i18n::tr("没有可移出的照片", "No photos to quarantine").to_string()
                    },
                );
            } else {
                let full_title = if protected_stars > 0 {
                    if i18n::is_en() {
                        format!("{title} ({protected_stars} starred kept)")
                    } else {
                        format!("{title}（已保护 {protected_stars} 张星标）")
                    }
                } else {
                    title
                };
                self.pending_quarantine = Some(QuarantineRequest {
                    tab_id: tab.id,
                    paths,
                    total_bytes,
                    title: full_title,
                });
            }
        }
        if let Some((group_idx, item_idx)) = actions.focus_item {
            tab.duplicate_focused = Some((group_idx, item_idx));
        }
        if let Some(path) = actions.reveal_in_os {
            platform::reveal_in_file_manager(&path);
        }
        if let Some(path) = actions.reveal_in_browse {
            tab.duplicate_compare = None;
            tab.view = ViewTab::Browse;
            tab.bump_transition();
            self.load_selection(tab, &path, true);
            return;
        }
        if let Some((group_idx, cand_idx)) = actions.enter_compare {
            let seq = tab.bump_transition();
            tab.duplicate_compare = Some(DuplicateCompare::new(group_idx, cand_idx, seq));
        }
        if let Some(path) = actions.star_toggle {
            let auto = auto_preferred.contains(&path);
            self.ratings.toggle(&path, auto);
            tab.filter_dirty = true;
            tab.favorites_dirty = true;
            ui.ctx().request_repaint();
        }
        for key in actions.visible_keys {
            self.touch_thumb(key);
        }
        for (key, path, orientation, max_size) in actions.needed {
            if self.thumb_pending.len() >= MAX_THUMB_INFLIGHT {
                break;
            }
            if self.thumb_pending.contains(&key) || self.thumb_failed.contains(&key) {
                continue;
            }
            self.thumb_pending.insert(key);
            self.thumbs.request(ImageJob {
                path,
                max_size,
                orientation,
                cache_key: key,
            });
        }
    }

    /// 沉浸式全幅高清画质对比工作台：
    /// - 独立 1600px 真高清解码通道（绝不拿 256px 缩略图硬拉！）
    /// - 支持「← 上一张 / 下一张 →」与底部胶片带自由切换组内任意照片
    /// - 支持「上一组 / 下一组」连续筛图、左右基准互换、同步滚轮缩放与拖拽平移
    /// - 平滑返回查重列表（带过渡动画）
    fn show_duplicate_compare_workspace(&mut self, ui: &mut Ui, tab: &mut FolderTab) {
        let p = widgets::palette(ui);
        let Some(mut cmp) = tab.duplicate_compare.clone() else {
            return;
        };
        let Some(report) = tab.vision_report.as_ref() else {
            tab.duplicate_compare = None;
            return;
        };
        let Some(group) = report.groups.get(cmp.group_index).cloned() else {
            tab.duplicate_compare = None;
            return;
        };
        let item_count = group.items.len();
        if item_count < 2 {
            tab.duplicate_compare = None;
            return;
        }
        cmp.base_index = cmp.base_index.min(item_count - 1);
        cmp.candidate_index = cmp.candidate_index.min(item_count - 1);
        if cmp.candidate_index == cmp.base_index {
            cmp.candidate_index = if cmp.base_index == 0 { 1 } else { 0 };
        }

        // 查找当前组在 duplicate_order 中的位置，便于切换上一组/下一组
        let order_pos = tab
            .duplicate_order
            .iter()
            .position(|&idx| idx == cmp.group_index);
        let group_total = tab.duplicate_order.len().max(1);

        let base_item = &group.items[cmp.base_index];
        let cand_item = &group.items[cmp.candidate_index];

        let mut go_back = false;
        let mut step_cand: isize = 0;
        let mut step_group: isize = 0;
        let mut swap_base = false;
        let mut jump_to: Option<PathBuf> = None;
        let mut quarantine_cand = false;
        let mut trash_cand = false;
        let mut quarantine_others = false;
        let mut hd_requests: Vec<(u64, PathBuf, u16)> = Vec::new();
        let mut thumb_requests: Vec<(u64, PathBuf, u16)> = Vec::new();

        // 丝滑入场过渡动效
        let anim_t = widgets::transition_progress(
            ui.ctx(),
            Id::unique(("dup-compare-enter", tab.id, cmp.transition_seq)),
        );
        if anim_t < 1.0 {
            ui.set_opacity(0.25 + 0.75 * anim_t);
            ui.add_space((1.0 - anim_t) * 6.0);
        }
        let workspace_rect = ui.max_rect();

        // 顶部工作台导航栏（返回 + 组切换 + 候选图切换 + 缩放预设 + 清理操作，全员严格 28px 等高齐平）
        let top_bar_rect = widgets::card_compact(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = Vec2::new(6.0, 6.0);
                if widgets::btn_secondary(ui, i18n::tr("← 返回列表", "← Back to List"))
                    .hover_tip(i18n::tr(
                        "返回查重列表 (Esc / Alt+← / 鼠标侧键)",
                        "Return to duplicate list (Esc / Alt+← / Mouse Back)",
                    ))
                    .clicked()
                {
                    go_back = true;
                }
                let kind_color = match group.kind {
                    DuplicateKind::Exact => p.green,
                    DuplicateKind::NearDuplicate => p.teal,
                    DuplicateKind::SimilarBurst => p.amber,
                };
                widgets::pill(ui, group.kind.label(), kind_color);
                if group.kind == DuplicateKind::Exact {
                    let scope = classify_exact_duplicate_scope(&group.items);
                    let scope_col = match scope {
                        ExactDuplicateScope::CrossFolder => p.teal,
                        ExactDuplicateScope::SameFolder | ExactDuplicateScope::Mixed => p.amber,
                    };
                    widgets::pill(ui, scope.label(), scope_col);
                }
                widgets::pill(
                    ui,
                    &if i18n::is_en() {
                        format!("Similarity {}%", cand_item.similarity)
                    } else {
                        format!("相似度 {}%", cand_item.similarity)
                    },
                    p.ice,
                );
                if let Some(pos) = order_pos {
                    ui.label(
                        RichText::new(if i18n::is_en() {
                            format!("Group {} / {}", pos + 1, group_total)
                        } else {
                            format!("第 {} / {} 组", pos + 1, group_total)
                        })
                        .size(11.5)
                        .color(p.muted),
                    );
                }

                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    if widgets::btn_amber(ui, i18n::tr("仅留左侧·清理其余", "Keep Left Only"))
                        .hover_tip(i18n::tr(
                            "将本组除左侧基准图外的所有照片移入隔离区",
                            "Move every other photo in this group to Quarantine",
                        ))
                        .clicked()
                    {
                        quarantine_others = true;
                    }
                    if widgets::btn_tinted(ui, i18n::tr("右侧移入回收站", "Trash Right"), p.red)
                        .clicked()
                    {
                        trash_cand = true;
                    }
                    if widgets::btn_secondary(ui, i18n::tr("右侧移入隔离区", "Quarantine Right"))
                        .clicked()
                    {
                        quarantine_cand = true;
                    }
                    // 同步缩放预设（28px 等高）
                    if widgets::segment_chip(ui, "200%", (cmp.zoom - 2.0).abs() < 0.08).clicked() {
                        cmp.zoom = 2.0;
                    }
                    if widgets::segment_chip(ui, "100%", (cmp.zoom - 1.0).abs() < 0.05).clicked() {
                        cmp.reset_view();
                    }
                    ui.label(
                        RichText::new(format!("{}%", (cmp.zoom * 100.0).round() as i32))
                            .size(11.5)
                            .monospace()
                            .color(p.coffee),
                    );
                });
            });
            ui.min_rect()
        });

        ui.add_space(8.0);

        // 先将底部胶片带（Filmstrip）停靠到工作区底边，精确占位防任何窗口尺寸/DPI 下被裁切
        let filmstrip_rect = egui::Panel::bottom(Id::unique(("compare-filmstrip-dock", tab.id)))
            .show_separator_line(false)
            .frame(egui::Frame::NONE)
            .show(ui, |ui| {
                ui.add_space(6.0);
                widgets::card_compact(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new(if i18n::is_en() {
                                format!("All {item_count} photos in group")
                            } else {
                                format!("本组全部 {item_count} 张照片")
                            })
                            .size(11.5)
                            .strong()
                            .color(p.text),
                        );
                        let reason_text = i18n::translate_preferred_reason(&group.preferred_reason);
                        ui.label(
                            RichText::new(format!(
                                "{}{}",
                                i18n::tr("优选依据：", "Pick reason: "),
                                reason_text
                            ))
                            .size(10.5)
                            .color(p.coffee),
                        );
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            ui.label(
                                RichText::new(i18n::tr(
                                    "滚轮同步缩放 · 拖拽同步平移 · 点击留白/鼠标侧键/Alt+←/Esc 返回",
                                    "Wheel sync zoom · Drag sync pan · Click margin / Back / Alt+← / Esc to return",
                                ))
                                .size(10.5)
                                .color(p.coffee),
                            );
                        });
                    });
                    ui.add_space(4.0);
                    ScrollArea::horizontal()
                        .id_salt(("compare-filmstrip", tab.id, cmp.group_index))
                        .auto_shrink([false, true])
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 7.0;
                                for (idx, item) in group.items.iter().enumerate() {
                                    let is_base = idx == cmp.base_index;
                                    let is_cand = idx == cmp.candidate_index;
                                    let entry = tab.entry_by_path(&item.path);
                                    let thumb_key =
                                        entry.map(|e| entry_key(e, THUMB_LARGE_VARIANT));
                                    let tex = thumb_key.and_then(|k| self.thumb_textures.get(&k));
                                    if let (Some(e), Some(k)) = (entry, thumb_key)
                                        && tex.is_none()
                                        && can_thumbnail(e)
                                        && !self.thumb_pending.contains(&k)
                                        && !self.thumb_failed.contains(&k)
                                    {
                                        let orient =
                                            e.image.as_ref().map(|i| i.orientation).unwrap_or(1);
                                        thumb_requests.push((k, e.path.clone(), orient));
                                    }
                                    let resp =
                                        filmstrip_thumb(ui, item, idx, tex, is_base, is_cand);
                                    if resp.clicked() && !is_base {
                                        cmp.candidate_index = idx;
                                        cmp.reset_view();
                                    }
                                }
                            });
                        });
                    ui.min_rect()
                })
            })
            .inner;

        // 主体：左右双栏真高清对比画布 + 自动高亮胜出指标（此时 ui.available_height() 已严格扣除顶栏与底栏胶片带）
        let img_h = compare_image_height(ui.available_height());

        let mut zoom = cmp.zoom;
        let mut pan = cmp.pan;
        let base_entry = tab.entry_by_path(&base_item.path).cloned();
        let cand_entry = tab.entry_by_path(&cand_item.path).cloned();

        let mut retry_hd: Option<(u64, PathBuf, u16)> = None;
        let mut pane_rects = Vec::with_capacity(2);
        let group_nav = order_pos
            .filter(|_| group_total > 1)
            .map(|pos| PaneFooterNav::Group {
                pos,
                total: group_total,
            });
        let cand_nav = (item_count > 1).then_some(PaneFooterNav::Candidate {
            index: cmp.candidate_index,
            total: item_count,
        });
        let compare_max_px = self.settings.compare_max_px;
        let compare_variant = self.settings.effective_compare_variant();
        ui.columns(2, |columns| {
            pane_rects.push(hd_compare_pane(
                &mut columns[0],
                ComparePaneSpec {
                    heading: if cmp.base_index == 0 {
                        i18n::tr("★ 保留基准（算法优选）", "★ Base (Auto Best)")
                    } else {
                        i18n::tr("★ 保留基准（已手动指定）", "★ Base (Pinned)")
                    },
                    accent: p.amber,
                    item: base_item,
                    peer: cand_item,
                    entry: base_entry.as_ref(),
                    img_h,
                    compare_max_px,
                    compare_variant,
                    allow_set_base: false,
                    footer_nav: group_nav,
                },
                &self.compare_textures,
                &self.compare_pending,
                &self.compare_failed,
                &self.thumb_textures,
                &mut zoom,
                &mut pan,
                &mut hd_requests,
                &mut retry_hd,
                &mut jump_to,
                &mut swap_base,
                &mut step_group,
                &mut step_cand,
            ));
            pane_rects.push(hd_compare_pane(
                &mut columns[1],
                ComparePaneSpec {
                    heading: if cand_item.exact_match {
                        i18n::tr("对比候选（字节完全一致）", "Candidate (Byte-Identical)")
                    } else {
                        i18n::tr("对比候选图", "Candidate")
                    },
                    accent: p.ice,
                    item: cand_item,
                    peer: base_item,
                    entry: cand_entry.as_ref(),
                    img_h,
                    compare_max_px,
                    compare_variant,
                    allow_set_base: true,
                    footer_nav: cand_nav,
                },
                &self.compare_textures,
                &self.compare_pending,
                &self.compare_failed,
                &self.thumb_textures,
                &mut zoom,
                &mut pan,
                &mut hd_requests,
                &mut retry_hd,
                &mut jump_to,
                &mut swap_base,
                &mut step_group,
                &mut step_cand,
            ));
        });
        cmp.zoom = zoom;
        cmp.pan = pan;

        if let Some((key, path, orient)) = retry_hd {
            self.compare_failed.remove(&key);
            self.request_compare_hd(key, path, orient);
        }

        // 点击工作区边缘/卡片外空白处直接返回查重列表（不误触顶部栏、对比卡或底部胶片条）
        if !go_back
            && !self.modal_open()
            && ui.ctx().input(|i| i.pointer.primary_clicked())
            && let Some(pos) = ui.ctx().input(|i| i.pointer.interact_pos())
            && workspace_rect.contains(pos)
            && !top_bar_rect.expand(12.0).contains(pos)
            && !filmstrip_rect.expand(12.0).contains(pos)
            && !pane_rects.iter().any(|r| r.expand(12.0).contains(pos))
        {
            go_back = true;
        }

        // 发起高清大图解码请求（独立 1600px 通道）
        for (key, path, orient) in hd_requests {
            self.request_compare_hd(key, path, orient);
        }
        for (key, path, orient) in thumb_requests {
            if self.thumb_pending.len() < MAX_THUMB_INFLIGHT
                && !self.thumb_pending.contains(&key)
                && !self.thumb_failed.contains(&key)
            {
                self.thumb_pending.insert(key);
                self.thumbs.request(ImageJob {
                    path,
                    max_size: THUMB_LARGE_SIZE,
                    orientation: orient,
                    cache_key: key,
                });
            }
        }

        // 处理动作
        if go_back {
            tab.duplicate_compare = None;
            tab.bump_transition();
            return;
        }
        if swap_base {
            std::mem::swap(&mut cmp.base_index, &mut cmp.candidate_index);
            cmp.reset_view();
        }
        if step_cand != 0 {
            cmp.candidate_index =
                next_candidate_index(item_count, cmp.base_index, cmp.candidate_index, step_cand);
            cmp.reset_view();
        }
        if step_group != 0
            && let Some(pos) = order_pos
        {
            let next_pos = (pos as isize + step_group)
                .clamp(0, (tab.duplicate_order.len().saturating_sub(1)) as isize)
                as usize;
            if let Some(&next_group_idx) = tab.duplicate_order.get(next_pos)
                && next_group_idx != cmp.group_index
            {
                let seq = tab.bump_transition();
                tab.duplicate_compare = Some(DuplicateCompare::new(next_group_idx, 1, seq));
                return;
            }
        }
        if quarantine_cand {
            self.pending_quarantine = Some(QuarantineRequest {
                tab_id: tab.id,
                paths: vec![cand_item.path.clone()],
                total_bytes: cand_item.file_size,
                title: i18n::tr("移出右侧对比照片到隔离区", "Quarantine Right Candidate")
                    .to_string(),
            });
        } else if trash_cand {
            self.pending_delete = Some(DeleteRequest {
                tab_id: tab.id,
                paths: vec![cand_item.path.clone()],
                total_bytes: cand_item.file_size,
                title: i18n::tr("删除右侧对比照片", "Delete Right Candidate").to_string(),
                confirm_permanent: false,
            });
        } else if quarantine_others {
            let paths: Vec<PathBuf> = group
                .items
                .iter()
                .enumerate()
                .filter(|(idx, _)| *idx != cmp.base_index)
                .map(|(_, i)| i.path.clone())
                .collect();
            let bytes: u64 = group
                .items
                .iter()
                .enumerate()
                .filter(|(idx, _)| *idx != cmp.base_index)
                .map(|(_, i)| i.file_size)
                .sum();
            if !paths.is_empty() {
                self.pending_quarantine = Some(QuarantineRequest {
                    tab_id: tab.id,
                    paths,
                    total_bytes: bytes,
                    title: i18n::tr(
                        "仅保留左侧基准图，移出本组其余照片",
                        "Keep Left Base & Quarantine Others",
                    )
                    .to_string(),
                });
            }
        }
        if let Some(path) = jump_to {
            tab.duplicate_compare = None;
            tab.view = ViewTab::Browse;
            tab.bump_transition();
            self.load_selection(tab, &path, true);
            return;
        }
        tab.duplicate_compare = Some(cmp);
    }
}

fn compare_image_height(middle_available_height: f32) -> f32 {
    const PANE_CHROME: f32 = 208.0;
    (middle_available_height - PANE_CHROME).clamp(110.0, 620.0)
}

pub(super) fn next_candidate_index(
    total: usize,
    base: usize,
    current: usize,
    delta: isize,
) -> usize {
    if total <= 1 {
        return 0;
    }
    let mut idx = current as isize;
    for _ in 0..total {
        idx = (idx + delta).rem_euclid(total as isize);
        if idx as usize != base {
            return idx as usize;
        }
    }
    if base == 0 { 1 } else { 0 }
}

#[derive(Clone, Copy)]
enum PaneFooterNav {
    Group { pos: usize, total: usize },
    Candidate { index: usize, total: usize },
}

struct ComparePaneSpec<'a> {
    heading: &'a str,
    accent: Color32,
    item: &'a DuplicateItem,
    peer: &'a DuplicateItem,
    entry: Option<&'a MediaEntry>,
    img_h: f32,
    compare_max_px: u32,
    compare_variant: u32,
    allow_set_base: bool,
    footer_nav: Option<PaneFooterNav>,
}

#[allow(clippy::too_many_arguments)]
fn hd_compare_pane(
    ui: &mut Ui,
    spec: ComparePaneSpec<'_>,
    hd_textures: &std::collections::HashMap<u64, egui::TextureHandle>,
    hd_pending: &HashSet<u64>,
    hd_failed: &HashSet<u64>,
    thumb_textures: &std::collections::HashMap<u64, egui::TextureHandle>,
    zoom: &mut f32,
    pan: &mut Vec2,
    hd_requests: &mut Vec<(u64, PathBuf, u16)>,
    retry_hd: &mut Option<(u64, PathBuf, u16)>,
    jump_to: &mut Option<PathBuf>,
    swap_base: &mut bool,
    step_group: &mut isize,
    step_cand: &mut isize,
) -> Rect {
    let p = widgets::palette(ui);
    widgets::card_compact(ui, |ui| {
        ui.horizontal(|ui| {
            widgets::pill(ui, spec.heading, spec.accent);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                if widgets::btn_ghost(ui, i18n::tr("浏览定位", "Reveal in Grid")).clicked() {
                    *jump_to = Some(spec.item.path.clone());
                }
                if spec.allow_set_base
                    && widgets::btn_tinted(ui, i18n::tr("设为保留基准", "Set as Base"), p.amber)
                        .clicked()
                {
                    *swap_base = true;
                }
            });
        });
        ui.add_space(6.0);

        // 真高清画布（1600px，支持同步缩放与拖拽平移）
        let avail_w = ui.available_width().max(180.0);
        let (rect, response) =
            ui.allocate_exact_size(Vec2::new(avail_w, spec.img_h), Sense::click_and_drag());
        ui.painter().rect_filled(rect, 9, p.media_well);

        if response.hovered() {
            let scroll_y = ui.ctx().input_mut(|i| {
                let y = i.smooth_scroll_delta.y;
                if i.smooth_scroll_delta != Vec2::ZERO {
                    i.smooth_scroll_delta = Vec2::ZERO;
                }
                y
            });
            if scroll_y.abs() > 0.1 {
                let factor = (1.0 + scroll_y * 0.0025).clamp(0.78, 1.32);
                *zoom = (*zoom * factor).clamp(1.0, 6.0);
                if *zoom <= 1.01 {
                    *pan = Vec2::ZERO;
                }
            }
        }
        if response.dragged() && *zoom > 1.01 {
            *pan += response.drag_delta();
            ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
        } else if response.double_clicked() {
            if (*zoom - 1.0).abs() < 0.05 {
                *zoom = 2.0;
            } else {
                *zoom = 1.0;
                *pan = Vec2::ZERO;
            }
        }

        let mut is_hd_ready = false;
        let mut is_hd_failed = false;
        let mut hd_retry_info: Option<(u64, PathBuf, u16)> = None;
        let mut fallback_tex: Option<&egui::TextureHandle> = None;
        let mut hd_tex: Option<&egui::TextureHandle> = None;

        if let Some(entry) = spec.entry {
            let hd_key = entry_key(entry, spec.compare_variant);
            let orient = entry.image.as_ref().map(|i| i.orientation).unwrap_or(1);
            hd_tex = hd_textures.get(&hd_key);
            is_hd_ready = hd_tex.is_some();
            is_hd_failed = !is_hd_ready && hd_failed.contains(&hd_key);
            if is_hd_failed {
                hd_retry_info = Some((hd_key, entry.path.clone(), orient));
            } else if !is_hd_ready && can_thumbnail(entry) && !hd_pending.contains(&hd_key) {
                hd_requests.push((hd_key, entry.path.clone(), orient));
            }
            if !is_hd_ready {
                let tk = entry_key(entry, THUMB_LARGE_VARIANT);
                fallback_tex = thumb_textures.get(&tk);
            }
        }

        if let Some(tex) = hd_tex.or(fallback_tex) {
            let ts = tex.size_vec2();
            let fit_scale = (rect.width() / ts.x.max(1.0)).min(rect.height() / ts.y.max(1.0));
            let display_size = ts * (fit_scale * *zoom);
            let max_pan_x = ((display_size.x - rect.width()) * 0.5).max(0.0);
            let max_pan_y = ((display_size.y - rect.height()) * 0.5).max(0.0);
            *pan = Vec2::new(
                pan.x.clamp(-max_pan_x, max_pan_x),
                pan.y.clamp(-max_pan_y, max_pan_y),
            );
            let fitted = Rect::from_center_size(rect.center() + *pan, display_size);
            ui.painter().with_clip_rect(rect).image(
                tex.id(),
                fitted,
                Rect::from_min_max(egui::Pos2::ZERO, egui::Pos2::new(1.0, 1.0)),
                Color32::WHITE,
            );
        } else if is_hd_failed {
            ui.painter().text(
                rect.center(),
                Align2::CENTER_CENTER,
                i18n::tr("高清预览加载失败", "HD preview failed"),
                FontId::proportional(12.0),
                p.red,
            );
        } else {
            ui.painter().text(
                rect.center(),
                Align2::CENTER_CENTER,
                i18n::tr("正在解码高清预览…", "Decoding HD preview…"),
                FontId::proportional(12.0),
                Color32::from_rgb(165, 176, 196),
            );
        }

        // 右上角高清状态小标签（区分高清就绪 / 失败可重试 / 缩略图加载过渡）
        let (badge_text, badge_w, badge_color) = if is_hd_ready {
            (format!("HD {}px", spec.compare_max_px), 74.0, p.green)
        } else if is_hd_failed {
            (
                i18n::tr("高清加载失败", "HD failed").to_string(),
                84.0,
                p.red,
            )
        } else {
            (
                i18n::tr("高清解码中…", "Decoding HD…").to_string(),
                82.0,
                p.amber,
            )
        };
        let badge = Rect::from_min_size(
            rect.right_top() + Vec2::new(-badge_w - 8.0, 8.0),
            Vec2::new(badge_w, 18.0),
        );
        ui.painter()
            .rect_filled(badge, 6, Color32::from_rgba_unmultiplied(12, 16, 26, 200));
        ui.painter().text(
            badge.center(),
            Align2::CENTER_CENTER,
            badge_text,
            FontId::monospace(9.5),
            badge_color,
        );
        if is_hd_failed && let Some(info) = hd_retry_info {
            let retry_rect = Rect::from_min_size(
                badge.left_bottom() + Vec2::new(badge_w - 52.0, 4.0),
                Vec2::new(52.0, 22.0),
            );
            let btn_resp = ui.put(
                retry_rect,
                widgets::button_secondary_widget(ui, i18n::tr("重试", "Retry")),
            );
            if btn_resp.clicked() {
                *retry_hd = Some(info);
            }
        }

        ui.add_space(7.0);

        // 文件名 + 胜出差异指标条
        let name = spec
            .item
            .path
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_else(|| spec.item.path.display().to_string());
        ui.add(Label::new(RichText::new(&name).size(12.5).strong().color(p.text)).truncate())
            .on_hover_text(spec.item.path.display().to_string());
        ui.add_space(4.0);

        let res_win = spec.item.pixels() > spec.peer.pixels();
        let sharp_win = spec.item.sharpness > spec.peer.sharpness + 0.015;
        let size_win = spec.item.file_size > spec.peer.file_size;
        let score_win = spec.item.preference_score > spec.peer.preference_score + 0.005;

        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = Vec2::new(5.0, 4.0);
            widgets::pill(
                ui,
                &format!("{}×{}", spec.item.width, spec.item.height),
                if res_win { p.green } else { p.muted },
            );
            widgets::pill(
                ui,
                &format_bytes(spec.item.file_size),
                if size_win { p.ice } else { p.coffee },
            );
            widgets::pill(
                ui,
                &if i18n::is_en() {
                    format!("Sharp {}%", spec.item.sharpness_percent())
                } else {
                    format!("锐度 {}%", spec.item.sharpness_percent())
                },
                if sharp_win { p.green } else { p.muted },
            );
            widgets::pill(
                ui,
                &if i18n::is_en() {
                    format!("Score {:.0}", spec.item.preference_score * 100.0)
                } else {
                    format!("综合 {:.0} 分", spec.item.preference_score * 100.0)
                },
                if score_win { spec.accent } else { p.muted },
            );
        });
        if let Some(nav) = spec.footer_nav {
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 5.0;
                    match nav {
                        PaneFooterNav::Group { pos, total } => {
                            if ui
                                .add_enabled(
                                    pos + 1 < total,
                                    widgets::button_secondary_widget(
                                        ui,
                                        i18n::tr("下一组", "Next Group"),
                                    ),
                                )
                                .hover_tip(i18n::tr("切换至下一组 (])", "Next group (])"))
                                .clicked()
                            {
                                *step_group = 1;
                            }
                            if ui
                                .add_enabled(
                                    pos > 0,
                                    widgets::button_secondary_widget(
                                        ui,
                                        i18n::tr("上一组", "Prev Group"),
                                    ),
                                )
                                .hover_tip(i18n::tr("切换至上一组 ([)", "Previous group ([)"))
                                .clicked()
                            {
                                *step_group = -1;
                            }
                        }
                        PaneFooterNav::Candidate { index, total } => {
                            if widgets::btn_secondary(ui, i18n::tr("下一张 →", "Next →"))
                                .hover_tip(i18n::tr(
                                    "切换组内下一张候选照片 (→)",
                                    "Next candidate (→)",
                                ))
                                .clicked()
                            {
                                *step_cand = 1;
                            }
                            ui.label(
                                RichText::new(if i18n::is_en() {
                                    format!("{}/{}", index + 1, total)
                                } else {
                                    format!("对比 {}/{}", index + 1, total)
                                })
                                .size(11.5)
                                .monospace()
                                .color(p.text),
                            );
                            if widgets::btn_secondary(ui, i18n::tr("← 上一张", "← Prev"))
                                .hover_tip(i18n::tr(
                                    "切换组内上一张候选照片 (←)",
                                    "Previous candidate (←)",
                                ))
                                .clicked()
                            {
                                *step_cand = -1;
                            }
                        }
                    }
                });
            });
        }
        if let Some(entry) = spec.entry {
            let mut meta = Vec::new();
            if let Some(cam) = entry.camera_label() {
                meta.push(cam);
            }
            if let Some(at) = entry.taken_at() {
                meta.push(format_friendly_datetime(&at));
            }
            if !meta.is_empty() {
                ui.add_space(3.0);
                ui.label(RichText::new(meta.join(" · ")).size(10.5).color(p.coffee));
            }
        }
        ui.min_rect()
    })
}

fn filmstrip_thumb(
    ui: &mut Ui,
    item: &DuplicateItem,
    index: usize,
    texture: Option<&egui::TextureHandle>,
    is_base: bool,
    is_cand: bool,
) -> egui::Response {
    let p = widgets::palette(ui);
    let size = Vec2::new(82.0, 62.0);
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    let border_color = if is_base {
        p.amber
    } else if is_cand {
        p.ice
    } else if response.hovered() {
        p.border_strong
    } else {
        p.border
    };
    ui.painter().rect_filled(rect, 7, p.media_well);
    if let Some(tex) = texture {
        let inner = rect.shrink(2.0);
        let ts = tex.size_vec2();
        let scale = (inner.width() / ts.x.max(1.0)).min(inner.height() / ts.y.max(1.0));
        let fitted = Rect::from_center_size(inner.center(), ts * scale);
        widgets::paint_rounded_image(&ui.painter().with_clip_rect(inner), fitted, tex.id(), 4);
    }
    let tag = if is_base {
        i18n::tr("基准", "Base").to_string()
    } else if is_cand {
        i18n::tr("对比中", "Active").to_string()
    } else {
        format!("#{}", index + 1)
    };
    let tag_color = if is_base {
        p.amber
    } else if is_cand {
        p.ice
    } else {
        Color32::from_rgb(215, 222, 234)
    };
    let tag_rect =
        Rect::from_min_size(rect.left_top() + Vec2::new(3.0, 3.0), Vec2::new(36.0, 14.0));
    ui.painter().rect_filled(
        tag_rect,
        4,
        Color32::from_rgba_unmultiplied(10, 14, 22, 205),
    );
    ui.painter().text(
        tag_rect.center(),
        Align2::CENTER_CENTER,
        tag,
        FontId::proportional(9.0),
        tag_color,
    );
    ui.painter().rect_stroke(
        rect,
        7,
        Stroke::new(if is_base || is_cand { 2.0 } else { 1.0 }, border_color),
        egui::StrokeKind::Inside,
    );
    if response.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    let name = item
        .path
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_default();
    response.hover_tip(if i18n::is_en() {
        format!(
            "{name}\n{}×{} · {} · Sharp {}%",
            item.width,
            item.height,
            format_bytes(item.file_size),
            item.sharpness_percent()
        )
    } else {
        format!(
            "{name}\n{}×{} · {} · 锐度 {}%",
            item.width,
            item.height,
            format_bytes(item.file_size),
            item.sharpness_percent()
        )
    })
}

#[allow(clippy::too_many_arguments)]
fn show_pagination_bar(
    ui: &mut Ui,
    tab_id: u64,
    page: usize,
    total_pages: usize,
    visible_count: usize,
    page_input: &mut String,
    page_target: &mut Option<usize>,
    is_bottom: bool,
) {
    let p = widgets::palette(ui);
    let mut jump_clicked = false;
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = Vec2::new(6.0, 5.0);
        if ui
            .add_enabled(
                page > 0,
                widgets::button_secondary_widget(ui, i18n::tr("首页", "First")),
            )
            .clicked()
        {
            *page_target = Some(0);
        }
        if ui
            .add_enabled(
                page > 0,
                widgets::button_secondary_widget(ui, i18n::tr("上一页", "Prev")),
            )
            .clicked()
        {
            *page_target = Some(page.saturating_sub(1));
        }
        ui.label(
            RichText::new(if i18n::is_en() {
                format!(
                    "Page {} / {} · {} groups",
                    page + 1,
                    total_pages,
                    visible_count
                )
            } else {
                format!(
                    "第 {} / {} 页 · 共 {} 组",
                    page + 1,
                    total_pages,
                    visible_count
                )
            })
            .size(11.5)
            .color(p.muted),
        );
        if ui
            .add_enabled(
                page + 1 < total_pages,
                widgets::button_secondary_widget(ui, i18n::tr("下一页", "Next")),
            )
            .clicked()
        {
            *page_target = Some(page + 1);
        }
        if ui
            .add_enabled(
                page + 1 < total_pages,
                widgets::button_secondary_widget(ui, i18n::tr("尾页", "Last")),
            )
            .clicked()
        {
            *page_target = Some(total_pages.saturating_sub(1));
        }
        ui.add_space(6.0);
        let edit_resp = ui.add(
            TextEdit::singleline(page_input)
                .id(Id::unique(("dup-page-jump", tab_id, is_bottom)))
                .desired_width(54.0)
                .hint_text(i18n::tr("页码", "Page")),
        );
        if edit_resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
            jump_clicked = true;
        }
        if widgets::btn_secondary(ui, i18n::tr("跳转", "Go")).clicked() {
            jump_clicked = true;
        }
        if is_bottom {
            ui.add_space(6.0);
            ui.label(
                RichText::new(i18n::tr("PageUp / PageDown 翻页", "PageUp / PageDown"))
                    .size(10.5)
                    .color(p.coffee),
            );
        }
    });
    if jump_clicked {
        let trimmed = page_input.trim();
        if let Ok(num) = trimmed.parse::<usize>() {
            let clamped = num.clamp(1, total_pages.max(1));
            *page_target = Some(clamped - 1);
            page_input.clear();
        }
    }
}

fn estimate_group_card_height(group: &DuplicateGroup, col_w: f32, tile_w: f32, tile_h: f32) -> f32 {
    let inner_w = (col_w - 22.0).max(tile_w);
    let per_row = ((inner_w + GRID_SPACING) / (tile_w + GRID_SPACING))
        .floor()
        .max(1.0) as usize;
    let shown = group.items.len().min(GROUP_PREVIEW_LIMIT);
    let rows = shown.div_ceil(per_row).max(1);
    let distinct_parents: HashSet<&Path> = group
        .items
        .iter()
        .map(|i| i.path.parent().unwrap_or_else(|| Path::new("")))
        .collect();
    let row_h = tile_h
        + if distinct_parents.len() > 1 {
            56.0
        } else {
            42.0
        };
    let tiles_h = rows as f32 * row_h + rows.saturating_sub(1) as f32 * GRID_SPACING;
    let reason_h = if group.preferred_reason.is_empty() {
        0.0
    } else {
        18.0
    };
    let extra_h = if group.items.len() > GROUP_PREVIEW_LIMIT {
        20.0
    } else {
        0.0
    };
    22.0 + 30.0 + reason_h + 8.0 + tiles_h + extra_h
}

#[allow(clippy::too_many_arguments)]
fn duplicate_group_card(
    ui: &mut Ui,
    group: &DuplicateGroup,
    group_idx: usize,
    display_index: usize,
    tile_width: f32,
    tile_height: f32,
    ctx: &DuplicateRenderCtx<'_>,
    actions: &mut DuplicateActions,
) {
    let p = widgets::palette(ui);
    let focused_cand = ctx
        .focused
        .filter(|(g, _)| *g == group_idx)
        .map(|(_, idx)| if idx == 0 { 1 } else { idx })
        .unwrap_or(1);

    widgets::card_compact(ui, |ui| {
        let kind_color = match group.kind {
            DuplicateKind::Exact => p.green,
            DuplicateKind::NearDuplicate => p.teal,
            DuplicateKind::SimilarBurst => p.amber,
        };
        let compact_header = ui.available_width() < 760.0;
        let show_meta_pills = |ui: &mut Ui| {
            if group.kind == DuplicateKind::Exact {
                let scope = classify_exact_duplicate_scope(&group.items);
                let scope_col = match scope {
                    ExactDuplicateScope::CrossFolder => p.teal,
                    ExactDuplicateScope::SameFolder | ExactDuplicateScope::Mixed => p.amber,
                };
                let tip = exact_duplicate_folders_summary(&group.items, ctx.root_folder);
                let pill_resp = ui.horizontal(|ui| {
                    widgets::pill(ui, scope.label(), scope_col);
                });
                pill_resp.response.on_hover_text(tip);
            }
            widgets::pill(
                ui,
                &if i18n::is_en() {
                    format!("{} photos", group.items.len())
                } else {
                    format!("{} 张", group.items.len())
                },
                p.coffee,
            );
            widgets::pill(
                ui,
                &if i18n::is_en() {
                    format!("{}% match", group.similarity)
                } else {
                    format!("相似度 {}%", group.similarity)
                },
                p.ice,
            );
            widgets::pill(
                ui,
                &format!(
                    "{} {}",
                    i18n::tr("可省", "Save"),
                    format_bytes(group.reclaimable_bytes)
                ),
                p.amber,
            );
        };
        let mut show_actions = |ui: &mut Ui| {
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                if widgets::btn_tinted(ui, i18n::tr("仅留优选", "Keep Best"), p.amber)
                    .hover_tip(i18n::tr(
                        "将该组非优选图片安全移入隔离文件夹",
                        "Move non-best photos in this group to Quarantine",
                    ))
                    .clicked()
                {
                    let non_pref: Vec<PathBuf> =
                        group.items.iter().skip(1).map(|i| i.path.clone()).collect();
                    actions.quarantine_group = Some((
                        non_pref,
                        group.reclaimable_bytes,
                        if i18n::is_en() {
                            format!("Quarantine non-best photos in Group #{}", display_index + 1)
                        } else {
                            format!("清理相似组 #{} 的非优选照片", display_index + 1)
                        },
                    ));
                }
                if widgets::btn_primary(ui, i18n::tr("高清对比", "HD Compare"))
                    .hover_tip(i18n::tr(
                        "切入全幅 1600px 高清对比工作台，可自由切换组内任意照片",
                        "Open full-pane 1600 px synchronized side-by-side compare",
                    ))
                    .clicked()
                {
                    actions.enter_compare = Some((group_idx, focused_cand));
                }
            });
        };

        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            ui.label(
                RichText::new(if i18n::is_en() {
                    format!("Group #{}", display_index + 1)
                } else {
                    format!("组 #{}", display_index + 1)
                })
                .size(14.0)
                .strong()
                .color(p.text),
            );
            widgets::pill(ui, group.kind.label(), kind_color);
            if !compact_header {
                show_meta_pills(ui);
            }
            show_actions(ui);
        });
        if compact_header {
            ui.add_space(4.0);
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = Vec2::new(6.0, 4.0);
                show_meta_pills(ui);
            });
        }
        let reason = i18n::translate_preferred_reason(&group.preferred_reason);
        if !reason.is_empty() {
            ui.add_space(3.0);
            ui.label(
                RichText::new(format!("{}{reason}", i18n::tr("优选依据：", "Best pick: ")))
                    .size(10.5)
                    .color(p.coffee),
            );
        }

        ui.add_space(8.0);

        let distinct_parents: HashSet<&Path> = group
            .items
            .iter()
            .map(|i| i.path.parent().unwrap_or_else(|| Path::new("")))
            .collect();
        let mut seen_names: HashSet<String> = HashSet::new();
        let has_name_collision = group.items.iter().any(|i| {
            let n = i
                .path
                .file_name()
                .map(|x| x.to_string_lossy().to_lowercase())
                .unwrap_or_default();
            !seen_names.insert(n)
        });
        let show_subfolder = distinct_parents.len() > 1 || has_name_collision;

        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = Vec2::new(GRID_SPACING, GRID_SPACING);
            for (rank, item) in group.items.iter().take(GROUP_PREVIEW_LIMIT).enumerate() {
                let Some(&entry_index) = ctx.entry_index.get(item.path.as_path()) else {
                    continue;
                };
                let entry = &ctx.entries[entry_index];
                let key = entry_key(entry, THUMB_LARGE_VARIANT);
                let texture = ctx.textures.get(&key);
                let is_auto = ctx.auto_preferred.contains(&entry.path);
                let favorite = ctx.ratings.is_favorite(&entry.path, is_auto);
                let is_best = rank == 0;
                let is_focused = ctx.focused == Some((group_idx, rank));

                let (response, star_clicked) = duplicate_item_tile(
                    ui,
                    entry,
                    item,
                    ctx.root_folder,
                    texture,
                    is_best,
                    is_focused,
                    favorite,
                    show_subfolder,
                    tile_width,
                    tile_height,
                );
                let cmp_cand = if rank == 0 { 1 } else { rank };
                response.context_menu(|ui| {
                    if ui
                        .button(i18n::tr("浏览定位", "Reveal in Browse Grid"))
                        .clicked()
                    {
                        actions.reveal_in_browse = Some(entry.path.clone());
                        ui.close();
                    }
                    if ui
                        .button(i18n::tr("打开文件所在位置", "Open File Location"))
                        .clicked()
                    {
                        actions.reveal_in_os = Some(entry.path.clone());
                        ui.close();
                    }
                    ui.separator();
                    if ui
                        .button(i18n::tr("进入高清对比", "Open HD Compare"))
                        .clicked()
                    {
                        actions.enter_compare = Some((group_idx, cmp_cand));
                        ui.close();
                    }
                });
                if star_clicked {
                    actions.star_toggle = Some(entry.path.clone());
                } else if response.double_clicked() {
                    actions.enter_compare = Some((group_idx, if rank == 0 { 1 } else { rank }));
                } else if response.clicked() {
                    // 单击仅预选高亮，不再突脸弹窗！
                    actions.focus_item = Some((group_idx, rank));
                }
                if ui.is_rect_visible(response.rect) {
                    if texture.is_some() {
                        actions.visible_keys.insert(key);
                    } else if can_thumbnail(entry)
                        && !ctx.pending.contains(&key)
                        && !ctx.failed.contains(&key)
                        && actions.needed.len() < 16
                    {
                        let orientation = entry
                            .image
                            .as_ref()
                            .map(|info| info.orientation)
                            .unwrap_or(1);
                        actions.needed.push((
                            key,
                            entry.path.clone(),
                            orientation,
                            THUMB_LARGE_SIZE,
                        ));
                    }
                }
            }
        });

        if group.items.len() > GROUP_PREVIEW_LIMIT {
            ui.add_space(5.0);
            ui.label(
                RichText::new(if i18n::is_en() {
                    format!(
                        "{} more hidden — click HD Compare to browse all frames in the filmstrip",
                        group.items.len() - GROUP_PREVIEW_LIMIT
                    )
                } else {
                    format!(
                        "另有 {} 张未展开，点击「高清对比」可在底部胶片带浏览全部照片",
                        group.items.len() - GROUP_PREVIEW_LIMIT
                    )
                })
                .size(10.5)
                .color(p.coffee),
            );
        }
    });
}

#[allow(clippy::too_many_arguments)]
fn duplicate_item_tile(
    ui: &mut Ui,
    entry: &MediaEntry,
    item: &DuplicateItem,
    root_folder: &Path,
    texture: Option<&egui::TextureHandle>,
    is_best: bool,
    is_focused: bool,
    favorite: bool,
    show_subfolder: bool,
    width: f32,
    image_height: f32,
) -> (egui::Response, bool) {
    let p = widgets::palette(ui);
    let extra_dir_h = if show_subfolder { 14.0 } else { 0.0 };
    let total_height = image_height + 42.0 + extra_dir_h;
    let (rect, response) = ui.allocate_exact_size(Vec2::new(width, total_height), Sense::click());
    let mut star_clicked = false;

    if ui.is_rect_visible(rect) {
        let hovered = response.hovered();
        let bg = if is_focused {
            widgets::color_soft(p.ice, if p.dark { 26 } else { 18 })
        } else if is_best {
            widgets::color_soft(p.amber, if p.dark { 20 } else { 14 })
        } else if hovered {
            p.surface_hover
        } else {
            p.surface_soft
        };
        let border = if is_focused {
            p.ice
        } else if is_best {
            widgets::color_soft(p.amber, 165)
        } else if hovered {
            p.border_strong
        } else {
            p.border
        };
        ui.painter().rect_filled(rect, 9, bg);

        let image_rect = Rect::from_min_size(
            rect.min + Vec2::new(3.0, 3.0),
            Vec2::new((width - 6.0).max(8.0), (image_height - 4.0).max(8.0)),
        );
        ui.painter().rect_filled(image_rect, 7, p.media_well);
        if let Some(tex) = texture {
            let ts = tex.size_vec2();
            let scale =
                (image_rect.width() / ts.x.max(1.0)).min(image_rect.height() / ts.y.max(1.0));
            let fitted = Rect::from_center_size(image_rect.center(), ts * scale);
            widgets::paint_rounded_image(
                &ui.painter().with_clip_rect(image_rect),
                fitted,
                tex.id(),
                6,
            );
        }

        let badge_text = if is_best {
            i18n::tr("★ 优选", "★ Best").to_string()
        } else if item.exact_match {
            i18n::tr("100% 一致", "100% Exact").to_string()
        } else {
            format!("{}%", item.similarity)
        };
        let badge_color = if is_best {
            p.amber
        } else if item.exact_match {
            p.green
        } else {
            p.ice
        };
        let badge_w = if is_best {
            48.0
        } else if item.exact_match {
            if i18n::is_en() { 64.0 } else { 58.0 }
        } else {
            36.0
        };
        let badge = Rect::from_min_size(
            image_rect.left_top() + Vec2::new(5.0, 5.0),
            Vec2::new(badge_w, 17.0),
        );
        ui.painter()
            .rect_filled(badge, 6, Color32::from_rgba_unmultiplied(12, 16, 24, 205));
        ui.painter().text(
            badge.center(),
            Align2::CENTER_CENTER,
            badge_text,
            FontId::proportional(9.5),
            badge_color,
        );

        let star_rect = Rect::from_center_size(
            image_rect.right_top() + Vec2::new(-14.0, 14.0),
            Vec2::splat(22.0),
        );
        let star_hovered = response
            .hover_pos()
            .is_some_and(|pos| star_rect.contains(pos));
        if favorite || hovered {
            ui.painter().circle_filled(
                star_rect.center(),
                10.0,
                Color32::from_rgba_unmultiplied(12, 16, 24, 185),
            );
            ui.painter().text(
                star_rect.center(),
                Align2::CENTER_CENTER,
                "★",
                FontId::proportional(13.0),
                if favorite {
                    p.amber
                } else {
                    Color32::from_rgb(175, 184, 198)
                },
            );
            star_clicked = star_hovered
                && response.clicked()
                && response
                    .interact_pointer_pos()
                    .is_some_and(|pos| star_rect.contains(pos));
        }

        let name_clip = Rect::from_min_max(
            egui::pos2(rect.left() + 6.0, image_rect.bottom() + 2.0),
            egui::pos2(rect.right() - 6.0, image_rect.bottom() + 20.0),
        );
        let mut name_job = egui::text::LayoutJob::simple_singleline(
            entry.name.clone(),
            FontId::proportional(11.0),
            p.text,
        );
        name_job.wrap.max_width = name_clip.width().max(12.0);
        name_job.wrap.max_rows = 1;
        name_job.wrap.break_anywhere = false;
        name_job.wrap.overflow_character = Some('…');
        let name_galley = ui.ctx().fonts_mut(|f| f.layout_job(name_job));
        ui.painter().with_clip_rect(name_clip).galley(
            egui::pos2(
                name_clip.left(),
                name_clip.center().y - name_galley.size().y * 0.5,
            ),
            name_galley,
            p.text,
        );

        let rel_dir_text = relative_parent_label(&entry.path, root_folder);
        let metrics_bottom = if show_subfolder {
            rect.bottom() - 16.0
        } else {
            rect.bottom() - 2.0
        };
        let metrics_clip = Rect::from_min_max(
            egui::pos2(rect.left() + 6.0, image_rect.bottom() + 20.0),
            egui::pos2(rect.right() - 6.0, metrics_bottom),
        );
        let size_compact = if width < 160.0 {
            format_bytes(item.file_size).replace(' ', "")
        } else {
            format_bytes(item.file_size)
        };
        let sep = if width < 160.0 { "·" } else { " · " };
        let metrics = if i18n::is_en() {
            format!(
                "{}×{}{sep}{size_compact}{sep}S{}%",
                item.width,
                item.height,
                item.sharpness_percent()
            )
        } else {
            format!(
                "{}×{}{sep}{size_compact}{sep}锐{}%",
                item.width,
                item.height,
                item.sharpness_percent()
            )
        };
        let metrics_font = FontId::monospace(if width < 160.0 { 8.4 } else { 9.2 });
        let mut metrics_job =
            egui::text::LayoutJob::simple_singleline(metrics, metrics_font, p.coffee);
        metrics_job.wrap.max_width = metrics_clip.width().max(12.0);
        metrics_job.wrap.max_rows = 1;
        metrics_job.wrap.break_anywhere = false;
        metrics_job.wrap.overflow_character = Some('…');
        let metrics_galley = ui.ctx().fonts_mut(|f| f.layout_job(metrics_job));
        ui.painter().with_clip_rect(metrics_clip).galley(
            egui::pos2(
                metrics_clip.left(),
                metrics_clip.center().y - metrics_galley.size().y * 0.5,
            ),
            metrics_galley,
            p.coffee,
        );
        if show_subfolder {
            let dir_clip = Rect::from_min_max(
                egui::pos2(rect.left() + 6.0, metrics_bottom),
                egui::pos2(rect.right() - 6.0, rect.bottom() - 2.0),
            );
            let mut dir_job = egui::text::LayoutJob::simple_singleline(
                rel_dir_text,
                FontId::proportional(9.0),
                p.muted,
            );
            dir_job.wrap.max_width = dir_clip.width().max(12.0);
            dir_job.wrap.max_rows = 1;
            dir_job.wrap.break_anywhere = true;
            dir_job.wrap.overflow_character = Some('…');
            let dir_galley = ui.ctx().fonts_mut(|f| f.layout_job(dir_job));
            ui.painter().with_clip_rect(dir_clip).galley(
                egui::pos2(
                    dir_clip.left(),
                    dir_clip.center().y - dir_galley.size().y * 0.5,
                ),
                dir_galley,
                p.muted,
            );
        }

        ui.painter().rect_stroke(
            rect,
            9,
            Stroke::new(if is_focused || is_best { 1.5 } else { 1.0 }, border),
            egui::StrokeKind::Inside,
        );
    }

    if response.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    let rel_dir = relative_parent_label(&entry.path, root_folder);
    let response = response.hover_tip(if i18n::is_en() {
        format!(
            "{}\nFolder: {rel_dir}\n{}×{} · {} · Sharp {}% · Score {:.0}\nClick: Focus · Double-click: HD Compare · Right-click: Reveal / Open",
            entry.name,
            item.width,
            item.height,
            format_bytes(item.file_size),
            item.sharpness_percent(),
            item.preference_score * 100.0
        )
    } else {
        format!(
            "{}\n所在目录：{rel_dir}\n{}×{} · {} · 锐度 {}% · 综合 {:.0} 分\n单击预选 · 双击高清对比 · 右键浏览定位 / 打开位置",
            entry.name,
            item.width,
            item.height,
            format_bytes(item.file_size),
            item.sharpness_percent(),
            item.preference_score * 100.0
        )
    });
    (response, star_clicked)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mk_item(path: &str) -> DuplicateItem {
        DuplicateItem {
            path: PathBuf::from(path),
            width: 1000,
            height: 1000,
            file_size: 100,
            sharpness: 0.5,
            exposure: 0.5,
            contrast: 0.5,
            preference_score: 0.5,
            similarity: 100,
            exact_match: true,
        }
    }

    #[test]
    fn classifies_exact_duplicate_folder_scopes() {
        let same = vec![mk_item("D:/root/a/1.jpg"), mk_item("D:/root/a/2.jpg")];
        assert_eq!(
            classify_exact_duplicate_scope(&same),
            ExactDuplicateScope::SameFolder
        );

        let cross = vec![mk_item("D:/root/a/1.jpg"), mk_item("D:/root/b/1.jpg")];
        assert_eq!(
            classify_exact_duplicate_scope(&cross),
            ExactDuplicateScope::CrossFolder
        );

        let mixed = vec![
            mk_item("D:/root/a/1.jpg"),
            mk_item("D:/root/a/2.jpg"),
            mk_item("D:/root/b/1.jpg"),
        ];
        assert_eq!(
            classify_exact_duplicate_scope(&mixed),
            ExactDuplicateScope::Mixed
        );
    }

    #[test]
    fn compare_workspace_filmstrip_never_clips_in_real_layout() {
        let base_item = mk_item("D:/root/a/PANA9273.JPG");
        let cand_item = mk_item("D:/root/b/PANA9273.JPG");
        let dummy_entry = MediaEntry {
            path: PathBuf::from("D:/root/a/PANA9273.JPG"),
            name: "PANA9273.JPG".to_string(),
            ext: "jpg".to_string(),
            kind: crate::model::MediaKind::Image,
            size: 11_700_000,
            modified: None,
            image: Some(crate::model::ImageInfo {
                make: Some("Panasonic".to_string()),
                model: Some("DC-S1".to_string()),
                taken_at: Some(
                    chrono::NaiveDate::from_ymd_opt(2025, 6, 26)
                        .unwrap()
                        .and_hms_opt(13, 59, 0)
                        .unwrap(),
                ),
                ..Default::default()
            }),
            video: None,
            read_error: None,
        };
        let empty_hd = std::collections::HashMap::new();
        let empty_set = HashSet::new();

        for (w, h) in [(1000.0_f32, 640.0_f32), (1366.0, 768.0), (1920.0, 1080.0)] {
            let ctx = egui::Context::default();
            widgets::apply_theme(&ctx, crate::settings::ThemeMode::Dark);
            let mut central_rect = Rect::NOTHING;
            let mut filmstrip_rect = Rect::NOTHING;
            let mut thumb_rects = Vec::new();
            let mut pane_rects = Vec::new();

            for frame in 0..2 {
                thumb_rects.clear();
                pane_rects.clear();
                let raw = egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, Vec2::new(w, h))),
                    time: Some(frame as f64 * 0.016),
                    ..Default::default()
                };
                let mut out = ctx.run_ui(raw, |root| {
                    egui::Panel::top("t-top")
                        .exact_size(52.0)
                        .show(root, |_| {});
                    egui::Panel::top("t-tab")
                        .exact_size(38.0)
                        .show(root, |_| {});
                    egui::Panel::bottom("t-status")
                        .exact_size(27.0)
                        .show(root, |_| {});
                    egui::CentralPanel::default()
                        .frame(
                            egui::Frame::new()
                                .fill(Color32::TRANSPARENT)
                                .inner_margin(egui::Margin::symmetric(18, 14)),
                        )
                        .show(root, |ui| {
                            central_rect = ui.max_rect();
                            widgets::card_compact(ui, |ui| {
                                ui.horizontal(|ui| {
                                    widgets::btn_secondary(ui, "← 返回列表");
                                    widgets::pill(ui, "完全重复", Color32::GREEN);
                                });
                            });
                            ui.add_space(8.0);
                            filmstrip_rect = egui::Panel::bottom(Id::unique("test-filmstrip-dock"))
                                .show_separator_line(false)
                                .frame(egui::Frame::NONE)
                                .show(ui, |ui| {
                                    ui.add_space(6.0);
                                    widgets::card_compact(ui, |ui| {
                                        ui.label(RichText::new("本组全部 4 张照片").size(11.5));
                                        ui.add_space(4.0);
                                        ScrollArea::horizontal()
                                            .id_salt("test-fs")
                                            .auto_shrink([false, true])
                                            .show(ui, |ui| {
                                                ui.horizontal(|ui| {
                                                    ui.spacing_mut().item_spacing.x = 7.0;
                                                    for idx in 0..4 {
                                                        thumb_rects.push(
                                                            filmstrip_thumb(
                                                                ui,
                                                                &base_item,
                                                                idx,
                                                                None,
                                                                idx == 0,
                                                                idx == 3,
                                                            )
                                                            .rect,
                                                        );
                                                    }
                                                });
                                            });
                                        ui.min_rect()
                                    })
                                })
                                .inner;

                            let img_h = compare_image_height(ui.available_height());
                            let mut zoom = 1.0;
                            let mut pan = Vec2::ZERO;
                            let mut hd_req = Vec::new();
                            let mut retry_hd = None;
                            let mut jump_to = None;
                            let mut swap_base = false;
                            let mut step_g = 0;
                            let mut step_c = 0;
                            ui.columns(2, |cols| {
                                pane_rects.push(hd_compare_pane(
                                    &mut cols[0],
                                    ComparePaneSpec {
                                        heading: "★ 保留基准（算法优选）",
                                        accent: Color32::YELLOW,
                                        item: &base_item,
                                        peer: &cand_item,
                                        entry: Some(&dummy_entry),
                                        img_h,
                                        compare_max_px: 1600,
                                        compare_variant: 1,
                                        allow_set_base: false,
                                        footer_nav: Some(PaneFooterNav::Group {
                                            pos: 0,
                                            total: 10,
                                        }),
                                    },
                                    &empty_hd,
                                    &empty_set,
                                    &empty_set,
                                    &empty_hd,
                                    &mut zoom,
                                    &mut pan,
                                    &mut hd_req,
                                    &mut retry_hd,
                                    &mut jump_to,
                                    &mut swap_base,
                                    &mut step_g,
                                    &mut step_c,
                                ));
                                pane_rects.push(hd_compare_pane(
                                    &mut cols[1],
                                    ComparePaneSpec {
                                        heading: "对比候选（字节完全一致）",
                                        accent: Color32::LIGHT_BLUE,
                                        item: &cand_item,
                                        peer: &base_item,
                                        entry: Some(&dummy_entry),
                                        img_h,
                                        compare_max_px: 1600,
                                        compare_variant: 1,
                                        allow_set_base: true,
                                        footer_nav: Some(PaneFooterNav::Candidate {
                                            index: 1,
                                            total: 4,
                                        }),
                                    },
                                    &empty_hd,
                                    &empty_set,
                                    &empty_set,
                                    &empty_hd,
                                    &mut zoom,
                                    &mut pan,
                                    &mut hd_req,
                                    &mut retry_hd,
                                    &mut jump_to,
                                    &mut swap_base,
                                    &mut step_g,
                                    &mut step_c,
                                ));
                            });
                        });
                });
                out.textures_delta.clear();
            }

            assert!(
                filmstrip_rect.bottom() <= central_rect.bottom() + 0.5,
                "[{w}x{h}] 胶片带底边 ({:?}) 超出中心区底边 ({:?})",
                filmstrip_rect.bottom(),
                central_rect.bottom()
            );
            for (idx, tr) in thumb_rects.iter().enumerate() {
                assert!(
                    tr.bottom() <= central_rect.bottom() + 0.5,
                    "[{w}x{h}] 胶片带缩略图 #{idx} ({tr:?}) 被裁出中心区 ({central_rect:?})"
                );
            }
            for (idx, pr) in pane_rects.iter().enumerate() {
                assert!(
                    pr.bottom() <= filmstrip_rect.top() + 0.5,
                    "[{w}x{h}] 对比卡片 #{idx} 底边 ({}) 压到胶片带顶边 ({})",
                    pr.bottom(),
                    filmstrip_rect.top()
                );
            }
        }
    }
}
