use eframe::egui::{
    self, Align, Align2, Color32, FontId, Frame, Id, Label, Layout, Margin, Order, Rect, RichText,
    ScrollArea, Sense, Stroke, TextEdit, Ui, Vec2,
};

use crate::api::generate_token;
use crate::frame_watermark::{self, BrandLogoRule, BuiltinBadgeMode};
use crate::i18n::{self, Language};
use crate::model::format_bytes;
use crate::platform;
use crate::settings::{self, COMPARE_MAX_PRESETS, ThemeMode};
use crate::widgets;

use super::helpers::token_hint;
use super::{ExifStudioApp, ToastKind};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum SettingsSection {
    #[default]
    General,
    Performance,
    Workflow,
    Api,
}

impl SettingsSection {
    const ALL: [Self; 4] = [Self::General, Self::Performance, Self::Workflow, Self::Api];

    pub(super) fn from_arg(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "perf" | "performance" | "cache" => Self::Performance,
            "workflow" | "watermark" => Self::Workflow,
            "api" => Self::Api,
            _ => Self::General,
        }
    }

    fn title(self) -> &'static str {
        match self {
            Self::General => i18n::tr("常规与外观", "General"),
            Self::Performance => i18n::tr("性能与缓存", "Performance"),
            Self::Workflow => i18n::tr("工作流与水印", "Workflow"),
            Self::Api => i18n::tr("本地 API", "Local API"),
        }
    }

    fn subtitle(self) -> &'static str {
        match self {
            Self::General => i18n::tr("语言、主题与浏览", "Language & display"),
            Self::Performance => i18n::tr("线程、解码与缓存", "Threads & cache"),
            Self::Workflow => i18n::tr("备份、隔离与水印", "Safety & watermark"),
            Self::Api => i18n::tr("本机只读接口", "Loopback HTTP"),
        }
    }
}

