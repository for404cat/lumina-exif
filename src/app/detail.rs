use eframe::egui::{
    self, Align, Align2, Button, Color32, ComboBox, FontId, Frame, Label, Layout, Margin, Rect,
    RichText, ScrollArea, Sense, Stroke, TextEdit, Ui, Vec2,
};

use crate::annotations::CullStatus;
use crate::exif_io;
use crate::i18n;
use crate::map_picker::{self, MapPickerTarget};
use crate::model::{
    CAMERA_BRANDS, MediaEntry, MediaKind, format_bytes, format_friendly_local,
    is_writable_extension, known_camera_brand, trim_float,
};
use crate::platform;
use crate::widgets;

use super::helpers::{
    HoverTipExt, build_info_text, collapsed_summary, datetime_field, field_label,
    friendly_media_error, info_row, is_raw_label, labeled_field, orientation_label,
    orientation_options, show_details_pending, show_summary_line, show_video_placeholder,
    tab_button, tab_button_enabled, unit_field, warning_card,
};
use super::tab::{DeleteRequest, DetailTab, FolderTab, LightboxState};
use super::{ExifStudioApp, PendingBatchExif, ToastKind};

impl ExifStudioApp {
    pub(super) fn show_detail_header(
        &mut self,
        ui: &mut Ui,
        tab: &mut FolderTab,
        entry: &MediaEntry,
    ) {
        let p = widgets::palette(ui);
        let mut reveal = false;
        let mut reload = false;
        let mut play_video = false;
        let mut open_lightbox = false;
        ui.horizontal(|ui| {
            let color = match entry.kind {
                MediaKind::Image => p.ice,
                MediaKind::Video => p.amber,
            };
            widgets::pill(ui, entry.kind.label(), color);
            widgets::pill(ui, &entry.format_label(), p.coffee);
            if tab.scanning {
                widgets::pill(ui, i18n::tr("扫描中", "Scanning"), p.teal);
            }
            ui.add_space(4.0);
            ui.add(
                Label::new(RichText::new(&entry.name).size(18.5).strong().color(p.text)).truncate(),
            )
            .hover_tip(&entry.name);
        });
        let path = entry.path.display().to_string();
        widgets::split_row(
            ui,
            28.0,
            |ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                if entry.kind == MediaKind::Video {
                    if widgets::btn_amber(ui, i18n::tr("播放", "Play"))
                        .hover_tip(i18n::tr(
                            "在系统默认播放器中打开",
                            "Open in system default player",
                        ))
                        .clicked()
                    {
                        play_video = true;
                    }
                } else if widgets::btn_secondary(ui, i18n::tr("大图预览", "Lightbox"))
                    .hover_tip(i18n::tr(
                        "全屏灯箱预览，支持缩放与拖拽 (Space)",
                        "Open full-screen Lightbox with zoom & pan (Space)",
                    ))
                    .clicked()
                {
                    open_lightbox = true;
                }
                if widgets::btn_ghost(ui, i18n::tr("重新读取", "Reload")).clicked() {
                    reload = true;
                }
                if widgets::btn_ghost(ui, i18n::tr("打开位置", "Show in Folder"))
                    .hover_tip(i18n::tr("在系统文件管理器中定位", "Reveal in file manager"))
                    .clicked()
                {
                    reveal = true;
                }
            },
            |ui| {
                ui.add(Label::new(RichText::new(&path).size(10.5).color(p.coffee)).truncate())
                    .hover_tip(path);
            },
        );
        if let Some(ann) = self.annotations.get(&entry.path) {
            ui.add_space(4.0);
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = Vec2::new(6.0, 4.0);
                if let Some(status) = ann.status {
                    let col = match status {
                        CullStatus::Pick => p.green,
                        CullStatus::Maybe => p.amber,
                        CullStatus::Reject => p.red,
                    };
                    widgets::pill(ui, status.label(), col);
                }
                if let Some(score) = ann.score {
                    widgets::pill(ui, &format!("★ {score:.1}"), p.ice);
                }
                for badge in &ann.badges {
                    widgets::pill(ui, badge, p.coffee);
                }
                let tip = match &ann.note {
                    Some(n) => format!("{} · {n}", ann.source),
                    None => ann.source.clone(),
                };
                ui.label(RichText::new(&ann.source).size(10.0).color(p.coffee))
                    .hover_tip(tip);
            });
        }
        if let Some(error) = &entry.read_error {
            ui.add_space(5.0);
            ui.add(
                Label::new(
                    RichText::new(format!(
                        "{}{}",
                        i18n::tr("无法读取照片元数据：", "Failed to read metadata: "),
                        friendly_media_error(error)
                    ))
                    .size(11.0)
                    .color(p.red),
                )
                .wrap(),
            )
            .on_hover_text(error);
        }
        if reveal {
            platform::reveal_in_file_manager(&entry.path);
        }
        if play_video {
            if self.settings.confirm_external_video {
                self.pending_open_video = Some(entry.path.clone());
            } else {
                platform::open_file(&entry.path);
                self.set_toast(
                    ToastKind::Success,
                    i18n::tr("已交给系统播放器打开", "Opened in system player"),
                );
            }
        }
        if open_lightbox {
            tab.lightbox = Some(LightboxState::default());
        }
        if reload {
            self.reload_selected(tab);
        }
    }

    pub(super) fn show_preview(&mut self, ui: &mut Ui, tab: &mut FolderTab, entry: &MediaEntry) {
        let p = widgets::palette(ui);
        let mut retry = false;
        let mut play_video = false;
        let mut open_lightbox = false;
        Frame::new()
            .fill(p.media_well)
            .stroke(Stroke::new(1.0, p.border))
            .corner_radius(13)
            .inner_margin(Margin::same(8))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                if entry.kind == MediaKind::Video {
                    let error = self.preview.error.as_deref();
                    if show_video_placeholder(
                        ui,
                        entry,
                        self.preview.texture.as_ref(),
                        self.preview.loading,
                        error,
                    ) {
                        play_video = true;
                    }
                    return;
                }
                if let Some(texture) = &self.preview.texture {
                    let available = ui.available_width();
                    let texture_size = texture.size_vec2();
                    let max_height = 380.0;
                    let scale = (available / texture_size.x.max(1.0))
                        .min(max_height / texture_size.y.max(1.0))
                        .clamp(0.01, 1.5);
                    let size = texture_size * scale;
                    let height = (size.y + 12.0).clamp(150.0, max_height + 12.0);
                    let (rect, response) =
                        ui.allocate_exact_size(Vec2::new(available, height), Sense::click());
                    let image_rect = Rect::from_center_size(rect.center(), size);
                    widgets::paint_rounded_image(ui.painter(), image_rect, texture.id(), 6);
                    ui.painter().rect_stroke(
                        image_rect,
                        6,
                        Stroke::new(1.0, p.border),
                        egui::StrokeKind::Outside,
                    );
                    if response.hovered() {
                        ui.ctx().set_cursor_icon(egui::CursorIcon::ZoomIn);
                        let hint_rect = Rect::from_min_size(
                            rect.right_bottom() - Vec2::new(142.0, 26.0),
                            Vec2::new(134.0, 22.0),
                        );
                        let (hint_bg, hint_fg) = if p.dark {
                            (
                                Color32::from_rgba_unmultiplied(12, 16, 24, 204),
                                Color32::from_rgb(236, 240, 248),
                            )
                        } else {
                            (Color32::from_rgba_unmultiplied(255, 255, 255, 232), p.text)
                        };
                        ui.painter().rect_filled(hint_rect, 6, hint_bg);
                        ui.painter().rect_stroke(
                            hint_rect,
                            6,
                            Stroke::new(0.8, p.border),
                            egui::StrokeKind::Inside,
                        );
                        ui.painter().text(
                            hint_rect.center(),
                            Align2::CENTER_CENTER,
                            i18n::tr("点击 / Space 大图缩放", "Click / Space for Lightbox"),
                            FontId::proportional(10.0),
                            hint_fg,
                        );
                    }
                    if response.clicked() && !self.modal_open() {
                        open_lightbox = true;
                    }
                } else if let Some(error) = &self.preview.error {
                    let (rect, preview_response) = ui.allocate_exact_size(
                        Vec2::new(ui.available_width(), 160.0),
                        Sense::hover(),
                    );
                    preview_response.on_hover_text(error);
                    ui.painter().text(
                        rect.center() - Vec2::new(0.0, 16.0),
                        Align2::CENTER_CENTER,
                        i18n::tr("无法生成预览", "Preview Unavailable"),
                        FontId::proportional(15.0),
                        p.text,
                    );
                    ui.painter().text(
                        rect.center() + Vec2::new(0.0, 8.0),
                        Align2::CENTER_CENTER,
                        widgets::truncate(&friendly_media_error(error), 68),
                        FontId::proportional(11.5),
                        p.muted,
                    );
                    let button_rect = Rect::from_center_size(
                        rect.center() + Vec2::new(0.0, 42.0),
                        Vec2::new(76.0, widgets::BTN_HEIGHT),
                    );
                    if ui
                        .put(
                            button_rect,
                            widgets::button_secondary_widget(ui, i18n::tr("重试", "Retry")),
                        )
                        .clicked()
                    {
                        retry = true;
                    }
                } else {
                    ui.allocate_ui_with_layout(
                        Vec2::new(ui.available_width(), 190.0),
                        Layout::top_down(Align::Center),
                        |ui| {
                            ui.add_space(60.0);
                            widgets::spinner(ui, 22.0);
                            ui.add_space(8.0);
                            ui.label(
                                RichText::new(i18n::tr("正在生成预览…", "Generating preview…"))
                                    .size(12.0)
                                    .color(p.muted),
                            );
                        },
                    );
                }
            });
        if retry {
            self.request_preview(entry);
        }
        if play_video {
            if self.settings.confirm_external_video {
                self.pending_open_video = Some(entry.path.clone());
            } else {
                platform::open_file(&entry.path);
                self.set_toast(
                    ToastKind::Success,
                    i18n::tr("已交给系统播放器打开", "Opened in system player"),
                );
            }
        }
        if open_lightbox {
            tab.lightbox = Some(LightboxState::default());
        }
    }

    pub(super) fn show_detail_tabs(
        &mut self,
        ui: &mut Ui,
        tab: &mut FolderTab,
        entry: &MediaEntry,
    ) {
        let p = widgets::palette(ui);
        let writable = tab
            .details
            .as_ref()
            .map(|details| details.is_writable)
            .unwrap_or(false);
        let dirty = tab.edit_is_dirty();
        let mut next_tab = tab.detail_tab;
        ui.horizontal(|ui| {
            if tab_button(
                ui,
                i18n::tr("完整信息", "Metadata"),
                tab.detail_tab == DetailTab::Info,
            )
            .clicked()
            {
                next_tab = DetailTab::Info;
            }
            if entry.kind == MediaKind::Image {
                let response = tab_button_enabled(
                    ui,
                    i18n::tr("编辑 EXIF", "Edit EXIF"),
                    tab.detail_tab == DetailTab::Edit,
                    writable,
                );
                if response.clicked() {
                    next_tab = DetailTab::Edit;
                }
                if !writable {
                    response.on_disabled_hover_text(i18n::tr(
                        "该格式不支持写入 EXIF",
                        "EXIF writing is not supported for this format",
                    ));
                }
            }
            if dirty {
                ui.add_space(6.0);
                widgets::pill(ui, i18n::tr("有未保存修改", "Unsaved"), p.amber);
            }
            if entry.kind == MediaKind::Image {
                ui.add_space(8.0);
                if widgets::btn_tinted(ui, i18n::tr("个性水印 / 画框", "Frames & Marks"), p.amber)
                    .hover_tip(i18n::tr(
                        "进入个性水印/画框工作台，生成带品牌徽章的参数画框或 v2 隐写水印",
                        "Open Frames & Marks studio for EXIF frames and invisible watermarks",
                    ))
                    .clicked()
                {
                    tab.view = super::tab::ViewTab::Studio;
                }
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if entry.kind == MediaKind::Video {
                    ui.label(
                        RichText::new(i18n::tr(
                            "视频容器元数据为只读",
                            "Video container metadata is read-only",
                        ))
                        .size(11.0)
                        .color(p.coffee),
                    );
                }
            });
        });
        tab.detail_tab = next_tab;
        ui.add_space(6.0);
        widgets::divider(ui);
    }

    pub(super) fn show_info_tab(&mut self, ui: &mut Ui, tab: &mut FolderTab, entry: &MediaEntry) {
        let p = widgets::palette(ui);
        if tab.details.is_none() {
            show_details_pending(ui, tab.details_request.is_some());
            return;
        }
        let show_raw = self.settings.show_raw_tags;
        let mut copy = false;
        let mut copy_gps = false;
        let mut extract_template = false;
        widgets::split_row(
            ui,
            26.0,
            |ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                if widgets::btn_ghost(ui, i18n::tr("复制全部", "Copy All")).clicked() {
                    copy = true;
                }
                if entry.kind == MediaKind::Image
                    && is_writable_extension(&entry.ext)
                    && widgets::btn_tinted(
                        ui,
                        i18n::tr("提取为批量模板", "Use as Batch Template"),
                        p.ice,
                    )
                    .hover_tip(i18n::tr(
                        "把当前照片的相机、镜头、焦段、GPS 与署名装填到批量工作台，方便同步给其他照片",
                        "Load this photo's camera, lens, focal length, GPS, and credits into the batch workbench",
                    ))
                    .clicked()
                {
                    extract_template = true;
                }
            },
            |ui| {
                ui.add(
                    Label::new(
                        RichText::new(i18n::tr("文件信息", "File Info"))
                            .size(14.5)
                            .strong()
                            .color(p.text),
                    )
                    .truncate(),
                );
            },
        );
        ui.add_space(6.0);
        widgets::card(ui, |ui| {
            info_row(ui, i18n::tr("文件名", "Filename"), &entry.name);
            info_row(
                ui,
                i18n::tr("类型", "Type"),
                &format!("{} · {}", entry.kind.label(), entry.format_label()),
            );
            info_row(ui, i18n::tr("大小", "Size"), &entry.size_label());
            if let Some(modified) = entry.modified {
                info_row(
                    ui,
                    i18n::tr("修改时间", "Modified"),
                    &format_friendly_local(&modified),
                );
            }
            if let Some(resolution) = entry.resolution_label() {
                info_row(ui, i18n::tr("尺寸", "Dimensions"), &resolution);
            }
            match entry.kind {
                MediaKind::Image => {
                    let has_exif = entry
                        .image
                        .as_ref()
                        .map(|info| info.has_exif)
                        .unwrap_or(false);
                    info_row(
                        ui,
                        "EXIF",
                        if has_exif {
                            i18n::tr("有", "Present")
                        } else {
                            i18n::tr("无", "None")
                        },
                    );
                    if let Some(gps) = entry.image.as_ref().and_then(|info| info.gps) {
                        info_row(ui, "GPS", &format!("{:.6}, {:.6}", gps.0, gps.1));
                    }
                }
                MediaKind::Video => {
                    if let Some(info) = &entry.video
                        && let Some(gps) = info.gps
                    {
                        info_row(ui, "GPS", &format!("{:.6}, {:.6}", gps.0, gps.1));
                    }
                    info_row(
                        ui,
                        i18n::tr("元数据", "Metadata"),
                        i18n::tr("容器标签 · 只读", "Container tags · Read-only"),
                    );
                }
            }
        });

        let entry_gps = match entry.kind {
            MediaKind::Image => entry.image.as_ref().and_then(|info| info.gps),
            MediaKind::Video => entry.video.as_ref().and_then(|info| info.gps),
        }
        .filter(|(lat, lon)| {
            lat.is_finite()
                && lon.is_finite()
                && (-90.0..=90.0).contains(lat)
                && (-180.0..=180.0).contains(lon)
        });
        let mut info_map = std::mem::take(&mut tab.info_map);
        info_map.sync_external_coord(entry_gps, self.settings.theme);
        let mut map_rendered = false;

        let Some(details) = tab.details.as_ref() else {
            tab.info_map = info_map;
            return;
        };
        if let Some(error) = &details.exif_error {
            ui.add_space(10.0);
            warning_card(
                ui,
                i18n::tr("照片读取提示", "Read Notice"),
                &friendly_media_error(error),
            );
        }
        if let Some(error) = &details.write_error {
            ui.add_space(10.0);
            warning_card(
                ui,
                i18n::tr("EXIF 写入不可用", "EXIF Write Unavailable"),
                error,
            );
        }

        let has_location_group = details.groups.iter().any(|g| g.name == "位置信息");
        if details.groups.is_empty() && entry_gps.is_none() {
            ui.add_space(10.0);
            widgets::card(ui, |ui| {
                widgets::empty_hint(
                    ui,
                    i18n::tr(
                        "这个文件没有可读取的 EXIF 信息",
                        "No readable EXIF metadata found in this file",
                    ),
                );
            });
        } else {
            for group in &details.groups {
                let visible_count = group
                    .fields
                    .iter()
                    .filter(|field| show_raw || !is_raw_label(&field.label))
                    .count();
                if visible_count == 0 {
                    continue;
                }
                ui.add_space(10.0);
                let collapsed = self.collapsed.contains(&group.name);
                let mut toggle = false;
                widgets::card(ui, |ui| {
                    let count_text = if i18n::is_en() {
                        format!("{visible_count} tags")
                    } else {
                        format!("{visible_count} 项")
                    };
                    if widgets::collapsible_header(
                        ui,
                        i18n::translate_exif_group(&group.name),
                        &count_text,
                        collapsed,
                    ) {
                        toggle = true;
                    }
                    if collapsed {
                        let summary = collapsed_summary(&group.name, entry, group);
                        show_summary_line(ui, &summary);
                    } else {
                        let mut shown = 0usize;
                        for field in &group.fields {
                            if !show_raw && is_raw_label(&field.label) {
                                continue;
                            }
                            if shown > 0 {
                                ui.add_space(1.5);
                            }
                            info_row(
                                ui,
                                i18n::translate_exif_label(&field.label),
                                &i18n::translate_datetime_display(&field.value),
                            );
                            shown += 1;
                        }
                        if group.name == "位置信息" && entry_gps.is_some() {
                            ui.add_space(8.0);
                            widgets::split_row(
                                ui,
                                24.0,
                                |ui| {
                                    if widgets::btn_ghost(ui, i18n::tr("复制坐标", "Copy Coords"))
                                        .clicked()
                                    {
                                        copy_gps = true;
                                    }
                                },
                                |ui| {
                                    ui.label(
                                        RichText::new(i18n::tr("地图预览", "Map Preview"))
                                            .size(11.5)
                                            .color(p.coffee),
                                    );
                                },
                            );
                            ui.add_space(4.0);
                            map_picker::render_readonly_map(
                                ui,
                                &mut self.map_service,
                                &mut info_map,
                                210.0,
                            );
                            map_rendered = true;
                        }
                    }
                });
                if toggle {
                    if collapsed {
                        self.collapsed.remove(&group.name);
                    } else {
                        self.collapsed.insert(group.name.clone());
                    }
                }
            }

            if let Some((lat, lon)) = entry_gps
                && !has_location_group
            {
                ui.add_space(10.0);
                let group_name = "位置信息";
                let collapsed = self.collapsed.contains(group_name);
                let mut toggle = false;
                widgets::card(ui, |ui| {
                    let count_text = if i18n::is_en() { "2 tags" } else { "2 项" };
                    if widgets::collapsible_header(
                        ui,
                        i18n::translate_exif_group(group_name),
                        count_text,
                        collapsed,
                    ) {
                        toggle = true;
                    }
                    let lat_str = format!("{lat:.6}");
                    let lon_str = format!("{lon:.6}");
                    if collapsed {
                        let summary = vec![
                            (i18n::tr("纬度", "Latitude").to_string(), lat_str),
                            (i18n::tr("经度", "Longitude").to_string(), lon_str),
                        ];
                        show_summary_line(ui, &summary);
                    } else {
                        info_row(ui, i18n::tr("纬度", "Latitude"), &lat_str);
                        ui.add_space(1.5);
                        info_row(ui, i18n::tr("经度", "Longitude"), &lon_str);
                        ui.add_space(8.0);
                        widgets::split_row(
                            ui,
                            24.0,
                            |ui| {
                                if widgets::btn_ghost(ui, i18n::tr("复制坐标", "Copy Coords"))
                                    .clicked()
                                {
                                    copy_gps = true;
                                }
                            },
                            |ui| {
                                ui.label(
                                    RichText::new(i18n::tr("地图预览", "Map Preview"))
                                        .size(11.5)
                                        .color(p.coffee),
                                );
                            },
                        );
                        ui.add_space(4.0);
                        map_picker::render_readonly_map(
                            ui,
                            &mut self.map_service,
                            &mut info_map,
                            210.0,
                        );
                        map_rendered = true;
                    }
                });
                if toggle {
                    if collapsed {
                        self.collapsed.remove(group_name);
                    } else {
                        self.collapsed.insert(group_name.to_string());
                    }
                }
            }
        }

        if copy {
            let text = build_info_text(entry, &details.groups, show_raw);
            ui.ctx().copy_text(text);
            self.set_toast(
                ToastKind::Success,
                i18n::tr("已复制全部元数据", "Metadata copied to clipboard"),
            );
        }
        if !map_rendered {
            info_map.wheel_armed = false;
            info_map.hover_entered_at = None;
        }
        tab.info_map = info_map;
        if copy_gps && let Some((lat, lon)) = entry_gps {
            ui.ctx().copy_text(format!("{lat:.6}, {lon:.6}"));
            self.set_toast(
                ToastKind::Success,
                i18n::tr("已复制 GPS 坐标", "GPS coordinates copied"),
            );
        }
        if extract_template {
            match exif_io::read_editable(&entry.path) {
                Ok(fields) => {
                    let count = tab.batch_draft.load_template_from(&fields);
                    if count > 0 {
                        self.set_toast(
                            ToastKind::Success,
                            if i18n::is_en() {
                                format!(
                                    "Loaded {count} fields from {} into batch template (multi-select to apply)",
                                    entry.name
                                )
                            } else {
                                format!(
                                    "已从 {} 提取 {count} 项参数到批量草稿（多选后可直接套用）",
                                    entry.name
                                )
                            },
                        );
                    } else {
                        self.set_toast(
                            ToastKind::Info,
                            i18n::tr(
                                "该照片没有可提取的器材/GPS/署名字段",
                                "No camera, GPS, or credit fields found to extract",
                            ),
                        );
                    }
                }
                Err(err) => self.set_toast(ToastKind::Error, err),
            }
        }
    }

    pub(super) fn show_edit_tab(&mut self, ui: &mut Ui, tab: &mut FolderTab, _entry: &MediaEntry) {
        let p = widgets::palette(ui);
        let Some(details) = tab.details.as_ref() else {
            show_details_pending(ui, tab.details_request.is_some());
            return;
        };
        if !details.is_writable {
            widgets::card(ui, |ui| {
                ui.label(
                    RichText::new(i18n::tr(
                        "该格式不支持写入 EXIF",
                        "EXIF writing is not supported for this format",
                    ))
                    .size(14.0)
                    .strong()
                    .color(p.text),
                );
                ui.add_space(4.0);
                ui.label(
                    RichText::new(i18n::tr(
                        "支持写入的格式：JPEG、PNG、TIFF、WebP、HEIF、AVIF、JXL。",
                        "Writable formats: JPEG, PNG, TIFF, WebP, HEIF, AVIF, JXL.",
                    ))
                    .size(12.0)
                    .color(p.muted),
                );
            });
            return;
        }
        let Some(original) = details.original.clone() else {
            let error = details.write_error.clone().unwrap_or_else(|| {
                i18n::tr(
                    "无法读取可编辑的 EXIF 字段",
                    "Unable to load editable EXIF fields",
                )
                .to_string()
            });
            warning_card(
                ui,
                i18n::tr("EXIF 写入不可用", "EXIF Write Unavailable"),
                &error,
            );
            return;
        };
        let mut editable = details.editable.clone().unwrap_or_else(|| original.clone());
        let last_saved = details.last_saved.clone();
        let mut backup = self.settings.backup;
        let mut save_clicked = false;
        let mut reset_clicked = false;
        let mut insert_now = false;
        let matched_brand = known_camera_brand(&editable.make);
        let mut brand_custom =
            details.brand_custom || (!editable.make.trim().is_empty() && matched_brand.is_none());
        let dirty = editable != original;

        widgets::card(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new(i18n::tr("编辑 EXIF", "Edit EXIF"))
                        .size(14.5)
                        .strong()
                        .color(p.text),
                );
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui
                        .add_enabled(
                            dirty,
                            Button::new(
                                RichText::new(i18n::tr("保存修改", "Save Changes"))
                                    .size(12.5)
                                    .color(p.on_accent),
                            )
                            .fill(p.ice)
                            .stroke(Stroke::NONE),
                        )
                        .hover_tip(i18n::tr(
                            "把当前修改写入文件 (Ctrl+S)",
                            "Write changes to disk (Ctrl+S)",
                        ))
                        .clicked()
                    {
                        save_clicked = true;
                    }
                    if ui
                        .add_enabled(
                            dirty,
                            Button::new(
                                RichText::new(i18n::tr("撤销修改", "Revert")).size(12.0),
                            )
                            .fill(p.surface_soft),
                        )
                        .clicked()
                    {
                        reset_clicked = true;
                    }
                    if ui
                        .add(
                            Button::new(
                                RichText::new(i18n::tr("一键脱敏", "Scrub Privacy"))
                                    .size(11.5)
                                    .color(p.teal),
                            )
                            .fill(widgets::color_soft(p.teal, 20)),
                        )
                        .hover_tip(i18n::tr(
                            "清空 GPS 坐标、作者、版权与处理软件（保留拍摄时间与曝光参数）",
                            "Clear GPS, artist, copyright, software, and comments (keeps capture time & exposure)",
                        ))
                        .clicked()
                    {
                        editable.gps_latitude.clear();
                        editable.gps_longitude.clear();
                        editable.gps_altitude.clear();
                        editable.artist.clear();
                        editable.copyright.clear();
                        editable.software.clear();
                        editable.user_comment.clear();
                    }
                });
            });
            ui.add_space(5.0);
            ui.horizontal(|ui| {
                ui.checkbox(
                    &mut backup,
                    RichText::new(i18n::tr(
                        "写入前创建 .bak 备份",
                        "Create .bak backup before writing",
                    ))
                    .size(11.5),
                );
                ui.add_space(8.0);
                if dirty {
                    ui.label(
                        RichText::new(i18n::tr("有未保存的修改", "Unsaved changes"))
                            .size(11.0)
                            .color(p.amber),
                    );
                } else if let Some(message) = &last_saved {
                    ui.label(RichText::new(message).size(11.0).color(p.green));
                }
            });
        });

        ui.add_space(10.0);
        widgets::card(ui, |ui| {
            widgets::section_header(
                ui,
                i18n::tr("描述与署名", "Description & Credits"),
                i18n::tr("留空表示不写入或清除该项", "Leave blank to omit or clear"),
            );
            labeled_field(
                ui,
                i18n::tr("图像描述", "Description"),
                true,
                i18n::tr("例如：傍晚的城市天际线", "e.g. City skyline at dusk"),
                &mut editable.description,
            );
            ui.columns(2, |columns| {
                labeled_field(
                    &mut columns[0],
                    i18n::tr("作者", "Artist"),
                    true,
                    i18n::tr("摄影师姓名", "Photographer name"),
                    &mut editable.artist,
                );
                labeled_field(
                    &mut columns[1],
                    i18n::tr("版权", "Copyright"),
                    true,
                    i18n::tr("例如 © 2026 for404cat", "e.g. © 2026 Author"),
                    &mut editable.copyright,
                );
                labeled_field(
                    &mut columns[0],
                    i18n::tr("处理软件", "Software"),
                    true,
                    i18n::tr("例如 Adobe Lightroom", "e.g. Adobe Lightroom"),
                    &mut editable.software,
                );
            });
        });

        ui.add_space(10.0);
        widgets::card(ui, |ui| {
            widgets::section_header(ui, i18n::tr("设备与镜头", "Camera & Lens"), "");
            ui.columns(2, |columns| {
                let brand = &mut columns[0];
                field_label(brand, i18n::tr("相机品牌", "Camera Make"), false);
                let selected_brand = if editable.make.trim().is_empty() {
                    "未设置"
                } else if brand_custom {
                    "其他"
                } else {
                    matched_brand.unwrap_or("其他")
                };
                let selected_brand_disp = if selected_brand == "未设置" {
                    i18n::tr("未设置", "Not set")
                } else {
                    i18n::translate_brand(selected_brand)
                };
                ComboBox::from_id_salt(("camera-brand", tab.id))
                    .selected_text(selected_brand_disp)
                    .width(brand.available_width())
                    .show_ui(brand, |ui| {
                        if ui
                            .selectable_label(
                                selected_brand == "未设置",
                                i18n::tr("未设置", "Not set"),
                            )
                            .clicked()
                            && !editable.make.trim().is_empty()
                        {
                            editable.make.clear();
                            brand_custom = false;
                        }
                        for candidate in CAMERA_BRANDS {
                            if ui
                                .selectable_label(
                                    selected_brand == candidate,
                                    i18n::translate_brand(candidate),
                                )
                                .clicked()
                                && selected_brand != candidate
                            {
                                if candidate == "其他" {
                                    brand_custom = true;
                                } else {
                                    editable.make = candidate.to_string();
                                    brand_custom = false;
                                }
                            }
                        }
                    });
                if brand_custom {
                    brand.add_space(4.0);
                    labeled_field(
                        brand,
                        i18n::tr("自定义品牌", "Custom Make"),
                        false,
                        i18n::tr("输入相机品牌", "Enter camera make"),
                        &mut editable.make,
                    );
                }
                labeled_field(
                    &mut columns[1],
                    i18n::tr("相机型号", "Camera Model"),
                    true,
                    i18n::tr("例如 ILCE-7M4、EOS R5", "e.g. ILCE-7M4, EOS R5"),
                    &mut editable.model,
                );
                labeled_field(
                    &mut columns[0],
                    i18n::tr("镜头品牌", "Lens Make"),
                    true,
                    i18n::tr("例如 SONY、SIGMA", "e.g. SONY, SIGMA"),
                    &mut editable.lens_make,
                );
                labeled_field(
                    &mut columns[1],
                    i18n::tr("镜头型号", "Lens Model"),
                    true,
                    i18n::tr("例如 FE 24-70mm F2.8 GM II", "e.g. FE 24-70mm F2.8 GM II"),
                    &mut editable.lens_model,
                );
            });
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new(i18n::tr("方向", "Orientation"))
                        .size(11.5)
                        .color(p.muted),
                );
                ComboBox::from_id_salt("orientation")
                    .selected_text(orientation_label(editable.orientation))
                    .width(172.0)
                    .show_ui(ui, |ui| {
                        for (value, label) in orientation_options() {
                            ui.selectable_value(&mut editable.orientation, value, label);
                        }
                    });
            });
        });

        ui.add_space(10.0);
        widgets::card(ui, |ui| {
            widgets::section_header(
                ui,
                i18n::tr("拍摄参数", "Exposure Settings"),
                i18n::tr(
                    "自动转换为 EXIF 有理数",
                    "Encoded as EXIF rationals automatically",
                ),
            );
            ui.columns(3, |columns| {
                unit_field(&mut columns[0], "ISO", None, None, "100", &mut editable.iso);
                unit_field(
                    &mut columns[1],
                    i18n::tr("光圈", "Aperture"),
                    Some("f /"),
                    None,
                    "2.8",
                    &mut editable.f_number,
                );
                unit_field(
                    &mut columns[2],
                    i18n::tr("快门", "Shutter"),
                    None,
                    Some("s"),
                    "1/125",
                    &mut editable.exposure_time,
                );
                unit_field(
                    &mut columns[0],
                    i18n::tr("焦距", "Focal Length"),
                    None,
                    Some("mm"),
                    "35",
                    &mut editable.focal_length,
                );
                unit_field(
                    &mut columns[1],
                    i18n::tr("35mm 等效", "35mm Equiv"),
                    None,
                    Some("mm"),
                    "52",
                    &mut editable.focal_length_35mm,
                );
            });
        });

        ui.add_space(10.0);
        widgets::card(ui, |ui| {
            widgets::section_header(ui, i18n::tr("时间信息", "Timestamp"), "");
            datetime_field(ui, &mut editable.date_time_original);
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new(i18n::tr("时区偏移", "UTC Offset"))
                        .size(11.5)
                        .color(p.muted),
                );
                ui.add(
                    TextEdit::singleline(&mut editable.offset_time_original)
                        .hint_text("+08:00")
                        .desired_width(96.0),
                );
                if widgets::btn_ghost(ui, i18n::tr("当前时间", "Set Now")).clicked() {
                    insert_now = true;
                }
                if !editable.date_time_original.trim().is_empty()
                    && widgets::btn_ghost(ui, i18n::tr("清除", "Clear")).clicked()
                {
                    editable.date_time_original.clear();
                }
            });
        });

        ui.add_space(10.0);
        let mut open_single_map = false;
        widgets::card(ui, |ui| {
            widgets::section_header(
                ui,
                i18n::tr("GPS 位置", "GPS Location"),
                i18n::tr(
                    "十进制度 · 支持下方开源在线地图直接点选或展开大地图搜索",
                    "Decimal degrees · Click map below to drop a pin or expand for place search",
                ),
            );
            ui.columns(3, |columns| {
                labeled_field(
                    &mut columns[0],
                    i18n::tr("纬度", "Latitude"),
                    true,
                    "31.2304",
                    &mut editable.gps_latitude,
                );
                labeled_field(
                    &mut columns[1],
                    i18n::tr("经度", "Longitude"),
                    true,
                    "121.4737",
                    &mut editable.gps_longitude,
                );
                labeled_field(
                    &mut columns[2],
                    i18n::tr("海拔 (m)", "Altitude (m)"),
                    true,
                    "12.5",
                    &mut editable.gps_altitude,
                );
            });
            let latitude = editable.gps_latitude.trim().parse::<f64>().ok();
            let longitude = editable.gps_longitude.trim().parse::<f64>().ok();
            let valid_coord = match (latitude, longitude) {
                (Some(lat), Some(lon))
                    if (-90.0..=90.0).contains(&lat) && (-180.0..=180.0).contains(&lon) =>
                {
                    Some((lat, lon))
                }
                _ => None,
            };
            let invalid = latitude.is_some_and(|v| !(-90.0..=90.0).contains(&v))
                || longitude.is_some_and(|v| !(-180.0..=180.0).contains(&v));
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                if invalid {
                    ui.label(
                        RichText::new(i18n::tr(
                            "纬度需在 -90…90，经度需在 -180…180。",
                            "Latitude must be in -90…90, longitude in -180…180.",
                        ))
                        .size(11.0)
                        .color(p.red),
                    );
                } else {
                    ui.label(
                        RichText::new(i18n::tr(
                            "北纬/东经为正，南纬/西经为负；单击地图即可落点。",
                            "N/E positive, S/W negative · Click map to place marker.",
                        ))
                        .size(11.0)
                        .color(p.coffee),
                    );
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    if (!editable.gps_latitude.trim().is_empty()
                        || !editable.gps_longitude.trim().is_empty()
                        || !editable.gps_altitude.trim().is_empty())
                        && widgets::btn_ghost(ui, i18n::tr("清除位置", "Clear GPS")).clicked()
                    {
                        editable.gps_latitude.clear();
                        editable.gps_longitude.clear();
                        editable.gps_altitude.clear();
                    }
                    if widgets::btn_tinted(ui, i18n::tr("大地图选点", "Open Map Picker"), p.ice)
                        .hover_tip(i18n::tr(
                            "展开全屏在线地图，支持地名搜索与街道级精准选点",
                            "Open full-screen map with place search and street-level picking",
                        ))
                        .clicked()
                    {
                        open_single_map = true;
                    }
                });
            });
            ui.add_space(8.0);
            tab.edit_map
                .sync_external_coord(valid_coord, self.settings.theme);
            let outcome = map_picker::render_map_canvas(
                ui,
                &mut self.map_service,
                &mut tab.edit_map,
                220.0,
                true,
            );
            if let Some((lat, lon)) = outcome.picked {
                editable.gps_latitude = trim_float(lat, 6);
                editable.gps_longitude = trim_float(lon, 6);
            }
            if outcome.open_fullscreen {
                open_single_map = true;
            }
        });
        if open_single_map {
            self.open_map_picker(
                MapPickerTarget::SingleEdit { tab_id: tab.id },
                tab.edit_map.clone(),
            );
        }

        ui.add_space(10.0);
        widgets::card(ui, |ui| {
            widgets::section_header(ui, i18n::tr("用户备注", "User Comment"), "UserComment");
            ui.add(
                TextEdit::multiline(&mut editable.user_comment)
                    .hint_text(i18n::tr("输入备注信息…", "Enter comment…"))
                    .desired_rows(3)
                    .desired_width(f32::INFINITY),
            );
        });

        if insert_now {
            let now = chrono::Local::now();
            editable.date_time_original = now.format("%Y:%m:%d %H:%M:%S").to_string();
            editable.offset_time_original = now.format("%:z").to_string();
        }
        if backup != self.settings.backup {
            self.settings.backup = backup;
            self.settings_draft.backup = backup;
            self.save_settings();
        }
        if save_clicked {
            if let Some(details) = tab.details.as_mut() {
                details.editable = Some(editable);
            }
            self.save_selected(tab);
            return;
        }
        if reset_clicked {
            if let Some(details) = tab.details.as_mut() {
                details.editable = details.original.clone();
                details.write_error = None;
                details.brand_custom = details.original.as_ref().is_some_and(|fields| {
                    !fields.make.trim().is_empty() && known_camera_brand(&fields.make).is_none()
                });
            }
            self.set_toast(
                ToastKind::Info,
                i18n::tr("已撤销未保存的修改", "Reverted unsaved changes"),
            );
            return;
        }
        if let Some(details) = tab.details.as_mut() {
            details.editable = Some(editable);
            details.brand_custom = brand_custom;
        }
    }

    /// 批量工作台：批量 EXIF 写入、隐私脱敏、清单导出、以及带二次确认的「全部删除所选」。
    /// 渲染路径全程复用 O(1) 选区摘要缓存，全选数万文件依然保持 60 帧丝滑响应。
    pub(super) fn show_batch_workbench(&mut self, ui: &mut Ui, tab: &mut FolderTab) {
        let p = widgets::palette(ui);
        let summary = tab.batch_selection_summary();
        let total_count = summary.total_count;
        let total_bytes = summary.total_bytes;
        let writable_count = summary.writable_count;

        let mut apply_batch = false;
        let mut quick_strip_gps = false;
        let mut quick_strip_privacy = false;
        let mut request_delete = false;
        let mut export_csv = false;
        let mut export_json = false;
        let mut include_sha256 = ui.ctx().data(|d| {
            d.get_temp::<bool>(egui::Id::unique("manifest-include-sha256"))
                .unwrap_or(true)
        });
        let mut star_all: Option<bool> = None;
        let mut clear_multi = false;
        let mut open_batch_map = false;
        let mut open_batch_frame = false;
        let mut backup = self.settings.backup;

        ScrollArea::vertical()
            .id_salt(("batch-workbench", tab.id))
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    widgets::pill(ui, i18n::tr("批量工作台", "Batch Workbench"), p.ice);
                    ui.label(
                        RichText::new(if i18n::is_en() {
                            format!("{total_count} files selected")
                        } else {
                            format!("已选择 {total_count} 个文件")
                        })
                        .size(19.0)
                        .strong()
                        .color(p.text),
                    );
                    ui.label(
                        RichText::new(if i18n::is_en() {
                            format!(
                                "{} · {writable_count} EXIF-writable",
                                format_bytes(total_bytes)
                            )
                        } else {
                            format!(
                                "{} · 其中 {writable_count} 张支持写入 EXIF",
                                format_bytes(total_bytes)
                            )
                        })
                        .size(11.5)
                        .color(p.coffee),
                    );
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.spacing_mut().item_spacing.x = 6.0;
                        if widgets::btn_secondary(ui, i18n::tr("退出多选", "Exit Multi-select"))
                            .clicked()
                        {
                            clear_multi = true;
                        }
                        if widgets::btn_tinted(
                            ui,
                            &if i18n::is_en() {
                                format!("Delete ({total_count})")
                            } else {
                                format!("删除所选 ({total_count})")
                            },
                            p.red,
                        )
                        .hover_tip(i18n::tr(
                            "弹出二次确认：可移至系统回收站或彻底永久删除",
                            "Confirm before moving to Trash or deleting permanently",
                        ))
                        .clicked()
                        {
                            request_delete = true;
                        }
                        if widgets::btn_ghost(ui, i18n::tr("取消星标", "Unstar")).clicked() {
                            star_all = Some(false);
                        }
                        if widgets::btn_ghost(ui, i18n::tr("★ 批量星标", "★ Star All")).clicked()
                        {
                            star_all = Some(true);
                        }
                        if widgets::btn_tinted(ui, i18n::tr("批量画框出图", "Batch Frame"), p.amber)
                            .hover_tip(i18n::tr(
                                "进入个性水印/画框工作台，按各自真实 EXIF 批量生成自定义商标参数画框",
                                "Open Frames & Marks studio to batch-generate EXIF frames",
                            ))
                            .clicked()
                        {
                            open_batch_frame = true;
                        }
                    });
                });

                ui.add_space(12.0);

                // Card 1: 导出清单
                widgets::card(ui, |ui| {
                    widgets::section_header(
                        ui,
                        i18n::tr("导出元数据清单", "Export Metadata Manifest"),
                        i18n::tr(
                            "用于归档、交付核验或外部脚本处理",
                            "For archiving, delivery verification, or external scripts",
                        ),
                    );
                    ui.horizontal_wrapped(|ui| {
                        ui.spacing_mut().item_spacing.x = 8.0;
                        ui.checkbox(
                            &mut include_sha256,
                            RichText::new(i18n::tr(
                                "附带每个文件的 SHA-256 校验值",
                                "Include SHA-256 checksum per file",
                            ))
                            .size(12.0),
                        );
                        ui.add_space(8.0);
                        if widgets::btn_tinted(ui, i18n::tr("导出 CSV 清单", "Export CSV"), p.teal)
                            .clicked()
                        {
                            export_csv = true;
                        }
                        if widgets::btn_secondary(ui, i18n::tr("导出 JSON 清单", "Export JSON"))
                            .clicked()
                        {
                            export_json = true;
                        }
                    });
                });

                ui.add_space(12.0);

                // Card 2: 批量写入 EXIF（署名 + 相机/镜头 + 焦段/时间 + GPS 地图选点）
                widgets::card(ui, |ui| {
                    widgets::section_header(
                        ui,
                        i18n::tr("批量写入 EXIF", "Batch Edit EXIF"),
                        i18n::tr(
                            "仅修改勾选的字段，未勾选字段在每张照片中保持原样",
                            "Only checked fields are updated; unchecked tags stay untouched",
                        ),
                    );
                    if writable_count == 0 {
                        widgets::empty_hint(
                            ui,
                            i18n::tr(
                                "当前选中文件中没有支持写入 EXIF 的图片",
                                "No EXIF-writable photos in the current selection",
                            ),
                        );
                        return;
                    }
                    let draft = &mut tab.batch_draft;

                    ui.label(
                        RichText::new(i18n::tr("署名与描述", "Credits & Description"))
                            .size(11.5)
                            .strong()
                            .color(p.coffee),
                    );
                    ui.add_space(4.0);
                    batch_text_row(
                        ui,
                        &mut draft.apply_artist,
                        i18n::tr("作者", "Artist"),
                        i18n::tr("留空表示清除作者字段", "Leave empty to clear Artist"),
                        &mut draft.artist,
                    );
                    batch_text_row(
                        ui,
                        &mut draft.apply_copyright,
                        i18n::tr("版权", "Copyright"),
                        i18n::tr("例如 © 2026 for404cat", "e.g. © 2026 Author"),
                        &mut draft.copyright,
                    );
                    batch_text_row(
                        ui,
                        &mut draft.apply_description,
                        i18n::tr("图像描述", "Description"),
                        i18n::tr("留空表示清除描述", "Leave empty to clear Description"),
                        &mut draft.description,
                    );
                    batch_text_row(
                        ui,
                        &mut draft.apply_software,
                        i18n::tr("处理软件", "Software"),
                        i18n::tr("留空表示清除软件字段", "Leave empty to clear Software"),
                        &mut draft.software,
                    );
                    batch_text_row(
                        ui,
                        &mut draft.apply_user_comment,
                        i18n::tr("用户备注", "Comment"),
                        i18n::tr("写入 UserComment", "Writes to UserComment"),
                        &mut draft.user_comment,
                    );

                    ui.add_space(6.0);
                    widgets::divider(ui);
                    ui.add_space(8.0);

                    ui.label(
                        RichText::new(i18n::tr("相机、镜头与焦段", "Camera, Lens & Optics"))
                            .size(11.5)
                            .strong()
                            .color(p.coffee),
                    );
                    ui.add_space(4.0);
                    ui.columns(2, |columns| {
                        batch_text_row(
                            &mut columns[0],
                            &mut draft.apply_make,
                            i18n::tr("相机品牌", "Make"),
                            i18n::tr("例如 SONY / Canon / Panasonic", "e.g. SONY / Canon / Panasonic"),
                            &mut draft.make,
                        );
                        batch_text_row(
                            &mut columns[1],
                            &mut draft.apply_model,
                            i18n::tr("相机型号", "Model"),
                            i18n::tr("例如 ILCE-7M4 / DC-S1", "e.g. ILCE-7M4 / EOS R5"),
                            &mut draft.model,
                        );
                        batch_text_row(
                            &mut columns[0],
                            &mut draft.apply_lens_make,
                            i18n::tr("镜头品牌", "Lens Make"),
                            i18n::tr("例如 SIGMA / FE / LUMIX", "e.g. SIGMA / SONY / LUMIX"),
                            &mut draft.lens_make,
                        );
                        batch_text_row(
                            &mut columns[1],
                            &mut draft.apply_lens_model,
                            i18n::tr("镜头型号", "Lens Model"),
                            i18n::tr("例如 FE 35mm F1.4 GM", "e.g. FE 35mm F1.4 GM"),
                            &mut draft.lens_model,
                        );
                        batch_text_row(
                            &mut columns[0],
                            &mut draft.apply_focal_length,
                            i18n::tr("焦距 (mm)", "Focal (mm)"),
                            i18n::tr("例如 35 或 85", "e.g. 35 or 85"),
                            &mut draft.focal_length,
                        );
                        batch_text_row(
                            &mut columns[1],
                            &mut draft.apply_focal_length_35mm,
                            i18n::tr("35mm 等效", "35mm Equiv"),
                            i18n::tr("整数，例如 50", "Integer, e.g. 50"),
                            &mut draft.focal_length_35mm,
                        );
                    });

                    // 拍摄时间（支持固定时间写入，或 ±天/时/分/秒 相对偏移校时）
                    ui.horizontal_wrapped(|ui| {
                        ui.allocate_ui_with_layout(
                            Vec2::new(112.0, 24.0),
                            Layout::left_to_right(Align::Center),
                            |ui| {
                                if ui
                                    .checkbox(
                                        &mut draft.apply_date_time,
                                        RichText::new(i18n::tr("固定拍摄时间", "Set Date Taken"))
                                            .size(12.0),
                                    )
                                    .changed()
                                    && draft.apply_date_time
                                {
                                    draft.apply_time_shift = false;
                                }
                            },
                        );
                        ui.add_enabled(
                            draft.apply_date_time,
                            TextEdit::singleline(&mut draft.date_time_original)
                                .hint_text("YYYY:MM:DD HH:MM:SS")
                                .desired_width(185.0),
                        );
                        ui.add_enabled(
                            draft.apply_date_time,
                            TextEdit::singleline(&mut draft.offset_time_original)
                                .hint_text("+08:00")
                                .desired_width(72.0),
                        );
                        if draft.apply_date_time
                            && widgets::btn_ghost(ui, i18n::tr("填入当前时间", "Set Now")).clicked()
                        {
                            let now = chrono::Local::now();
                            draft.date_time_original =
                                now.format("%Y:%m:%d %H:%M:%S").to_string();
                            draft.offset_time_original = now.format("%:z").to_string();
                        }
                    });
                    ui.add_space(4.0);
                    ui.horizontal_wrapped(|ui| {
                        ui.spacing_mut().item_spacing = Vec2::new(6.0, 4.0);
                        ui.allocate_ui_with_layout(
                            Vec2::new(112.0, 24.0),
                            Layout::left_to_right(Align::Center),
                            |ui| {
                                if ui
                                    .checkbox(
                                        &mut draft.apply_time_shift,
                                        RichText::new(i18n::tr("时间批量偏移", "Shift Time"))
                                            .size(12.0),
                                    )
                                    .changed()
                                    && draft.apply_time_shift
                                {
                                    draft.apply_date_time = false;
                                }
                            },
                        );
                        ui.add_enabled(
                            draft.apply_time_shift,
                            egui::DragValue::new(&mut draft.shift_days)
                                .range(-3650..=3650)
                                .suffix(i18n::tr(" 天", " d")),
                        );
                        ui.add_enabled(
                            draft.apply_time_shift,
                            egui::DragValue::new(&mut draft.shift_hours)
                                .range(-23..=23)
                                .suffix(i18n::tr(" 时", " h")),
                        );
                        ui.add_enabled(
                            draft.apply_time_shift,
                            egui::DragValue::new(&mut draft.shift_minutes)
                                .range(-59..=59)
                                .suffix(i18n::tr(" 分", " m")),
                        );
                        ui.add_enabled(
                            draft.apply_time_shift,
                            egui::DragValue::new(&mut draft.shift_seconds)
                                .range(-59..=59)
                                .suffix(i18n::tr(" 秒", " s")),
                        );
                        ui.label(
                            RichText::new(i18n::tr(
                                "修正时区或双机时间差，保留连拍间隔",
                                "Fix timezone or multi-camera clock drift while preserving burst intervals",
                            ))
                            .size(10.5)
                            .color(p.coffee),
                        );
                    });

                    ui.add_space(6.0);
                    widgets::divider(ui);
                    ui.add_space(8.0);

                    // GPS 位置（支持批量写入 + 地图选点，或批量清除脱敏，二者互斥）
                    ui.horizontal(|ui| {
                        if ui
                            .checkbox(
                                &mut draft.apply_gps,
                                RichText::new(i18n::tr(
                                    "批量写入 GPS 位置（经纬度 / 海拔）",
                                    "Set GPS Coordinates (Lat / Lon / Altitude)",
                                ))
                                .size(12.0)
                                .strong()
                                .color(p.ice),
                            )
                            .changed()
                            && draft.apply_gps
                        {
                            draft.clear_gps = false;
                        }
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if widgets::btn_tinted(
                                ui,
                                i18n::tr("大地图选点", "Open Map Picker"),
                                p.ice,
                            )
                            .hover_tip(i18n::tr(
                                "打开全屏开源地图，搜索地名并点选坐标批量写入",
                                "Open full-screen map to search and pick GPS coordinates",
                            ))
                            .clicked()
                            {
                                open_batch_map = true;
                            }
                        });
                    });
                    if draft.apply_gps {
                        ui.add_space(6.0);
                        ui.columns(3, |columns| {
                            labeled_field(
                                &mut columns[0],
                                i18n::tr("纬度", "Latitude"),
                                true,
                                "31.2304",
                                &mut draft.gps_latitude,
                            );
                            labeled_field(
                                &mut columns[1],
                                i18n::tr("经度", "Longitude"),
                                true,
                                "121.4737",
                                &mut draft.gps_longitude,
                            );
                            labeled_field(
                                &mut columns[2],
                                i18n::tr("海拔 (m)", "Altitude (m)"),
                                true,
                                "12.5",
                                &mut draft.gps_altitude,
                            );
                        });
                        let batch_coord = match (
                            draft.gps_latitude.trim().parse::<f64>().ok(),
                            draft.gps_longitude.trim().parse::<f64>().ok(),
                        ) {
                            (Some(lat), Some(lon))
                                if (-90.0..=90.0).contains(&lat)
                                    && (-180.0..=180.0).contains(&lon) =>
                            {
                                Some((lat, lon))
                            }
                            _ => None,
                        };
                        ui.add_space(6.0);
                        tab.batch_map
                            .sync_external_coord(batch_coord, self.settings.theme);
                        let outcome = map_picker::render_map_canvas(
                            ui,
                            &mut self.map_service,
                            &mut tab.batch_map,
                            210.0,
                            true,
                        );
                        if let Some((lat, lon)) = outcome.picked {
                            draft.gps_latitude = trim_float(lat, 6);
                            draft.gps_longitude = trim_float(lon, 6);
                        }
                        if outcome.open_fullscreen {
                            open_batch_map = true;
                        }
                    }

                    ui.add_space(6.0);
                    if ui
                        .checkbox(
                            &mut draft.clear_gps,
                            RichText::new(i18n::tr(
                                "批量清除所有选中照片的 GPS 经纬度与海拔（隐私脱敏）",
                                "Strip GPS coordinates & altitude from all selected photos",
                            ))
                            .size(12.0)
                            .color(p.amber),
                        )
                        .changed()
                        && draft.clear_gps
                    {
                        draft.apply_gps = false;
                    }

                    ui.add_space(10.0);
                    ui.horizontal(|ui| {
                        ui.checkbox(
                            &mut backup,
                            RichText::new(i18n::tr(
                                "写入前创建 .bak 备份",
                                "Create .bak backup before writing",
                            ))
                            .size(11.5),
                        );
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            ui.spacing_mut().item_spacing.x = 8.0;
                            if ui
                                .add_enabled(
                                    draft.has_any_change(),
                                    widgets::button_primary_widget(
                                        ui,
                                        &if i18n::is_en() {
                                            format!("Apply to {writable_count} Photos")
                                        } else {
                                            format!("应用到 {writable_count} 张图片")
                                        },
                                    ),
                                )
                                .clicked()
                            {
                                apply_batch = true;
                            }
                            if widgets::btn_tinted(
                                ui,
                                i18n::tr("一键全量隐私脱敏", "Scrub All Privacy"),
                                p.amber,
                            )
                            .hover_tip(i18n::tr(
                                "清空 GPS、相机型号、镜头、作者与备注（保留像素与拍摄方向）",
                                "Clear GPS, camera, lens, artist, and comments while preserving pixels & orientation",
                            ))
                            .clicked()
                            {
                                quick_strip_privacy = true;
                            }
                            if widgets::btn_tinted(
                                ui,
                                i18n::tr("一键仅清除 GPS", "Strip GPS Only"),
                                p.teal,
                            )
                            .clicked()
                            {
                                quick_strip_gps = true;
                            }
                        });
                    });
                });

                ui.add_space(12.0);

                // Card 3: 批量文件清理（危险操作区，二次确认保护）
                widgets::card(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.vertical(|ui| {
                            ui.label(
                                RichText::new(i18n::tr("批量删除文件", "Batch Delete Files"))
                                    .size(14.0)
                                    .strong()
                                    .color(p.red),
                            );
                            ui.label(
                                RichText::new(if i18n::is_en() {
                                    format!(
                                        "{total_count} files ({}) — asks for confirmation first (defaults to Trash).",
                                        format_bytes(total_bytes)
                                    )
                                } else {
                                    format!(
                                        "共 {total_count} 个文件（{}），点击右侧按钮后需二次确认（默认移至系统回收站）。",
                                        format_bytes(total_bytes)
                                    )
                                })
                                .size(11.0)
                                .color(p.muted),
                            );
                        });
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if widgets::btn_danger(
                                ui,
                                &if i18n::is_en() {
                                    format!("Delete All Selected ({total_count})")
                                } else {
                                    format!("全部删除所选 ({total_count})")
                                },
                            )
                            .clicked()
                            {
                                request_delete = true;
                            }
                        });
                    });
                });

                ui.add_space(12.0);

                // Card 4: 已选文件清单预览
                widgets::card(ui, |ui| {
                    widgets::section_header(
                        ui,
                        i18n::tr("已选文件列表", "Selected Files"),
                        &if i18n::is_en() {
                            format!("Showing first {} / {total_count}", total_count.min(40))
                        } else {
                            format!("显示前 {} / {total_count} 项", total_count.min(40))
                        },
                    );
                    for &entry_idx in &summary.preview_indices {
                        let Some(entry) = tab.entries.get(entry_idx) else {
                            continue;
                        };
                        widgets::split_row(
                            ui,
                            22.0,
                            |ui| {
                                ui.spacing_mut().item_spacing.x = 6.0;
                                ui.label(
                                    RichText::new(entry.size_label())
                                        .size(11.0)
                                        .monospace()
                                        .color(p.muted),
                                );
                                if let Some(res) = entry.resolution_label() {
                                    ui.label(
                                        RichText::new(res)
                                            .size(11.0)
                                            .monospace()
                                            .color(p.coffee),
                                    );
                                }
                            },
                            |ui| {
                                widgets::pill(ui, &entry.format_label(), p.coffee);
                                ui.add(
                                    Label::new(RichText::new(&entry.name).size(12.0).color(p.text))
                                        .truncate(),
                                )
                                .hover_tip(&entry.name);
                            },
                        );
                        ui.add_space(2.0);
                    }
                });
                ui.add_space(20.0);
            });

        ui.ctx().data_mut(|d| {
            d.insert_temp(egui::Id::unique("manifest-include-sha256"), include_sha256);
        });
        if backup != self.settings.backup {
            self.settings.backup = backup;
            self.settings_draft.backup = backup;
            self.save_settings();
        }
        if request_delete && total_count > 0 {
            let paths = tab.selected_paths_vec();
            self.pending_delete = Some(DeleteRequest {
                tab_id: tab.id,
                paths,
                total_bytes,
                title: if i18n::is_en() {
                    format!("Delete {total_count} Selected Files")
                } else {
                    format!("确认删除所选的 {total_count} 个文件")
                },
                confirm_permanent: false,
            });
        }
        if let Some(mark) = star_all {
            let auto_preferred = tab
                .vision_report
                .as_ref()
                .map(|r| r.preferred.clone())
                .unwrap_or_default();
            let paths = tab.selected_paths_vec();
            for path in &paths {
                let is_auto = auto_preferred.contains(path);
                let current = self.ratings.is_favorite(path, is_auto);
                if current != mark {
                    self.ratings.toggle(path, is_auto);
                }
            }
            tab.filter_dirty = true;
            tab.favorites_dirty = true;
            self.set_toast(
                ToastKind::Success,
                if i18n::is_en() {
                    if mark {
                        format!("Starred {total_count} files")
                    } else {
                        format!("Unstarred {total_count} files")
                    }
                } else if mark {
                    format!("已为 {total_count} 个文件设为星标")
                } else {
                    format!("已取消 {total_count} 个文件的星标")
                },
            );
        }
        if export_csv || export_json {
            let ext = if export_csv { "csv" } else { "json" };
            let default_name = format!("exif-manifest.{ext}");
            if let Some(output) = rfd::FileDialog::new()
                .set_title(i18n::tr("保存元数据清单", "Save Metadata Manifest"))
                .set_file_name(&default_name)
                .save_file()
            {
                let items: Vec<MediaEntry> = tab
                    .entries
                    .iter()
                    .filter(|e| tab.selected_set.contains(&e.path))
                    .cloned()
                    .collect();
                self.start_manifest_export_task(items, include_sha256, export_csv, output);
            }
        }
        if quick_strip_privacy {
            let writable_paths = tab.selected_writable_paths();
            if !writable_paths.is_empty() {
                let count = writable_paths.len();
                self.pending_batch_exif = Some(PendingBatchExif {
                    tab_id: tab.id,
                    paths: writable_paths,
                    draft: super::tab::BatchEditDraft {
                        strip_all_privacy: true,
                        ..Default::default()
                    },
                    summary_title: i18n::tr("确认批量全量隐私脱敏", "Confirm Full Privacy Scrub")
                        .to_string(),
                    summary_detail: if i18n::is_en() {
                        format!(
                            "Scrubs EXIF, GPS, MakerNote, serials, embedded thumbnails, XMP/IPTC/COM/PNG text from {count} photo(s) while preserving Orientation, ICC, and dimensions."
                        )
                    } else {
                        format!(
                            "将彻底清除 {count} 张照片的 EXIF、GPS、MakerNote、序列号、内嵌缩略图及 XMP/IPTC/COM/PNG 文本块，仅保留方向、ICC 与尺寸信息。"
                        )
                    },
                });
            }
        } else if quick_strip_gps {
            let writable_paths = tab.selected_writable_paths();
            if !writable_paths.is_empty() {
                let count = writable_paths.len();
                self.pending_batch_exif = Some(PendingBatchExif {
                    tab_id: tab.id,
                    paths: writable_paths,
                    draft: super::tab::BatchEditDraft {
                        clear_gps: true,
                        ..Default::default()
                    },
                    summary_title: i18n::tr("确认批量清除 GPS", "Confirm Batch GPS Strip")
                        .to_string(),
                    summary_detail: if i18n::is_en() {
                        format!("Removes all GPS IFD tags from {count} photo(s).")
                    } else {
                        format!("将从 {count} 张照片中移除全部 GPS 定位标签。")
                    },
                });
            }
        } else if apply_batch {
            let writable_paths = tab.selected_writable_paths();
            if !writable_paths.is_empty() {
                let count = writable_paths.len();
                let draft = tab.batch_draft.clone();
                let summary_detail = if draft.strip_all_privacy {
                    if i18n::is_en() {
                        format!(
                            "Full privacy scrub will run on {count} photo(s) (keeps Orientation, ICC, dimensions)."
                        )
                    } else {
                        format!("将对 {count} 张照片执行全量隐私脱敏（保留方向、ICC 与尺寸）。")
                    }
                } else if i18n::is_en() {
                    format!("Applies checked batch EXIF changes to {count} photo(s).")
                } else {
                    format!("将把已勾选的批量 EXIF 修改写入 {count} 张照片。")
                };
                self.pending_batch_exif = Some(PendingBatchExif {
                    tab_id: tab.id,
                    paths: writable_paths,
                    draft,
                    summary_title: i18n::tr("确认批量写入 EXIF", "Confirm Batch EXIF Write")
                        .to_string(),
                    summary_detail,
                });
            }
        }
        if open_batch_map {
            let batch_coord = match (
                tab.batch_draft.gps_latitude.trim().parse::<f64>().ok(),
                tab.batch_draft.gps_longitude.trim().parse::<f64>().ok(),
            ) {
                (Some(lat), Some(lon))
                    if (-90.0..=90.0).contains(&lat) && (-180.0..=180.0).contains(&lon) =>
                {
                    Some((lat, lon))
                }
                _ => None,
            };
            tab.batch_map
                .sync_external_coord(batch_coord, self.settings.theme);
            self.open_map_picker(
                MapPickerTarget::BatchEdit { tab_id: tab.id },
                tab.batch_map.clone(),
            );
        }
        if open_batch_frame {
            let image_paths = tab.selected_image_paths();
            if image_paths.is_empty() {
                self.set_toast(
                    ToastKind::Info,
                    i18n::tr(
                        "所选文件中没有支持画框导出的图片",
                        "No image files selected for framing",
                    ),
                );
            } else {
                tab.view = super::tab::ViewTab::Studio;
            }
        }
        if clear_multi {
            if let Some(primary) = tab.selected.clone() {
                tab.set_single_selection(primary);
            } else {
                tab.clear_selection();
            }
        }
    }
}

fn batch_text_row(ui: &mut Ui, enabled: &mut bool, label: &str, hint: &str, value: &mut String) {
    ui.horizontal(|ui| {
        ui.allocate_ui_with_layout(
            Vec2::new(104.0, 24.0),
            Layout::left_to_right(Align::Center),
            |ui| {
                ui.checkbox(enabled, RichText::new(label).size(12.0));
            },
        );
        ui.add_enabled(
            *enabled,
            TextEdit::singleline(value)
                .hint_text(hint)
                .desired_width(f32::INFINITY),
        );
    });
    ui.add_space(4.0);
}
