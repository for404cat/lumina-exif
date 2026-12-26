use std::time::Duration;

use eframe::egui::{
    self, Align2, Button, Frame, Id, Label, Margin, Order, ProgressBar, RichText, Stroke, Vec2,
};

use crate::i18n;
use crate::model::format_bytes;
use crate::platform;
use crate::widgets;

use super::helpers::{HoverTipExt, folder_title};
use super::{ExifStudioApp, TabAction, ToastKind};

impl ExifStudioApp {
    pub(super) fn show_toast(&mut self, ctx: &egui::Context) {
        let Some(toast) = &self.toast else {
            return;
        };
        let p = widgets::palette_ctx(ctx);
        let duration = match toast.kind {
            ToastKind::Error => Duration::from_secs(8),
            _ => Duration::from_secs(5),
        };
        if toast.created.elapsed() > duration {
            self.toast = None;
            return;
        }
        let color = match toast.kind {
            ToastKind::Info => p.ice,
            ToastKind::Success => p.green,
            ToastKind::Error => p.red,
        };
        let elapsed = toast.created.elapsed().as_secs_f32();
        let remaining = duration.as_secs_f32() - elapsed;
        let appear = (elapsed / 0.16).clamp(0.0, 1.0);
        let fade_out = (remaining / 0.25).clamp(0.0, 1.0);
        let opacity = appear.min(fade_out);
        if appear < 1.0 || fade_out < 1.0 {
            ctx.request_repaint_after(Duration::from_millis(16));
        } else {
            // 静态展示期 0 刷新，仅在临近淡出前精准唤醒一次
            let wait_until_fade = (remaining - 0.26).max(0.05);
            ctx.request_repaint_after(Duration::from_secs_f32(wait_until_fade));
        }
        egui::Area::new(Id::unique("exif-toast"))
            .anchor(Align2::RIGHT_BOTTOM, Vec2::new(-16.0, -38.0))
            .order(Order::Tooltip)
            .show(ctx, |ui| {
                ui.set_opacity(opacity);
                Frame::new()
                    .fill(p.acrylic_surface)
                    .stroke(Stroke::new(1.0, color))
                    .corner_radius(10)
                    .inner_margin(Margin::symmetric(13, 8))
                    .show(ui, |ui| {
                        ui.set_max_width(460.0);
                        ui.horizontal(|ui| {
                            ui.label(RichText::new("●").size(10.0).color(color));
                            ui.add(
                                Label::new(RichText::new(&toast.text).size(12.0).color(p.text))
                                    .wrap(),
                            );
                        });
                    });
            });
    }