impl ExifStudioApp {
    pub(super) fn show_settings_window(&mut self, ctx: &egui::Context) {
        if !self.show_settings {
            return;
        }
        let p = widgets::palette_ctx(ctx);
        let mut draft = self.settings_draft.clone();
        let saved = &self.settings;
        let saved_token = saved.api_token.clone();
        let saved_port = saved.api_port;
        let saved_enabled = saved.api_enabled;
        let usage = self.cache.usage_bytes();
        let metadata_size = self.meta_cache.file_size();
        let metadata_records = self.meta_cache.len();
        let vision_records = self.vision_cache.len();
        let watermark_records = self.watermark_index.len();
        let annotation_records = self.annotations.len();
        let api_running = self.api_server.is_some();
        let api_port = self.api_server.as_ref().map(|server| server.port);
        let api_error = self.api_error.clone();
        let any_busy = self
            .tabs
            .iter()
            .any(|tab| tab.scanning || tab.vision.is_some());
        let mut section = self.settings_section;
        let mut new_brand_keyword = self.settings_brand_keyword.clone();

        let mut open = true;
        let mut apply = false;
        let mut cancel = false;
        let mut choose_cache = false;
        let mut default_cache = false;
        let mut clear_cache = false;
        let mut open_cache = false;
        let mut clear_watermark_index = false;
        let mut clear_annotations = false;
        let mut upload_private_logo = false;
        let mut clear_private_logo = false;
        let mut open_logos_dir = false;
        let mut upload_brand_rule: Option<String> = None;
        let mut remove_brand_rule: Option<usize> = None;
        let mut copy_token = false;
        let mut copy_curl = false;
        let mut regenerate_token = false;

        let dirty = is_settings_dirty(&draft, saved);
        let settings_height = (ctx.content_rect().height() * 0.86).clamp(500.0, 660.0);

        egui::Window::new(i18n::tr("设置中心", "Settings"))
            .id(Id::unique("settings-window"))
            .order(Order::Foreground)
            .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .fixed_size(Vec2::new(710.0, settings_height))
            .show(ctx, |ui| {
                const CONTENT_W: f32 = 694.0;
                ui.set_min_width(CONTENT_W);
                ui.set_max_width(CONTENT_W);
                let footer_height = 44.0;
                let body_height = (settings_height - 52.0 - footer_height).max(260.0);

                ui.allocate_ui_with_layout(
                    Vec2::new(CONTENT_W, body_height),
                    Layout::left_to_right(Align::Min),
                    |ui| {
                        // 左侧分类导航栏
                        let nav_width = 162.0;
                        Frame::new()
                            .fill(p.surface_soft)
                            .stroke(Stroke::new(1.0, p.border))
                            .corner_radius(10)
                            .inner_margin(Margin::same(6))
                            .show(ui, |ui| {
                                ui.set_width(nav_width - 14.0);
                                ui.set_min_height((body_height - 14.0).max(220.0));
                                ui.vertical(|ui| {
                                    ui.spacing_mut().item_spacing.y = 4.0;
                                    for item in SettingsSection::ALL {
                                        if nav_item(ui, item, section == item).clicked() {
                                            section = item;
                                        }
                                    }
                                });
                            });

                        ui.add_space(12.0);

                        // 右侧当前分类配置区
                        ui.vertical(|ui| {
                            ui.set_width(ui.available_width());
                            ScrollArea::vertical()
                                .id_salt(("settings-pane-scroll", section as u8))
                                .max_height(body_height)
                                .auto_shrink([false, false])
                                .show(ui, |ui| {
                                    ui.set_width(ui.available_width() - 4.0);
                                    match section {
                                        SettingsSection::General => {
                                            show_general_section(ui, &mut draft, &p);
                                        }
                                        SettingsSection::Performance => {
                                            show_performance_section(
                                                ui,
                                                &mut draft,
                                                &p,
                                                PerformanceCtx {
                                                    any_scanning: any_busy,
                                                    usage,
                                                    metadata_size,
                                                    metadata_records,
                                                    vision_records,
                                                    choose_cache: &mut choose_cache,
                                                    default_cache: &mut default_cache,
                                                    open_cache: &mut open_cache,
                                                    clear_cache: &mut clear_cache,
                                                },
                                            );
                                        }
                                        SettingsSection::Workflow => {
                                            show_workflow_section(
                                                ui,
                                                &mut draft,
                                                &p,
                                                WorkflowCtx {
                                                    watermark_records,
                                                    new_brand_keyword: &mut new_brand_keyword,
                                                    clear_watermark_index: &mut clear_watermark_index,
                                                    upload_private_logo: &mut upload_private_logo,
                                                    clear_private_logo: &mut clear_private_logo,
                                                    open_logos_dir: &mut open_logos_dir,
                                                    upload_brand_rule: &mut upload_brand_rule,
                                                    remove_brand_rule: &mut remove_brand_rule,
                                                },
                                            );
                                        }
                                        SettingsSection::Api => {
                                            show_api_section(
                                                ui,
                                                &mut draft,
                                                &p,
                                                ApiSectionCtx {
                                                    saved_token: &saved_token,
                                                    saved_port,
                                                    saved_enabled,
                                                    api_running,
                                                    api_port,
                                                    api_error: api_error.as_deref(),
                                                    annotation_records,
                                                    copy_token: &mut copy_token,
                                                    copy_curl: &mut copy_curl,
                                                    regenerate_token: &mut regenerate_token,
                                                    clear_annotations: &mut clear_annotations,
                                                },
                                            );
                                        }
                                    }
                                });
                        });
                    },
                );

                ui.add_space(6.0);
                ui.separator();
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    if dirty {
                        ui.label(
                            RichText::new(i18n::tr(
                                "● 有未保存的更改",
                                "● Unsaved changes",
                            ))
                            .size(11.0)
                            .color(p.amber),
                        );
                    } else {
                        ui.label(
                            RichText::new(i18n::tr(
                                "常用视图切换位于主界面顶栏，此处集中管理偏好与引擎参数",
                                "Quick view toggles live in the toolbar; engine & preference controls live here.",
                            ))
                            .size(10.5)
                            .color(p.coffee),
                        );
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.spacing_mut().item_spacing.x = 8.0;
                        if widgets::btn_primary(ui, i18n::tr("保存并应用", "Save & Apply"))
                            .clicked()
                        {
                            apply = true;
                        }
                        if widgets::btn_secondary(ui, i18n::tr("取消", "Cancel")).clicked() {
                            cancel = true;
                        }
                    });
                });
            });

        self.settings_section = section;
        self.settings_brand_keyword = new_brand_keyword;

        if upload_private_logo
            && let Some(path) = rfd::FileDialog::new()
                .set_title(i18n::tr("选择私有 Logo 图片", "Select Private Logo Image"))
                .add_filter("Images", &["png", "jpg", "jpeg", "webp"])
                .pick_file()
        {
            match frame_watermark::import_logo_file(&path, "private_logo") {
                Ok(saved_path) => {
                    draft.frame_logo.private_logo_path = Some(saved_path);
                    self.set_toast(
                        ToastKind::Success,
                        i18n::tr(
                            "私有 Logo 已导入，点击保存生效",
                            "Private logo imported — save to apply",
                        ),
                    );
                }
                Err(err) => self.set_toast(ToastKind::Error, err),
            }
        }
        if clear_private_logo {
            draft.frame_logo.private_logo_path = None;
        }
        if open_logos_dir {
            let dir = frame_watermark::logos_dir();
            let _ = std::fs::create_dir_all(&dir);
            platform::open_directory(&dir);
        }
        if let Some(keyword) = upload_brand_rule {
            let kw = keyword.trim().to_string();
            if !kw.is_empty()
                && let Some(path) = rfd::FileDialog::new()
                    .set_title(i18n::tr("选择品牌商标图片", "Select Brand Logo Image"))
                    .add_filter("Images", &["png", "jpg", "jpeg", "webp"])
                    .pick_file()
            {
                match frame_watermark::import_logo_file(&path, &kw) {
                    Ok(saved_path) => {
                        if let Some(existing) = draft
                            .frame_logo
                            .brand_rules
                            .iter_mut()
                            .find(|r| r.keyword.eq_ignore_ascii_case(&kw))
                        {
                            existing.logo_path = saved_path;
                        } else {
                            draft.frame_logo.brand_rules.push(BrandLogoRule {
                                keyword: kw,
                                logo_path: saved_path,
                            });
                        }
                        self.settings_brand_keyword.clear();
                        self.set_toast(
                            ToastKind::Success,
                            i18n::tr(
                                "品牌商标已添加，点击保存生效",
                                "Brand logo mapping added — save to apply",
                            ),
                        );
                    }
                    Err(err) => self.set_toast(ToastKind::Error, err),
                }
            }
        }
        if let Some(idx) = remove_brand_rule
            && idx < draft.frame_logo.brand_rules.len()
        {
            draft.frame_logo.brand_rules.remove(idx);
        }
        if clear_annotations {
            let removed = self.annotations.clear_all();
            self.set_toast(
                ToastKind::Success,
                if i18n::is_en() {
                    format!("Cleared {removed} plugin / auto-cull annotations")
                } else {
                    format!("已清空 {removed} 条插件与自动选片注解")
                },
            );
        }

        if choose_cache
            && let Some(path) = rfd::FileDialog::new()
                .set_title(i18n::tr("选择缓存目录", "Select Cache Directory"))
                .set_directory(draft.cache_dir())
                .pick_folder()
        {
            draft.cache_dir = Some(path);
        }
        if default_cache {
            draft.cache_dir = None;
        }
        if regenerate_token {
            draft.api_token = generate_token();
        }
        if copy_token {
            let token = if draft.api_token.is_empty() {
                saved_token.clone()
            } else {
                draft.api_token.clone()
            };
            if !token.is_empty() {
                ctx.copy_text(token);
                self.set_toast(
                    ToastKind::Success,
                    i18n::tr(
                        "Bearer Token 已复制到剪贴板",
                        "Bearer token copied to clipboard",
                    ),
                );
            }
        }
        if copy_curl {
            let token = if draft.api_token.is_empty() {
                saved_token
            } else {
                draft.api_token.clone()
            };
            let port = api_port.unwrap_or(draft.api_port);
            let cmd = format!(
                "curl -H \"Authorization: Bearer {}\" http://127.0.0.1:{}/v1/folders",
                if token.is_empty() { "<TOKEN>" } else { &token },
                port
            );
            ctx.copy_text(cmd);
            self.set_toast(
                ToastKind::Success,
                i18n::tr(
                    "curl 调用示例已复制到剪贴板",
                    "curl example copied to clipboard",
                ),
            );
        }
        if open_cache {
            let directory = draft.cache_dir();
            let _ = std::fs::create_dir_all(&directory);
            platform::open_directory(&directory);
        }
        self.settings_draft = draft;

        if clear_cache {
            self.clear_caches();
            self.set_toast(
                ToastKind::Success,
                i18n::tr("当前缓存已清理", "All local caches cleared"),
            );
        }
        if clear_watermark_index {
            self.watermark_index.clear();
            self.set_toast(
                ToastKind::Success,
                i18n::tr(
                    "本地水印视觉指纹库已清空",
                    "Local watermark visual index cleared",
                ),
            );
        }
        if !ctx.egui_wants_keyboard_input()
            && ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape))
        {
            cancel = true;
        }
        if apply {
            self.apply_settings(ctx);
        } else if cancel || !open {
            self.show_settings = false;
        }
    }
}

