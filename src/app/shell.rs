use eframe::egui::{
    self, Align, Align2, Button, Color32, FontId, Frame, Id, Layout, Margin, Rect, RichText,
    ScrollArea, Sense, Stroke, Ui, Vec2,
};

use crate::i18n;
use crate::model::format_bytes;
use crate::settings::ThemeMode;
use crate::widgets;

use super::ExifStudioApp;
use super::helpers::HoverTipExt;
use super::tab::{FolderTab, ViewTab};

impl ExifStudioApp {
    pub(super) fn show_top_bar(&mut self, root: &mut Ui) {
        let p = widgets::palette_for(self.settings.theme);
        let active_view = self
            .active
            .and_then(|index| self.tabs.get(index))
            .map(|tab| tab.view);
        let mut open_folder = false;
        let mut open_settings = false;
        let mut toggle_theme = false;
        let mut next_view = None;

        egui::Panel::top("app-top-bar")
            .exact_size(52.0)
            .frame(
                Frame::new()
                    .fill(p.acrylic_topbar)
                    .stroke(Stroke::new(0.0, Color32::TRANSPARENT))
                    .inner_margin(Margin::symmetric(16, 7)),
            )
            .show(root, |ui| {
                // 底部 1px 细分割线
                let bar_rect = ui.max_rect();
                ui.painter().line_segment(
                    [
                        egui::pos2(bar_rect.left() - 16.0, bar_rect.bottom() + 7.0),
                        egui::pos2(bar_rect.right() + 16.0, bar_rect.bottom() + 7.0),
                    ],
                    Stroke::new(1.0, p.border),
                );

                ui.horizontal_centered(|ui| {
                    // 双瞳几何光圈 Logo（深靛圆角底 + 冰蓝外环 + 暖珀中心）
                    let (logo_rect, _) =
                        ui.allocate_exact_size(Vec2::new(28.0, 28.0), Sense::hover());
                    ui.painter().rect_filled(
                        logo_rect,
                        8,
                        if p.dark {
                            Color32::from_rgb(18, 24, 38)
                        } else {
                            Color32::from_rgb(24, 32, 49)
                        },
                    );
                    ui.painter().rect_stroke(
                        logo_rect,
                        8,
                        Stroke::new(1.0, widgets::color_soft(p.ice, 115)),
                        egui::StrokeKind::Inside,
                    );
                    let c = logo_rect.center();
                    ui.painter().circle_stroke(
                        c,
                        8.2,
                        Stroke::new(2.0, Color32::from_rgb(108, 168, 255)),
                    );
                    ui.painter()
                        .circle_filled(c, 3.4, Color32::from_rgb(242, 184, 88));

                    ui.add_space(5.0);
                    ui.label(
                        RichText::new("Lumina EXIF")
                            .size(16.0)
                            .strong()
                            .color(p.text),
                    );
                    if ui.available_width() > 650.0 {
                        ui.label(
                            RichText::new(i18n::tr(
                                "白露影像台 · 本地元数据工作台",
                                "Local Metadata Workbench",
                            ))
                            .size(11.0)
                            .color(p.coffee),
                        );
                    }

                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.spacing_mut().item_spacing.x = 7.0;
                        let open_btn = ui
                            .add(
                                Button::new(
                                    RichText::new(i18n::tr("+ 打开文件夹", "+ Open Folder"))
                                        .size(12.5)
                                        .strong()
                                        .color(p.on_accent),
                                )
                                .fill(p.ice)
                                .stroke(Stroke::NONE)
                                .corner_radius(8)
                                .min_size(Vec2::new(0.0, 30.0)),
                            )
                            .hover_tip(i18n::tr(
                                "打开一个或多个文件夹 (Ctrl+O)",
                                "Open one or more folders (Ctrl+O)",
                            ));
                        if open_btn.hovered() {
                            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                        }
                        if open_btn.clicked() {
                            open_folder = true;
                        }
                        if top_bar_action_button(
                            ui,
                            i18n::tr("设置", "Settings"),
                            self.show_settings,
                        )
                        .hover_tip(i18n::tr("打开设置中心 (Ctrl+,)", "Open Settings (Ctrl+,)"))
                        .clicked()
                        {
                            open_settings = true;
                        }
                        if theme_toggle_button(ui, self.settings.theme)
                            .hover_tip(i18n::tr(
                                "切换浅色「晨露」/ 深色「夜露」主题",
                                "Toggle Morning Dew (Light) / Night Dew (Dark) theme",
                            ))
                            .clicked()
                        {
                            toggle_theme = true;
                        }
                        ui.add_space(3.0);
                        if let Some(view) = active_view
                            && let Some(next) = view_switch(ui, view)
                        {
                            next_view = Some(next);
                        }
                    });
                });
            });

        if toggle_theme {
            self.cli_theme_override = None;
            self.settings.theme = self.settings.theme.toggle();
            self.persisted_theme = self.settings.theme;
            self.settings_draft.theme = self.settings.theme;
            self.save_settings();
            widgets::apply_theme(root.ctx(), self.settings.theme);
            root.ctx().request_repaint();
        }
        if open_folder {
            self.choose_folder(root.ctx());
        }
        if open_settings {
            self.open_settings();
        }
        if let (Some(index), Some(view)) = (self.active, next_view)
            && let Some(tab) = self.tabs.get_mut(index)
            && tab.view != view
        {
            tab.view = view;
            tab.bump_transition();
            if view == ViewTab::Stats {
                tab.stats_dirty = true;
            } else if view == ViewTab::Duplicates {
                tab.duplicates_page = 0;
                tab.vision_start_at = root.ctx().input(|input| input.time) + 0.12;
            }
        }
    }

    pub(super) fn show_tab_strip(&mut self, root: &mut Ui) {
        let p = widgets::palette_for(self.settings.theme);
        let mut activate = None;
        let mut close = None;
        let mut new_folder = false;
        egui::Panel::top("folder-tab-strip")
            .exact_size(38.0)
            .frame(
                Frame::new()
                    .fill(widgets::color_soft(
                        p.surface_solid,
                        if p.dark { 200 } else { 208 },
                    ))
                    .inner_margin(Margin::symmetric(16, 4)),
            )
            .show(root, |ui| {
                ScrollArea::horizontal()
                    .id_salt("folder-tabs")
                    .auto_shrink([false, true])
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 5.0;
                            for (index, tab) in self.tabs.iter().enumerate() {
                                let active = self.active == Some(index);
                                let (select, closes) = tab_chip(ui, tab, active);
                                if select {
                                    activate = Some(index);
                                }
                                if closes {
                                    close = Some(index);
                                }
                            }
                            let add_btn = ui
                                .add(
                                    Button::new(RichText::new("+").size(15.5).color(p.muted))
                                        .frame(false)
                                        .min_size(Vec2::new(26.0, 26.0)),
                                )
                                .hover_tip(i18n::tr("打开另一个文件夹", "Open another folder"));
                            if add_btn.hovered() {
                                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                            }
                            if add_btn.clicked() {
                                new_folder = true;
                            }
                            if self.tabs.is_empty() {
                                ui.label(
                                    RichText::new(i18n::tr(
                                        "每个文件夹独立标签页 · 可直接拖入文件夹或图片",
                                        "One tab per folder · Drag and drop folders or photos anywhere",
                                    ))
                                    .size(11.0)
                                    .color(p.coffee),
                                );
                            }
                        });
                    });
            });

        if let Some(index) = close {
            self.request_close_tab(index);
        } else if let Some(index) = activate {
            self.activate_tab(index);
        }
        if new_folder {
            self.choose_folder(root.ctx());
        }
    }

    pub(super) fn show_status_bar(&mut self, root: &mut Ui) {
        let p = widgets::palette_for(self.settings.theme);
        let left;
        let mut right_parts: Vec<String> = Vec::new();
        let mut scanning = false;
        if let Some(tab) = self.active.and_then(|index| self.tabs.get(index)) {
            if tab.scanning {
                scanning = true;
                left = if tab.scan_queued {
                    i18n::tr("排队等待扫描…", "Queued for scan…").to_string()
                } else if tab.scan_total == 0 {
                    if i18n::is_en() {
                        format!("Discovering files… {} found", tab.scan_discovered)
                    } else {
                        format!("正在发现文件… 已找到 {} 个", tab.scan_discovered)
                    }
                } else if i18n::is_en() {
                    format!("Scanning {} / {}", tab.scan_done, tab.scan_total)
                } else {
                    format!("正在扫描 {} / {}", tab.scan_done, tab.scan_total)
                };
            } else {
                let images = tab.image_count;
                let videos = tab.entries.len().saturating_sub(images);
                let sel_note = if tab.selected_set.len() >= 2 {
                    if i18n::is_en() {
                        format!("  ·  {} selected", tab.selected_set.len())
                    } else {
                        format!("  ·  已选 {} 项", tab.selected_set.len())
                    }
                } else {
                    String::new()
                };
                left = if i18n::is_en() {
                    format!(
                        "{} files ({images} photos / {videos} videos)  ·  {}{sel_note}",
                        tab.entries.len(),
                        format_bytes(tab.total_bytes),
                    )
                } else {
                    format!(
                        "{} 个文件（图 {images} / 视 {videos}） ·  {}{sel_note}",
                        tab.entries.len(),
                        format_bytes(tab.total_bytes),
                    )
                };
            }
            if matches!(tab.view, ViewTab::Browse | ViewTab::Studio) && tab.selected_set.len() <= 1
            {
                if let Some(entry) = tab.selected_entry() {
                    right_parts.push(widgets::truncate(&entry.name, 46));
                    if entry.kind == crate::model::MediaKind::Image {
                        right_parts.push(
                            i18n::tr(
                                "Space 大图 · Ctrl/Shift 多选",
                                "Space Lightbox · Ctrl/Shift Multi-select",
                            )
                            .to_string(),
                        );
                    } else {
                        right_parts.push(
                            i18n::tr("Ctrl/Shift 多选", "Ctrl/Shift Multi-select").to_string(),
                        );
                    }
                } else {
                    right_parts
                        .push(i18n::tr("Ctrl/Shift 多选", "Ctrl/Shift Multi-select").to_string());
                }
            } else if tab.view == ViewTab::Duplicates && tab.duplicate_compare.is_some() {
                right_parts.push(
                    i18n::tr(
                        "←/→ 切换候选图 · [/] 切组 · 滚轮同步缩放 · Esc 返回",
                        "←/→ Candidate · [/] Group · Wheel Sync Zoom · Esc Back",
                    )
                    .to_string(),
                );
            }
        } else {
            left = i18n::tr(
                "就绪 · 打开文件夹或拖入媒体文件开始",
                "Ready · Open a folder or drop media files to begin",
            )
            .to_string();
        }

        if let Some(server) = &self.api_server {
            right_parts.push(format!("API 127.0.0.1:{}", server.port));
        } else if self.api_error.is_some() {
            right_parts.push(i18n::tr("API 未启动", "API offline").to_string());
        }
        let right = right_parts.join("   ·   ");

        egui::Panel::bottom("app-status-bar")
            .exact_size(27.0)
            .frame(
                Frame::new()
                    .fill(p.acrylic_topbar)
                    .stroke(Stroke::new(0.0, Color32::TRANSPARENT))
                    .inner_margin(Margin::symmetric(16, 4)),
            )
            .show(root, |ui| {
                widgets::split_row(
                    ui,
                    19.0,
                    |ui| {
                        if !right.is_empty() {
                            ui.add(
                                egui::Label::new(RichText::new(right).size(10.5).color(p.coffee))
                                    .truncate(),
                            );
                        }
                    },
                    |ui| {
                        ui.spacing_mut().item_spacing.x = 6.0;
                        if scanning {
                            widgets::spinner(ui, 12.0);
                        }
                        ui.add(
                            egui::Label::new(RichText::new(left).size(11.0).color(p.muted))
                                .truncate(),
                        );
                    },
                );
            });
    }

    pub(super) fn show_welcome(&mut self, ui: &mut Ui) {
        let p = widgets::palette(ui);
        let mut open_folder = false;
        let height = ui.available_height();
        ui.add_space((height * 0.12).min(90.0));
        ui.vertical_centered(|ui| {
            // 居中克制磨砂亚克力欢迎卡片
            let card_w = (ui.available_width() * 0.62).clamp(420.0, 620.0);
            ui.allocate_ui(Vec2::new(card_w, 340.0), |ui| {
                widgets::card(ui, |ui| {
                    ui.add_space(16.0);
                    ui.vertical_centered(|ui| {
                        let (rect, _) = ui.allocate_exact_size(Vec2::splat(72.0), Sense::hover());
                        let center = rect.center();
                        ui.painter().circle_filled(
                            center,
                            34.0,
                            widgets::color_soft(p.ice, if p.dark { 22 } else { 18 }),
                        );
                        ui.painter()
                            .circle_stroke(center, 28.0, Stroke::new(1.8, p.ice));
                        ui.painter()
                            .circle_stroke(center, 16.0, Stroke::new(1.2, p.border_strong));
                        ui.painter().circle_filled(center, 6.5, p.amber);

                        ui.add_space(16.0);
                        ui.label(
                            RichText::new(i18n::tr("Lumina EXIF · 白露影像台", "Lumina EXIF"))
                                .size(22.0)
                                .strong()
                                .color(p.text),
                        );
                        ui.add_space(6.0);
                        ui.label(
                            RichText::new(i18n::tr(
                                "白露未晞，每一张照片都有据可查 — 不建库、不上传、直读本地与 SMB",
                                "Local-first photo & video metadata workbench — no catalog, no uploads, direct local & SMB access",
                            ))
                            .size(12.5)
                            .color(p.muted),
                        );
                        ui.add_space(22.0);
                        if ui
                            .add(
                                Button::new(
                                    RichText::new(i18n::tr(
                                        "打开照片 / 视频文件夹",
                                        "Open Photo / Video Folder",
                                    ))
                                    .size(14.0)
                                    .strong()
                                    .color(p.on_accent),
                                )
                                .fill(p.ice)
                                .stroke(Stroke::NONE)
                                .corner_radius(10)
                                .min_size(Vec2::new(220.0, 40.0)),
                            )
                            .clicked()
                        {
                            open_folder = true;
                        }
                        ui.add_space(12.0);
                        ui.label(
                            RichText::new(i18n::tr(
                                "快捷键 Ctrl+O 打开 · 直接将文件夹或照片拖入窗口",
                                "Press Ctrl+O to open · Or drag and drop folders or photos here",
                            ))
                            .size(11.0)
                            .color(p.coffee),
                        );
                        ui.add_space(18.0);
                        ui.horizontal_wrapped(|ui| {
                            ui.spacing_mut().item_spacing = Vec2::new(6.0, 6.0);
                            let tags = if i18n::is_en() {
                                [
                                    "Multi-threaded EXIF",
                                    "Open-Map GPS",
                                    "SHA-256 + DCT Dedupe",
                                    "1600px HD Compare",
                                    "Privacy Scrub",
                                ]
                            } else {
                                [
                                    "多线程批量 EXIF",
                                    "在线地图选点",
                                    "SHA-256 + DCT 查重",
                                    "1600px 高清对比",
                                    "隐私脱敏",
                                ]
                            };
                            for tag in tags {
                                widgets::pill(ui, tag, p.coffee);
                            }
                        });
                    });
                    ui.add_space(12.0);
                });
            });
        });
        if open_folder {
            self.choose_folder(ui.ctx());
        }
    }

    /// 仅在首次启动或首次升级到新版本时展示的轻导览浮卡，支持点击能力直达、右上角 ×、一键跳过或 Esc 彻底打断退出。
    pub(super) fn show_onboarding_overlay(&mut self, ctx: &egui::Context) {
        if !self.show_onboarding_guide {
            return;
        }
        let esc = ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape));
        let p = widgets::palette_ctx(ctx);
        let mut open = true;
        let mut dismiss = esc;
        let mut jump_view: Option<ViewTab> = None;

        egui::Window::new(i18n::tr(
            "欢迎使用 Lumina EXIF · 新功能速览",
            "Welcome to Lumina EXIF · What's New",
        ))
        .id(Id::unique("onboarding-guide-modal"))
        .order(egui::Order::Foreground)
        .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
        .open(&mut open)
        .collapsible(false)
        .resizable(false)
        .fixed_size(Vec2::new(620.0, 336.0))
        .show(ctx, |ui| {
            ui.set_min_width(600.0);
            ui.set_max_width(600.0);
            ui.label(
                RichText::new(i18n::tr(
                    "核心亮点已为你置顶，此引导仅在首次启动或版本升级时出现一次，可随时一键跳过。",
                    "Key features at a glance — shown once per install/upgrade and skippable anytime.",
                ))
                .size(11.5)
                .color(p.coffee),
            );
            ui.add_space(10.0);
            ui.columns(2, |cols| {
                if onboarding_tile(
                    &mut cols[0],
                    i18n::tr("个性水印 / 画框工坊", "Frames & Marks Studio"),
                    i18n::tr(
                        "顶栏独立工作台 · 15 套原创品牌徽章 · 仅用私有 Logo · 轻量双水印",
                        "Top-bar studio · 15 original emblems · private logo · dual watermarks",
                    ),
                    p.amber,
                ) {
                    jump_view = Some(ViewTab::Studio);
                    dismiss = true;
                }
                cols[0].add_space(8.0);
                if onboarding_tile(
                    &mut cols[0],
                    i18n::tr("互动开源摄影足迹地图", "GPS Footprint Map"),
                    i18n::tr(
                        "统计页接入 5 样式免 Key 开源地图，自动框选坐标并双向点击定位",
                        "5-style keyless open map in Stats with auto-fit & click-to-locate",
                    ),
                    p.teal,
                ) {
                    jump_view = Some(ViewTab::Stats);
                    dismiss = true;
                }

                if onboarding_tile(
                    &mut cols[1],
                    i18n::tr("多线程批量 EXIF 与脱敏", "Parallel Batch EXIF"),
                    i18n::tr(
                        "多选全选 0 卡顿缓存 · 时间偏移 · 隐私脱敏 · 回收站安全确认",
                        "Cached multi-select · time shifts · privacy scrub · Trash safety",
                    ),
                    p.ice,
                ) {
                    jump_view = Some(ViewTab::Browse);
                    dismiss = true;
                }
                cols[1].add_space(8.0);
                if onboarding_tile(
                    &mut cols[1],
                    i18n::tr("v2 查重与自动选片", "v2 Dedupe & Auto-Cull"),
                    i18n::tr(
                        "SMB 流水线预读提速 · 1600px 高清对比 · 双向 AI 插件接口",
                        "Pipelined SMB reads · 1600 px compare · lumina-plugin/1 API",
                    ),
                    p.green,
                ) {
                    jump_view = Some(ViewTab::Duplicates);
                    dismiss = true;
                }
            });
            ui.add_space(14.0);
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new(format!("v{}", env!("CARGO_PKG_VERSION")))
                        .size(10.5)
                        .monospace()
                        .color(p.coffee),
                );
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    if widgets::btn_primary(ui, i18n::tr("开始使用", "Got It")).clicked() {
                        dismiss = true;
                    }
                    if widgets::btn_ghost(ui, i18n::tr("一键跳过 / 不再提示", "Skip & Don't Show Again"))
                        .clicked()
                    {
                        dismiss = true;
                    }
                });
            });
        });

        if dismiss || !open {
            self.show_onboarding_guide = false;
            let ver = env!("CARGO_PKG_VERSION").to_string();
            if self.settings.last_seen_guide_version != ver {
                self.settings.last_seen_guide_version = ver.clone();
                self.settings_draft.last_seen_guide_version = ver;
                self.save_settings();
            }
            if let Some(view) = jump_view {
                if let Some(idx) = self.active
                    && let Some(tab) = self.tabs.get_mut(idx)
                {
                    tab.view = view;
                    tab.bump_transition();
                    if view == ViewTab::Stats {
                        tab.stats_dirty = true;
                    } else if view == ViewTab::Duplicates {
                        tab.duplicates_page = 0;
                        tab.duplicates_loaded = super::tab::DUPLICATES_WATERFALL_CHUNK;
                        tab.duplicates_scroll_top = true;
                    }
                } else {
                    self.start_view = Some(view);
                }
            }
            ctx.request_repaint();
        }
    }
}

