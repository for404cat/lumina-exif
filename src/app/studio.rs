use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, TryRecvError};

use eframe::egui::{
    self, Align, Align2, Button, Color32, Frame, Label, Layout, Margin, Rect, RichText, ScrollArea,
    Sense, Stroke, TextEdit, Vec2,
};

use crate::frame_watermark::{
    self, BrandLogoRule, DualWatermarkFormat, FrameMetadata, FrameOutputResolution,
    FrameRenderOptions, FrameStyle, ResolvedLogo,
};
use crate::i18n;
use crate::model::{MediaKind, format_bytes};
use crate::platform;
use crate::watermark::{self, Recognition, VisualRecord};
use crate::widgets;

use super::tab::FolderTab;
use super::{ExifStudioApp, FrameExportReport, ToastKind};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum StudioMode {
    #[default]
    Frame,
    Invisible,
}

enum StudioWmOutcome {
    Embedded {
        path: PathBuf,
        metadata_copied: bool,
        record: VisualRecord,
    },
    Extracted(Option<Recognition>),
}

pub(super) struct StudioState {
    pub mode: StudioMode,
    pub primary_path: Option<PathBuf>,
    pub meta: Option<FrameMetadata>,
    pub style: FrameStyle,
    pub show_lens: bool,
    pub show_date: bool,
    pub custom_tagline: String,
    pub only_private_logo: bool,
    pub output_resolution: FrameOutputResolution,
    pub folder: String,
    pub embed_invisible: bool,
    pub dual_format: DualWatermarkFormat,
    pub invisible_text: String,
    pub invisible_passphrase: String,
    pub preview_dirty: bool,
    pub preview_busy: bool,
    pub preview_seq: u64,
    pub preview_rx: Option<Receiver<(u64, Result<egui::ColorImage, String>)>>,
    pub preview_texture: Option<egui::TextureHandle>,
    pub export_busy: bool,
    pub export_tab_id: Option<u64>,
    pub export_rx: Option<Receiver<FrameExportReport>>,
    pub message: Option<(bool, String)>,
    pub last_output: Option<PathBuf>,
    // 隐写暗水印工坊字段
    pub wm_folder: String,
    pub wm_text: String,
    pub wm_passphrase: String,
    pub wm_extract_passphrase: String,
    pub wm_extract_path: Option<PathBuf>,
    pub wm_busy: bool,
    pub wm_tab_id: Option<u64>,
    wm_rx: Option<Receiver<Result<StudioWmOutcome, String>>>,
    pub wm_message: Option<(bool, String)>,
    pub wm_last_output: Option<PathBuf>,
    pub wm_last_extract: Option<String>,
}

impl StudioState {
    pub fn from_settings(settings: &crate::settings::Settings) -> Self {
        Self {
            mode: StudioMode::Frame,
            primary_path: None,
            meta: None,
            style: settings.frame_style,
            show_lens: true,
            show_date: true,
            custom_tagline: String::new(),
            only_private_logo: settings.frame_logo.only_private_logo,
            output_resolution: FrameOutputResolution::Original,
            folder: settings.frame_folder.clone(),
            embed_invisible: false,
            dual_format: DualWatermarkFormat::LightJpeg,
            invisible_text: String::new(),
            invisible_passphrase: String::new(),
            preview_dirty: false,
            preview_busy: false,
            preview_seq: 0,
            preview_rx: None,
            preview_texture: None,
            export_busy: false,
            export_tab_id: None,
            export_rx: None,
            message: None,
            last_output: None,
            wm_folder: settings.watermark_folder.clone(),
            wm_text: String::new(),
            wm_passphrase: String::new(),
            wm_extract_passphrase: String::new(),
            wm_extract_path: None,
            wm_busy: false,
            wm_tab_id: None,
            wm_rx: None,
            wm_message: None,
            wm_last_output: None,
            wm_last_extract: None,
        }
    }

    pub fn sync_from_settings(&mut self, settings: &crate::settings::Settings) {
        self.style = settings.frame_style;
        self.only_private_logo = settings.frame_logo.only_private_logo;
        self.folder = settings.frame_folder.clone();
        self.wm_folder = settings.watermark_folder.clone();
        self.preview_dirty = true;
    }

    pub fn clear_preview_state(&mut self) {
        self.primary_path = None;
        self.meta = None;
        self.preview_texture = None;
        self.preview_dirty = false;
        self.preview_busy = false;
        self.preview_seq = self.preview_seq.wrapping_add(1);
        self.preview_rx = None;
        self.message = None;
    }

    pub fn is_busy(&self) -> bool {
        self.preview_busy || self.export_busy || self.wm_busy
    }
}