struct PerformanceCtx<'a> {
    any_scanning: bool,
    usage: u64,
    metadata_size: u64,
    metadata_records: usize,
    vision_records: usize,
    choose_cache: &'a mut bool,
    default_cache: &'a mut bool,
    open_cache: &'a mut bool,
    clear_cache: &'a mut bool,
}

struct WorkflowCtx<'a> {
    watermark_records: usize,
    new_brand_keyword: &'a mut String,
    clear_watermark_index: &'a mut bool,
    upload_private_logo: &'a mut bool,
    clear_private_logo: &'a mut bool,
    open_logos_dir: &'a mut bool,
    upload_brand_rule: &'a mut Option<String>,
    remove_brand_rule: &'a mut Option<usize>,
}

struct ApiSectionCtx<'a> {
    saved_token: &'a str,
    saved_port: u16,
    saved_enabled: bool,
    api_running: bool,
    api_port: Option<u16>,
    api_error: Option<&'a str>,
    annotation_records: usize,
    copy_token: &'a mut bool,
    copy_curl: &'a mut bool,
    regenerate_token: &'a mut bool,
    clear_annotations: &'a mut bool,
}

fn show_general_section(ui: &mut Ui, draft: &mut settings::Settings, p: &widgets::Palette) {
    section_heading(
        ui,
        i18n::tr("语言与外观", "Language & Appearance"),
        i18n::tr(
            "切换语言或主题后点击保存即时生效，无需重启。",
            "Language and theme take effect immediately on save.",
        ),
        p,
    );
    widgets::card_compact(ui, |ui| {
        ui.horizontal(|ui| {
            ui.label(
                RichText::new(i18n::tr("界面语言", "Interface Language"))
                    .size(12.0)
                    .strong()
                    .color(p.text),
            );
            ui.add_space(10.0);
            for lang in Language::ALL {
                if widgets::segment_chip(ui, lang.native_name(), draft.language == lang).clicked() {
                    draft.language = lang;
                }
            }
        });
        ui.add_space(10.0);
        ui.columns(2, |columns| {
            if theme_option_card(
                &mut columns[0],
                ThemeMode::Light,
                draft.theme == ThemeMode::Light,
            )
            .clicked()
            {
                draft.theme = ThemeMode::Light;
            }
            if theme_option_card(
                &mut columns[1],
                ThemeMode::Dark,
                draft.theme == ThemeMode::Dark,
            )
            .clicked()
            {
                draft.theme = ThemeMode::Dark;
            }
        });
    });

    ui.add_space(8.0);
    section_heading(
        ui,
        i18n::tr("浏览与交互偏好", "Browsing & Interaction"),
        i18n::tr(
            "控制元数据展示深度、视频打开方式与输出子目录过滤。",
            "Control metadata verbosity, video launch behavior, and subfolder visibility.",
        ),
        p,
    );
    widgets::card_compact(ui, |ui| {
        ui.checkbox(
            &mut draft.show_raw_tags,
            RichText::new(i18n::tr(
                "显示原始未映射的 Tag(...) 字段",
                "Show unmapped raw Tag(...) EXIF fields",
            ))
            .size(12.0),
        );
        ui.add_space(4.0);
        ui.checkbox(
            &mut draft.confirm_external_video,
            RichText::new(i18n::tr(
                "调用外部播放器打开视频前弹窗确认",
                "Confirm before opening videos in external player",
            ))
            .size(12.0),
        );
        ui.add_space(4.0);
        ui.checkbox(
            &mut draft.hide_output_subfolders,
            RichText::new(i18n::tr(
                "在浏览列表中自动隐藏隔离区与水印输出子目录",
                "Hide quarantine & watermark output subfolders in Browse",
            ))
            .size(12.0),
        );
        ui.label(
            RichText::new(i18n::tr(
                "开启后，已隔离的重复片和导出的水印副本不会混入主图库列表（扫描统计不受影响）。",
                "Keeps quarantined duplicates and exported watermarked copies out of the main Browse grid.",
            ))
            .size(10.5)
            .color(p.coffee),
        );
        ui.add_space(6.0);
        ui.checkbox(
            &mut draft.stats_bar_hover_preview,
            RichText::new(i18n::tr(
                "统计页年份 / 月份柱状图单击或悬停时浮出照片预览",
                "Show floating photo preview on Stats year/month bars",
            ))
            .size(12.0),
        );
        ui.label(
            RichText::new(i18n::tr(
                "关闭后仍可双击年份或月份柱子直接新开对应时间范围的独立会话标签。",
                "Double-clicking a year or month bar still opens a filtered session tab when disabled.",
            ))
            .size(10.5)
            .color(p.coffee),
        );
        ui.add_space(6.0);
        ui.checkbox(
            &mut draft.duplicates_infinite_waterfall,
            RichText::new(i18n::tr(
                "查重双列瀑布流启用无限滚动（触底自动续载）",
                "Enable infinite scroll in Duplicates two-column waterfall",
            ))
            .size(12.0),
        );
        ui.label(
            RichText::new(i18n::tr(
                "配合视口虚拟化裁剪，滚到底部自动加载后续分组；关闭时可手动点击「加载更多」或「加载剩余全部」。",
                "Auto-loads more groups near the bottom using viewport virtualization.",
            ))
            .size(10.5)
            .color(p.coffee),
        );
    });
}