fn onboarding_tile(ui: &mut Ui, title: &str, desc: &str, accent: Color32) -> bool {
    let p = widgets::palette(ui);
    let w = ui.available_width();
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, 86.0), Sense::click());
    if resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    let fill = if resp.hovered() {
        p.surface_hover
    } else {
        p.surface_soft
    };
    let border = if resp.hovered() { accent } else { p.border };
    ui.painter().rect_filled(rect, 10, fill);
    ui.painter()
        .rect_stroke(rect, 10, Stroke::new(1.0, border), egui::StrokeKind::Inside);
    ui.painter().rect_filled(
        Rect::from_min_size(
            rect.left_top() + Vec2::new(12.0, 14.0),
            Vec2::new(3.5, 20.0),
        ),
        2,
        accent,
    );
    ui.painter().text(
        rect.left_top() + Vec2::new(24.0, 24.0),
        Align2::LEFT_CENTER,
        title,
        FontId::proportional(13.5),
        p.text,
    );
    let mut job = egui::text::LayoutJob::simple(
        desc.to_string(),
        FontId::proportional(11.0),
        p.muted,
        (w - 28.0).max(80.0),
    );
    job.wrap.max_rows = 2;
    let galley = ui.ctx().fonts_mut(|f| f.layout_job(job));
    ui.painter()
        .galley(rect.left_top() + Vec2::new(14.0, 44.0), galley, p.muted);
    resp.clicked()
}

