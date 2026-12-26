use std::collections::HashSet;
use std::path::PathBuf;
use std::time::Instant;

use eframe::egui::{
    self, Align2, Button, Color32, ComboBox, FontId, Frame, Label, Margin, ProgressBar, Rect,
    RichText, ScrollArea, Sense, Stroke, TextEdit, Ui, Vec2,
};

use crate::annotations::{CullStatus, PhotoAnnotation};
use crate::i18n;
use crate::model::{MediaEntry, MediaKind};
use crate::settings::PhotoSort;
use crate::thumbs::ImageJob;
use crate::widgets;

use super::helpers::{
    HoverTipExt, browse_time_axis, can_thumbnail, entry_key, folder_groups, friendly_media_error,
    show_folder_group_chips,
};
use super::tab::{
    FAVORITE_REFRESH_INTERVAL, FolderTab, KindFilter, LightboxState, SCAN_CHIP_INTERVAL,
};
use super::{
    ExifStudioApp, GRID_SPACING, MAX_THUMB_INFLIGHT, THUMB_LARGE_SIZE, THUMB_LARGE_VARIANT,
    THUMB_SIZE, THUMB_VARIANT, TabAction,
};

enum TileClick {
    Single(PathBuf),
    Toggle(PathBuf),
    Range(PathBuf),
    Double(PathBuf),
}