impl ExifStudioApp {
    pub(super) fn poll_studio(&mut self, ctx: &egui::Context) {
        let mut preview_result = None;
        let mut export_result = None;
        let mut wm_result = None;

        if let Some(rx) = self.studio.preview_rx.as_ref() {
            match rx.try_recv() {
                Ok(res) => {
                    preview_result = Some(res);
                    self.studio.preview_busy = false;
                    self.studio.preview_rx = None;
                }
                Err(TryRecvError::Empty) => {}
                Err(TryRecvError::Disconnected) => {
                    self.studio.preview_busy = false;
                    self.studio.preview_rx = None;
                }
            }
        }
        if let Some(rx) = self.studio.export_rx.as_ref() {
            match rx.try_recv() {
                Ok(res) => {
                    export_result = Some(res);
                    self.studio.export_busy = false;
                    self.studio.export_rx = None;
                }
                Err(TryRecvError::Empty) => {}
                Err(TryRecvError::Disconnected) => {
                    self.studio.export_busy = false;
                    self.studio.export_rx = None;
                }
            }
        }
        if let Some(rx) = self.studio.wm_rx.as_ref() {
            match rx.try_recv() {
                Ok(res) => {
                    wm_result = Some(res);
                    self.studio.wm_busy = false;
                    self.studio.wm_rx = None;
                }
                Err(TryRecvError::Empty) => {}
                Err(TryRecvError::Disconnected) => {
                    self.studio.wm_busy = false;
                    self.studio.wm_rx = None;
                }
            }
        }

        if let Some((seq, res)) = preview_result {
            if seq == self.studio.preview_seq {
                match res {
                    Ok(color) => {
                        self.studio.preview_texture = Some(ctx.load_texture(
                            "studio-frame-preview",
                            color,
                            egui::TextureOptions::LINEAR,
                        ));
                    }
                    Err(err) => {
                        self.studio.message = Some((false, err));
                    }
                }
            }
            ctx.request_repaint();
        }

        if let Some(report) = export_result {
            let export_tab_id = self.studio.export_tab_id.take();
            let mut new_paths = Vec::new();
            for item in report.exported {
                if let Some(rec) = item.invisible_record {
                    self.watermark_index.add(rec);
                }
                new_paths.push(item.path);
            }
            self.watermark_index.save();
            if let Some(first) = new_paths.first() {
                self.studio.last_output = Some(first.clone());
            }
            if report.failed == 0 {
                let total_bytes: u64 = new_paths
                    .iter()
                    .filter_map(|p| std::fs::metadata(p).ok().map(|m| m.len()))
                    .sum();
                let size_hint = if total_bytes > 0 {
                    format!(" ({})", format_bytes(total_bytes))
                } else {
                    String::new()
                };
                self.studio.message = Some((
                    true,
                    if i18n::is_en() {
                        format!("Exported {} framed image(s){size_hint}", new_paths.len())
                    } else {
                        format!("已生成 {} 张画框出图{size_hint}", new_paths.len())
                    },
                ));
            } else {
                let tail = report.last_error.unwrap_or_default();
                self.studio.message = Some((
                    false,
                    if i18n::is_en() {
                        format!(
                            "Exported {}, failed {}: {tail}",
                            new_paths.len(),
                            report.failed
                        )
                    } else {
                        format!(
                            "成功 {} 张，失败 {} 张：{tail}",
                            new_paths.len(),
                            report.failed
                        )
                    },
                ));
            }
            if !new_paths.is_empty()
                && let Some(tab_id) = export_tab_id
            {
                for p in &new_paths {
                    self.register_watermark_output(tab_id, p);
                }
            }
            ctx.request_repaint();
        }

        if let Some(res) = wm_result {
            let wm_tab_id = self.studio.wm_tab_id.take();
            match res {
                Ok(StudioWmOutcome::Embedded {
                    path,
                    metadata_copied,
                    record,
                }) => {
                    self.watermark_index.add(record);
                    self.watermark_index.save();
                    let size_hint = std::fs::metadata(&path)
                        .ok()
                        .map(|m| format!(" ({})", format_bytes(m.len())))
                        .unwrap_or_default();
                    let msg = if i18n::is_en() {
                        if metadata_copied {
                            format!("Embedded v2 watermark copy{size_hint}")
                        } else {
                            format!("Embedded v2 watermark copy{size_hint} (EXIF copy skipped)")
                        }
                    } else if metadata_copied {
                        format!("已生成 v2 抗裁剪暗水印副本{size_hint}")
                    } else {
                        format!("已生成 v2 抗裁剪暗水印副本{size_hint}（元数据复制跳过）")
                    };
                    if let Some(tab_id) = wm_tab_id {
                        self.register_watermark_output(tab_id, &path);
                    }
                    self.studio.wm_last_output = Some(path);
                    self.studio.wm_message = Some((true, msg));
                }
                Ok(StudioWmOutcome::Extracted(Some(Recognition::Embedded(text)))) => {
                    self.studio.wm_last_extract = Some(text.clone());
                    self.studio.wm_message = Some((
                        true,
                        i18n::tr("已直接从像素 LSB 还原原文：", "Recovered from pixel LSB: ")
                            .to_string()
                            + &text,
                    ));
                }
                Ok(StudioWmOutcome::Extracted(Some(Recognition::Visual(text)))) => {
                    self.studio.wm_last_extract = Some(text.clone());
                    self.studio.wm_message = Some((
                        true,
                        i18n::tr(
                            "已通过本机视觉指纹溯源命中：",
                            "Matched via local visual index: ",
                        )
                        .to_string()
                            + &text,
                    ));
                }
                Ok(StudioWmOutcome::Extracted(None)) => {
                    self.studio.wm_last_extract = None;
                    self.studio.wm_message = Some((
                        false,
                        i18n::tr(
                            "未检测到匹配的暗水印或视觉指纹（请确认口令）",
                            "No matching watermark or visual fingerprint found",
                        )
                        .to_string(),
                    ));
                }
                Err(err) => {
                    self.studio.wm_message = Some((false, err));
                }
            }
            ctx.request_repaint();
        }
    }