fn show_performance_section(
    ui: &mut Ui,
    draft: &mut settings::Settings,
    p: &widgets::Palette,
    ctx: PerformanceCtx<'_>,
) {
    section_heading(
        ui,
        i18n::tr("并发与高清解码", "Concurrency & HD Decoding"),
        i18n::tr(
            "按你的磁盘类型（NVMe / 机械盘 / NAS）与内存容量微调引擎吞吐。",
            "Tune engine concurrency for NVMe, HDD, or NAS storage and memory budget.",
        ),
        p,
    );
    widgets::card_compact(ui, |ui| {
        ui.label(
            RichText::new(i18n::tr("目录扫描并行线程", "Folder Scan Worker Threads"))
                .size(11.5)
                .strong()
                .color(p.text),
        );
        ui.add_space(4.0);
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = Vec2::new(6.0, 5.0);
            for count in [0usize, 2, 4, 8, 16, 24] {
                let label = if count == 0 {
                    i18n::tr("自动", "Auto").to_string()
                } else {
                    count.to_string()
                };
                if widgets::segment_chip(ui, &label, draft.scan_threads == count).clicked() {
                    draft.scan_threads = count;
                }
            }
        });
        ui.label(
            RichText::new(i18n::tr(
                "机械硬盘或低速 NAS 建议 2–4 线程减少随机寻道；本地 NVMe 推荐「自动」或 16+。",
                "Use 2–4 threads for HDD/NAS to avoid seek thrashing; Auto or 16+ shines on local NVMe.",
            ))
            .size(10.5)
            .color(p.coffee),
        );

        ui.add_space(10.0);
        ui.label(
            RichText::new(i18n::tr("批量 EXIF 写入线程", "Batch EXIF Write Threads"))
                .size(11.5)
                .strong()
                .color(p.text),
        );
        ui.add_space(4.0);
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = Vec2::new(6.0, 5.0);
            for count in [0usize, 1, 2, 4, 8] {
                let label = if count == 0 {
                    i18n::tr("自动", "Auto").to_string()
                } else {
                    count.to_string()
                };
                if widgets::segment_chip(ui, &label, draft.batch_write_threads == count).clicked() {
                    draft.batch_write_threads = count;
                }
            }
        });

        ui.add_space(10.0);
        ui.label(
            RichText::new(i18n::tr(
                "查重高清对比台最大解码边长",
                "HD Compare Workbench Max Resolution",
            ))
            .size(11.5)
            .strong()
            .color(p.text),
        );
        ui.add_space(4.0);
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = Vec2::new(6.0, 5.0);
            for preset in COMPARE_MAX_PRESETS {
                let tag = match preset {
                    1200 => i18n::tr("1200px · 省内存", "1200px · Light"),
                    2400 => i18n::tr("2400px · 超清数毛", "2400px · Ultra"),
                    _ => i18n::tr("1600px · 均衡", "1600px · Balanced"),
                };
                if widgets::segment_chip(ui, tag, draft.compare_max_px == preset).clicked() {
                    draft.compare_max_px = preset;
                }
            }
        });
    });

    ui.add_space(12.0);
    section_heading(
        ui,
        i18n::tr("本地磁盘缓存", "Disk Cache Storage"),
        i18n::tr(
            "缩略图、元数据与查重视觉指纹均保存在本地目录。",
            "Thumbnails, metadata, and perceptual hashes are stored locally.",
        ),
        p,
    );
    widgets::card_compact(ui, |ui| {
        ui.label(
            RichText::new(i18n::tr("缓存目录", "Cache Directory"))
                .size(11.5)
                .strong()
                .color(p.text),
        );
        let cache_path = draft.cache_dir().display().to_string();
        ui.add(Label::new(RichText::new(&cache_path).size(11.0).color(p.muted)).truncate())
            .on_hover_text(cache_path);
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            if widgets::btn_secondary(ui, i18n::tr("选择目录…", "Browse…")).clicked() {
                *ctx.choose_cache = true;
            }
            if widgets::btn_secondary(ui, i18n::tr("恢复默认", "Reset Default")).clicked() {
                *ctx.default_cache = true;
            }
            if widgets::btn_secondary(ui, i18n::tr("打开目录", "Open Folder")).clicked() {
                *ctx.open_cache = true;
            }
        });
        if ctx.any_scanning {
            ui.add_space(4.0);
            ui.label(
                RichText::new(i18n::tr(
                    "扫描或视觉分析进行中，缓存目录暂不可切换。",
                    "Cannot switch cache directory while scanning or analyzing.",
                ))
                .size(10.5)
                .color(p.amber),
            );
        }

        ui.add_space(10.0);
        ui.label(
            RichText::new(i18n::tr(
                "缩略图与预览磁盘缓存上限",
                "Thumbnail & Preview Cache Limit",
            ))
            .size(11.5)
            .strong()
            .color(p.text),
        );
        ui.add_space(4.0);
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = Vec2::new(6.0, 5.0);
            for preset in [512u64, 1024, 2048, 4096, 8192] {
                let label = if preset >= 1024 {
                    format!("{} GB", preset / 1024)
                } else {
                    format!("{preset} MB")
                };
                if widgets::segment_chip(ui, &label, draft.cache_limit_mb == preset).clicked() {
                    draft.cache_limit_mb = preset;
                }
            }
            ui.add_sized(
                Vec2::new(104.0, widgets::BTN_HEIGHT),
                egui::DragValue::new(&mut draft.cache_limit_mb)
                    .range(settings::cache_limit_range_mb())
                    .speed(64.0)
                    .suffix(" MB"),
            );
        });

        ui.add_space(8.0);
        ui.label(
            RichText::new(if i18n::is_en() {
                format!(
                    "Usage: Thumbs {} · Metadata {} ({} items) · Vision {} items",
                    format_bytes(ctx.usage),
                    format_bytes(ctx.metadata_size),
                    ctx.metadata_records,
                    ctx.vision_records,
                )
            } else {
                format!(
                    "当前占用：缩略图/预览 {} · 元数据 {} ({} 条) · 视觉指纹 {} 条",
                    format_bytes(ctx.usage),
                    format_bytes(ctx.metadata_size),
                    ctx.metadata_records,
                    ctx.vision_records,
                )
            })
            .size(11.0)
            .color(p.coffee),
        );
        ui.add_space(6.0);
        if widgets::btn_tinted(ui, i18n::tr("清理全部缓存", "Clear All Caches"), p.red).clicked()
        {
            *ctx.clear_cache = true;
        }
    });
}