fn view_switch(ui: &mut Ui, current: ViewTab) -> Option<ViewTab> {
    let p = widgets::palette(ui);
    let items: [(&str, ViewTab); 4] = [
        (i18n::tr("浏览", "Browse"), ViewTab::Browse),
        (i18n::tr("个性水印/画框", "Frames"), ViewTab::Studio),
        (i18n::tr("统计", "Stats"), ViewTab::Stats),
        (i18n::tr("查重", "Duplicates"), ViewTab::Duplicates),
    ];
    let segment = if i18n::is_en() { 76.0 } else { 88.0 };
    let height = 30.0;
    let (rect, _) = ui.allocate_exact_size(
        Vec2::new(segment * items.len() as f32 + 6.0, height),
        Sense::hover(),
    );
    let mut responses = Vec::with_capacity(items.len());
    for (index, (label, _)) in items.iter().enumerate() {
        let segment_rect = Rect::from_min_size(
            egui::Pos2::new(rect.left() + 3.0 + index as f32 * segment, rect.top() + 3.0),
            Vec2::new(segment, height - 6.0),
        );
        let response = ui.interact(
            segment_rect,
            Id::unique(("view-segment", index)),
            Sense::click(),
        );
        response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, *label));
        responses.push(response);
    }
    let selected = items
        .iter()
        .position(|(_, view)| *view == current)
        .unwrap_or(0);
    let animated =
        ui.ctx()
            .animate_value_with_time(Id::unique("view-switch-pill"), selected as f32, 0.18);

    ui.painter().rect_filled(rect, 8, p.surface_soft);
    ui.painter().rect_stroke(
        rect,
        8,
        Stroke::new(1.0, p.border),
        egui::StrokeKind::Inside,
    );
    let pill = Rect::from_min_size(
        egui::Pos2::new(rect.left() + 3.0 + animated * segment, rect.top() + 3.0),
        Vec2::new(segment, height - 6.0),
    );
    ui.painter().rect_filled(pill, 6, p.surface_solid);
    ui.painter().rect_stroke(
        pill,
        6,
        Stroke::new(
            1.0,
            widgets::color_soft(p.ice, if p.dark { 130 } else { 110 }),
        ),
        egui::StrokeKind::Inside,
    );

    let hovered = responses.iter().position(|response| response.hovered());
    for (index, (label, _)) in items.iter().enumerate() {
        let center = egui::Pos2::new(
            rect.left() + 3.0 + index as f32 * segment + segment / 2.0,
            rect.center().y,
        );
        ui.painter().text(
            center,
            Align2::CENTER_CENTER,
            *label,
            FontId::proportional(12.5),
            if index == selected {
                p.ice
            } else if hovered == Some(index) {
                p.text
            } else {
                p.muted
            },
        );
    }
    if hovered.is_some() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    for (index, response) in responses.iter().enumerate() {
        if response.clicked() {
            let next = items[index].1;
            if next != current {
                return Some(next);
            }
        }
    }
    None
}

