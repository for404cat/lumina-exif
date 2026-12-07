use std::collections::HashSet;
use std::path::PathBuf;
use std::time::Duration;

use eframe::egui::{
    self, Align2, Button, Frame, Id, Label, Margin, Order, RichText, Sense, Stroke, TextEdit, Vec2,
};

use crate::i18n;
use crate::model::format_bytes;
use crate::platform;
use crate::widgets;

use super::helpers::{HoverTipExt, folder_title, quarantine_files};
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
            TabAction::Close => i18n::tr("关闭标签页", "closing this tab"),
        };
        let mut cancel = false;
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
        let mut cancel = false;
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

    /// 批量删除二次确认弹窗：默认推荐移入系统回收站（可恢复），显式勾选后可永久删除。
    pub(super) fn show_delete_dialog(&mut self, ctx: &egui::Context) {
        let Some(mut req) = self.pending_delete.clone() else {
            return;
        };
        let p = widgets::palette_ctx(ctx);
        let mut open = true;
        let mut cancel = false;
        let mut do_trash = false;
        let mut do_permanent = false;

        egui::Window::new(&req.title)
            .id(Id::unique("batch-delete-confirm-dialog"))
            .order(Order::Foreground)
            .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .default_width(480.0)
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
                ui.horizontal(|ui| {
                    if ui
                        .add(
                            Button::new(
                                RichText::new(i18n::tr(
                                    "移至系统回收站（推荐）",
                                    "Move to Trash (Recommended)",
                                ))
                                .size(12.5)
                                .strong()
                                .color(p.on_accent),
                            )
                            .fill(p.ice)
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

        if do_trash || do_permanent {
            self.pending_delete = None;
            let mut deleted = Vec::new();
            let mut failed: Vec<(PathBuf, String)> = Vec::new();
            for path in &req.paths {
                let res = if do_permanent {
                    std::fs::remove_file(path).map_err(|e| format!("永久删除失败：{e}"))
                } else {
                    platform::move_to_trash(path)
                };
                match res {
                    Ok(()) => deleted.push(path.clone()),
                    Err(err) => failed.push((path.clone(), err)),
                }
            }
            if !deleted.is_empty() {
                if let Some(tab_idx) = self.tabs.iter().position(|t| t.id == req.tab_id) {
                    for path in &deleted {
                        if let Some(entry) = self.tabs[tab_idx].entry_by_path(path).cloned() {
                            self.invalidate_entry_visuals(&entry);
                        }
                        self.meta_cache.forget(path);
                    }
                    let removed: HashSet<PathBuf> = deleted.iter().cloned().collect();
                    self.tabs[tab_idx].remove_paths(&removed);
                    self.api_dirty = true;
                }
            }
            let verb = if do_permanent {
                i18n::tr("彻底删除", "Permanently deleted")
            } else {
                i18n::tr("移入回收站", "Moved to Trash")
            };
            if failed.is_empty() {
                self.set_toast(
                    ToastKind::Success,
                    if i18n::is_en() {
                        format!("{verb} {} files", deleted.len())
                    } else {
                        format!("已{verb} {} 个文件", deleted.len())
                    },
                );
            } else {
                self.set_toast(
                    ToastKind::Error,
                    if i18n::is_en() {
                        format!(
                            "{verb} {}, {} failed ({})",
                            deleted.len(),
                            failed.len(),
                            failed[0].1
                        )
                    } else {
                        format!(
                            "{verb} {} 个，{} 个失败（{}）",
                            deleted.len(),
                            failed.len(),
                            failed[0].1
                        )
                    },
                );
            }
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
        let mut cancel = false;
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
            if let Some(tab_idx) = self.tabs.iter().position(|t| t.id == req.tab_id) {
                let root = self.tabs[tab_idx].folder.clone();
                let (dest, moved, failed) = quarantine_files(&root, &folder_name, &req.paths);
                if !moved.is_empty() {
                    let removed: HashSet<PathBuf> = moved.iter().cloned().collect();
                    self.tabs[tab_idx].remove_paths(&removed);
                    self.api_dirty = true;
                }
                if failed.is_empty() {
                    self.set_toast(
                        ToastKind::Success,
                        if i18n::is_en() {
                            format!("Moved {} photos to {}", moved.len(), dest.display())
                        } else {
                            format!("已安全移出 {} 张照片到 {}", moved.len(), dest.display())
                        },
                    );
                } else {
                    self.set_toast(
                        ToastKind::Error,
                        if i18n::is_en() {
                            format!(
                                "Moved {}, {} failed ({})",
                                moved.len(),
                                failed.len(),
                                failed[0].1
                            )
                        } else {
                            format!(
                                "移出 {} 张，{} 张失败（{}）",
                                moved.len(),
                                failed.len(),
                                failed[0].1
                            )
                        },
                    );
                }
            }
        } else if cancel || !open {
            self.pending_quarantine = None;
        }
    }

    pub(super) fn show_watermark_dialog(&mut self, ctx: &egui::Context) {
        let robust = self.settings.watermark_robust;
        let Some(dialog) = self.watermark_dialog.as_mut() else {
            return;
        };
        let p = widgets::palette_ctx(ctx);
        let mut open = true;
        let mut embed_clicked = false;
        let mut extract_clicked = false;
        let busy = dialog.busy;
        egui::Window::new(i18n::tr("隐写水印", "Invisible Watermark"))
            .id(Id::unique("watermark-dialog"))
            .order(Order::Foreground)
            .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .default_width(540.0)
            .show(ctx, |ui| {
                ui.label(
                    RichText::new(i18n::tr("文件", "File"))
                        .size(10.5)
                        .color(p.coffee),
                );
                ui.add(
                    Label::new(
                        RichText::new(dialog.path.display().to_string())
                            .size(11.5)
                            .color(p.text),
                    )
                    .truncate(),
                )
                .on_hover_text(dialog.path.display().to_string());
                ui.add_space(6.0);
                ui.label(
                    RichText::new(i18n::tr("输出子文件夹", "Output Subfolder"))
                        .size(11.0)
                        .color(p.muted),
                );
                ui.add(
                    TextEdit::singleline(&mut dialog.folder)
                        .hint_text("watermarked")
                        .desired_width(220.0),
                );
                ui.add_space(8.0);
                ui.label(
                    RichText::new(i18n::tr("水印内容", "Watermark Text"))
                        .size(11.0)
                        .color(p.muted),
                );
                ui.add(
                    TextEdit::singleline(&mut dialog.text)
                        .hint_text(i18n::tr(
                            "例如：© 2026 摄影作者 · 禁止转载",
                            "e.g. © 2026 Photographer · All Rights Reserved",
                        ))
                        .char_limit(4096)
                        .desired_width(f32::INFINITY),
                );
                ui.add_space(6.0);
                ui.label(
                    RichText::new(i18n::tr("口令（可选）", "Passphrase (optional)"))
                        .size(11.0)
                        .color(p.muted),
                );
                ui.add(
                    TextEdit::singleline(&mut dialog.passphrase)
                        .password(true)
                        .hint_text(i18n::tr(
                            "识别时必须输入相同口令",
                            "Same passphrase required for extraction",
                        ))
                        .desired_width(f32::INFINITY),
                );
                ui.add_space(6.0);
                ui.label(
                    RichText::new(if robust {
                        i18n::tr(
                            "写入生成 8-bit PNG 副本（不改原图）：已启用 v2 抗裁剪分块隐写 + 多尺度抗调色/抗镜像/抗二创视觉指纹。",
                            "Writes an 8-bit PNG copy (original untouched): v2 tiled crop-resilient LSB + multi-scale color/mirror/remix visual index enabled.",
                        )
                    } else {
                        i18n::tr(
                            "写入生成 8-bit PNG 副本（不改原图）：标准隐写模式（可在「设置 → 工作流与水印」开启 v2 抗裁剪与抗二创增强）。",
                            "Writes an 8-bit PNG copy (original untouched): standard mode (enable v2 crop & remix resilience in Settings → Workflow).",
                        )
                    })
                    .size(10.5)
                    .color(p.coffee),
                );
                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    if ui
                        .add_enabled(
                            !busy && !dialog.text.trim().is_empty(),
                            Button::new(
                                RichText::new(i18n::tr("写入水印副本", "Embed Watermark"))
                                    .size(12.5)
                                    .color(p.on_accent),
                            )
                            .fill(p.ice)
                            .stroke(Stroke::NONE),
                        )
                        .clicked()
                    {
                        embed_clicked = true;
                    }
                    if ui
                        .add_enabled(
                            !busy,
                            Button::new(
                                RichText::new(i18n::tr("识别水印", "Detect Watermark")).size(12.5),
                            )
                            .fill(p.surface_soft),
                        )
                        .clicked()
                    {
                        extract_clicked = true;
                    }
                    if busy {
                        ui.spinner();
                        ui.label(
                            RichText::new(i18n::tr("处理中…", "Working…"))
                                .size(11.0)
                                .color(p.muted),
                        );
                    }
                });
                if let Some((success, message)) = &dialog.message {
                    ui.add_space(6.0);
                    ui.label(
                        RichText::new(message)
                            .size(11.0)
                            .color(if *success { p.green } else { p.red }),
                    );
                }
                if let Some(output) = &dialog.output_path {
                    ui.add_space(5.0);
                    let response = ui
                        .add(
                            Label::new(
                                RichText::new(output.display().to_string())
                                    .size(10.5)
                                    .color(p.ice)
                                    .underline(),
                            )
                            .sense(Sense::click())
                            .wrap(),
                        )
                        .on_hover_text(i18n::tr("点击打开输出文件夹", "Click to open output folder"));
                    if response.clicked()
                        && let Some(parent) = output.parent()
                    {
                        platform::open_directory(parent);
                    }
                }
                if let Some(text) = &dialog.extracted {
                    ui.add_space(6.0);
                    let mut text = text.clone();
                    ui.add(
                        TextEdit::multiline(&mut text)
                            .interactive(false)
                            .desired_rows(3)
                            .desired_width(f32::INFINITY),
                    );
                }
            });
        if !open {
            self.watermark_dialog = None;
            return;
        }
        if embed_clicked {
            self.start_watermark_embed();
        }
        if extract_clicked {
            self.start_watermark_extract();
        }
    }
}