impl ExifStudioApp {
    pub(super) fn show_left_panel(&mut self, root: &mut Ui, tab: &mut FolderTab) {
        let p = widgets::palette_for(self.settings.theme);
        let mut click: Option<TileClick> = None;
        let mut star_toggle: Option<PathBuf> = None;
        let mut rescan = false;
        let mut recursive_changed = false;
        let mut zoom_commit = false;
        let mut select_all = false;
        let mut clear_multi = false;
        let mut zoom = self.settings.thumbnail_zoom.clamp(0.0, 1.0);
        let mut needed: Vec<(u64, PathBuf, u16, u32)> = Vec::new();
        let mut visible_keys: HashSet<u64> = HashSet::new();
        let mut photo_sort = self.settings.photo_sort;
        let mut sort_changed = false;
        let auto_preferred = tab
            .vision_report
            .as_ref()
            .map(|report| report.preferred.clone())
            .unwrap_or_default();

        let textures = &self.thumb_textures;
        let pending = &self.thumb_pending;
        let failed = &self.thumb_failed;
        let ratings = &self.ratings;
        if tab.favorites_dirty
            && (!tab.scanning || tab.favorites_built_at.elapsed() >= FAVORITE_REFRESH_INTERVAL)
        {
            tab.favorite_count = tab
                .entries
                .iter()
                .filter(|entry| {
                    ratings.is_favorite(&entry.path, auto_preferred.contains(&entry.path))
                })
                .count();
            tab.favorites_dirty = false;
            tab.favorites_built_at = Instant::now();
        }
        let favorite_count = tab.favorite_count;
        let hidden_subfolders = self.settings.hide_output_subfolders.then_some((
            self.settings.quarantine_folder.as_str(),
            self.settings.watermark_folder.as_str(),
            self.settings.frame_folder.as_str(),
        ));
        if tab.folder_groups_dirty
            && (!tab.scanning || tab.folder_groups_built_at.elapsed() >= SCAN_CHIP_INTERVAL)
        {
            tab.folder_group_cache = folder_groups(tab, hidden_subfolders);
            tab.folder_groups_dirty = false;
            tab.folder_groups_built_at = Instant::now();
        }

        egui::Panel::left("file-list-panel")
            .resizable(true)
            .default_size(342.0)
            .size_range(278.0..=520.0)
            .frame(
                Frame::new()
                    .fill(p.acrylic_sidebar)
                    .stroke(Stroke::new(0.0, Color32::TRANSPARENT))
                    .inner_margin(Margin::symmetric(12, 10)),
            )
            .show(root, |ui| {
                // 右侧 1px 细分割线
                let panel_rect = ui.max_rect();
                ui.painter().line_segment(
                    [
                        egui::pos2(panel_rect.right() + 12.0, panel_rect.top() - 10.0),
                        egui::pos2(panel_rect.right() + 12.0, panel_rect.bottom() + 10.0),
                    ],
                    Stroke::new(1.0, p.border),
                );

                // Row 1: 目录标题 + 快捷开关（使用 split_row 根治长目录名撞按钮）
                let display_name = tab.display_title();
                let full_path = tab.folder.display().to_string();
                widgets::split_row(
                    ui,
                    24.0,
                    |ui| {
                        ui.spacing_mut().item_spacing.x = 4.0;
                        if widgets::btn_ghost(ui, i18n::tr("刷新", "Refresh"))
                            .hover_tip(i18n::tr("重新扫描文件夹 (F5)", "Rescan folder (F5)"))
                            .clicked()
                        {
                            rescan = true;
                        }
                        if widgets::segment_chip(
                            ui,
                            &format!("★ {favorite_count}"),
                            tab.favorites_only,
                        )
                        .hover_tip(i18n::tr(
                            "仅显示手动星标或查重优选照片",
                            "Show starred or auto-picked best photos only",
                        ))
                        .clicked()
                        {
                            tab.favorites_only = !tab.favorites_only;
                            tab.filter_dirty = true;
                            tab.reset_list_scroll = true;
                        }
                        if widgets::segment_chip(
                            ui,
                            i18n::tr("子目录", "Subfolders"),
                            tab.recursive,
                        )
                        .hover_tip(i18n::tr(
                            "切换是否递归扫描子文件夹",
                            "Include subfolders recursively",
                        ))
                        .clicked()
                        {
                            recursive_changed = true;
                        }
                    },
                    |ui| {
                        ui.add(
                            Label::new(
                                RichText::new(&display_name)
                                    .size(14.5)
                                    .strong()
                                    .color(p.text),
                            )
                            .truncate(),
                        )
                        .hover_tip(full_path);
                    },
                );

                if let Some(filter) = tab.date_filter {
                    ui.add_space(4.0);
                    widgets::pill(
                        ui,
                        &if i18n::is_en() {
                            format!("Session scope: {}", filter.label())
                        } else {
                            format!("独立会话 · 仅显示 {}", filter.label())
                        },
                        p.amber,
                    );
                }

                ui.add_space(6.0);

                // Row 2: 搜索框
                ui.horizontal(|ui| {
                    let clear_reserve = if tab.search.is_empty() { 0.0 } else { 26.0 };
                    let search_w = (ui.available_width() - clear_reserve).max(100.0);
                    if ui
                        .add(
                            TextEdit::singleline(&mut tab.search)
                                .hint_text(i18n::tr(
                                    "搜索文件名、相机、镜头…",
                                    "Search filename, camera, lens…",
                                ))
                                .desired_width(search_w),
                        )
                        .changed()
                    {
                        tab.filter_dirty = true;
                    }
                    if !tab.search.is_empty()
                        && ui
                            .add(
                                Button::new(RichText::new("×").size(13.0).color(p.muted))
                                    .fill(p.surface_soft)
                                    .stroke(Stroke::new(1.0, p.border))
                                    .corner_radius(6)
                                    .min_size(Vec2::new(24.0, 24.0)),
                            )
                            .hover_tip(i18n::tr("清空搜索", "Clear search"))
                            .clicked()
                    {
                        tab.search.clear();
                        tab.filter_dirty = true;
                    }
                });

                ui.add_space(5.0);

                // Row 3: 类型过滤胶囊（支持自动换行，防止数万文件数字撑爆窄栏）
                let total = tab.entries.len();
                let images = tab.image_count;
                let videos = total.saturating_sub(images);
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = Vec2::new(4.0, 4.0);
                    if widgets::segment_chip(
                        ui,
                        &format!("{} {total}", i18n::tr("全部", "All")),
                        tab.kind_filter == KindFilter::All,
                    )
                    .clicked()
                    {
                        tab.kind_filter = KindFilter::All;
                        tab.filter_dirty = true;
                    }
                    if widgets::segment_chip(
                        ui,
                        &format!("{} {images}", i18n::tr("图", "Photos")),
                        tab.kind_filter == KindFilter::Images,
                    )
                    .clicked()
                    {
                        tab.kind_filter = KindFilter::Images;
                        tab.filter_dirty = true;
                    }
                    if widgets::segment_chip(
                        ui,
                        &format!("{} {videos}", i18n::tr("视", "Videos")),
                        tab.kind_filter == KindFilter::Videos,
                    )
                    .clicked()
                    {
                        tab.kind_filter = KindFilter::Videos;
                        tab.filter_dirty = true;
                    }
                });

                ui.add_space(5.0);

                // Row 4: 排序 + 网格缩放滑块
                ui.horizontal(|ui| {
                    ComboBox::from_id_salt(("photo-sort", tab.id))
                        .selected_text(photo_sort.label())
                        .width(128.0)
                        .show_ui(ui, |ui| {
                            for option in [
                                PhotoSort::Filename,
                                PhotoSort::TakenTime,
                                PhotoSort::Resolution,
                            ] {
                                ui.selectable_value(&mut photo_sort, option, option.label());
                            }
                        });
                    sort_changed = photo_sort != self.settings.photo_sort;
                    ui.add_space(4.0);
                    if ui
                        .add(
                            Button::new(RichText::new("−").size(12.5).color(p.muted))
                                .frame(false)
                                .min_size(Vec2::new(16.0, 20.0)),
                        )
                        .hover_tip(i18n::tr("缩小缩略图", "Smaller thumbnails"))
                        .clicked()
                    {
                        zoom = (zoom - 0.15).clamp(0.0, 1.0);
                        zoom_commit = true;
                    }
                    let width = (ui.available_width() - 24.0).max(40.0);
                    let (rect, response) =
                        ui.allocate_exact_size(Vec2::new(width, 20.0), Sense::click_and_drag());
                    if response.hovered() {
                        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                    }
                    let track = Rect::from_center_size(rect.center(), Vec2::new(rect.width(), 4.5));
                    ui.painter().rect_filled(track, 3, p.surface_soft);
                    let knob_x = egui::lerp(track.left()..=track.right(), zoom.clamp(0.0, 1.0));
                    ui.painter().rect_filled(
                        Rect::from_min_max(
                            track.left_top(),
                            egui::Pos2::new(knob_x, track.bottom()),
                        ),
                        3,
                        p.ice,
                    );
                    ui.painter().circle_filled(
                        egui::Pos2::new(knob_x, track.center().y),
                        5.8,
                        p.ice,
                    );
                    if (response.dragged() || response.clicked())
                        && let Some(position) = response.interact_pointer_pos()
                    {
                        zoom = ((position.x - track.left()) / track.width()).clamp(0.0, 1.0);
                    }
                    if response.drag_stopped() || response.clicked() {
                        zoom_commit = true;
                    }
                    response
                        .hover_tip(i18n::tr("缩放缩略图网格大小", "Adjust thumbnail grid size"));
                    if ui
                        .add(
                            Button::new(RichText::new("+").size(12.5).color(p.muted))
                                .frame(false)
                                .min_size(Vec2::new(16.0, 20.0)),
                        )
                        .hover_tip(i18n::tr("放大缩略图", "Larger thumbnails"))
                        .clicked()
                    {
                        zoom = (zoom + 0.15).clamp(0.0, 1.0);
                        zoom_commit = true;
                    }
                });

                let folder_groups_list = std::mem::take(&mut tab.folder_group_cache);
                if !folder_groups_list.is_empty() {
                    ui.add_space(4.0);
                    show_folder_group_chips(ui, tab, &folder_groups_list);
                }
                tab.folder_group_cache = folder_groups_list;

                if tab.selected_set.len() >= 2 {
                    ui.add_space(5.0);
                    Frame::new()
                        .fill(widgets::color_soft(p.ice, if p.dark { 24 } else { 18 }))
                        .stroke(Stroke::new(1.0, widgets::color_soft(p.ice, 100)))
                        .corner_radius(8)
                        .inner_margin(Margin::symmetric(9, 4))
                        .show(ui, |ui| {
                            widgets::split_row(
                                ui,
                                22.0,
                                |ui| {
                                    ui.spacing_mut().item_spacing.x = 6.0;
                                    if widgets::btn_ghost(ui, i18n::tr("取消多选", "Clear"))
                                        .clicked()
                                    {
                                        clear_multi = true;
                                    }
                                    if widgets::btn_ghost(ui, i18n::tr("全选当前", "Select All"))
                                        .clicked()
                                    {
                                        select_all = true;
                                    }
                                },
                                |ui| {
                                    ui.add(
                                        Label::new(
                                            RichText::new(if i18n::is_en() {
                                                format!("{} selected", tab.selected_set.len())
                                            } else {
                                                format!("已选 {} 项", tab.selected_set.len())
                                            })
                                            .size(11.5)
                                            .strong()
                                            .color(p.ice),
                                        )
                                        .truncate(),
                                    );
                                },
                            );
                        });
                }

                if tab.scanning {
                    ui.add_space(5.0);
                    let fraction = if tab.scan_total > 0 {
                        tab.scan_done as f32 / tab.scan_total as f32
                    } else {
                        0.0
                    };
                    ui.add(
                        ProgressBar::new(fraction)
                            .desired_height(4.0)
                            .fill(p.ice)
                            .animate(true),
                    );
                }

                ui.add_space(6.0);
                widgets::divider(ui);
                ui.add_space(4.0);

                if tab.filtered.is_empty() {
                    let message = if tab.scanning {
                        i18n::tr("正在读取元数据…", "Reading metadata…")
                    } else if tab.entries.is_empty() {
                        i18n::tr(
                            "没有找到支持的图片或视频",
                            "No supported photos or videos found",
                        )
                    } else if tab.favorites_only {
                        i18n::tr(
                            "还没有优选照片；可点击缩略图右上角星标",
                            "No starred photos yet — click the star icon on any thumbnail",
                        )
                    } else {
                        i18n::tr(
                            "没有匹配当前筛选条件的文件",
                            "No files match the current filter",
                        )
                    };
                    ui.add_space(28.0);
                    ui.vertical_centered(|ui| {
                        ui.label(RichText::new(message).size(12.0).color(p.muted));
                    });
                    return;
                }

                let available = ui.available_width().max(120.0);
                let target = 82.0 + zoom * 220.0;
                let columns = (((available + GRID_SPACING) / (target + GRID_SPACING)).floor()
                    as usize)
                    .max(1);
                tab.browse_columns = columns;
                let cell_width = ((available - GRID_SPACING * columns.saturating_sub(1) as f32)
                    / columns as f32)
                    .clamp(70.0, 340.0);
                let image_height = (cell_width * 0.86).clamp(64.0, 210.0);
                let cell_height = image_height + 26.0;
                let row_height = cell_height + GRID_SPACING;
                let (variant, thumb_size) = if cell_width >= 140.0 {
                    (THUMB_LARGE_VARIANT, THUMB_LARGE_SIZE)
                } else {
                    (THUMB_VARIANT, THUMB_SIZE)
                };

                let mut jump_position = None;
                if photo_sort == PhotoSort::TakenTime && tab.filtered_time_range.is_some() {
                    jump_position = browse_time_axis(ui, tab);
                    if let Some(position) = jump_position
                        && let Some(&entry_index) = tab.filtered.get(position)
                    {
                        click = Some(TileClick::Single(tab.entries[entry_index].path.clone()));
                    }
                    ui.add_space(3.0);
                }

                let entries = &tab.entries;
                let filtered = &tab.filtered;
                let primary_path = tab.selected.clone();
                let selected_set = &tab.selected_set;
                let multi_mode = selected_set.len() >= 2;
                let reset_scroll = std::mem::take(&mut tab.reset_list_scroll);

                let mut scroll_area = ScrollArea::vertical()
                    .id_salt(("file-list-scroll", tab.id))
                    .auto_shrink([false, false]);
                if let Some(position) = jump_position {
                    let row = position / columns;
                    scroll_area = scroll_area.vertical_scroll_offset(row as f32 * row_height);
                } else if reset_scroll {
                    scroll_area = scroll_area.vertical_scroll_offset(0.0);
                }
                let rows = filtered.len().div_ceil(columns);
                let modifiers = ui.ctx().input(|input| input.modifiers);

                scroll_area.show_rows(ui, row_height, rows, |ui, range| {
                    ui.spacing_mut().item_spacing = Vec2::new(GRID_SPACING, GRID_SPACING);
                    for row in range {
                        ui.horizontal(|ui| {
                            for column in 0..columns {
                                let position = row * columns + column;
                                let Some(&entry_index) = filtered.get(position) else {
                                    break;
                                };
                                let entry = &entries[entry_index];
                                let key = entry_key(entry, variant);
                                let texture = textures.get(&key);
                                let is_primary =
                                    primary_path.as_deref() == Some(entry.path.as_path());
                                let is_in_set = selected_set.contains(&entry.path);
                                let is_auto = auto_preferred.contains(&entry.path);
                                let favorite = ratings.is_favorite(&entry.path, is_auto);
                                let auto_badge =
                                    is_auto && ratings.manual_state(&entry.path) != Some(false);
                                let annotation = self.annotations.get(&entry.path);
                                let outcome = photo_tile(
                                    ui,
                                    entry,
                                    texture,
                                    is_primary,
                                    is_in_set,
                                    multi_mode,
                                    favorite,
                                    auto_badge,
                                    annotation.as_ref(),
                                    cell_width,
                                    image_height,
                                );
                                if outcome.star_clicked {
                                    star_toggle = Some(entry.path.clone());
                                } else if outcome.check_clicked {
                                    click = Some(TileClick::Toggle(entry.path.clone()));
                                } else if outcome.response.double_clicked() {
                                    click = Some(TileClick::Double(entry.path.clone()));
                                } else if outcome.response.clicked() {
                                    if modifiers.shift {
                                        click = Some(TileClick::Range(entry.path.clone()));
                                    } else if modifiers.command || modifiers.ctrl {
                                        click = Some(TileClick::Toggle(entry.path.clone()));
                                    } else {
                                        click = Some(TileClick::Single(entry.path.clone()));
                                    }
                                }
                                if texture.is_some() {
                                    visible_keys.insert(key);
                                } else if can_thumbnail(entry)
                                    && !pending.contains(&key)
                                    && !failed.contains(&key)
                                    && needed.len() < 16
                                {
                                    let orientation = entry
                                        .image
                                        .as_ref()
                                        .map(|info| info.orientation)
                                        .unwrap_or(1);
                                    needed.push((key, entry.path.clone(), orientation, thumb_size));
                                }
                            }
                        });
                    }
                });
            });

        self.settings.thumbnail_zoom = zoom;
        if self.show_settings {
            self.settings_draft.thumbnail_zoom = zoom;
        }
        if zoom_commit {
            self.save_settings();
        }
        if sort_changed {
            self.settings.photo_sort = photo_sort;
            if self.show_settings {
                self.settings_draft.photo_sort = photo_sort;
            }
            self.save_settings();
            for item in &mut self.tabs {
                item.filter_dirty = true;
                item.reset_list_scroll = true;
            }
            tab.filter_dirty = true;
            tab.reset_list_scroll = true;
            root.ctx().request_repaint();
        }
        if select_all {
            if tab.edit_is_dirty() {
                self.set_toast(
                    super::ToastKind::Info,
                    i18n::tr(
                        "当前有未保存的单图修改，请先保存或撤销后再全选",
                        "Save or revert your unsaved edits before selecting all",
                    ),
                );
            } else {
                tab.select_all_filtered();
            }
        }
        if clear_multi {
            if let Some(primary) = tab.selected.clone() {
                tab.set_single_selection(primary);
            } else {
                tab.clear_selection();
            }
        }
        if let Some(path) = star_toggle {
            let auto = auto_preferred.contains(&path);
            self.ratings.toggle(&path, auto);
            tab.filter_dirty = true;
            tab.favorites_dirty = true;
            root.ctx().request_repaint();
        }
        if let Some(action) = click {
            match action {
                TileClick::Single(path) => {
                    self.load_selection(tab, &path, true);
                }
                TileClick::Toggle(path) => {
                    if !tab.edit_is_dirty() {
                        tab.toggle_multi_selection(&path);
                        if let Some(primary) = tab.selected.clone()
                            && let Some(entry) = tab.entry_by_path(&primary).cloned()
                        {
                            self.ensure_details(tab, &entry);
                            self.request_preview(&entry);
                        }
                    } else {
                        self.load_selection(tab, &path, true);
                    }
                }
                TileClick::Range(path) => {
                    if !tab.edit_is_dirty() {
                        tab.select_range_to(&path);
                        if let Some(entry) = tab.entry_by_path(&path).cloned() {
                            self.ensure_details(tab, &entry);
                            self.request_preview(&entry);
                        }
                    } else {
                        self.load_selection(tab, &path, true);
                    }
                }
                TileClick::Double(path) => {
                    self.load_selection(tab, &path, true);
                    if self.pending_action.is_none()
                        && let Some(entry) = tab.entry_by_path(&path)
                        && entry.kind == MediaKind::Image
                    {
                        tab.lightbox = Some(LightboxState::default());
                    }
                }
            }
        }
        if recursive_changed {
            if tab.edit_is_dirty() {
                self.pending_action = Some(super::PendingAction {
                    tab_id: tab.id,
                    action: TabAction::ToggleRecursive,
                });
            } else {
                tab.recursive = !tab.recursive;
                let select = tab.selected.clone();
                self.scan_tab(tab, true, select);
            }
        } else if rescan {
            let select = tab.selected.clone();
            if tab.edit_is_dirty() {
                self.pending_action = Some(super::PendingAction {
                    tab_id: tab.id,
                    action: TabAction::Rescan,
                });
            } else {
                self.scan_tab(tab, true, select);
            }
        }
        for key in visible_keys {
            self.touch_thumb(key);
        }
        for (key, path, orientation, max_size) in needed {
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

    pub(super) fn central_browse(&mut self, ui: &mut Ui, tab: &mut FolderTab) {
        let p = widgets::palette(ui);
        if tab.is_multi_selected() {
            self.show_batch_workbench(ui, tab);
            return;
        }
        let Some(entry) = tab.selected_entry().cloned() else {
            ui.add_space(80.0);
            ui.vertical_centered(|ui| {
                if tab.scanning {
                    widgets::spinner(ui, 22.0);
                    ui.add_space(10.0);
                    let message = if tab.scan_queued {
                        i18n::tr(
                            "当前标签页正在排队，等待其他文件夹扫描完成…",
                            "Queued — waiting for another folder scan to finish…",
                        )
                        .to_string()
                    } else if tab.scan_total == 0 {
                        if i18n::is_en() {
                            format!("Discovering files… {} found", tab.scan_discovered)
                        } else {
                            format!("正在发现文件… 已找到 {} 个", tab.scan_discovered)
                        }
                    } else if i18n::is_en() {
                        format!("Reading metadata… {} / {}", tab.scan_done, tab.scan_total)
                    } else {
                        format!("正在读取元数据… {} / {}", tab.scan_done, tab.scan_total)
                    };
                    ui.label(RichText::new(message).size(13.0).color(p.muted));
                } else {
                    ui.label(
                        RichText::new(i18n::tr(
                            "从左侧选择一个文件查看详情（Ctrl / Shift 可多选批量处理）",
                            "Select a file on the left to inspect (Ctrl / Shift for batch editing)",
                        ))
                        .size(13.0)
                        .color(p.muted),
                    );
                }
            });
            return;
        };

        ScrollArea::vertical()
            .id_salt(("detail-scroll", tab.id))
            .auto_shrink([false, false])
            .show(ui, |ui| {
                Frame::NONE
                    .inner_margin(Margin {
                        right: 10,
                        ..Default::default()
                    })
                    .show(ui, |ui| {
                        self.show_detail_header(ui, tab, &entry);
                        ui.add_space(12.0);
                        self.show_preview(ui, tab, &entry);
                        ui.add_space(10.0);
                        super::helpers::show_quick_facts(ui, &entry);
                        ui.add_space(14.0);
                        self.show_detail_tabs(ui, tab, &entry);
                        ui.add_space(10.0);
                        match tab.detail_tab {
                            super::tab::DetailTab::Info => self.show_info_tab(ui, tab, &entry),
                            super::tab::DetailTab::Edit => self.show_edit_tab(ui, tab, &entry),
                        }
                        ui.add_space(20.0);
                    });
            });
    }
}