fn show_workflow_section(
    ui: &mut Ui,
    draft: &mut settings::Settings,
    p: &widgets::Palette,
    ctx: WorkflowCtx<'_>,
) {
    section_heading(
        ui,
        i18n::tr("写入安全与输出目录", "Write Safety & Subfolders"),
        i18n::tr(
            "查重严格度与分页/双列切换已常驻「查重」工具栏并自动记忆。",
            "Duplicate sensitivity & layout live directly in the Duplicates bar and auto-save.",
        ),
        p,
    );
    widgets::card_compact(ui, |ui| {
        ui.checkbox(
            &mut draft.backup,
            RichText::new(i18n::tr(
                "写入 EXIF 前自动创建 .bak 备份",
                "Create .bak backup before writing EXIF",
            ))
            .size(12.0),
        );
        ui.add_space(6.0);
        ui.columns(3, |cols| {
            cols[0].label(
                RichText::new(i18n::tr("重复隔离目录", "Quarantine Folder"))
                    .size(11.0)
                    .strong()
                    .color(p.text),
            );
            cols[0].add_space(2.0);
            cols[0].add(
                TextEdit::singleline(&mut draft.quarantine_folder)
                    .hint_text(settings::DEFAULT_QUARANTINE_FOLDER)
                    .desired_width(f32::INFINITY),
            );

            cols[1].label(
                RichText::new(i18n::tr("隐写水印目录", "Watermark Folder"))
                    .size(11.0)
                    .strong()
                    .color(p.text),
            );
            cols[1].add_space(2.0);
            cols[1].add(
                TextEdit::singleline(&mut draft.watermark_folder)
                    .hint_text("watermarked")
                    .desired_width(f32::INFINITY),
            );

            cols[2].label(
                RichText::new(i18n::tr("画框输出目录", "Framed Output"))
                    .size(11.0)
                    .strong()
                    .color(p.text),
            );
            cols[2].add_space(2.0);
            cols[2].add(
                TextEdit::singleline(&mut draft.frame_folder)
                    .hint_text("framed")
                    .desired_width(f32::INFINITY),
            );
        });
    });

    ui.add_space(8.0);
    section_heading(
        ui,
        i18n::tr(
            "画框商标与私有 Logo 管理",
            "Frame Watermark Logos & Private Emblem",
        ),
        i18n::tr(
            "默认内置原创几何致敬徽章；可上传自定义品牌商标映射，或一键切换为「仅使用私有 Logo」。",
            "Ships with original parody emblems; upload custom brand logos or lock to a private logo for all photos.",
        ),
        p,
    );
    widgets::card_compact(ui, |ui| {
        let priv_color = if draft.frame_logo.only_private_logo {
            p.amber
        } else {
            p.text
        };
        ui.checkbox(
            &mut draft.frame_logo.only_private_logo,
            RichText::new(i18n::tr(
                "仅使用私有 Logo（无视相机型号，禁用下方全部品牌/内置徽标，统一叠加自定义图案）",
                "Use Private Logo Only (ignore camera brand, disable all options below)",
            ))
            .size(12.0)
            .strong()
            .color(priv_color),
        );
        ui.add_space(6.0);
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = Vec2::new(6.0, 5.0);
            let priv_label = draft
                .frame_logo
                .private_logo_path
                .as_ref()
                .and_then(|path| path.file_name())
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| i18n::tr("未上传私有 Logo", "No private logo set").to_string());
            ui.label(
                RichText::new(format!(
                    "{}{}",
                    i18n::tr("私有图案：", "Private logo: "),
                    priv_label
                ))
                .size(11.0)
                .color(p.muted),
            );
            if widgets::btn_secondary(ui, i18n::tr("上传私有 Logo…", "Upload Private Logo…"))
                .clicked()
            {
                *ctx.upload_private_logo = true;
            }
            if draft.frame_logo.private_logo_path.is_some()
                && widgets::btn_ghost(ui, i18n::tr("清除", "Clear")).clicked()
            {
                *ctx.clear_private_logo = true;
            }
            if widgets::btn_ghost(ui, i18n::tr("打开商标目录", "Open Logos Folder")).clicked()
            {
                *ctx.open_logos_dir = true;
            }
        });

        ui.add_space(8.0);
        // 勾选「仅使用私有 Logo」时，下方所有内置徽章与品牌映射表全部置灰锁定
        let brand_controls_enabled = !draft.frame_logo.only_private_logo;
        ui.add_enabled_ui(brand_controls_enabled, |ui| {
            ui.label(
                RichText::new(i18n::tr("默认内置徽章风格", "Built-in Emblem Mode"))
                    .size(11.5)
                    .strong()
                    .color(p.text),
            );
            ui.add_space(4.0);
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = Vec2::new(6.0, 5.0);
                for mode in BuiltinBadgeMode::ALL {
                    if widgets::segment_chip(
                        ui,
                        mode.label(),
                        draft.frame_logo.builtin_mode == mode,
                    )
                    .clicked()
                    {
                        draft.frame_logo.builtin_mode = mode;
                    }
                }
            });

            ui.add_space(8.0);
            ui.label(
                RichText::new(i18n::tr(
                    "自定义品牌商标映射（按 EXIF Make / Model 关键词优先匹配）",
                    "Custom Brand Logo Mapping (matched against EXIF Make / Model)",
                ))
                .size(11.5)
                .strong()
                .color(p.text),
            );
            ui.add_space(4.0);
            if draft.frame_logo.brand_rules.is_empty() {
                ui.label(
                    RichText::new(i18n::tr(
                        "暂未添加自定义商标。输入品牌关键词（如 LEICA / SONY / XIAOMI / CANON）并上传透明 PNG 即可覆盖默认徽章。",
                        "No custom brand logos yet. Enter a keyword (e.g. LEICA, SONY, XIAOMI) and upload a PNG to override defaults.",
                    ))
                    .size(10.5)
                    .color(p.coffee),
                );
            } else {
                for (idx, rule) in draft.frame_logo.brand_rules.iter().enumerate() {
                    let fname = rule
                        .logo_path
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_else(|| rule.logo_path.display().to_string());
                    widgets::split_row(
                        ui,
                        20.0,
                        |ui| {
                            if widgets::btn_ghost(ui, i18n::tr("移除", "Remove")).clicked() {
                                *ctx.remove_brand_rule = Some(idx);
                            }
                        },
                        |ui| {
                            widgets::pill(ui, &rule.keyword, p.ice);
                            ui.label(RichText::new("→").size(11.0).color(p.coffee));
                            ui.add(
                                Label::new(RichText::new(&fname).size(11.0).color(p.muted))
                                    .truncate(),
                            )
                            .on_hover_text(rule.logo_path.display().to_string());
                        },
                    );
                }
            }
            ui.add_space(5.0);
            ui.horizontal(|ui| {
                ui.add(
                    TextEdit::singleline(ctx.new_brand_keyword)
                        .hint_text(i18n::tr("品牌关键词，如 LEICA / SONY", "Keyword e.g. LEICA / SONY"))
                        .desired_width(210.0),
                );
                if ui
                    .add_enabled(
                        !ctx.new_brand_keyword.trim().is_empty(),
                        widgets::button_secondary_widget(
                            ui,
                            i18n::tr("上传并绑定商标…", "Upload Logo…"),
                        ),
                    )
                    .clicked()
                {
                    *ctx.upload_brand_rule = Some(ctx.new_brand_keyword.clone());
                }
            });
        });
    });

    ui.add_space(8.0);
    section_heading(
        ui,
        i18n::tr(
            "隐写水印引擎（v2 抗裁剪与抗二创）",
            "Watermark Engine (v2 Resilient)",
        ),
        i18n::tr(
            "结合分块自同步像素隐写与多尺度色彩无关视觉指纹，抵御裁切、调色与二创。",
            "Combines self-sync tiled LSB with multi-scale color-invariant visual hashes.",
        ),
        p,
    );
    widgets::card_compact(ui, |ui| {
        ui.checkbox(
            &mut draft.watermark_robust,
            RichText::new(i18n::tr(
                "启用抗裁剪、抗调色与抗二次创作增强模式（推荐）",
                "Enable crop, color-grading & remix resilient mode (Recommended)",
            ))
            .size(12.0),
        );
        ui.add_space(4.0);
        ui.label(
            RichText::new(i18n::tr(
                "• 64×64 分块自同步平铺 LSB + 多块多数表决：任意偏心裁剪（≥64px）或局部贴纸/文字涂抹仍可直接还原原文。\n• 20 锚点双轴梯度 + DCT 结构指纹 + 镜像匹配：即便经过重度调色 LUT、黑白滤镜、水平翻转、加条幅或 JPEG 重压缩仍可溯源。",
                "• 64×64 self-sync tiled LSB with majority voting: survives off-center crops (≥64px) and sticker/doodle occlusion.\n• 20-anchor dual-axis gradient + DCT structural index + mirror matching: survives color grading, B&W filters, horizontal flips, overlays, and JPEG recompression.",
            ))
            .size(10.5)
            .color(p.coffee),
        );
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            ui.label(
                RichText::new(if i18n::is_en() {
                    format!(
                        "Local visual watermark index: {} records",
                        ctx.watermark_records
                    )
                } else {
                    format!(
                        "本地水印视觉指纹库：已登记 {} 条作品",
                        ctx.watermark_records
                    )
                })
                .size(11.0)
                .color(p.muted),
            );
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui
                    .add_enabled(
                        ctx.watermark_records > 0,
                        egui::Button::new(
                            RichText::new(i18n::tr("清空指纹库", "Clear Index"))
                                .size(11.0)
                                .color(if ctx.watermark_records > 0 {
                                    p.red
                                } else {
                                    p.muted
                                }),
                        )
                        .fill(if ctx.watermark_records > 0 {
                            widgets::color_soft(p.red, if p.dark { 26 } else { 18 })
                        } else {
                            p.surface_soft
                        })
                        .stroke(Stroke::new(
                            1.0,
                            if ctx.watermark_records > 0 {
                                widgets::color_soft(p.red, 95)
                            } else {
                                p.border
                            },
                        ))
                        .corner_radius(7),
                    )
                    .clicked()
                {
                    *ctx.clear_watermark_index = true;
                }
            });
        });
    });
}