    pub(super) fn central_studio(&mut self, ui: &mut egui::Ui, tab: &mut FolderTab) {
        let p = widgets::palette(ui);

        // 同步左侧选区主图至工坊（切图自动触发实时预览刷新）
        let desired_entry = tab
            .selected_entry()
            .filter(|e| e.kind == MediaKind::Image)
            .cloned()
            .or_else(|| {
                tab.entries
                    .iter()
                    .find(|e| e.kind == MediaKind::Image && tab.selected_set.contains(&e.path))
                    .cloned()
            });
        let desired_path = desired_entry.as_ref().map(|e| e.path.clone());
        if desired_path != self.studio.primary_path {
            self.studio.primary_path = desired_path;
            self.studio.meta = desired_entry.as_ref().map(FrameMetadata::from_entry);
            self.studio.preview_texture = None;
            self.studio.preview_dirty = true;
            self.studio.message = None;
        }
        if self.studio.mode == StudioMode::Frame
            && self.studio.primary_path.is_some()
            && self.studio.preview_dirty
            && !self.studio.preview_busy
        {
            self.start_studio_preview();
        }

        let summary = tab.batch_selection_summary();
        let selected_img_count = summary.image_count;

        // 顶部工作台标题与模式切换
        widgets::split_row(
            ui,
            34.0,
            |ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                if widgets::segment_chip(
                    ui,
                    i18n::tr("v2 隐写暗水印", "Invisible Watermark"),
                    self.studio.mode == StudioMode::Invisible,
                )
                .clicked()
                {
                    self.studio.mode = StudioMode::Invisible;
                }
                if widgets::segment_chip(
                    ui,
                    i18n::tr("EXIF 参数画框", "EXIF Frames"),
                    self.studio.mode == StudioMode::Frame,
                )
                .clicked()
                {
                    self.studio.mode = StudioMode::Frame;
                    self.studio.preview_dirty = true;
                }
            },
            |ui| {
                ui.add(
                    Label::new(
                        RichText::new(i18n::tr("个性水印 / 画框", "Frames & Marks"))
                            .size(21.0)
                            .strong()
                            .color(p.text),
                    )
                    .truncate(),
                );
                ui.add_space(6.0);
                widgets::pill(
                    ui,
                    &if i18n::is_en() {
                        format!("{selected_img_count} photo(s)")
                    } else {
                        format!("已选 {selected_img_count} 张图")
                    },
                    p.amber,
                );
            },
        );
        ui.add_space(8.0);

        if self.studio.primary_path.is_none() && self.studio.mode == StudioMode::Frame {
            widgets::card(ui, |ui| {
                widgets::empty_hint(
                    ui,
                    i18n::tr(
                        "请在左侧缩略图网格点选一张或多张图片（支持 Ctrl/Shift 多选）以预览并生成个性画框水印",
                        "Select one or more photos from the grid on the left to preview and export custom EXIF frames",
                    ),
                );
            });
            return;
        }