pub(super) struct TileOutcome {
    pub response: egui::Response,
    pub star_clicked: bool,
    pub check_clicked: bool,
}

#[allow(clippy::too_many_arguments)]
pub(super) fn photo_tile(
    ui: &mut Ui,
    entry: &MediaEntry,
    texture: Option<&egui::TextureHandle>,
    primary_selected: bool,
    in_selection_set: bool,
    multi_mode: bool,
    favorite: bool,
    auto_badge: bool,
    annotation: Option<&PhotoAnnotation>,
    width: f32,
    image_height: f32,
) -> TileOutcome {
    let p = widgets::palette(ui);
    let height = image_height + 26.0;
    let (rect, response) = ui.allocate_exact_size(Vec2::new(width, height), Sense::click());
    response
        .widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, entry.name.as_str()));
    let mut star_clicked = false;
    let mut check_clicked = false;
    let mut star_hovered = false;
    let mut check_hovered = false;
    let mut star_label = i18n::tr("设为星标", "Star photo");

    if ui.is_rect_visible(rect) {
        let hovered = response.hovered();
        let selected = primary_selected || in_selection_set;
        let card_bg = if primary_selected {
            widgets::color_soft(p.amber, if p.dark { 24 } else { 18 })
        } else if in_selection_set {
            widgets::color_soft(p.ice, if p.dark { 26 } else { 18 })
        } else if hovered {
            p.surface_hover
        } else {
            p.acrylic_surface
        };
        let border_color = if primary_selected {
            p.amber
        } else if in_selection_set {
            p.ice
        } else if hovered {
            p.border_strong
        } else {
            p.border
        };

        ui.painter().rect_filled(rect, 10, card_bg);

        let image_rect = Rect::from_min_size(
            rect.min + Vec2::new(3.0, 3.0),
            Vec2::new((width - 6.0).max(8.0), (image_height - 4.0).max(8.0)),
        );
        ui.painter().rect_filled(image_rect, 7, p.media_well);

        if let Some(texture) = texture {
            let texture_size = texture.size_vec2();
            let scale = (image_rect.width() / texture_size.x.max(1.0))
                .min(image_rect.height() / texture_size.y.max(1.0));
            let fitted = Rect::from_center_size(image_rect.center(), texture_size * scale);
            widgets::paint_rounded_image(
                &ui.painter().with_clip_rect(image_rect),
                fitted,
                texture.id(),
                5,
            );
        } else if entry.kind == MediaKind::Image {
            ui.painter().text(
                image_rect.center(),
                Align2::CENTER_CENTER,
                "IMG",
                FontId::monospace(10.0),
                widgets::color_soft(p.teal, 170),
            );
        }

        if entry.kind == MediaKind::Video {
            let center = image_rect.center();
            let (circle_fill, circle_stroke) = if texture.is_some() {
                (
                    Color32::from_rgba_unmultiplied(10, 14, 22, 185),
                    Stroke::new(1.0, Color32::from_rgba_unmultiplied(255, 255, 255, 65)),
                )
            } else {
                (
                    if p.dark {
                        p.surface_soft
                    } else {
                        Color32::from_rgba_unmultiplied(26, 36, 56, 200)
                    },
                    Stroke::new(
                        1.0,
                        if p.dark {
                            p.border_strong
                        } else {
                            Color32::from_rgba_unmultiplied(255, 255, 255, 70)
                        },
                    ),
                )
            };
            ui.painter()
                .circle(center, 13.0, circle_fill, circle_stroke);
            let triangle = vec![
                center + Vec2::new(-3.5, -6.0),
                center + Vec2::new(-3.5, 6.0),
                center + Vec2::new(6.5, 0.0),
            ];
            ui.painter()
                .add(egui::Shape::convex_polygon(triangle, p.amber, Stroke::NONE));

            if width >= 84.0 {
                let badge_text = entry
                    .video
                    .as_ref()
                    .and_then(|v| v.duration_secs)
                    .filter(|d| *d > 0.0)
                    .map(crate::model::format_duration)
                    .unwrap_or_else(|| {
                        let ext = entry.ext.trim().to_ascii_uppercase();
                        if ext.is_empty() {
                            "VID".to_string()
                        } else {
                            ext
                        }
                    });
                let pill_font = FontId::monospace(9.5);
                let pill_fg = if texture.is_some() {
                    Color32::from_rgb(236, 240, 248)
                } else {
                    p.muted
                };
                let galley = ui.painter().layout_no_wrap(badge_text, pill_font, pill_fg);
                let pill_w =
                    (galley.size().x + 10.0).clamp(28.0, (image_rect.width() - 10.0).max(28.0));
                let pill_rect = Rect::from_min_size(
                    egui::pos2(image_rect.left() + 5.0, image_rect.bottom() - 21.0),
                    Vec2::new(pill_w, 16.0),
                );
                let pill_bg = if texture.is_some() {
                    Color32::from_rgba_unmultiplied(12, 16, 24, 195)
                } else {
                    p.surface_soft
                };
                ui.painter().rect(
                    pill_rect,
                    5,
                    pill_bg,
                    Stroke::new(1.0, p.border),
                    egui::StrokeKind::Inside,
                );
                let text_pos = egui::pos2(
                    pill_rect.center().x - galley.size().x * 0.5,
                    pill_rect.center().y - galley.size().y * 0.5,
                );
                ui.painter()
                    .with_clip_rect(pill_rect.shrink2(Vec2::new(3.0, 0.0)))
                    .galley(text_pos, galley, pill_fg);
            }
        }

        // 左上多选复选框
        let check_rect = Rect::from_min_size(
            image_rect.left_top() + Vec2::new(5.0, 5.0),
            Vec2::splat(18.0),
        );
        check_hovered = response
            .hover_pos()
            .is_some_and(|pos| check_rect.contains(pos));
        if multi_mode || hovered || (in_selection_set && !primary_selected) {
            ui.painter().rect_filled(
                check_rect,
                5,
                if in_selection_set {
                    p.ice
                } else {
                    Color32::from_rgba_unmultiplied(14, 18, 28, 175)
                },
            );
            ui.painter().rect_stroke(
                check_rect,
                5,
                Stroke::new(
                    1.0,
                    if in_selection_set {
                        p.ice
                    } else if check_hovered {
                        Color32::WHITE
                    } else {
                        Color32::from_rgba_unmultiplied(255, 255, 255, 110)
                    },
                ),
                egui::StrokeKind::Inside,
            );
            if in_selection_set {
                // 矢量几何居中对勾，避免字体基线偏移导致歪斜
                let c = check_rect.center();
                let check_stroke = Stroke::new(1.9, Color32::WHITE);
                let p0 = c + Vec2::new(-4.0, 0.2);
                let p1 = c + Vec2::new(-1.1, 3.1);
                let p2 = c + Vec2::new(4.3, -2.9);
                ui.painter().line_segment([p0, p1], check_stroke);
                ui.painter().line_segment([p1, p2], check_stroke);
            }
            if check_hovered {
                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
            }
            check_clicked = check_hovered
                && response.clicked()
                && response
                    .interact_pointer_pos()
                    .is_some_and(|pos| check_rect.contains(pos));
        } else if auto_badge {
            let badge = Rect::from_min_size(
                image_rect.left_top() + Vec2::new(5.0, 5.0),
                Vec2::new(32.0, 16.0),
            );
            ui.painter()
                .rect_filled(badge, 6, Color32::from_rgba_unmultiplied(12, 16, 24, 195));
            ui.painter().text(
                badge.center(),
                Align2::CENTER_CENTER,
                i18n::tr("优选", "Best"),
                FontId::proportional(9.5),
                p.amber,
            );
        }

        // 右下角插件 / 基础自动选片注解小胶囊（例如 "推荐 8.7" / "闭眼" / "疑似糊片"）
        if let Some(ann) = annotation
            && (ann.status.is_some() || !ann.badges.is_empty())
        {
            let tag_color = match ann.status {
                Some(CullStatus::Pick) => p.green,
                Some(CullStatus::Maybe) => p.amber,
                Some(CullStatus::Reject) => p.red,
                None => p.ice,
            };
            let label = if let Some(first) = ann.badges.first() {
                widgets::truncate(first, 6)
            } else if let Some(status) = ann.status {
                status.label().to_string()
            } else {
                String::new()
            };
            if !label.is_empty() {
                let bw = (label.chars().count() as f32 * 9.5 + 14.0)
                    .clamp(32.0, (image_rect.width() - 10.0).max(32.0));
                let tag_rect = Rect::from_min_size(
                    image_rect.right_bottom() + Vec2::new(-bw - 5.0, -20.0),
                    Vec2::new(bw, 16.0),
                );
                ui.painter().rect_filled(
                    tag_rect,
                    6,
                    Color32::from_rgba_unmultiplied(12, 16, 24, 205),
                );
                ui.painter().rect_stroke(
                    tag_rect,
                    6,
                    Stroke::new(0.8, widgets::color_soft(tag_color, 150)),
                    egui::StrokeKind::Inside,
                );
                ui.painter().text(
                    tag_rect.center(),
                    Align2::CENTER_CENTER,
                    label,
                    FontId::proportional(9.0),
                    tag_color,
                );
            }
        }

        // 右上星标按钮
        let star_rect = Rect::from_center_size(
            image_rect.right_top() + Vec2::new(-14.0, 14.0),
            Vec2::splat(22.0),
        );
        star_hovered = response
            .hover_pos()
            .is_some_and(|position| star_rect.contains(position));
        star_label = if favorite {
            if auto_badge {
                i18n::tr("取消自动优选", "Dismiss auto-pick")
            } else {
                i18n::tr("取消星标", "Remove star")
            }
        } else {
            i18n::tr("设为星标", "Star photo")
        };
        if favorite || auto_badge || hovered {
            ui.painter().circle_filled(
                star_rect.center(),
                10.0,
                Color32::from_rgba_unmultiplied(12, 16, 24, 185),
            );
            if star_hovered {
                ui.painter().circle_stroke(
                    star_rect.center(),
                    10.5,
                    Stroke::new(1.0, widgets::color_soft(p.amber, 175)),
                );
                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
            }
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
                    .is_some_and(|position| star_rect.contains(position));
        }

        // 省略号单行文件名，绝不把末尾字母劈成半截
        let text_clip = Rect::from_min_max(
            egui::pos2(rect.left() + 6.0, image_rect.bottom() + 2.0),
            egui::pos2(rect.right() - 6.0, rect.bottom() - 2.0),
        );
        let name_color = if selected { p.text } else { p.muted };
        let mut name_job = egui::text::LayoutJob::simple_singleline(
            entry.name.clone(),
            FontId::proportional(if width >= 140.0 { 11.5 } else { 10.5 }),
            name_color,
        );
        name_job.wrap.max_width = text_clip.width().max(12.0);
        name_job.wrap.max_rows = 1;
        name_job.wrap.break_anywhere = false;
        name_job.wrap.overflow_character = Some('…');
        let name_galley = ui.ctx().fonts_mut(|f| f.layout_job(name_job));
        ui.painter().with_clip_rect(text_clip).galley(
            egui::pos2(
                text_clip.left(),
                text_clip.center().y - name_galley.size().y * 0.5,
            ),
            name_galley,
            name_color,
        );

        ui.painter().rect_stroke(
            rect,
            10,
            Stroke::new(if selected { 1.5 } else { 1.0 }, border_color),
            egui::StrokeKind::Inside,
        );
    }

    let hover = if star_hovered {
        star_label.to_string()
    } else if check_hovered {
        if in_selection_set {
            if multi_mode {
                i18n::tr("从多选中取消", "Remove from selection").to_string()
            } else {
                i18n::tr(
                    "当前选中项（点击其他照片复选框可多选）",
                    "Selected (click other checkboxes to multi-select)",
                )
                .to_string()
            }
        } else {
            i18n::tr("加入多选（Ctrl+点击）", "Add to selection (Ctrl+Click)").to_string()
        }
    } else {
        match &entry.read_error {
            Some(error) => format!(
                "{}\n{}{}",
                entry.name,
                i18n::tr("无法读取：", "Read error: "),
                friendly_media_error(error)
            ),
            None => {
                let mut parts = vec![entry.name.clone(), entry.size_label()];
                if let Some(res) = entry.resolution_label() {
                    parts.push(res);
                }
                parts.join(" · ")
            }
        }
    };

    TileOutcome {
        response: response.hover_tip(hover),
        star_clicked,
        check_clicked,
    }
}
