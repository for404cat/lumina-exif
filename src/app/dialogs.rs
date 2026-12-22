use std::collections::HashSet;
use std::path::PathBuf;
use std::time::Duration;

use eframe::egui::{
    self, Align, Align2, Button, Color32, Frame, Id, Label, Layout, Margin, Order, Rect, RichText,
    ScrollArea, Sense, Stroke, TextEdit, Vec2,
};

use crate::frame_watermark::{
    self, BrandLogoRule, DualWatermarkFormat, FrameOutputResolution, FrameStyle, ResolvedLogo,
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
                        widgets::spinner(ui, 15.0);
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

    pub(super) fn show_frame_dialog(&mut self, ctx: &egui::Context) {
        if self.frame_dialog.is_none() {
            return;
        }
        let p = widgets::palette_ctx(ctx);
        let logo_settings_snapshot = self.settings.frame_logo.clone();
        let brand_rule_count = logo_settings_snapshot.brand_rules.len();
        let mut open = true;
        let mut export_single = false;
        let mut export_batch = false;
        let mut open_logo_settings = false;
        let mut quick_upload_brand: Option<String> = None;
        let mut quick_upload_private = false;

        let Some(dialog) = self.frame_dialog.as_mut() else {
            return;
        };
        let detected_brand =
            frame_watermark::detected_brand_keyword(&dialog.meta.make, &dialog.meta.model);
        let mut effective_logo = logo_settings_snapshot;
        effective_logo.only_private_logo = dialog.only_private_logo;
        let resolved_logo =
            frame_watermark::resolve_logo(&effective_logo, &dialog.meta.make, &dialog.meta.model);
        let target_count = dialog.targets.len();
        let busy = dialog.export_busy;

        const WIN_W: f32 = 860.0;
        const WIN_H: f32 = 548.0;
        const CONTENT_W: f32 = 844.0;
        const LEFT_W: f32 = 412.0;
        const GAP_W: f32 = 14.0;
        const RIGHT_W: f32 = CONTENT_W - LEFT_W - GAP_W; // 418.0
        const RIGHT_INNER_W: f32 = RIGHT_W - 18.0; // 为滚动条留出恒定余量，彻底杜绝横向宽度震荡

        egui::Window::new(i18n::tr("EXIF 画框水印（自定义商标）", "EXIF Frame Watermark"))
            .id(Id::unique("frame-watermark-dialog"))
            .order(Order::Foreground)
            .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .fixed_size(Vec2::new(WIN_W, WIN_H))
            .show(ctx, |ui| {
                ui.set_min_width(CONTENT_W);
                ui.set_max_width(CONTENT_W);
                ui.horizontal_top(|ui| {
                    ui.spacing_mut().item_spacing.x = 0.0;

                    // 左栏：硬锁 412px 宽，实时预览
                    ui.allocate_ui_with_layout(
                        Vec2::new(LEFT_W, 506.0),
                        Layout::top_down(Align::Min),
                        |ui| {
                            ui.spacing_mut().item_spacing.x = 8.0;
                            ui.set_min_width(LEFT_W);
                            ui.set_max_width(LEFT_W);
                            ui.horizontal(|ui| {
                                ui.set_width(LEFT_W);
                                ui.label(
                                    RichText::new(i18n::tr("实时预览", "Live Preview"))
                                        .size(13.0)
                                        .strong()
                                        .color(p.text),
                                );
                                if dialog.preview_busy {
                                    widgets::spinner(ui, 14.0);
                                }
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    let name = dialog
                                        .primary_path
                                        .file_name()
                                        .map(|n| n.to_string_lossy().into_owned())
                                        .unwrap_or_default();
                                    ui.add(
                                        Label::new(
                                            RichText::new(name).size(10.5).color(p.coffee),
                                        )
                                        .truncate(),
                                    );
                                });
                            });
                            ui.add_space(6.0);
                            Frame::new()
                                .fill(p.media_well)
                                .stroke(Stroke::new(1.0, p.border))
                                .corner_radius(10)
                                .inner_margin(Margin::same(8))
                                .show(ui, |ui| {
                                    let box_size = Vec2::new(LEFT_W - 18.0, 464.0);
                                    let (rect, _) =
                                        ui.allocate_exact_size(box_size, Sense::hover());
                                    if let Some(tex) = &dialog.preview_texture {
                                        let ts = tex.size_vec2();
                                        let scale = (rect.width() / ts.x.max(1.0))
                                            .min(rect.height() / ts.y.max(1.0));
                                        let fitted =
                                            Rect::from_center_size(rect.center(), ts * scale);
                                        ui.painter().image(
                                            tex.id(),
                                            fitted,
                                            Rect::from_min_max(
                                                egui::Pos2::ZERO,
                                                egui::Pos2::new(1.0, 1.0),
                                            ),
                                            Color32::WHITE,
                                        );
                                    } else {
                                        ui.painter().text(
                                            rect.center(),
                                            Align2::CENTER_CENTER,
                                            i18n::tr(
                                                "正在渲染画框预览…",
                                                "Rendering frame preview…",
                                            ),
                                            egui::FontId::proportional(12.5),
                                            p.muted,
                                        );
                                    }
                                });
                        },
                    );

                    ui.add_space(GAP_W);

                    // 右栏：硬锁 418px 宽，画框风格、商标模式与明暗双水印选项
                    ui.allocate_ui_with_layout(
                        Vec2::new(RIGHT_W, 506.0),
                        Layout::top_down(Align::Min),
                        |ui| {
                            ui.spacing_mut().item_spacing.x = 8.0;
                            ui.set_min_width(RIGHT_W);
                            ui.set_max_width(RIGHT_W);
                            ScrollArea::vertical()
                                .id_salt("frame-dialog-controls")
                                .max_width(RIGHT_W)
                                .max_height(462.0)
                                .auto_shrink([false, false])
                                .show(ui, |ui| {
                                    ui.set_min_width(RIGHT_INNER_W);
                                    ui.set_max_width(RIGHT_INNER_W);

                                    ui.label(
                                        RichText::new(i18n::tr(
                                            "画框风格预设",
                                            "Frame Style Preset",
                                        ))
                                        .size(12.0)
                                        .strong()
                                        .color(p.text),
                                    );
                                    ui.add_space(4.0);
                                    ui.horizontal_wrapped(|ui| {
                                        ui.spacing_mut().item_spacing = Vec2::new(6.0, 6.0);
                                        for style in FrameStyle::ALL {
                                            if widgets::segment_chip(
                                                ui,
                                                style.label(),
                                                dialog.style == style,
                                            )
                                            .clicked()
                                            {
                                                dialog.style = style;
                                                dialog.preview_dirty = true;
                                            }
                                        }
                                    });

                                    ui.add_space(10.0);
                                    ui.label(
                                        RichText::new(i18n::tr("商标与徽标", "Logo & Emblem"))
                                            .size(12.0)
                                            .strong()
                                            .color(p.text),
                                    );
                                    ui.add_space(4.0);
                                    let priv_color = if dialog.only_private_logo {
                                        p.amber
                                    } else {
                                        p.text
                                    };
                                    if ui
                                        .checkbox(
                                            &mut dialog.only_private_logo,
                                            RichText::new(i18n::tr(
                                                "仅使用私有 Logo（无视相机型号统一覆盖）",
                                                "Private Logo Only (override all camera brands)",
                                            ))
                                            .size(11.5)
                                            .color(priv_color),
                                        )
                                        .changed()
                                    {
                                        dialog.preview_dirty = true;
                                    }
                                    ui.add_space(4.0);
                                    let (status_text, status_color) = if dialog.only_private_logo {
                                        match &resolved_logo {
                                            ResolvedLogo::CustomImage(path) => {
                                                let fname = path
                                                    .file_name()
                                                    .map(|n| n.to_string_lossy().into_owned())
                                                    .unwrap_or_default();
                                                (
                                                    if i18n::is_en() {
                                                        format!("Active: private logo ({fname})")
                                                    } else {
                                                        format!("当前生效：私有 Logo（{fname}）")
                                                    },
                                                    p.amber,
                                                )
                                            }
                                            _ => (
                                                i18n::tr(
                                                    "尚未上传私有 Logo（当前隐藏徽章）",
                                                    "No private logo uploaded yet (emblem hidden)",
                                                )
                                                .to_string(),
                                                p.coffee,
                                            ),
                                        }
                                    } else {
                                        let brand_prefix = match &detected_brand {
                                            Some(b) => {
                                                if i18n::is_en() {
                                                    format!("Detected: {b}")
                                                } else {
                                                    format!("识别品牌：{b}")
                                                }
                                            }
                                            None => i18n::tr(
                                                "未检出机身品牌",
                                                "No camera brand detected",
                                            )
                                            .to_string(),
                                        };
                                        match &resolved_logo {
                                            ResolvedLogo::CustomImage(path) => {
                                                let fname = path
                                                    .file_name()
                                                    .map(|n| n.to_string_lossy().into_owned())
                                                    .unwrap_or_default();
                                                (
                                                    if i18n::is_en() {
                                                        format!("{brand_prefix} → custom {fname}")
                                                    } else {
                                                        format!("{brand_prefix} → 自定义商标 {fname}")
                                                    },
                                                    p.green,
                                                )
                                            }
                                            ResolvedLogo::Parody(badge) => (
                                                if i18n::is_en() {
                                                    format!("{brand_prefix} → {}", badge.label())
                                                } else {
                                                    format!("{brand_prefix} → 内置「{}」", badge.label())
                                                },
                                                if detected_brand.is_some() {
                                                    p.ice
                                                } else {
                                                    p.coffee
                                                },
                                            ),
                                            ResolvedLogo::None => (
                                                if i18n::is_en() {
                                                    format!("{brand_prefix} → text only")
                                                } else {
                                                    format!("{brand_prefix} → 纯文字（无徽章）")
                                                },
                                                p.coffee,
                                            ),
                                        }
                                    };
                                    ui.add(
                                        Label::new(
                                            RichText::new(status_text)
                                                .size(11.0)
                                                .color(status_color),
                                        )
                                        .truncate(),
                                    );
                                    ui.add_space(4.0);
                                    ui.horizontal(|ui| {
                                        ui.set_width(RIGHT_INNER_W);
                                        if dialog.only_private_logo {
                                            if widgets::btn_secondary(
                                                ui,
                                                i18n::tr("上传私有 Logo…", "Upload Private Logo…"),
                                            )
                                            .clicked()
                                            {
                                                quick_upload_private = true;
                                            }
                                        } else if let Some(brand) = &detected_brand {
                                            let btn_text = if i18n::is_en() {
                                                format!("Set Logo for {brand}…")
                                            } else {
                                                format!("为 {brand} 上传商标…")
                                            };
                                            if widgets::btn_secondary(ui, &btn_text).clicked() {
                                                quick_upload_brand = Some(brand.clone());
                                            }
                                        }
                                        ui.with_layout(
                                            Layout::right_to_left(Align::Center),
                                            |ui| {
                                                let manage_label = if brand_rule_count > 0 {
                                                    if i18n::is_en() {
                                                        format!("Manage Logos ({brand_rule_count})…")
                                                    } else {
                                                        format!("管理商标 ({brand_rule_count})…")
                                                    }
                                                } else {
                                                    i18n::tr("管理商标…", "Manage Logos…")
                                                        .to_string()
                                                };
                                                if widgets::btn_ghost(ui, &manage_label).clicked() {
                                                    open_logo_settings = true;
                                                }
                                            },
                                        );
                                    });

                                    ui.add_space(10.0);
                                    ui.label(
                                        RichText::new(i18n::tr("参数与文案", "Metadata & Tagline"))
                                            .size(12.0)
                                            .strong()
                                            .color(p.text),
                                    );
                                    ui.add_space(4.0);
                                    ui.horizontal(|ui| {
                                        if ui
                                            .checkbox(
                                                &mut dialog.show_lens,
                                                RichText::new(i18n::tr(
                                                    "显示镜头信息",
                                                    "Show Lens",
                                                ))
                                                .size(11.5),
                                            )
                                            .changed()
                                        {
                                            dialog.preview_dirty = true;
                                        }
                                        ui.add_space(10.0);
                                        if ui
                                            .checkbox(
                                                &mut dialog.show_date,
                                                RichText::new(i18n::tr(
                                                    "显示拍摄时间",
                                                    "Show Date",
                                                ))
                                                .size(11.5),
                                            )
                                            .changed()
                                        {
                                            dialog.preview_dirty = true;
                                        }
                                    });
                                    ui.add_space(5.0);
                                    if ui
                                        .add(
                                            TextEdit::singleline(&mut dialog.custom_tagline)
                                                .hint_text(i18n::tr(
                                                    "自定义副标题/签名（留空则自动读取 EXIF 镜头）",
                                                    "Custom tagline / credit (blank uses EXIF lens)",
                                                ))
                                                .desired_width(RIGHT_INNER_W - 10.0),
                                        )
                                        .changed()
                                    {
                                        dialog.preview_dirty = true;
                                    }

                                    ui.add_space(10.0);
                                    ui.label(
                                        RichText::new(i18n::tr("导出分辨率", "Output Resolution"))
                                            .size(12.0)
                                            .strong()
                                            .color(p.text),
                                    );
                                    ui.add_space(4.0);
                                    ui.horizontal_wrapped(|ui| {
                                        ui.spacing_mut().item_spacing = Vec2::new(6.0, 5.0);
                                        for res in FrameOutputResolution::ALL {
                                            if widgets::segment_chip(
                                                ui,
                                                res.label(),
                                                dialog.output_resolution == res,
                                            )
                                            .clicked()
                                            {
                                                dialog.output_resolution = res;
                                            }
                                        }
                                    });

                                    ui.add_space(10.0);
                                    ui.horizontal(|ui| {
                                        ui.label(
                                            RichText::new(i18n::tr(
                                                "输出子文件夹",
                                                "Output Folder",
                                            ))
                                            .size(11.5)
                                            .color(p.muted),
                                        );
                                        ui.add(
                                            TextEdit::singleline(&mut dialog.folder)
                                                .hint_text("framed")
                                                .desired_width(170.0),
                                        );
                                    });

                                    ui.add_space(10.0);
                                    Frame::new()
                                        .fill(p.surface_soft)
                                        .stroke(Stroke::new(1.0, p.border))
                                        .corner_radius(8)
                                        .inner_margin(Margin::same(8))
                                        .show(ui, |ui| {
                                            let box_w = RIGHT_INNER_W - 18.0;
                                            ui.set_min_width(box_w);
                                            ui.set_max_width(box_w);
                                            ui.checkbox(
                                                &mut dialog.embed_invisible,
                                                RichText::new(i18n::tr(
                                                    "明暗双水印：同步嵌入 v2 抗裁剪/抗二创暗水印",
                                                    "Dual Watermark: embed v2 crop-resilient watermark",
                                                ))
                                                .size(11.0)
                                                .color(p.text),
                                            );
                                            if dialog.embed_invisible {
                                                ui.add_space(5.0);
                                                ui.horizontal_wrapped(|ui| {
                                                    ui.spacing_mut().item_spacing =
                                                        Vec2::new(6.0, 5.0);
                                                    for fmt in DualWatermarkFormat::ALL {
                                                        if widgets::segment_chip(
                                                            ui,
                                                            fmt.label(),
                                                            dialog.dual_format == fmt,
                                                        )
                                                        .clicked()
                                                        {
                                                            dialog.dual_format = fmt;
                                                        }
                                                    }
                                                });
                                                ui.add_space(4.0);
                                                let fmt_tip = match dialog.dual_format {
                                                    DualWatermarkFormat::LightJpeg => i18n::tr(
                                                        "体积与原图相当，写入多尺度视觉指纹抗裁剪/转发溯源（推荐发微信/QQ）",
                                                        "Compact JPEG with multi-scale visual fingerprint (best for sharing)",
                                                    ),
                                                    DualWatermarkFormat::LosslessPng => i18n::tr(
                                                        "额外写入像素 LSB 支持离线提取；原图无损 PNG 体积较大，分享建议切 2560px",
                                                        "Adds offline pixel LSB; full-res PNG is large — use 2560px for sharing",
                                                    ),
                                                };
                                                ui.add(
                                                    Label::new(
                                                        RichText::new(fmt_tip)
                                                            .size(10.0)
                                                            .color(p.coffee),
                                                    )
                                                    .wrap(),
                                                );
                                                ui.add_space(5.0);
                                                ui.add(
                                                    TextEdit::singleline(
                                                        &mut dialog.invisible_text,
                                                    )
                                                    .hint_text(i18n::tr(
                                                        "暗水印版权文本（如 © 2026 作者）",
                                                        "Invisible copyright text",
                                                    ))
                                                    .desired_width(box_w - 8.0),
                                                );
                                                ui.add_space(4.0);
                                                ui.add(
                                                    TextEdit::singleline(
                                                        &mut dialog.invisible_passphrase,
                                                    )
                                                    .password(true)
                                                    .hint_text(i18n::tr(
                                                        "暗水印口令（可选）",
                                                        "Passphrase (optional)",
                                                    ))
                                                    .desired_width(box_w - 8.0),
                                                );
                                            }
                                        });

                                    if let Some((ok, msg)) = &dialog.message {
                                        ui.add_space(6.0);
                                        ui.label(
                                            RichText::new(msg)
                                                .size(11.0)
                                                .color(if *ok { p.green } else { p.red }),
                                        );
                                    }
                                    if let Some(out) = &dialog.last_output {
                                        ui.add_space(3.0);
                                        let resp = ui
                                            .add(
                                                Label::new(
                                                    RichText::new(out.display().to_string())
                                                        .size(10.5)
                                                        .color(p.ice)
                                                        .underline(),
                                                )
                                                .sense(Sense::click())
                                                .wrap(),
                                            )
                                            .on_hover_text(i18n::tr(
                                                "点击打开输出文件夹",
                                                "Click to open output folder",
                                            ));
                                        if resp.clicked()
                                            && let Some(parent) = out.parent()
                                        {
                                            platform::open_directory(parent);
                                        }
                                    }
                                });

                            ui.add_space(8.0);
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 8.0;
                                let can_embed = !dialog.embed_invisible
                                    || !dialog.invisible_text.trim().is_empty();
                                if ui
                                    .add_enabled(
                                        !busy && can_embed,
                                        Button::new(
                                            RichText::new(i18n::tr(
                                                "导出当前画框",
                                                "Export Current",
                                            ))
                                            .size(12.5)
                                            .color(p.on_accent),
                                        )
                                        .fill(p.ice)
                                        .stroke(Stroke::NONE),
                                    )
                                    .clicked()
                                {
                                    export_single = true;
                                }
                                if target_count > 1
                                    && ui
                                        .add_enabled(
                                            !busy && can_embed,
                                            Button::new(
                                                RichText::new(if i18n::is_en() {
                                                    format!("Batch Export ({target_count})")
                                                } else {
                                                    format!("批量生成所选 ({target_count} 张)")
                                                })
                                                .size(12.5)
                                                .color(p.on_accent),
                                            )
                                            .fill(p.amber)
                                            .stroke(Stroke::NONE),
                                        )
                                        .clicked()
                                {
                                    export_batch = true;
                                }
                                if busy {
                                    widgets::spinner(ui, 16.0);
                                }
                            });
                        },
                    );
                });
            });

        if !open {
            self.frame_dialog = None;
            return;
        }
        if quick_upload_private
            && let Some(path) = rfd::FileDialog::new()
                .set_title(i18n::tr("选择私有 Logo 图片", "Select Private Logo Image"))
                .add_filter("Images", &["png", "jpg", "jpeg", "webp"])
                .pick_file()
        {
            match frame_watermark::import_logo_file(&path, "private_logo") {
                Ok(saved_path) => {
                    self.settings.frame_logo.private_logo_path = Some(saved_path);
                    self.settings.save();
                    if let Some(dialog) = self.frame_dialog.as_mut() {
                        dialog.preview_dirty = true;
                    }
                    self.set_toast(
                        ToastKind::Success,
                        i18n::tr(
                            "私有 Logo 已绑定并刷新预览",
                            "Private logo applied & preview updated",
                        ),
                    );
                }
                Err(err) => self.set_toast(ToastKind::Error, err),
            }
        }
        if let Some(brand) = quick_upload_brand
            && let Some(path) = rfd::FileDialog::new()
                .set_title(if i18n::is_en() {
                    format!("Select Logo Image for {brand}")
                } else {
                    format!("选择 {brand} 品牌商标图片")
                })
                .add_filter("Images", &["png", "jpg", "jpeg", "webp"])
                .pick_file()
        {
            match frame_watermark::import_logo_file(&path, &brand) {
                Ok(saved_path) => {
                    if let Some(existing) = self
                        .settings
                        .frame_logo
                        .brand_rules
                        .iter_mut()
                        .find(|r| r.keyword.eq_ignore_ascii_case(&brand))
                    {
                        existing.logo_path = saved_path;
                    } else {
                        self.settings.frame_logo.brand_rules.push(BrandLogoRule {
                            keyword: brand.clone(),
                            logo_path: saved_path,
                        });
                    }
                    self.settings.save();
                    if let Some(dialog) = self.frame_dialog.as_mut() {
                        dialog.preview_dirty = true;
                    }
                    self.set_toast(
                        ToastKind::Success,
                        if i18n::is_en() {
                            format!("Logo bound for {brand} & preview updated")
                        } else {
                            format!("已为 {brand} 绑定自定义商标并刷新预览")
                        },
                    );
                }
                Err(err) => self.set_toast(ToastKind::Error, err),
            }
        }
        if open_logo_settings {
            self.frame_dialog = None;
            self.open_settings();
            self.settings_section = super::settings::SettingsSection::Workflow;
            return;
        }
        if export_single {
            self.start_frame_export(false);
        } else if export_batch {
            self.start_frame_export(true);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