        match self.studio.mode {
            StudioMode::Frame => self.show_studio_frame_pane(ui, tab, selected_img_count),
            StudioMode::Invisible => self.show_studio_invisible_pane(ui, tab.id),
        }
    }

    fn show_studio_frame_pane(
        &mut self,
        ui: &mut egui::Ui,
        tab: &FolderTab,
        selected_img_count: usize,
    ) {
        let p = widgets::palette(ui);
        let avail = ui.available_size();
        let gap = 14.0;
        let ctrl_w = (avail.x * 0.40).clamp(320.0, 410.0);
        let preview_w = (avail.x - ctrl_w - gap).max(260.0);
        let pane_h = (avail.y - 6.0).max(380.0);

        let logo_snapshot = self.settings.frame_logo.clone();
        let brand_rule_count = logo_snapshot.brand_rules.len();
        let (make, model) = self
            .studio
            .meta
            .as_ref()
            .map(|m| (m.make.clone(), m.model.clone()))
            .unwrap_or_default();
        let detected_brand = frame_watermark::detected_brand_keyword(&make, &model);
        let mut effective_logo = logo_snapshot;
        effective_logo.only_private_logo = self.studio.only_private_logo;
        let resolved_logo = frame_watermark::resolve_logo(&effective_logo, &make, &model);

        let mut quick_upload_brand: Option<String> = None;
        let mut quick_upload_private = false;
        let mut open_logo_settings = false;
        let mut export_single = false;
        let mut export_batch = false;

        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = 0.0;

            // 左栏：大图实时预览槽
            ui.allocate_ui_with_layout(
                Vec2::new(preview_w, pane_h),
                Layout::top_down(Align::Min),
                |ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    ui.set_min_width(preview_w);
                    ui.set_max_width(preview_w);
                    widgets::split_row(
                        ui,
                        22.0,
                        |ui| {
                            let name = self
                                .studio
                                .primary_path
                                .as_ref()
                                .and_then(|pth| pth.file_name())
                                .map(|n| n.to_string_lossy().into_owned())
                                .unwrap_or_default();
                            ui.add(
                                Label::new(RichText::new(name).size(11.0).color(p.coffee))
                                    .truncate(),
                            );
                        },
                        |ui| {
                            ui.spacing_mut().item_spacing.x = 7.0;
                            ui.label(
                                RichText::new(i18n::tr("实时画框预览", "Live Frame Preview"))
                                    .size(13.0)
                                    .strong()
                                    .color(p.text),
                            );
                            if self.studio.preview_busy {
                                widgets::spinner(ui, 13.0);
                            }
                        },
                    );
                    ui.add_space(6.0);
                    Frame::new()
                        .fill(p.media_well)
                        .stroke(Stroke::new(1.0, p.border))
                        .corner_radius(10)
                        .inner_margin(Margin::same(12))
                        .show(ui, |ui| {
                            let well_size = Vec2::new(preview_w - 26.0, pane_h - 56.0);
                            let (rect, _) = ui.allocate_exact_size(well_size, Sense::hover());
                            if let Some(tex) = &self.studio.preview_texture {
                                let ts = tex.size_vec2();
                                let scale = (rect.width() / ts.x.max(1.0))
                                    .min(rect.height() / ts.y.max(1.0));
                                let fitted = Rect::from_center_size(rect.center(), ts * scale);
                                ui.painter().image(
                                    tex.id(),
                                    fitted,
                                    Rect::from_min_max(egui::Pos2::ZERO, egui::Pos2::new(1.0, 1.0)),
                                    Color32::WHITE,
                                );
                            } else {
                                ui.painter().text(
                                    rect.center(),
                                    Align2::CENTER_CENTER,
                                    i18n::tr("正在渲染画框预览…", "Rendering frame preview…"),
                                    egui::FontId::proportional(13.0),
                                    p.muted,
                                );
                            }
                        });
                },
            );

            ui.add_space(gap);

            // 右栏：控制参数面板
            ui.allocate_ui_with_layout(
                Vec2::new(ctrl_w, pane_h),
                Layout::top_down(Align::Min),
                |ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    ui.set_min_width(ctrl_w);
                    ui.set_max_width(ctrl_w);
                    ScrollArea::vertical()
                        .id_salt("studio-frame-controls")
                        .max_height((pane_h - 46.0).max(200.0))
                        .auto_shrink([false, false])
                        .show(ui, |ui| {
                            let inner_w = (ctrl_w - 14.0).max(260.0);
                            ui.set_max_width(inner_w);

                            widgets::card_compact(ui, |ui| {
                                ui.label(
                                    RichText::new(i18n::tr("画框风格", "Frame Style"))
                                        .size(12.0)
                                        .strong()
                                        .color(p.text),
                                );
                                ui.add_space(5.0);
                                ui.horizontal_wrapped(|ui| {
                                    ui.spacing_mut().item_spacing = Vec2::new(6.0, 6.0);
                                    for style in FrameStyle::ALL {
                                        if widgets::segment_chip(
                                            ui,
                                            style.label(),
                                            self.studio.style == style,
                                        )
                                        .clicked()
                                        {
                                            self.studio.style = style;
                                            self.studio.preview_dirty = true;
                                        }
                                    }
                                });
                            });

                            ui.add_space(8.0);

                            widgets::card_compact(ui, |ui| {
                                ui.label(
                                    RichText::new(i18n::tr(
                                        "品牌徽标与私有商标",
                                        "Brand Emblem & Custom Logo",
                                    ))
                                    .size(12.0)
                                    .strong()
                                    .color(p.text),
                                );
                                ui.add_space(5.0);
                                let priv_color = if self.studio.only_private_logo {
                                    p.amber
                                } else {
                                    p.text
                                };
                                if ui
                                    .checkbox(
                                        &mut self.studio.only_private_logo,
                                        RichText::new(i18n::tr(
                                            "仅使用私有 Logo（无视相机型号统一覆盖）",
                                            "Private Logo Only (override all brands)",
                                        ))
                                        .size(11.5)
                                        .color(priv_color),
                                    )
                                    .changed()
                                {
                                    self.studio.preview_dirty = true;
                                }
                                let (status_text, status_col) = if self.studio.only_private_logo {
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
                                                "No private logo uploaded yet",
                                            )
                                            .to_string(),
                                            p.coffee,
                                        ),
                                    }
                                } else {
                                    let prefix = match &detected_brand {
                                        Some(b) => {
                                            if i18n::is_en() {
                                                format!("Detected: {b}")
                                            } else {
                                                format!("识别品牌：{b}")
                                            }
                                        }
                                        None => i18n::tr("未检出机身品牌", "No brand detected")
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
                                                    format!("{prefix} → custom {fname}")
                                                } else {
                                                    format!("{prefix} → 自定义 {fname}")
                                                },
                                                p.green,
                                            )
                                        }
                                        ResolvedLogo::Parody(badge) => (
                                            if i18n::is_en() {
                                                format!("{prefix} → {}", badge.label())
                                            } else {
                                                format!("{prefix} → 内置「{}」", badge.label())
                                            },
                                            p.ice,
                                        ),
                                        ResolvedLogo::None => (
                                            format!(
                                                "{prefix} → {}",
                                                i18n::tr("纯文字", "Text only")
                                            ),
                                            p.coffee,
                                        ),
                                    }
                                };
                                ui.add(
                                    Label::new(
                                        RichText::new(status_text).size(11.0).color(status_col),
                                    )
                                    .wrap(),
                                );
                                ui.add_space(4.0);
                                ui.horizontal_wrapped(|ui| {
                                    ui.spacing_mut().item_spacing = Vec2::new(6.0, 5.0);
                                    if self.studio.only_private_logo {
                                        if widgets::btn_secondary(
                                            ui,
                                            i18n::tr("上传私有 Logo…", "Upload Private Logo…"),
                                        )
                                        .clicked()
                                        {
                                            quick_upload_private = true;
                                        }
                                    } else if let Some(brand) = &detected_brand {
                                        let label = if i18n::is_en() {
                                            format!("Set Logo for {brand}…")
                                        } else {
                                            format!("为 {brand} 上传商标…")
                                        };
                                        if widgets::btn_secondary(ui, &label).clicked() {
                                            quick_upload_brand = Some(brand.clone());
                                        }
                                    }
                                    let manage = if brand_rule_count > 0 {
                                        if i18n::is_en() {
                                            format!("Manage Logos ({brand_rule_count})…")
                                        } else {
                                            format!("管理商标 ({brand_rule_count})…")
                                        }
                                    } else {
                                        i18n::tr("管理商标…", "Manage Logos…").to_string()
                                    };
                                    if widgets::btn_ghost(ui, &manage).clicked() {
                                        open_logo_settings = true;
                                    }
                                });
                            });

                            ui.add_space(8.0);

                            widgets::card_compact(ui, |ui| {
                                ui.label(
                                    RichText::new(i18n::tr(
                                        "参数文案与输出规格",
                                        "Metadata & Export Settings",
                                    ))
                                    .size(12.0)
                                    .strong()
                                    .color(p.text),
                                );
                                ui.add_space(4.0);
                                ui.horizontal(|ui| {
                                    if ui
                                        .checkbox(
                                            &mut self.studio.show_lens,
                                            RichText::new(i18n::tr("显示镜头信息", "Show Lens"))
                                                .size(11.5),
                                        )
                                        .changed()
                                    {
                                        self.studio.preview_dirty = true;
                                    }
                                    ui.add_space(8.0);
                                    if ui
                                        .checkbox(
                                            &mut self.studio.show_date,
                                            RichText::new(i18n::tr("显示拍摄时间", "Show Date"))
                                                .size(11.5),
                                        )
                                        .changed()
                                    {
                                        self.studio.preview_dirty = true;
                                    }
                                });
                                ui.add_space(4.0);
                                if ui
                                    .add(
                                        TextEdit::singleline(&mut self.studio.custom_tagline)
                                            .hint_text(i18n::tr(
                                                "自定义副标题/签名（留空读 EXIF 镜头）",
                                                "Custom tagline (blank uses EXIF lens)",
                                            ))
                                            .desired_width(inner_w - 28.0),
                                    )
                                    .changed()
                                {
                                    self.studio.preview_dirty = true;
                                }
                                ui.add_space(6.0);
                                ui.label(
                                    RichText::new(i18n::tr("导出分辨率", "Output Resolution"))
                                        .size(11.0)
                                        .color(p.muted),
                                );
                                ui.add_space(3.0);
                                ui.horizontal_wrapped(|ui| {
                                    ui.spacing_mut().item_spacing = Vec2::new(6.0, 5.0);
                                    for res in FrameOutputResolution::ALL {
                                        if widgets::segment_chip(
                                            ui,
                                            res.label(),
                                            self.studio.output_resolution == res,
                                        )
                                        .clicked()
                                        {
                                            self.studio.output_resolution = res;
                                        }
                                    }
                                });
                                ui.add_space(6.0);
                                ui.horizontal(|ui| {
                                    ui.label(
                                        RichText::new(i18n::tr("输出子目录", "Subfolder"))
                                            .size(11.0)
                                            .color(p.muted),
                                    );
                                    ui.add(
                                        TextEdit::singleline(&mut self.studio.folder)
                                            .hint_text("framed")
                                            .desired_width(140.0),
                                    );
                                });
                            });

                            ui.add_space(8.0);

                            widgets::card_compact(ui, |ui| {
                                ui.checkbox(
                                    &mut self.studio.embed_invisible,
                                    RichText::new(i18n::tr(
                                        "明暗双水印：同步嵌入 v2 抗裁剪/二创暗水印",
                                        "Dual Watermark: embed v2 crop-resilient mark",
                                    ))
                                    .size(11.5)
                                    .color(p.text),
                                );
                                if self.studio.embed_invisible {
                                    ui.add_space(5.0);
                                    ui.horizontal_wrapped(|ui| {
                                        ui.spacing_mut().item_spacing = Vec2::new(6.0, 5.0);
                                        for fmt in DualWatermarkFormat::ALL {
                                            if widgets::segment_chip(
                                                ui,
                                                fmt.label(),
                                                self.studio.dual_format == fmt,
                                            )
                                            .clicked()
                                            {
                                                self.studio.dual_format = fmt;
                                            }
                                        }
                                    });
                                    ui.add_space(4.0);
                                    ui.add(
                                        TextEdit::singleline(&mut self.studio.invisible_text)
                                            .hint_text(i18n::tr(
                                                "暗水印版权文本（如 © 2026 作者）",
                                                "Invisible copyright text",
                                            ))
                                            .desired_width(inner_w - 28.0),
                                    );
                                    ui.add_space(4.0);
                                    ui.add(
                                        TextEdit::singleline(&mut self.studio.invisible_passphrase)
                                            .password(true)
                                            .hint_text(i18n::tr(
                                                "暗水印口令（可选）",
                                                "Passphrase (optional)",
                                            ))
                                            .desired_width(inner_w - 28.0),
                                    );
                                }
                            });

                            if let Some((ok, msg)) = &self.studio.message {
                                ui.add_space(6.0);
                                ui.add(
                                    Label::new(RichText::new(msg).size(11.0).color(if *ok {
                                        p.green
                                    } else {
                                        p.red
                                    }))
                                    .wrap(),
                                );
                            }
                            if let Some(out) = &self.studio.last_output {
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
                        let can_embed = !self.studio.embed_invisible
                            || !self.studio.invisible_text.trim().is_empty();
                        let busy = self.studio.export_busy;
                        if ui
                            .add_enabled(
                                !busy && can_embed && self.studio.primary_path.is_some(),
                                Button::new(
                                    RichText::new(i18n::tr("导出当前画框", "Export Current"))
                                        .size(12.5)
                                        .strong()
                                        .color(p.on_accent),
                                )
                                .fill(p.ice)
                                .stroke(Stroke::NONE)
                                .corner_radius(8),
                            )
                            .clicked()
                        {
                            export_single = true;
                        }
                        if selected_img_count > 1
                            && ui
                                .add_enabled(
                                    !busy && can_embed,
                                    Button::new(
                                        RichText::new(if i18n::is_en() {
                                            format!("Batch Export ({selected_img_count})")
                                        } else {
                                            format!("批量生成 ({selected_img_count} 张)")
                                        })
                                        .size(12.5)
                                        .strong()
                                        .color(p.on_accent),
                                    )
                                    .fill(p.amber)
                                    .stroke(Stroke::NONE)
                                    .corner_radius(8),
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

        if quick_upload_private
            && let Some(path) = rfd::FileDialog::new()
                .set_title(i18n::tr("选择私有 Logo 图片", "Select Private Logo Image"))
                .add_filter("Images", &["png", "jpg", "jpeg", "webp"])
                .pick_file()
        {
            match frame_watermark::import_logo_file(&path, "private_logo") {
                Ok(saved) => {
                    self.settings.frame_logo.private_logo_path = Some(saved);
                    self.settings_draft.frame_logo.private_logo_path =
                        self.settings.frame_logo.private_logo_path.clone();
                    self.save_settings();
                    self.studio.preview_dirty = true;
                    self.set_toast(
                        ToastKind::Success,
                        i18n::tr("私有 Logo 已绑定并刷新预览", "Private logo applied"),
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
                Ok(saved) => {
                    if let Some(existing) = self
                        .settings
                        .frame_logo
                        .brand_rules
                        .iter_mut()
                        .find(|r| r.keyword.eq_ignore_ascii_case(&brand))
                    {
                        existing.logo_path = saved;
                    } else {
                        self.settings.frame_logo.brand_rules.push(BrandLogoRule {
                            keyword: brand.clone(),
                            logo_path: saved,
                        });
                    }
                    self.settings_draft.frame_logo.brand_rules =
                        self.settings.frame_logo.brand_rules.clone();
                    self.save_settings();
                    self.studio.preview_dirty = true;
                    self.set_toast(
                        ToastKind::Success,
                        if i18n::is_en() {
                            format!("Logo bound for {brand}")
                        } else {
                            format!("已为 {brand} 绑定自定义商标并刷新预览")
                        },
                    );
                }
                Err(err) => self.set_toast(ToastKind::Error, err),
            }
        }
        if open_logo_settings {
            self.open_settings();
            self.settings_section = super::settings::SettingsSection::Workflow;
            return;
        }
        if export_single {
            self.start_studio_export(tab, false);
        } else if export_batch {
            self.start_studio_export(tab, true);
        }
    }

    fn show_studio_invisible_pane(&mut self, ui: &mut egui::Ui, tab_id: u64) {
        let p = widgets::palette(ui);
        let current_img = self.studio.primary_path.clone();
        let mut run_embed = false;
        let mut run_extract = false;
        let mut pick_extract_file = false;

        ScrollArea::vertical()
            .id_salt("studio-invisible-scroll")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                widgets::card(ui, |ui| {
                    widgets::section_header(
                        ui,
                        i18n::tr("嵌入 v2 抗裁剪/抗二创暗水印", "Embed v2 Invisible Watermark"),
                        i18n::tr(
                            "64×64 平铺 LSB + 20 锚点多尺度视觉指纹，输出瘦身 3 通道 PNG 副本",
                            "64×64 tiled LSB + 20-anchor visual fingerprint, saved as optimized PNG",
                        ),
                    );
                    if let Some(src) = &current_img {
                        ui.label(
                            RichText::new(format!(
                                "{}{}",
                                i18n::tr("目标图片：", "Source: "),
                                src.display()
                            ))
                            .size(11.5)
                            .color(p.coffee),
                        );
                    } else {
                        ui.label(
                            RichText::new(i18n::tr(
                                "请先在左侧点选一张图片",
                                "Select an image on the left first",
                            ))
                            .size(11.5)
                            .color(p.amber),
                        );
                    }
                    ui.add_space(6.0);
                    ui.add(
                        TextEdit::singleline(&mut self.studio.wm_text)
                            .hint_text(i18n::tr(
                                "版权/署名文本（如 © 2026 Lumina EXIF）",
                                "Watermark text (e.g. © 2026 Author)",
                            ))
                            .desired_width(420.0),
                    );
                    ui.add_space(5.0);
                    ui.horizontal(|ui| {
                        ui.add(
                            TextEdit::singleline(&mut self.studio.wm_passphrase)
                                .password(true)
                                .hint_text(i18n::tr(
                                    "口令（可选，用于位流打散）",
                                    "Passphrase (optional)",
                                ))
                                .desired_width(240.0),
                        );
                        ui.label(
                            RichText::new(i18n::tr("输出子目录", "Subfolder"))
                                .size(11.5)
                                .color(p.muted),
                        );
                        ui.add(
                            TextEdit::singleline(&mut self.studio.wm_folder)
                                .hint_text("watermarked")
                                .desired_width(140.0),
                        );
                    });
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 8.0;
                        if ui
                            .add_enabled(
                                !self.studio.wm_busy
                                    && current_img.is_some()
                                    && !self.studio.wm_text.trim().is_empty(),
                                widgets::button_primary_widget(
                                    ui,
                                    i18n::tr("生成暗水印副本", "Embed Watermark Copy"),
                                ),
                            )
                            .clicked()
                        {
                            run_embed = true;
                        }
                        if self.studio.wm_busy {
                            widgets::spinner(ui, 14.0);
                            ui.label(
                                RichText::new(i18n::tr("正在处理…", "Processing…"))
                                    .size(11.5)
                                    .color(p.coffee),
                            );
                        }
                    });
                });

                ui.add_space(12.0);

                widgets::card(ui, |ui| {
                    widgets::section_header(
                        ui,
                        i18n::tr("提取 / 溯源识别", "Extract / Visual Match"),
                        i18n::tr(
                            "优先从像素 LSB 离线提取，若经强有损转码/调色则自动检索本机指纹库",
                            "Recovers pixel LSB first, then falls back to local multi-scale visual index",
                        ),
                    );
                    ui.horizontal_wrapped(|ui| {
                        if widgets::btn_secondary(ui, i18n::tr("选择待检图片…", "Pick Image…"))
                            .clicked()
                        {
                            pick_extract_file = true;
                        }
                        let shown = self
                            .studio
                            .wm_extract_path
                            .as_ref()
                            .or(current_img.as_ref())
                            .map(|pth| pth.display().to_string())
                            .unwrap_or_else(|| {
                                i18n::tr("默认检测左侧当前选中图片", "Uses selected image by default")
                                    .to_string()
                            });
                        ui.label(RichText::new(shown).size(11.0).color(p.coffee));
                    });
                    ui.add_space(5.0);
                    ui.horizontal(|ui| {
                        ui.add(
                            TextEdit::singleline(&mut self.studio.wm_extract_passphrase)
                                .password(true)
                                .hint_text(i18n::tr("提取口令（留空表示无口令）", "Passphrase (optional)"))
                                .desired_width(240.0),
                        );
                        if ui
                            .add_enabled(
                                !self.studio.wm_busy
                                    && (self.studio.wm_extract_path.is_some()
                                        || current_img.is_some()),
                                widgets::button_tinted_widget(
                                    ui,
                                    i18n::tr("立即检测", "Detect"),
                                    p.teal,
                                ),
                            )
                            .clicked()
                        {
                            run_extract = true;
                        }
                    });
                    if let Some((ok, msg)) = &self.studio.wm_message {
                        ui.add_space(8.0);
                        ui.add(
                            Label::new(
                                RichText::new(msg)
                                    .size(12.0)
                                    .color(if *ok { p.green } else { p.amber }),
                            )
                            .wrap(),
                        );
                    }
                    if let Some(out) = &self.studio.wm_last_output {
                        let resp = ui
                            .add(
                                Label::new(
                                    RichText::new(out.display().to_string())
                                        .size(10.5)
                                        .color(p.ice)
                                        .underline(),
                                )
                                .sense(Sense::click()),
                            )
                            .on_hover_text(i18n::tr("点击打开输出文件夹", "Open folder"));
                        if resp.clicked()
                            && let Some(parent) = out.parent()
                        {
                            platform::open_directory(parent);
                        }
                    }
                });
            });

        if pick_extract_file
            && let Some(path) = rfd::FileDialog::new()
                .set_title(i18n::tr("选择待检测图片", "Select Image to Inspect"))
                .add_filter(
                    "Images",
                    &["png", "jpg", "jpeg", "webp", "bmp", "gif", "tif", "tiff"],
                )
                .pick_file()
        {
            self.studio.wm_extract_path = Some(path);
        }
        if run_embed && let Some(src) = current_img {
            self.start_studio_wm_embed(tab_id, src);
        } else if run_extract
            && let Some(target) = self.studio.wm_extract_path.clone().or(current_img)
        {
            self.start_studio_wm_extract(target);
        }
    }

    fn start_studio_preview(&mut self) {
        let Some(source) = self.studio.primary_path.clone() else {
            return;
        };
        let Some(meta) = self.studio.meta.clone() else {
            return;
        };
        self.studio.preview_dirty = false;
        self.studio.preview_busy = true;
        self.studio.preview_seq = self.studio.preview_seq.wrapping_add(1);
        let seq = self.studio.preview_seq;
        let mut logo = self.settings.frame_logo.clone();
        logo.only_private_logo = self.studio.only_private_logo;
        let opts = FrameRenderOptions {
            style: self.studio.style,
            show_lens: self.studio.show_lens,
            show_date: self.studio.show_date,
            custom_tagline: self.studio.custom_tagline.clone(),
            logo,
            ..FrameRenderOptions::default()
        };
        let (tx, rx) = mpsc::channel();
        self.studio.preview_rx = Some(rx);
        std::thread::Builder::new()
            .name("studio-frame-preview".to_string())
            .spawn(move || {
                let res = frame_watermark::render_preview(&source, &meta, &opts, 960).map(|rgba| {
                    let size = [rgba.width() as usize, rgba.height() as usize];
                    egui::ColorImage::from_rgba_unmultiplied(size, rgba.as_raw())
                });
                let _ = tx.send((seq, res));
            })
            .expect("无法启动画框工坊预览线程");
    }

    fn start_studio_export(&mut self, tab: &FolderTab, batch: bool) {
        if self.studio.export_busy {
            return;
        }
        let folder = match watermark::validate_folder_name(&self.studio.folder) {
            Ok(f) => f,
            Err(err) => {
                self.studio.message = Some((false, err));
                return;
            }
        };
        self.studio.folder = folder.clone();
        let mut dirty = false;
        if self.settings.frame_folder != folder {
            self.settings.frame_folder = folder.clone();
            self.settings_draft.frame_folder = folder.clone();
            dirty = true;
        }
        if self.settings.frame_style != self.studio.style {
            self.settings.frame_style = self.studio.style;
            self.settings_draft.frame_style = self.studio.style;
            dirty = true;
        }
        if self.settings.frame_logo.only_private_logo != self.studio.only_private_logo {
            self.settings.frame_logo.only_private_logo = self.studio.only_private_logo;
            self.settings_draft.frame_logo.only_private_logo = self.studio.only_private_logo;
            dirty = true;
        }
        if dirty {
            self.save_settings();
        }
        let paths = if batch {
            tab.selected_image_paths()
        } else {
            self.studio.primary_path.iter().cloned().collect()
        };
        if paths.is_empty() {
            return;
        }
        let mut logo = self.settings.frame_logo.clone();
        logo.only_private_logo = self.studio.only_private_logo;
        let opts = FrameRenderOptions {
            style: self.studio.style,
            show_lens: self.studio.show_lens,
            show_date: self.studio.show_date,
            custom_tagline: self.studio.custom_tagline.clone(),
            logo,
            output_resolution: self.studio.output_resolution,
            dual_format: self.studio.dual_format,
            embed_invisible_text: if self.studio.embed_invisible {
                self.studio.invisible_text.clone()
            } else {
                String::new()
            },
            embed_invisible_passphrase: if self.studio.embed_invisible {
                self.studio.invisible_passphrase.clone()
            } else {
                String::new()
            },
            embed_robust: self.settings.watermark_robust,
        };
        let primary_meta = self.studio.meta.clone();
        let batch_threads = self.settings.batch_write_threads;
        let (tx, rx) = mpsc::channel();
        self.studio.export_busy = true;
        self.studio.export_tab_id = Some(tab.id);
        self.studio.export_rx = Some(rx);
        self.studio.message = None;

        std::thread::Builder::new()
            .name("studio-frame-export".to_string())
            .spawn(move || {
                let workers = if batch_threads > 0 {
                    batch_threads.clamp(1, 16).min(paths.len()).max(1)
                } else {
                    std::thread::available_parallelism()
                        .map(|n| n.get())
                        .unwrap_or(4)
                        .min(6)
                        .min(paths.len())
                        .max(1)
                };
                let chunk_size = paths.len().div_ceil(workers);
                let mut exported = Vec::new();
                let mut failed = 0usize;
                let mut last_error = None;
                let results: Vec<Result<frame_watermark::FrameExportOutcome, String>> =
                    std::thread::scope(|scope| {
                        let handles: Vec<_> = paths
                            .chunks(chunk_size)
                            .map(|chunk| {
                                let opts = &opts;
                                let folder = &folder;
                                let primary_meta = &primary_meta;
                                scope.spawn(move || {
                                    chunk
                                        .iter()
                                        .map(|path| {
                                            let meta = if !batch && let Some(pm) = primary_meta {
                                                pm.clone()
                                            } else {
                                                FrameMetadata::from_path(path)
                                            };
                                            frame_watermark::export_framed(
                                                path, folder, &meta, opts,
                                            )
                                        })
                                        .collect::<Vec<_>>()
                                })
                            })
                            .collect();
                        handles
                            .into_iter()
                            .flat_map(|h| h.join().unwrap_or_default())
                            .collect()
                    });
                for res in results {
                    match res {
                        Ok(item) => exported.push(item),
                        Err(err) => {
                            failed += 1;
                            last_error = Some(err);
                        }
                    }
                }
                let _ = tx.send(FrameExportReport {
                    exported,
                    failed,
                    last_error,
                });
            })
            .expect("无法启动画框工坊导出线程");
    }

    fn start_studio_wm_embed(&mut self, tab_id: u64, source: PathBuf) {
        let folder = match watermark::validate_folder_name(&self.studio.wm_folder) {
            Ok(f) => f,
            Err(err) => {
                self.studio.wm_message = Some((false, err));
                return;
            }
        };
        self.studio.wm_folder = folder.clone();
        if self.settings.watermark_folder != folder {
            self.settings.watermark_folder = folder.clone();
            self.settings_draft.watermark_folder = folder.clone();
            self.save_settings();
        }
        let output = match watermark::default_output_path(&source, &folder) {
            Ok(p) => p,
            Err(err) => {
                self.studio.wm_message = Some((false, err));
                return;
            }
        };
        let text = self.studio.wm_text.clone();
        let passphrase = self.studio.wm_passphrase.clone();
        let robust = self.settings.watermark_robust;
        let (tx, rx) = mpsc::channel();
        self.studio.wm_busy = true;
        self.studio.wm_tab_id = Some(tab_id);
        self.studio.wm_rx = Some(rx);
        self.studio.wm_message = None;
        std::thread::Builder::new()
            .name("studio-wm-embed".to_string())
            .spawn(move || {
                let res =
                    watermark::embed_with_options(&source, &output, &text, &passphrase, robust)
                        .map(|out| StudioWmOutcome::Embedded {
                            path: out.path,
                            metadata_copied: out.metadata_copied,
                            record: out.record,
                        });
                let _ = tx.send(res);
            })
            .expect("无法启动暗水印嵌入线程");
    }

    fn start_studio_wm_extract(&mut self, path: PathBuf) {
        let passphrase = self.studio.wm_extract_passphrase.clone();
        let records = self.watermark_index.records().to_vec();
        let (tx, rx) = mpsc::channel();
        self.studio.wm_busy = true;
        self.studio.wm_rx = Some(rx);
        self.studio.wm_message = None;
        std::thread::Builder::new()
            .name("studio-wm-extract".to_string())
            .spawn(move || {
                let res = watermark::recognize(&path, &passphrase, &records)
                    .map(StudioWmOutcome::Extracted);
                let _ = tx.send(res);
            })
            .expect("无法启动暗水印提取线程");
    }
}