/// 顶栏设置等标准按钮：严格 30px 高度、8px 圆角，与分段器和主题切换齐平。
fn top_bar_action_button(ui: &mut Ui, label: &str, active: bool) -> egui::Response {
    let p = widgets::palette(ui);
    let resp = ui.add(
        Button::new(
            RichText::new(label)
                .size(12.0)
                .color(if active { p.ice } else { p.text }),
        )
        .fill(if active {
            widgets::color_soft(p.ice, if p.dark { 26 } else { 18 })
        } else {
            p.surface_soft
        })
        .stroke(Stroke::new(
            1.0,
            if active {
                widgets::color_soft(p.ice, if p.dark { 125 } else { 105 })
            } else {
                p.border
            },
        ))
        .corner_radius(8)
        .min_size(Vec2::new(54.0, 30.0)),
    );
    if resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    resp
}

/// 自绘矢量太阳/新月图标的主题切换按钮（30px 固定高度，杜绝字体缺字豆腐块）。
fn theme_toggle_button(ui: &mut Ui, mode: ThemeMode) -> egui::Response {
    let p = widgets::palette(ui);
    let label = mode.short_label();
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(72.0, 30.0), Sense::click());
    if ui.is_rect_visible(rect) {
        let fill = if resp.hovered() {
            p.surface_hover
        } else {
            p.surface_soft
        };
        let border = if resp.hovered() {
            p.border_strong
        } else {
            p.border
        };
        ui.painter().rect_filled(rect, 8, fill);
        ui.painter()
            .rect_stroke(rect, 8, Stroke::new(1.0, border), egui::StrokeKind::Inside);
        let icon_center = egui::pos2(rect.left() + 18.0, rect.center().y);
        widgets::paint_theme_icon(ui.painter(), icon_center, mode, p.amber);
        ui.painter().text(
            egui::pos2(rect.left() + 31.0, rect.center().y),
            Align2::LEFT_CENTER,
            label,
            FontId::proportional(12.0),
            p.text,
        );
    }
    if resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    resp
}