fn show_api_section(
    ui: &mut Ui,
    draft: &mut settings::Settings,
    p: &widgets::Palette,
    ctx: ApiSectionCtx<'_>,
) {
    section_heading(
        ui,
        i18n::tr("本地插件双向 HTTP API", "Local Plugin HTTP API"),
        i18n::tr(
            "仅监听 127.0.0.1，支持外部本地/线上 AI 插件读取目录与当前选区，并安全回写选片评分、角标与标签注解（绝不修改原图）。",
            "Loopback-only API for local/cloud AI plugins to read metadata & selection and post non-destructive scores/badges/tags.",
        ),
        p,
    );
    widgets::card_compact(ui, |ui| {
        ui.checkbox(
            &mut draft.api_enabled,
            RichText::new(i18n::tr(
                "启用仅限 127.0.0.1 的本地插件接口",
                "Enable local plugin HTTP API on 127.0.0.1",
            ))
            .size(12.0),
        );
        ui.add_space(4.0);
        ui.add_enabled(
            draft.api_enabled,
            egui::Checkbox::new(
                &mut draft.api_allow_annotations,
                RichText::new(i18n::tr(
                    "允许外部插件回写评分、选片状态与标签注解（POST /v1/annotations）",
                    "Allow plugins to post scores, cull status & tags (POST /v1/annotations)",
                ))
                .size(11.5),
            ),
        );
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            ui.label(
                RichText::new(i18n::tr("监听端口", "Port"))
                    .size(11.5)
                    .color(p.muted),
            );
            ui.add(
                egui::DragValue::new(&mut draft.api_port)
                    .range(1024..=65535)
                    .speed(1.0),
            );
            ui.add_space(12.0);
            let (status, color) = if ctx.api_running {
                (
                    format!(
                        "{} · 127.0.0.1:{}",
                        i18n::tr("● 运行中", "● Running"),
                        ctx.api_port.unwrap_or(ctx.saved_port)
                    ),
                    p.green,
                )
            } else if ctx.saved_enabled {
                (i18n::tr("● 未启动", "● Stopped").to_string(), p.red)
            } else {
                (i18n::tr("○ 已关闭", "○ Disabled").to_string(), p.muted)
            };
            ui.label(RichText::new(status).size(11.5).color(color));
        });
        if let Some(error) = ctx.api_error {
            ui.add_space(3.0);
            ui.label(RichText::new(error).size(10.5).color(p.red));
        }

        ui.add_space(10.0);
        ui.label(
            RichText::new(i18n::tr("访问令牌（Bearer Token）", "Bearer Token"))
                .size(11.5)
                .strong()
                .color(p.text),
        );
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            ui.label(
                RichText::new(token_hint(&draft.api_token))
                    .size(11.5)
                    .monospace()
                    .color(p.text),
            );
            if ui
                .add_enabled(
                    !draft.api_token.is_empty(),
                    widgets::button_secondary_widget(ui, i18n::tr("复制 Token", "Copy Token")),
                )
                .clicked()
            {
                *ctx.copy_token = true;
            }
            if widgets::btn_secondary(ui, i18n::tr("重新生成", "Regenerate")).clicked() {
                *ctx.regenerate_token = true;
            }
        });
        if draft.api_token != ctx.saved_token {
            ui.add_space(3.0);
            ui.label(
                RichText::new(i18n::tr(
                    "Token 已变更，保存后重启接口生效。",
                    "Token changed — save to restart API with the new token.",
                ))
                .size(10.5)
                .color(p.amber),
            );
        }

        ui.add_space(10.0);
        ui.horizontal(|ui| {
            ui.label(
                RichText::new(i18n::tr("快速调用示例", "Quick Call Example"))
                    .size(11.5)
                    .strong()
                    .color(p.text),
            );
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if widgets::btn_secondary(ui, i18n::tr("复制 curl 命令", "Copy curl Command"))
                    .clicked()
                {
                    *ctx.copy_curl = true;
                }
            });
        });
        ui.add_space(4.0);
        let preview_port = ctx.api_port.unwrap_or(draft.api_port);
        let preview_cmd = format!(
            "curl -H \"Authorization: Bearer {}\" http://127.0.0.1:{}/v1/folders",
            if draft.api_token.is_empty() {
                "<TOKEN>".to_string()
            } else {
                token_hint(&draft.api_token)
            },
            preview_port
        );
        Frame::new()
            .fill(p.surface_soft)
            .stroke(Stroke::new(1.0, p.border))
            .corner_radius(7)
            .inner_margin(Margin::symmetric(9, 7))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.add(
                    Label::new(
                        RichText::new(preview_cmd)
                            .size(10.5)
                            .monospace()
                            .color(p.muted),
                    )
                    .wrap(),
                );
            });
        ui.add_space(6.0);
        ui.label(
            RichText::new(i18n::tr(
                "支持端点：GET /v1/ping · /v1/folders · /v1/selection · /v1/files · /v1/annotations · POST/DELETE /v1/annotations",
                "Endpoints: GET /v1/ping · /v1/folders · /v1/selection · /v1/files · /v1/annotations · POST/DELETE /v1/annotations",
            ))
            .size(10.0)
            .color(p.coffee),
        );
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            ui.label(
                RichText::new(if i18n::is_en() {
                    format!(
                        "Stored plugin / auto-cull annotations: {}",
                        ctx.annotation_records
                    )
                } else {
                    format!("已保存的插件与自动选片注解：{} 条", ctx.annotation_records)
                })
                .size(11.0)
                .color(p.muted),
            );
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui
                    .add_enabled(
                        ctx.annotation_records > 0,
                        widgets::button_secondary_widget(
                            ui,
                            i18n::tr("清空注解", "Clear Annotations"),
                        ),
                    )
                    .clicked()
                {
                    *ctx.clear_annotations = true;
                }
            });
        });
    });
}