    pub(super) fn show_unsaved_dialog(&mut self, ctx: &egui::Context) {
        let Some(pending) = &self.pending_action else {
            return;
        };
        let p = widgets::palette_ctx(ctx);
        let Some(tab) = self.tabs.iter().find(|tab| tab.id == pending.tab_id) else {
            self.pending_action = None;
            return;
        };
        let name = folder_title(&tab.folder);
        let action_label = match pending.action {
            TabAction::Select(_) => i18n::tr("切换文件", "switching files"),
            TabAction::Rescan => i18n::tr("重新扫描", "rescanning"),
            TabAction::ToggleRecursive => i18n::tr("切换子目录扫描", "toggling subfolders"),
            TabAction::Close => i18n::tr("关闭标签页", "closing this tab"),
            TabAction::CloseApp => i18n::tr("退出应用", "closing the application"),
        };
        let mut cancel = ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape));
        let mut discard = false;
        egui::Window::new(i18n::tr("未保存的修改", "Unsaved Changes"))
            .id(Id::unique("unsaved-dialog"))
            .collapsible(false)
            .resizable(false)
            .order(Order::Foreground)
            .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
            .fixed_size(Vec2::new(390.0, 132.0))
            .show(ctx, |ui| {
                ui.add_space(4.0);
                ui.label(
                    RichText::new(if i18n::is_en() {
                        format!("Tab \"{name}\" has unsaved EXIF edits.")
                    } else {
                        format!("标签页「{name}」中有未保存的 EXIF 修改。")
                    })
                    .size(13.0)
                    .color(p.text),
                );
                ui.label(
                    RichText::new(if i18n::is_en() {
                        format!("Continuing with {action_label} will discard them.")
                    } else {
                        format!("继续{action_label}将丢失这些修改。")
                    })
                    .size(11.5)
                    .color(p.muted),
                );
                ui.add_space(12.0);
                ui.horizontal(|ui| {
                    if ui
                        .add(Button::new(i18n::tr("取消", "Cancel")).fill(p.surface_soft))
                        .clicked()
                    {
                        cancel = true;
                    }
                    if ui
                        .add(
                            Button::new(
                                RichText::new(i18n::tr("放弃修改并继续", "Discard & Continue"))
                                    .color(p.on_accent),
                            )
                            .fill(p.red)
                            .stroke(Stroke::NONE),
                        )
                        .clicked()
                    {
                        discard = true;
                    }
                });
            });
        if cancel {
            self.pending_action = None;
        }
        if discard {
            self.perform_pending_action();
        }
    }

    pub(super) fn show_external_open_dialog(&mut self, ctx: &egui::Context) {
        let Some(path) = self.pending_open_video.clone() else {
            return;
        };
        let p = widgets::palette_ctx(ctx);
        let mut open = true;
        let mut cancel = ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape));
        let mut confirm = false;
        egui::Window::new(i18n::tr("用外部播放器打开", "Open in External Player"))
            .id(Id::unique("external-open-dialog"))
            .order(Order::Foreground)
            .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .default_width(420.0)
            .show(ctx, |ui| {
                ui.add_space(4.0);
                ui.label(
                    RichText::new(i18n::tr(
                        "将在系统默认播放器中打开该视频",
                        "This video will open in your system default player.",
                    ))
                    .size(13.5)
                    .strong()
                    .color(p.text),
                );
                ui.add_space(5.0);
                ui.add(
                    Label::new(
                        RichText::new(path.display().to_string())
                            .size(11.0)
                            .color(p.muted),
                    )
                    .truncate(),
                )
                .hover_tip(path.display().to_string());
                ui.add_space(12.0);
                ui.horizontal(|ui| {
                    if ui
                        .add(
                            Button::new(RichText::new(i18n::tr("打开", "Open")).color(p.on_accent))
                                .fill(p.ice)
                                .stroke(Stroke::NONE),
                        )
                        .clicked()
                    {
                        confirm = true;
                    }
                    if ui
                        .add(Button::new(i18n::tr("取消", "Cancel")).fill(p.surface_soft))
                        .clicked()
                    {
                        cancel = true;
                    }
                });
            });
        if confirm {
            platform::open_file(&path);
            self.pending_open_video = None;
            self.set_toast(
                ToastKind::Success,
                i18n::tr("已交给系统播放器打开", "Opened in system player"),
            );
        } else if cancel || !open {
            self.pending_open_video = None;
        }
    }

    /// 批量删除二次确认弹窗：检测 SMB/可移动盘回收站支持，不支持时禁用回收站并提供安全隔离区入口。
    pub(super) fn show_delete_dialog(&mut self, ctx: &egui::Context) {
        let Some(mut req) = self.pending_delete.clone() else {
            return;
        };
        let p = widgets::palette_ctx(ctx);
        let trash_unsupported = req.paths.iter().any(|path| !platform::supports_trash(path));
        let mut open = true;
        let mut cancel = ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape));
        let mut do_trash = false;
        let mut do_quarantine = false;
        let mut do_permanent = false;

        egui::Window::new(&req.title)
            .id(Id::unique("batch-delete-confirm-dialog"))
            .order(Order::Foreground)
            .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .default_width(500.0)
            .show(ctx, |ui| {
                ui.add_space(4.0);
                ui.label(
                    RichText::new(if i18n::is_en() {
                        format!(
                            "Delete {} selected files ({})?",
                            req.paths.len(),
                            format_bytes(req.total_bytes)
                        )
                    } else {
                        format!(
                            "确认删除已选择的 {} 个文件（共 {}）？",
                            req.paths.len(),
                            format_bytes(req.total_bytes)
                        )
                    })
                    .size(13.5)
                    .strong()
                    .color(p.text),
                );
                if trash_unsupported {
                    ui.add_space(6.0);
                    Frame::new()
                        .fill(widgets::color_soft(p.amber, if p.dark { 28 } else { 20 }))
                        .stroke(Stroke::new(1.0, p.amber))
                        .corner_radius(8)
                        .inner_margin(Margin::same(8))
                        .show(ui, |ui| {
                            ui.add(
                                Label::new(
                                    RichText::new(i18n::tr(
                                        "检测到网络共享 (SMB/UNC) 或无回收站的驱动器，已禁用「移至系统回收站」以防误删。推荐使用下方「安全移入隔离区」。",
                                        "SMB/network or removable drive without Recycle Bin detected. Move to Trash is disabled to prevent accidental permanent loss — use Quarantine instead.",
                                    ))
                                    .size(11.0)
                                    .color(p.amber),
                                )
                                .wrap(),
                            );
                        });
                }
                ui.add_space(6.0);
                Frame::new()
                    .fill(p.surface_soft)
                    .stroke(Stroke::new(1.0, p.border))
                    .corner_radius(8)
                    .inner_margin(Margin::same(9))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        for path in req.paths.iter().take(7) {
                            let name = path
                                .file_name()
                                .map(|n| n.to_string_lossy().to_string())
                                .unwrap_or_else(|| path.display().to_string());
                            ui.add(
                                Label::new(RichText::new(name).size(11.0).color(p.muted))
                                    .truncate(),
                            );
                        }
                        if req.paths.len() > 7 {
                            ui.label(
                                RichText::new(if i18n::is_en() {
                                    format!("… and {} more files", req.paths.len() - 7)
                                } else {
                                    format!("… 以及另外 {} 个文件", req.paths.len() - 7)
                                })
                                .size(10.5)
                                .color(p.coffee),
                            );
                        }
                    });
                ui.add_space(10.0);
                ui.checkbox(
                    &mut req.confirm_permanent,
                    RichText::new(i18n::tr(
                        "我已知晓彻底删除不可恢复（启用右侧「永久删除」）",
                        "I understand permanent deletion cannot be undone (enables Delete Permanently)",
                    ))
                    .size(11.0)
                    .color(p.red),
                );
                ui.add_space(12.0);
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = Vec2::new(7.0, 6.0);
                    if trash_unsupported
                        && ui
                            .add(
                                Button::new(
                                    RichText::new(i18n::tr(
                                        "安全移入隔离区（推荐）",
                                        "Move to Quarantine (Safe)",
                                    ))
                                    .size(12.5)
                                    .strong()
                                    .color(p.on_accent),
                                )
                                .fill(p.amber)
                                .stroke(Stroke::NONE),
                            )
                            .clicked()
                    {
                        do_quarantine = true;
                    }
                    if ui
                        .add_enabled(
                            !trash_unsupported,
                            Button::new(
                                RichText::new(i18n::tr(
                                    "移至系统回收站（推荐）",
                                    "Move to Trash (Recommended)",
                                ))
                                .size(12.5)
                                .strong()
                                .color(if trash_unsupported {
                                    p.muted
                                } else {
                                    p.on_accent
                                }),
                            )
                            .fill(if trash_unsupported {
                                p.surface_soft
                            } else {
                                p.ice
                            })
                            .stroke(Stroke::NONE),
                        )
                        .clicked()
                    {
                        do_trash = true;
                    }
                    if ui
                        .add_enabled(
                            req.confirm_permanent,
                            Button::new(
                                RichText::new(i18n::tr("彻底永久删除", "Delete Permanently"))
                                    .size(12.0)
                                    .color(if req.confirm_permanent {
                                        p.on_accent
                                    } else {
                                        p.muted
                                    }),
                            )
                            .fill(if req.confirm_permanent {
                                p.red
                            } else {
                                p.surface_soft
                            })
                            .stroke(Stroke::NONE),
                        )
                        .clicked()
                    {
                        do_permanent = true;
                    }
                    if ui
                        .add(Button::new(i18n::tr("取消", "Cancel")).fill(p.surface_soft))
                        .clicked()
                    {
                        cancel = true;
                    }
                });
            });

        if do_quarantine {
            self.pending_delete = None;
            self.start_quarantine_task(req.tab_id, req.paths);
        } else if do_trash || do_permanent {
            self.pending_delete = None;
            self.start_delete_task(req.tab_id, req.paths, do_permanent);
        } else if cancel || !open {
            self.pending_delete = None;
        } else {
            self.pending_delete = Some(req);
        }
    }

    pub(super) fn show_quarantine_dialog(&mut self, ctx: &egui::Context) {
        let Some(req) = self.pending_quarantine.clone() else {
            return;
        };
        let p = widgets::palette_ctx(ctx);
        let folder_name = self.settings.quarantine_folder.clone();
        let mut open = true;
        let mut cancel = ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape));
        let mut confirm = false;

        egui::Window::new(&req.title)
            .id(Id::unique("quarantine-confirm-dialog"))
            .order(Order::Foreground)
            .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .default_width(460.0)
            .show(ctx, |ui| {
                ui.add_space(4.0);
                ui.label(
                    RichText::new(if i18n::is_en() {
                        format!(
                            "Move {} photos ({}) into quarantine folder:",
                            req.paths.len(),
                            format_bytes(req.total_bytes)
                        )
                    } else {
                        format!(
                            "即将把 {} 张照片（共 {}）移入隔离文件夹：",
                            req.paths.len(),
                            format_bytes(req.total_bytes)
                        )
                    })
                    .size(13.0)
                    .color(p.text),
                );
                ui.add_space(4.0);
                widgets::pill(ui, &folder_name, p.amber);
                ui.add_space(6.0);
                ui.label(
                    RichText::new(i18n::tr(
                        "不会永久删除原文件，移出文件会保留原有相对目录结构，核对无误后再手动清理即可。",
                        "Originals are never permanently deleted. Relative subfolder layout is preserved for safe review.",
                    ))
                    .size(11.0)
                    .color(p.muted),
                );
                ui.add_space(8.0);
                Frame::new()
                    .fill(p.surface_soft)
                    .stroke(Stroke::new(1.0, p.border))
                    .corner_radius(8)
                    .inner_margin(Margin::same(8))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        for path in req.paths.iter().take(6) {
                            let name = path
                                .file_name()
                                .map(|n| n.to_string_lossy().to_string())
                                .unwrap_or_else(|| path.display().to_string());
                            ui.add(
                                Label::new(RichText::new(name).size(11.0).color(p.muted))
                                    .truncate(),
                            );
                        }
                        if req.paths.len() > 6 {
                            ui.label(
                                RichText::new(if i18n::is_en() {
                                    format!("… and {} more", req.paths.len() - 6)
                                } else {
                                    format!("… 以及另外 {} 张", req.paths.len() - 6)
                                })
                                .size(10.5)
                                .color(p.coffee),
                            );
                        }
                    });
                ui.add_space(12.0);
                ui.horizontal(|ui| {
                    if ui
                        .add(
                            Button::new(
                                RichText::new(i18n::tr("确认移入隔离区", "Move to Quarantine"))
                                    .size(12.5)
                                    .color(p.on_accent),
                            )
                            .fill(p.amber)
                            .stroke(Stroke::NONE),
                        )
                        .clicked()
                    {
                        confirm = true;
                    }
                    if ui
                        .add(Button::new(i18n::tr("取消", "Cancel")).fill(p.surface_soft))
                        .clicked()
                    {
                        cancel = true;
                    }
                });
            });

        if confirm {
            self.pending_quarantine = None;
            self.start_quarantine_task(req.tab_id, req.paths);
        } else if cancel || !open {
            self.pending_quarantine = None;
        }
    }

    pub(super) fn show_batch_exif_confirm_dialog(&mut self, ctx: &egui::Context) {
        let Some(req) = self.pending_batch_exif.clone() else {
            return;
        };
        let p = widgets::palette_ctx(ctx);
        let backup_on = self.settings.backup;
        let mut open = true;
        let mut cancel = ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape));
        let mut confirm = false;

        egui::Window::new(&req.summary_title)
            .id(Id::unique("batch-exif-confirm-dialog"))
            .order(Order::Foreground)
            .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .default_width(470.0)
            .show(ctx, |ui| {
                ui.add_space(4.0);
                ui.add(
                    Label::new(RichText::new(&req.summary_detail).size(12.5).color(p.text)).wrap(),
                );
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    widgets::pill(
                        ui,
                        &if i18n::is_en() {
                            format!("{} target file(s)", req.paths.len())
                        } else {
                            format!("共 {} 张目标照片", req.paths.len())
                        },
                        p.ice,
                    );
                    widgets::pill(
                        ui,
                        if backup_on {
                            i18n::tr("备份：开启 (.bak)", "Backup: ON (.bak)")
                        } else {
                            i18n::tr("备份：关闭（直接覆写）", "Backup: OFF (overwrite)")
                        },
                        if backup_on { p.green } else { p.amber },
                    );
                });
                ui.add_space(8.0);
                Frame::new()
                    .fill(p.surface_soft)
                    .stroke(Stroke::new(1.0, p.border))
                    .corner_radius(8)
                    .inner_margin(Margin::same(8))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        for path in req.paths.iter().take(6) {
                            let name = path
                                .file_name()
                                .map(|n| n.to_string_lossy().to_string())
                                .unwrap_or_else(|| path.display().to_string());
                            ui.add(
                                Label::new(RichText::new(name).size(11.0).color(p.muted))
                                    .truncate(),
                            );
                        }
                        if req.paths.len() > 6 {
                            ui.label(
                                RichText::new(if i18n::is_en() {
                                    format!("… and {} more", req.paths.len() - 6)
                                } else {
                                    format!("… 以及另外 {} 张", req.paths.len() - 6)
                                })
                                .size(10.5)
                                .color(p.coffee),
                            );
                        }
                    });
                ui.add_space(12.0);
                ui.horizontal(|ui| {
                    if widgets::btn_primary(ui, i18n::tr("确认执行", "Confirm & Run")).clicked()
                    {
                        confirm = true;
                    }
                    if widgets::btn_secondary(ui, i18n::tr("取消", "Cancel")).clicked() {
                        cancel = true;
                    }
                });
            });

        if confirm {
            self.pending_batch_exif = None;
            self.start_batch_exif_task(req.tab_id, req.paths, req.draft);
        } else if cancel || !open {
            self.pending_batch_exif = None;
        }
    }

    pub(super) fn show_background_task_modal(&mut self, ctx: &egui::Context) {
        let Some(task) = self.bg_task.as_ref() else {
            return;
        };
        let p = widgets::palette_ctx(ctx);
        let done = task.done.load(std::sync::atomic::Ordering::Relaxed);
        let total = task.total.max(1);
        let fraction = (done as f32 / total as f32).clamp(0.0, 1.0);
        let cancelling = task.cancel.load(std::sync::atomic::Ordering::Relaxed);
        let elapsed = task.started.elapsed().as_secs_f32();
        let mut request_cancel = false;

        egui::Window::new(&task.title)
            .id(Id::unique("background-task-progress-modal"))
            .order(Order::Foreground)
            .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
            .collapsible(false)
            .resizable(false)
            .fixed_size(Vec2::new(400.0, 132.0))
            .show(ctx, |ui| {
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    widgets::spinner(ui, 14.0);
                    ui.label(
                        RichText::new(if cancelling {
                            i18n::tr("正在取消，等待当前文件完成…", "Cancelling…").to_string()
                        } else if i18n::is_en() {
                            format!("Processing {done} / {total} ({elapsed:.1}s)")
                        } else {
                            format!("正在处理 {done} / {total}（{elapsed:.1}s）")
                        })
                        .size(12.5)
                        .color(p.text),
                    );
                });
                ui.add_space(10.0);
                ui.add(
                    ProgressBar::new(fraction)
                        .desired_height(6.0)
                        .fill(p.ice)
                        .animate(true),
                );
                ui.add_space(12.0);
                ui.horizontal(|ui| {
                    if ui
                        .add_enabled(
                            !cancelling,
                            Button::new(i18n::tr("取消任务", "Cancel Task")).fill(p.surface_soft),
                        )
                        .clicked()
                    {
                        request_cancel = true;
                    }
                });
            });

        if request_cancel {
            task.cancel
                .store(true, std::sync::atomic::Ordering::Relaxed);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui::{Align, Layout, Rect, ScrollArea, Sense, TextEdit};

    #[test]
    fn anchored_two_pane_modal_does_not_oscillate_horizontally() {
        let ctx = egui::Context::default();
        let mut raw = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(
                egui::Pos2::ZERO,
                Vec2::new(1440.0, 900.0),
            )),
            ..Default::default()
        };
        let mut rects = Vec::new();
        let mut tagline = String::new();
        for frame in 0..10 {
            raw.time = Some(frame as f64 * 0.016);
            raw.events = vec![egui::Event::PointerMoved(egui::pos2(
                520.0 + frame as f32 * 17.0,
                380.0 + frame as f32 * 9.0,
            ))];
            let mut win_rect = Rect::NOTHING;
            let mut out = ctx.run_ui(raw.clone(), |root| {
                let resp = egui::Window::new("EXIF Frame Watermark")
                    .id(Id::unique("test-frame-dialog-stable"))
                    .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
                    .collapsible(false)
                    .resizable(false)
                    .fixed_size(Vec2::new(860.0, 548.0))
                    .show(root.ctx(), |ui| {
                        ui.set_min_width(844.0);
                        ui.set_max_width(844.0);
                        ui.horizontal_top(|ui| {
                            ui.spacing_mut().item_spacing.x = 0.0;
                            ui.allocate_ui_with_layout(
                                Vec2::new(412.0, 506.0),
                                Layout::top_down(Align::Min),
                                |ui| {
                                    ui.set_min_width(412.0);
                                    ui.set_max_width(412.0);
                                    ui.allocate_exact_size(Vec2::new(394.0, 464.0), Sense::hover());
                                },
                            );
                            ui.add_space(14.0);
                            ui.allocate_ui_with_layout(
                                Vec2::new(418.0, 506.0),
                                Layout::top_down(Align::Min),
                                |ui| {
                                    ui.set_min_width(418.0);
                                    ui.set_max_width(418.0);
                                    ScrollArea::vertical()
                                        .id_salt("test-right-scroll")
                                        .max_width(418.0)
                                        .max_height(462.0)
                                        .auto_shrink([false, false])
                                        .show(ui, |ui| {
                                            ui.set_min_width(400.0);
                                            ui.set_max_width(400.0);
                                            ui.add(
                                                TextEdit::singleline(&mut tagline)
                                                    .desired_width(390.0),
                                            );
                                        });
                                },
                            );
                        });
                    });
                if let Some(inner) = resp {
                    win_rect = inner.response.rect;
                }
            });
            out.textures_delta.clear();
            rects.push(win_rect);
        }
        let baseline = rects[2];
        for (i, r) in rects.iter().enumerate().skip(3) {
            assert!(
                (r.left() - baseline.left()).abs() < 0.01
                    && (r.width() - baseline.width()).abs() < 0.01,
                "frame {i} oscillated: baseline={baseline:?}, current={r:?}"
            );
        }
    }
}