fn tab_chip(ui: &mut Ui, tab: &FolderTab, active: bool) -> (bool, bool) {
    let p = widgets::palette(ui);
    let (rect, response) = ui.allocate_exact_size(Vec2::new(182.0, 28.0), Sense::click());
    let close_rect = Rect::from_center_size(
        rect.right_center() - Vec2::new(14.0, 0.0),
        Vec2::new(20.0, 22.0),
    );
    let hover_pos = response.hover_pos();
    let close_hovered = hover_pos.is_some_and(|pos| close_rect.contains(pos));
    let dirty = tab.edit_is_dirty();
    let mut select = false;
    let mut close = false;

    if ui.is_rect_visible(rect) {
        let fill = if active {
            p.acrylic_surface
        } else if response.hovered() {
            p.surface_soft
        } else {
            Color32::TRANSPARENT
        };
        ui.painter().rect_filled(rect, 8, fill);
        if active || response.hovered() {
            ui.painter().rect_stroke(
                rect,
                8,
                Stroke::new(
                    1.0,
                    if active {
                        widgets::color_soft(p.ice, if p.dark { 115 } else { 95 })
                    } else {
                        p.border
                    },
                ),
                egui::StrokeKind::Inside,
            );
        }
        if active {
            ui.painter().rect_filled(
                Rect::from_min_size(
                    rect.left_bottom() + Vec2::new(14.0, -2.4),
                    Vec2::new(rect.width() - 28.0, 2.0),
                ),
                2,
                p.ice,
            );
        }

        let mut title_x = rect.left() + 10.0;
        if dirty {
            ui.painter()
                .circle_filled(rect.left_center() + Vec2::new(10.0, 0.0), 3.0, p.amber);
            title_x += 10.0;
        } else if tab.scanning {
            ui.painter().circle_stroke(
                rect.left_center() + Vec2::new(10.0, 0.0),
                3.0,
                Stroke::new(1.4, if tab.scan_queued { p.muted } else { p.teal }),
            );
            title_x += 10.0;
        }

        let text_clip = Rect::from_min_max(
            egui::Pos2::new(title_x, rect.top()),
            egui::Pos2::new(close_rect.left() - 4.0, rect.bottom()),
        );
        let mut job = egui::text::LayoutJob::simple_singleline(
            tab.display_title(),
            FontId::proportional(12.0),
            if active { p.text } else { p.muted },
        );
        job.wrap.max_width = text_clip.width().max(12.0);
        job.wrap.max_rows = 1;
        job.wrap.break_anywhere = false;
        job.wrap.overflow_character = Some('…');
        let galley = ui.ctx().fonts_mut(|f| f.layout_job(job));
        let text_pos = egui::Pos2::new(title_x, rect.center().y - galley.size().y * 0.5);
        ui.painter().with_clip_rect(text_clip).galley(
            text_pos,
            galley,
            if active { p.text } else { p.muted },
        );
        ui.painter().text(
            close_rect.center(),
            Align2::CENTER_CENTER,
            "×",
            FontId::proportional(13.5),
            if close_hovered {
                p.red
            } else if active {
                p.muted
            } else {
                p.coffee
            },
        );
    }

    if response.middle_clicked() {
        close = true;
    } else if response.clicked()
        && let Some(pos) = response.interact_pointer_pos()
    {
        if close_rect.contains(pos) {
            close = true;
        } else {
            select = true;
        }
    }

    let status = if dirty {
        i18n::tr(" · 有未保存修改", " · Unsaved changes")
    } else if tab.scanning {
        i18n::tr(" · 正在扫描", " · Scanning")
    } else {
        ""
    };
    let _ = response
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .hover_tip(format!("{}{}", tab.folder.display(), status));
    (select && !close, close)
}
