use eframe::egui::{
    self, Align2, Color32, FontId, Frame, Id, Margin, Order, Rect, RichText, Sense, Stroke, Vec2,
};

use crate::i18n;
use crate::model::MediaKind;
use crate::platform;
use crate::widgets;

use super::ExifStudioApp;
use super::helpers::friendly_media_error;
use super::tab::FolderTab;

impl ExifStudioApp {
    pub(super) fn show_lightbox(&mut self, ctx: &egui::Context, tab: &mut FolderTab) {
        let Some(mut lb) = tab.lightbox.clone() else {
            return;
        };
        let Some(entry) = tab.selected_entry().cloned() else {
            tab.lightbox = None;
            return;
        };
        if entry.kind != MediaKind::Image {
            tab.lightbox = None;
            return;
        }

        let p = widgets::Palette::dark();
        let screen = ctx.content_rect();
        let mut close = false;
        let mut step: isize = 0;
        let mut toggle_star = false;
        let mut reveal = false;

        let paused = self.pending_action.is_some() || egui::Popup::is_any_open(ctx);
        if !paused {
            let esc = ctx.input_mut(|i| {
                i.consume_key(egui::Modifiers::NONE, egui::Key::Escape)
                    || i.consume_key(egui::Modifiers::ALT, egui::Key::ArrowLeft)
            }) || ctx.input(|i| i.pointer.button_clicked(egui::PointerButton::Extra1));
            let space = ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Space));
            let prev =
                ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowLeft));
            let next =
                ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowRight));
            let reset = ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Num0));
            let zoom_in = ctx.input_mut(|i| {
                i.consume_key(egui::Modifiers::NONE, egui::Key::Equals)
                    || i.consume_key(egui::Modifiers::SHIFT, egui::Key::Equals)
                    || i.consume_key(egui::Modifiers::NONE, egui::Key::Plus)
            });
            let zoom_out =
                ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Minus));
            let star_key = ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::S));
            let hud_key = ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::I));

            if esc || space {
                close = true;
            }
            if prev {
                step = -1;
            } else if next {
                step = 1;
            }
            if reset {
                lb.zoom = 1.0;
                lb.pan = Vec2::ZERO;
            }
            if zoom_in {
                lb.zoom = (lb.zoom * 1.25).clamp(0.25, 8.0);
            }
            if zoom_out {
                lb.zoom = (lb.zoom / 1.25).clamp(0.25, 8.0);
                if lb.zoom <= 1.01 {
                    lb.pan = Vec2::ZERO;
                }
            }
            if star_key {
                toggle_star = true;
            }
            if hud_key {
                lb.show_hud = !lb.show_hud;
            }
        }

        let auto_preferred = tab
            .vision_report
            .as_ref()
            .is_some_and(|report| report.preferred.contains(&entry.path));
        let is_fav = self.ratings.is_favorite(&entry.path, auto_preferred);

        egui::Area::new(Id::unique("exif-lightbox-overlay"))
            .order(Order::Foreground)
            .fixed_pos(screen.min)
            .interactable(true)
            .show(ctx, |ui| {
                ui.set_clip_rect(screen);
                let (bg_rect, response) =
                    ui.allocate_exact_size(screen.size(), Sense::click_and_drag());
                ui.painter().rect_filled(
                    bg_rect,
                    0,
                    Color32::from_rgba_unmultiplied(8, 10, 16, 242),
                );

                if response.hovered() {
                    let scroll_y = ui.ctx().input_mut(|i| {
                        let y = i.smooth_scroll_delta.y;
                        if i.smooth_scroll_delta != Vec2::ZERO {
                            i.smooth_scroll_delta = Vec2::ZERO;
                        }
                        y
                    });
                    if scroll_y.abs() > 0.1 {
                        let factor = (1.0 + scroll_y * 0.0025).clamp(0.75, 1.35);
                        lb.zoom = (lb.zoom * factor).clamp(0.25, 8.0);
                        if lb.zoom <= 1.01 {
                            lb.pan = Vec2::ZERO;
                        }
                    }
                }
                if response.dragged() && lb.zoom > 1.0 {
                    lb.pan += response.drag_delta();
                    ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
                } else if response.double_clicked() {
                    if (lb.zoom - 1.0).abs() < 0.05 {
                        lb.zoom = 2.0;
                    } else {
                        lb.zoom = 1.0;
                        lb.pan = Vec2::ZERO;
                    }
                }

                let canvas = bg_rect.shrink2(Vec2::new(48.0, 66.0));
                let mut drawn_img_rect: Option<Rect> = None;
                if let Some(texture) = &self.preview.texture {
                    let tex_size = texture.size_vec2();
                    let fit_scale = (canvas.width() / tex_size.x.max(1.0))
                        .min(canvas.height() / tex_size.y.max(1.0));
                    let display_size = tex_size * (fit_scale * lb.zoom);
                    let max_pan_x = ((display_size.x - canvas.width()) * 0.5).max(0.0);
                    let max_pan_y = ((display_size.y - canvas.height()) * 0.5).max(0.0);
                    lb.pan = Vec2::new(
                        lb.pan.x.clamp(-max_pan_x, max_pan_x),
                        lb.pan.y.clamp(-max_pan_y, max_pan_y),
                    );
                    let img_rect = Rect::from_center_size(canvas.center() + lb.pan, display_size);
                    drawn_img_rect = Some(img_rect);
                    ui.painter().with_clip_rect(bg_rect).image(
                        texture.id(),
                        img_rect,
                        Rect::from_min_max(egui::Pos2::ZERO, egui::Pos2::new(1.0, 1.0)),
                        Color32::WHITE,
                    );
                } else if self.preview.loading {
                    ui.put(
                        Rect::from_center_size(canvas.center(), Vec2::splat(32.0)),
                        egui::Spinner::new().size(28.0),
                    );
                } else if let Some(err) = &self.preview.error {
                    ui.painter().text(
                        canvas.center(),
                        Align2::CENTER_CENTER,
                        friendly_media_error(err),
                        FontId::proportional(14.0),
                        p.muted,
                    );
                }

                let top_rect = Rect::from_min_max(
                    screen.left_top() + Vec2::new(18.0, 14.0),
                    egui::pos2(screen.right() - 18.0, screen.top() + 58.0),
                );
                let bottom_rect = Rect::from_min_max(
                    egui::pos2(screen.left() + 18.0, screen.bottom() - 58.0),
                    screen.right_bottom() - Vec2::new(18.0, 12.0),
                );

                // 点击图片两侧空白处直接关闭返回（不拦截 HUD 栏与图片本体）
                if !paused
                    && response.clicked_by(egui::PointerButton::Primary)
                    && !response.double_clicked()
                    && let Some(pos) = response.interact_pointer_pos()
                {
                    let in_img = drawn_img_rect.is_some_and(|r| r.contains(pos));
                    let in_top = top_rect.contains(pos);
                    let in_bottom = lb.show_hud && bottom_rect.contains(pos);
                    if !in_img && !in_top && !in_bottom {
                        close = true;
                    }
                }

                ui.scope_builder(egui::UiBuilder::new().max_rect(top_rect), |ui| {
                    let zoom_pct = (lb.zoom * 100.0).round() as i32;
                    let mut reset_zoom = false;
                    Frame::new()
                        .fill(p.acrylic_surface)
                        .stroke(Stroke::new(1.0, p.border))
                        .corner_radius(10)
                        .inner_margin(Margin::symmetric(12, 6))
                        .show(ui, |ui| {
                            widgets::split_row(
                                ui,
                                28.0,
                                |ui| {
                                    ui.spacing_mut().item_spacing.x = 6.0;
                                    if widgets::btn_secondary(
                                        ui,
                                        i18n::tr("关闭 (Esc)", "Close (Esc)"),
                                    )
                                    .clicked()
                                    {
                                        close = true;
                                    }
                                    let star_resp = if is_fav {
                                        widgets::btn_tinted(
                                            ui,
                                            i18n::tr("★ 已星标", "★ Starred"),
                                            p.amber,
                                        )
                                    } else {
                                        widgets::btn_secondary(
                                            ui,
                                            i18n::tr("☆ 星标 (S)", "☆ Star (S)"),
                                        )
                                    };
                                    if star_resp.clicked() {
                                        toggle_star = true;
                                    }
                                    if widgets::btn_ghost(
                                        ui,
                                        i18n::tr("适应窗口 (0)", "Fit (0)"),
                                    )
                                    .clicked()
                                    {
                                        reset_zoom = true;
                                    }
                                    if widgets::btn_ghost(
                                        ui,
                                        i18n::tr("打开位置", "Show in Folder"),
                                    )
                                    .clicked()
                                    {
                                        reveal = true;
                                    }
                                },
                                |ui| {
                                    ui.spacing_mut().item_spacing.x = 6.0;
                                    ui.add(
                                        egui::Label::new(
                                            RichText::new(&entry.name)
                                                .size(13.5)
                                                .strong()
                                                .color(p.text),
                                        )
                                        .truncate(),
                                    );
                                    if let Some(res) = entry.resolution_label() {
                                        widgets::pill(ui, &res, p.coffee);
                                    }
                                    widgets::pill(ui, &format!("{zoom_pct}%"), p.ice);
                                },
                            );
                        });
                    if reset_zoom {
                        lb.zoom = 1.0;
                        lb.pan = Vec2::ZERO;
                    }
                });

                if lb.show_hud {
                    ui.scope_builder(egui::UiBuilder::new().max_rect(bottom_rect), |ui| {
                        Frame::new()
                            .fill(p.acrylic_surface)
                            .stroke(Stroke::new(1.0, p.border))
                            .corner_radius(10)
                            .inner_margin(Margin::symmetric(12, 6))
                            .show(ui, |ui| {
                                widgets::split_row(
                                    ui,
                                    28.0,
                                    |ui| {
                                        ui.add(
                                            egui::Label::new(
                                                RichText::new(i18n::tr(
                                                    "滚轮缩放 · 双击 2× · 点击空白/侧键/Esc 返回",
                                                    "Wheel zoom · Double-click 2× · Click margin / Back / Esc to close",
                                                ))
                                                .size(10.5)
                                                .color(p.coffee),
                                            )
                                            .truncate(),
                                        );
                                    },
                                    |ui| {
                                        ui.spacing_mut().item_spacing.x = 6.0;
                                        if widgets::btn_secondary(
                                            ui,
                                            i18n::tr("← 上一张", "← Prev"),
                                        )
                                        .clicked()
                                        {
                                            step = -1;
                                        }
                                        if widgets::btn_secondary(
                                            ui,
                                            i18n::tr("下一张 →", "Next →"),
                                        )
                                        .clicked()
                                        {
                                            step = 1;
                                        }
                                        ui.add_space(6.0);
                                        let mut facts = vec![entry.size_label()];
                                        if let Some(cam) = entry.camera_label() {
                                            facts.push(cam);
                                        }
                                        if let Some(exp) =
                                            entry.image.as_ref().and_then(|i| i.exposure_label())
                                        {
                                            facts.push(exp);
                                        }
                                        ui.add(
                                            egui::Label::new(
                                                RichText::new(facts.join("  ·  "))
                                                    .size(11.5)
                                                    .color(p.muted),
                                            )
                                            .truncate(),
                                        );
                                    },
                                );
                            });
                    });
                }
            });

        if toggle_star {
            self.ratings.toggle(&entry.path, auto_preferred);
            tab.filter_dirty = true;
            tab.favorites_dirty = true;
        }
        if reveal {
            platform::reveal_in_file_manager(&entry.path);
        }
        if step != 0 && self.step_filtered_image_selection(tab, step) {
            lb.zoom = 1.0;
            lb.pan = Vec2::ZERO;
        }
        tab.lightbox = if close { None } else { Some(lb) };
    }
}