fn section_heading(ui: &mut Ui, title: &str, desc: &str, p: &widgets::Palette) {
    ui.label(RichText::new(title).size(14.0).strong().color(p.text));
    ui.label(RichText::new(desc).size(10.5).color(p.coffee));
    ui.add_space(4.0);
}

fn nav_item(ui: &mut Ui, section: SettingsSection, active: bool) -> egui::Response {
    let p = widgets::palette(ui);
    let width = ui.available_width();
    let (rect, response) = ui.allocate_exact_size(Vec2::new(width, 46.0), Sense::click());
    let painter = ui.painter();
    let fill = if active {
        widgets::color_soft(p.ice, if p.dark { 28 } else { 20 })
    } else if response.hovered() {
        widgets::color_soft(p.text, if p.dark { 10 } else { 8 })
    } else {
        Color32::TRANSPARENT
    };
    painter.rect_filled(rect, 8, fill);
    if active {
        let bar = Rect::from_min_size(
            egui::pos2(rect.left() + 3.0, rect.top() + 10.0),
            Vec2::new(3.0, rect.height() - 20.0),
        );
        painter.rect_filled(bar, 2, p.ice);
    }
    painter.text(
        egui::pos2(rect.left() + 14.0, rect.top() + 16.0),
        Align2::LEFT_CENTER,
        section.title(),
        FontId::proportional(12.5),
        if active { p.ice } else { p.text },
    );
    painter.text(
        egui::pos2(rect.left() + 14.0, rect.top() + 33.0),
        Align2::LEFT_CENTER,
        section.subtitle(),
        FontId::proportional(9.8),
        p.coffee,
    );
    if response.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    response
}

fn is_settings_dirty(draft: &settings::Settings, saved: &settings::Settings) -> bool {
    draft.language != saved.language
        || draft.theme != saved.theme
        || draft.show_raw_tags != saved.show_raw_tags
        || draft.confirm_external_video != saved.confirm_external_video
        || draft.hide_output_subfolders != saved.hide_output_subfolders
        || draft.scan_threads != saved.scan_threads
        || draft.batch_write_threads != saved.batch_write_threads
        || draft.compare_max_px != saved.compare_max_px
        || draft.cache_dir != saved.cache_dir
        || draft.cache_limit_mb != saved.cache_limit_mb
        || draft.backup != saved.backup
        || draft.quarantine_folder != saved.quarantine_folder
        || draft.watermark_folder != saved.watermark_folder
        || draft.frame_folder != saved.frame_folder
        || draft.frame_style != saved.frame_style
        || draft.frame_logo != saved.frame_logo
        || draft.watermark_robust != saved.watermark_robust
        || draft.api_enabled != saved.api_enabled
        || draft.api_allow_annotations != saved.api_allow_annotations
        || draft.api_port != saved.api_port
        || draft.stats_bar_hover_preview != saved.stats_bar_hover_preview
        || draft.duplicates_infinite_waterfall != saved.duplicates_infinite_waterfall
        || draft.api_token != saved.api_token
}

fn theme_option_card(ui: &mut Ui, mode: ThemeMode, selected: bool) -> egui::Response {
    let p = widgets::palette(ui);
    let preview_p = widgets::palette_for(mode);
    let width = ui.available_width();
    let (rect, response) = ui.allocate_exact_size(Vec2::new(width, 66.0), Sense::click());
    let painter = ui.painter();
    painter.rect_filled(
        rect,
        10,
        if selected {
            widgets::color_soft(p.ice, if p.dark { 24 } else { 18 })
        } else {
            p.surface_soft
        },
    );
    painter.rect_stroke(
        rect,
        10,
        Stroke::new(
            if selected { 1.5 } else { 1.0 },
            if selected { p.ice } else { p.border },
        ),
        egui::StrokeKind::Inside,
    );

    let swatch = Rect::from_min_size(rect.min + Vec2::new(9.0, 9.0), Vec2::new(54.0, 48.0));
    painter.rect_filled(swatch, 7, preview_p.canvas);
    painter.rect_stroke(
        swatch,
        7,
        Stroke::new(1.0, preview_p.border_strong),
        egui::StrokeKind::Inside,
    );
    painter.rect_filled(
        Rect::from_min_size(swatch.min + Vec2::new(5.0, 7.0), Vec2::new(44.0, 14.0)),
        4,
        preview_p.surface_solid,
    );
    painter.circle_filled(swatch.min + Vec2::new(15.0, 34.0), 5.0, preview_p.ice);
    painter.circle_filled(swatch.min + Vec2::new(27.0, 34.0), 5.0, preview_p.amber);
    painter.circle_filled(swatch.min + Vec2::new(39.0, 34.0), 5.0, preview_p.coffee);

    painter.text(
        egui::pos2(rect.left() + 73.0, rect.top() + 24.0),
        Align2::LEFT_CENTER,
        mode.label(),
        FontId::proportional(12.5),
        if selected { p.ice } else { p.text },
    );
    painter.text(
        egui::pos2(rect.left() + 73.0, rect.top() + 43.0),
        Align2::LEFT_CENTER,
        match mode {
            ThemeMode::Light => i18n::tr("霜白纸感 · 冰蓝暖珀", "Soft gallery paper"),
            ThemeMode::Dark => i18n::tr("星夜靛灰 · 低噪护眼", "Deep indigo slate"),
        },
        FontId::proportional(10.0),
        p.coffee,
    );
    if response.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    response
}
