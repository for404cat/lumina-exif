mod browse;
mod detail;
mod dialogs;
mod duplicates;
mod helpers;
mod lightbox;
mod settings;
mod shell;
mod stats;
mod studio;
mod tab;

use std::collections::{HashMap, HashSet, VecDeque};
use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::task::{Context as TaskContext, Poll, Waker};
use std::time::{Duration, Instant};

use eframe::egui::{self, Color32, FontData, FontDefinitions, FontFamily, Frame, Id, Margin, Ui};

use crate::annotations::AnnotationStore;
use crate::api::{ApiFile, ApiFolder, ApiRegistry, ApiServer};
use crate::cache::CacheStore;
use crate::catalog::RatingCatalog;
use crate::details::{self, DetailsService};
use crate::exif_io;
use crate::frame_watermark::{FrameExportOutcome, FrameMetadata};
use crate::i18n::{self, Language};
use crate::map_picker::{
    self, MapModalAction, MapPickerModal, MapPickerTarget, MapService, MapViewState,
};
use crate::metacache::MetadataCache;
use crate::model::{MediaEntry, MediaKind, is_writable_extension, trim_float};
use crate::platform;
use crate::scan::{self, ScanMsg};
use crate::settings::{DuplicatesLayout, Settings, ThemeMode};
use crate::thumbs::{ImageJob, ImageService};
use crate::vision::{self, VisionCache, VisionMsg};
use crate::watermark::WatermarkIndex;
use crate::widgets;

use self::duplicates::next_candidate_index;
use self::helpers::{
    default_collapsed_groups, duplicates_total_pages, entry_key, export_manifest_csv_with_progress,
    export_manifest_json_with_progress, folder_title, go_duplicates_page, is_previewable,
    quarantine_files, refresh_filter, same_folder,
};
use self::settings::SettingsSection;
pub use self::tab::ViewTab;
use self::tab::{
    BatchEditDraft, DUPLICATES_WATERFALL_CHUNK, DeleteRequest, DetailTab, DuplicateCompare,
    FolderTab, LightboxState, QuarantineRequest, SCAN_FILTER_INTERVAL,
};

pub(super) const THUMB_SIZE: u32 = 112;
pub(super) const THUMB_LARGE_SIZE: u32 = 256;
pub(super) const PREVIEW_MAX: u32 = 1600;
const MAX_THUMB_TEXTURES: usize = 256;
const MAX_COMPARE_TEXTURES: usize = 16;
pub(super) const MAX_THUMB_INFLIGHT: usize = 48;
pub(super) const THUMB_VARIANT: u32 = 1;
const PREVIEW_VARIANT: u32 = 2;
pub(super) const THUMB_LARGE_VARIANT: u32 = 3;
const COMPARE_VARIANTS: [u32; 3] = [4, 41, 43];
pub(super) const GRID_SPACING: f32 = 7.0;
const API_PUBLISH_INTERVAL: Duration = Duration::from_millis(1000);
const MAX_CONCURRENT_SCANS: usize = 2;
const MAX_SCAN_BATCHES_PER_FRAME: usize = 64;
const MAX_TEXTURE_UPLOADS_PER_FRAME: usize = 8;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum ToastKind {
    Info,
    Success,
    Error,
}

pub(super) struct Toast {
    pub kind: ToastKind,
    pub text: String,
    pub created: Instant,
}

pub(super) struct FrameExportReport {
    pub exported: Vec<FrameExportOutcome>,
    pub failed: usize,
    pub last_error: Option<String>,
}

#[derive(Clone)]
pub(super) struct PendingBatchExif {
    pub tab_id: u64,
    pub paths: Vec<PathBuf>,
    pub draft: BatchEditDraft,
    pub summary_title: String,
    pub summary_detail: String,
}

enum BackgroundTaskOutcome {
    BatchExif {
        tab_id: u64,
        ok_paths: Vec<PathBuf>,
        failed: Vec<(PathBuf, String)>,
        cancelled: bool,
        elapsed: Duration,
    },
    Delete {
        tab_id: u64,
        permanent: bool,
        deleted: Vec<PathBuf>,
        failed: Vec<(PathBuf, String)>,
        cancelled: bool,
    },
    Quarantine {
        tab_id: u64,
        moved: Vec<PathBuf>,
        failed: Vec<(PathBuf, String)>,
        dest_dir: PathBuf,
        cancelled: bool,
    },
    ManifestExport {
        output: PathBuf,
        result: Result<usize, String>,
        cancelled: bool,
    },
}

pub(super) struct BackgroundTask {
    pub title: String,
    pub total: usize,
    pub done: Arc<AtomicUsize>,
    pub cancel: Arc<AtomicBool>,
    rx: Receiver<BackgroundTaskOutcome>,
    pub started: Instant,
}

#[derive(Default)]
pub(super) struct PreviewState {
    pub path: Option<PathBuf>,
    pub key: u64,
    pub texture: Option<egui::TextureHandle>,
    pub error: Option<String>,
    pub loading: bool,
}

#[derive(Clone)]
pub(super) enum TabAction {
    Select(PathBuf),
    Rescan,
    ToggleRecursive,
    Close,
    CloseApp,
}

pub(super) struct PendingAction {
    pub tab_id: u64,
    pub action: TabAction,
}

type FolderPicker = Pin<Box<dyn Future<Output = Option<Vec<rfd::FileHandle>>> + Send>>;

#[derive(Default)]
pub struct LaunchOptions {
    pub initial_paths: Vec<PathBuf>,
    pub initial_view: Option<ViewTab>,
    pub initial_settings: Option<Settings>,
    pub theme_override: Option<ThemeMode>,
    pub lang_override: Option<Language>,
    pub open_settings: bool,
    pub settings_tab: Option<String>,
}

pub struct ExifStudioApp {
    pub(super) tabs: Vec<FolderTab>,
    pub(super) active: Option<usize>,
    next_tab_id: u64,
    start_view: Option<ViewTab>,
    folder_picker: Option<FolderPicker>,
    detail_loader: DetailsService,
    pub(super) ratings: RatingCatalog,
    pub(super) annotations: Arc<AnnotationStore>,
    annotations_seen_rev: u64,
    watermark_index: WatermarkIndex,
    pub(super) vision_cache: Arc<VisionCache>,
    pub(super) thumbs: ImageService,
    previews: ImageService,
    compare_loader: ImageService,
    pub(super) thumb_textures: HashMap<u64, egui::TextureHandle>,
    thumb_ready: VecDeque<(u64, egui::ColorImage)>,
    pub(super) thumb_pending: HashSet<u64>,
    pub(super) thumb_failed: HashSet<u64>,
    thumb_lru: VecDeque<u64>,
    pub(super) compare_textures: HashMap<u64, egui::TextureHandle>,
    pub(super) compare_pending: HashSet<u64>,
    pub(super) compare_failed: HashSet<u64>,
    compare_lru: VecDeque<u64>,
    pub(super) preview: PreviewState,
    pub(super) cache: Arc<CacheStore>,
    pub(super) meta_cache: Arc<MetadataCache>,
    pub(super) settings: Settings,
    pub(super) settings_draft: Settings,
    cli_theme_override: Option<ThemeMode>,
    cli_lang_override: Option<Language>,
    persisted_theme: ThemeMode,
    persisted_lang: Language,
    allow_close: bool,
    pending_close_viewport: bool,
    settings_section: SettingsSection,
    pub(super) settings_brand_keyword: String,
    pub(super) show_settings: bool,
    studio: studio::StudioState,
    pub(super) show_onboarding_guide: bool,
    pub(super) pending_open_video: Option<PathBuf>,
    pub(super) pending_quarantine: Option<QuarantineRequest>,
    pub(super) pending_delete: Option<DeleteRequest>,
    pub(super) pending_batch_exif: Option<PendingBatchExif>,
    pub(super) bg_task: Option<BackgroundTask>,
    pending_date_session: Option<(u64, tab::DateScopeFilter)>,
    pub(super) map_service: MapService,
    pub(super) map_modal: Option<MapPickerModal>,
    map_modal_seq: u64,
    pub(super) collapsed: HashSet<String>,
    pub(super) toast: Option<Toast>,
    pub(super) pending_action: Option<PendingAction>,
    api_registry: Arc<ApiRegistry>,
    pub(super) api_server: Option<ApiServer>,
    pub(super) api_error: Option<String>,
    pub(super) api_dirty: bool,
    api_last_publish: Instant,
}

impl ExifStudioApp {
    pub fn new(
        cc: &eframe::CreationContext<'_>,
        initial: Option<PathBuf>,
        open_stats: bool,
    ) -> Self {
        Self::with_options(
            cc,
            LaunchOptions {
                initial_paths: initial.into_iter().collect(),
                initial_view: open_stats.then_some(ViewTab::Stats),
                initial_settings: None,
                theme_override: None,
                lang_override: None,
                open_settings: false,
                settings_tab: None,
            },
        )
    }

    pub fn with_options(cc: &eframe::CreationContext<'_>, options: LaunchOptions) -> Self {
        install_fonts(&cc.egui_ctx);
        let mut settings = options.initial_settings.unwrap_or_else(Settings::load);
        let persisted_theme = settings.theme;
        let persisted_lang = settings.language;
        let cli_theme_override = options.theme_override;
        let cli_lang_override = options.lang_override;
        if let Some(theme) = options.theme_override {
            settings.theme = theme;
        }
        if let Some(lang) = options.lang_override {
            settings.language = lang;
        }
        i18n::set(settings.language);
        widgets::apply_theme(&cc.egui_ctx, settings.theme);

        let cache_root = settings.cache_dir();
        let map_service = MapService::new(cache_root.clone());
        let cache = Arc::new(CacheStore::new(
            cache_root.clone(),
            settings.cache_limit_bytes(),
        ));
        let meta_cache = Arc::new(MetadataCache::load(metadata_cache_path(&cache_root)));
        let workers = image_worker_count();
        let settings_draft = settings.clone();
        let ratings = RatingCatalog::load();
        let annotations = AnnotationStore::load();
        let annotations_seen_rev = annotations.revision();
        let watermark_index = WatermarkIndex::load();
        let vision_cache = Arc::new(VisionCache::load(vision_cache_path(&cache_root)));
        let show_onboarding_guide =
            !options.open_settings && settings.last_seen_guide_version != env!("CARGO_PKG_VERSION");
        let studio = studio::StudioState::from_settings(&settings);
        let mut app = Self {
            tabs: Vec::new(),
            active: None,
            next_tab_id: 1,
            start_view: options.initial_view,
            folder_picker: None,
            detail_loader: DetailsService::new(),
            ratings,
            annotations,
            annotations_seen_rev,
            watermark_index,
            vision_cache,
            thumbs: ImageService::new("exif-thumbnails", workers, cache.clone()),
            previews: ImageService::new_coalescing("exif-preview", cache.clone()),
            compare_loader: ImageService::new("exif-compare-hd", 2, cache.clone()),
            thumb_textures: HashMap::new(),
            thumb_ready: VecDeque::new(),
            thumb_pending: HashSet::new(),
            thumb_failed: HashSet::new(),
            thumb_lru: VecDeque::new(),
            compare_textures: HashMap::new(),
            compare_pending: HashSet::new(),
            compare_failed: HashSet::new(),
            compare_lru: VecDeque::new(),
            preview: PreviewState::default(),
            cache,
            meta_cache,
            settings,
            settings_draft,
            cli_theme_override,
            cli_lang_override,
            persisted_theme,
            persisted_lang,
            allow_close: false,
            pending_close_viewport: false,
            settings_section: SettingsSection::General,
            settings_brand_keyword: String::new(),
            show_settings: false,
            studio,
            show_onboarding_guide,
            pending_open_video: None,
            pending_quarantine: None,
            pending_delete: None,
            pending_batch_exif: None,
            bg_task: None,
            pending_date_session: None,
            map_service,
            map_modal: None,
            map_modal_seq: 0,
            collapsed: default_collapsed_groups(),
            toast: None,
            pending_action: None,
            api_registry: Arc::new(ApiRegistry::default()),
            api_server: None,
            api_error: None,
            api_dirty: false,
            api_last_publish: Instant::now(),
        };

        for path in options.initial_paths {
            app.open_path(path);
        }
        if app.settings.api_enabled {
            if app.settings.api_token.is_empty() {
                app.settings.ensure_api_token();
                app.save_settings();
            }
            if let Err(error) = app.restart_api() {
                app.set_toast(
                    ToastKind::Error,
                    format!(
                        "{}{error}",
                        i18n::tr("本地 API 启动失败：", "Failed to start local API: ")
                    ),
                );
            }
        }
        app.settings_draft = app.settings.clone();
        if options.open_settings {
            app.show_settings = true;
            if let Some(tab) = options.settings_tab.as_deref() {
                app.settings_section = SettingsSection::from_arg(tab);
            }
        }
        app
    }

    pub(super) fn save_settings(&self) {
        let mut to_save = self.settings.clone();
        if self.cli_theme_override.is_some() {
            to_save.theme = self.persisted_theme;
        }
        if self.cli_lang_override.is_some() {
            to_save.language = self.persisted_lang;
        }
        to_save.save();
    }

    pub(super) fn request_compare_hd(&mut self, key: u64, path: PathBuf, orientation: u16) {
        if self.compare_textures.contains_key(&key) {
            self.compare_lru.retain(|item| *item != key);
            self.compare_lru.push_back(key);
            return;
        }
        if self.compare_pending.contains(&key) || self.compare_failed.contains(&key) {
            return;
        }
        self.compare_pending.insert(key);
        self.compare_loader.request(ImageJob {
            path,
            max_size: self.settings.compare_max_px,
            orientation,
            cache_key: key,
        });
    }

    fn open_path(&mut self, path: PathBuf) {
        let path = std::path::absolute(&path).unwrap_or(path);
        if !path.exists() {
            self.set_toast(
                ToastKind::Error,
                format!(
                    "{}{}",
                    i18n::tr("路径不存在：", "Path does not exist: "),
                    path.display()
                ),
            );
            return;
        }
        let extension = path
            .extension()
            .map(|value| value.to_string_lossy().to_lowercase())
            .unwrap_or_default();
        if crate::model::kind_for_extension(&extension).is_some() {
            let parent = path
                .parent()
                .map(Path::to_path_buf)
                .unwrap_or_else(|| PathBuf::from("."));
            self.open_folder(parent, Some(path));
        } else {
            self.open_folder(path, None);
        }
    }

    fn open_folder(&mut self, folder: PathBuf, select: Option<PathBuf>) {
        let canonical = std::path::absolute(&folder).unwrap_or_else(|_| folder.clone());
        if let Some(index) = self
            .tabs
            .iter()
            .position(|tab| tab.date_filter.is_none() && same_folder(&tab.canonical, &canonical))
        {
            self.active = Some(index);
            if let Some(view) = self.start_view.take() {
                self.tabs[index].view = view;
                if view == ViewTab::Stats {
                    self.tabs[index].stats_dirty = true;
                }
            }
            if let Some(path) = select {
                self.request_action_at(index, TabAction::Select(path));
            } else {
                let name = folder_title(&folder);
                self.set_toast(
                    ToastKind::Info,
                    if i18n::is_en() {
                        format!("{name} is already open in a tab")
                    } else {
                        format!("{name} 已在标签页中打开")
                    },
                );
            }
            return;
        }

        let id = self.next_tab_id;
        self.next_tab_id = self.next_tab_id.saturating_add(1);
        let mut tab = FolderTab::new(id, folder, canonical);
        if let Some(view) = self.start_view.take() {
            tab.view = view;
        }
        self.tabs.push(tab);
        let index = self.tabs.len() - 1;
        self.active = Some(index);
        self.scan_tab_at(index, select);
    }

    pub(super) fn request_date_session(
        &mut self,
        source_tab_id: u64,
        filter: tab::DateScopeFilter,
    ) {
        self.pending_date_session = Some((source_tab_id, filter));
    }

    fn open_date_session(&mut self, source_tab_id: u64, filter: tab::DateScopeFilter) {
        let Some(source) = self.tabs.iter().find(|t| t.id == source_tab_id) else {
            return;
        };
        let canonical = source.canonical.clone();
        if let Some(existing_idx) = self
            .tabs
            .iter()
            .position(|t| t.date_filter == Some(filter) && same_folder(&t.canonical, &canonical))
        {
            self.active = Some(existing_idx);
            self.tabs[existing_idx].view = ViewTab::Browse;
            self.tabs[existing_idx].bump_transition();
            return;
        }
        let matched: Vec<MediaEntry> = source
            .entries
            .iter()
            .filter(|e| filter.matches(e))
            .cloned()
            .collect();
        if matched.is_empty() {
            self.set_toast(
                ToastKind::Info,
                i18n::tr(
                    "该时间范围内没有匹配的照片",
                    "No photos found in that time range",
                ),
            );
            return;
        }
        let count = matched.len();
        let total_bytes: u64 = matched.iter().map(|e| e.size).sum();
        let folder = source.folder.clone();
        let recursive = source.recursive;
        let id = self.next_tab_id;
        self.next_tab_id = self.next_tab_id.saturating_add(1);
        let mut new_tab = FolderTab::new(id, folder, canonical);
        new_tab.entries = matched;
        new_tab.image_count = count;
        new_tab.total_bytes = total_bytes;
        new_tab.recursive = recursive;
        new_tab.date_filter = Some(filter);
        new_tab.view = ViewTab::Browse;
        new_tab.entry_index_dirty = true;
        new_tab.filter_dirty = true;
        new_tab.stats_dirty = true;
        new_tab.rebuild_entry_index();
        self.tabs.push(new_tab);
        self.active = Some(self.tabs.len() - 1);
        let scope_label = filter.label();
        self.set_toast(
            ToastKind::Success,
            if i18n::is_en() {
                format!("Opened {scope_label} session ({count} photos)")
            } else {
                format!("已新开「{scope_label}」会话（{count} 张照片）")
            },
        );
    }

    pub(super) fn choose_folder(&mut self, ctx: &egui::Context) {
        if self.folder_picker.is_some() {
            self.set_toast(
                ToastKind::Info,
                i18n::tr("文件夹选择窗口已打开", "Folder picker is already open"),
            );
            return;
        }
        let mut dialog = rfd::AsyncFileDialog::new().set_title(i18n::tr(
            "打开照片 / 视频文件夹",
            "Open Photo / Video Folder",
        ));
        if let Some(folder) = self.active.and_then(|index| self.tabs.get(index))
            && folder.folder.is_dir()
        {
            dialog = dialog.set_directory(&folder.folder);
        }
        self.folder_picker = Some(Box::pin(dialog.pick_folders()));
        ctx.request_repaint();
    }

    fn poll_folder_picker(&mut self, ctx: &egui::Context) {
        let Some(future) = self.folder_picker.as_mut() else {
            return;
        };
        let waker = Waker::noop();
        let mut task = TaskContext::from_waker(waker);
        match future.as_mut().poll(&mut task) {
            Poll::Ready(result) => {
                self.folder_picker = None;
                if let Some(handles) = result {
                    for handle in handles {
                        self.open_folder(handle.path().to_path_buf(), None);
                    }
                }
                ctx.request_repaint();
            }
            Poll::Pending => ctx.request_repaint_after(Duration::from_millis(100)),
        }
    }

    fn scan_tab_at(&mut self, index: usize, select: Option<PathBuf>) {
        let _ = self.with_tab_mut(index, |app, is_active, tab| {
            app.scan_tab(tab, is_active, select);
        });
    }

    pub(super) fn scan_tab(
        &mut self,
        tab: &mut FolderTab,
        is_active: bool,
        select: Option<PathBuf>,
    ) {
        tab.scan = None;
        tab.entries.clear();
        tab.filtered.clear();
        tab.filter_dirty = true;
        tab.folder_filter = None;
        tab.folder_groups_expanded = false;
        tab.clear_selection();
        tab.lightbox = None;
        tab.detail_tab = DetailTab::Info;
        tab.vision = None;
        tab.vision_report = None;
        tab.vision_progress = None;
        tab.vision_error = None;
        tab.vision_attempted = false;
        tab.stats = None;
        tab.stats_dirty = true;
        tab.scanning = true;
        tab.scan_queued = false;
        tab.scan_total = 0;
        tab.scan_done = 0;
        tab.scan_discovered = 0;
        tab.image_count = 0;
        tab.total_bytes = 0;
        tab.favorites_dirty = true;
        tab.favorite_count = 0;
        tab.folder_group_cache.clear();
        tab.folder_groups_dirty = false;
        tab.entry_index = Arc::new(HashMap::new());
        tab.entry_index_dirty = true;
        tab.filtered_time_range = None;
        tab.browse_time_cursor = 1.0;
        tab.last_filter_refresh = Instant::now() - SCAN_FILTER_INTERVAL;
        tab.pending_select = select;
        tab.reset_list_scroll = true;
        tab.duplicate_focused = None;
        tab.duplicate_compare = None;
        tab.touch_duplicates();
        tab.duplicates_notice = None;
        tab.vision_start_at = 0.0;
        tab.vision_cache_loaded = false;
        if is_active {
            self.preview = PreviewState::default();
        }

        let active_scans = self.tabs.iter().filter(|item| item.scan.is_some()).count();
        if active_scans >= MAX_CONCURRENT_SCANS {
            tab.scan_queued = true;
        } else {
            self.try_start_scan(tab);
        }
        self.api_dirty = true;
    }

    fn try_start_scan(&mut self, tab: &mut FolderTab) -> bool {
        let cache = self.meta_cache.clone();
        match scan::start_scan(
            tab.folder.clone(),
            tab.recursive,
            self.settings.scan_threads,
            cache,
        ) {
            Ok(handle) => {
                tab.scan = Some(handle);
                tab.scan_queued = false;
                tab.scanning = true;
                true
            }
            Err(error) => {
                tab.scan = None;
                tab.scan_queued = false;
                tab.scanning = false;
                self.set_toast(ToastKind::Error, error);
                false
            }
        }
    }

    fn launch_queued_scans(&mut self) {
        let mut active_scans = self.tabs.iter().filter(|tab| tab.scan.is_some()).count();
        if active_scans >= MAX_CONCURRENT_SCANS {
            return;
        }
        let queued: Vec<usize> = self
            .tabs
            .iter()
            .enumerate()
            .filter(|(_, tab)| tab.scanning && tab.scan_queued && tab.scan.is_none())
            .map(|(index, _)| index)
            .collect();
        for index in queued {
            if active_scans >= MAX_CONCURRENT_SCANS {
                break;
            }
            let started = self
                .with_tab_mut(index, |app, _is_active, tab| app.try_start_scan(tab))
                .unwrap_or(false);
            if started {
                active_scans += 1;
                self.api_dirty = true;
            }
        }
    }

    pub(super) fn with_tab_mut<R>(
        &mut self,
        index: usize,
        action: impl FnOnce(&mut Self, bool, &mut FolderTab) -> R,
    ) -> Option<R> {
        if index >= self.tabs.len() {
            return None;
        }
        let is_active = self.active == Some(index);
        let mut tab = std::mem::replace(&mut self.tabs[index], FolderTab::placeholder());
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            action(self, is_active, &mut tab)
        }));
        if index < self.tabs.len() {
            self.tabs[index] = tab;
        }
        match result {
            Ok(value) => Some(value),
            Err(payload) => std::panic::resume_unwind(payload),
        }
    }

    fn request_action_at(&mut self, index: usize, action: TabAction) {
        let Some(tab) = self.tabs.get(index) else {
            return;
        };
        if tab.edit_is_dirty() {
            self.pending_action = Some(PendingAction {
                tab_id: tab.id,
                action,
            });
        } else {
            self.perform_action_at(index, action);
        }
    }

    fn perform_action_at(&mut self, index: usize, action: TabAction) {
        match action {
            TabAction::Close => self.close_tab(index),
            TabAction::CloseApp => {
                self.allow_close = true;
                self.pending_close_viewport = true;
            }
            TabAction::Rescan => {
                let _ = self.with_tab_mut(index, |app, is_active, tab| {
                    let select = tab.selected.clone();
                    app.scan_tab(tab, is_active, select);
                });
            }
            TabAction::ToggleRecursive => {
                let _ = self.with_tab_mut(index, |app, is_active, tab| {
                    tab.recursive = !tab.recursive;
                    tab.details = None;
                    tab.details_request = None;
                    let select = tab.selected.clone();
                    app.scan_tab(tab, is_active, select);
                });
            }
            TabAction::Select(path) => {
                let _ = self.with_tab_mut(index, |app, is_active, tab| {
                    tab.details = None;
                    tab.details_request = None;
                    app.load_selection(tab, &path, is_active);
                });
            }
        }
    }

    pub(super) fn perform_pending_action(&mut self) {
        let Some(pending) = self.pending_action.take() else {
            return;
        };
        let Some(index) = self.tabs.iter().position(|tab| tab.id == pending.tab_id) else {
            return;
        };
        self.perform_action_at(index, pending.action);
    }

    pub(super) fn activate_tab(&mut self, index: usize) {
        if index < self.tabs.len() {
            self.active = Some(index);
            self.tabs[index].bump_transition();
        }
    }

    fn close_tab(&mut self, index: usize) {
        if index >= self.tabs.len() {
            return;
        }
        self.tabs.remove(index);
        if self.tabs.is_empty() {
            self.active = None;
            self.preview = PreviewState::default();
            self.studio.clear_preview_state();
            self.compare_pending.clear();
            self.compare_failed.clear();
            self.compare_textures.clear();
            self.compare_lru.clear();
        } else if self.active == Some(index) {
            let next = index.min(self.tabs.len() - 1);
            self.active = Some(next);
            self.preview = PreviewState::default();
        } else if let Some(active) = self.active
            && active > index
        {
            self.active = Some(active - 1);
        }
        self.api_dirty = true;
        self.launch_queued_scans();
    }

    pub(super) fn request_close_tab(&mut self, index: usize) {
        self.request_action_at(index, TabAction::Close);
    }

    pub(super) fn load_selection(&mut self, tab: &mut FolderTab, path: &Path, is_active: bool) {
        if tab.selected.as_deref() == Some(path) && tab.selected_set.len() <= 1 {
            return;
        }
        if tab.edit_is_dirty() {
            self.pending_action = Some(PendingAction {
                tab_id: tab.id,
                action: TabAction::Select(path.to_path_buf()),
            });
            return;
        }
        let Some(entry) = tab.entry_by_path(path).cloned() else {
            return;
        };
        if (entry.kind == MediaKind::Video || !is_writable_extension(&entry.ext))
            && tab.detail_tab == DetailTab::Edit
        {
            tab.detail_tab = DetailTab::Info;
        }
        tab.set_single_selection(path.to_path_buf());
        self.ensure_details(tab, &entry);
        if is_active {
            self.request_preview(&entry);
        }
    }

    pub(super) fn step_filtered_selection(&mut self, tab: &mut FolderTab, delta: isize) {
        if tab.filtered.is_empty() {
            return;
        }
        let current_pos = tab
            .selected
            .as_ref()
            .and_then(|sel| {
                tab.filtered
                    .iter()
                    .position(|&idx| &tab.entries[idx].path == sel)
            })
            .unwrap_or(0);
        let next_pos =
            (current_pos as isize + delta).clamp(0, (tab.filtered.len() - 1) as isize) as usize;
        if let Some(&entry_idx) = tab.filtered.get(next_pos) {
            let path = tab.entries[entry_idx].path.clone();
            self.load_selection(tab, &path, true);
        }
    }

    pub(super) fn step_filtered_image_selection(
        &mut self,
        tab: &mut FolderTab,
        delta: isize,
    ) -> bool {
        if tab.filtered.is_empty() || delta == 0 {
            return false;
        }
        let step = if delta > 0 { 1isize } else { -1isize };
        let current_pos = tab
            .selected
            .as_ref()
            .and_then(|sel| {
                tab.filtered
                    .iter()
                    .position(|&idx| &tab.entries[idx].path == sel)
            })
            .unwrap_or(0) as isize;
        let mut pos = current_pos + step;
        while pos >= 0 && (pos as usize) < tab.filtered.len() {
            let entry_idx = tab.filtered[pos as usize];
            if tab.entries[entry_idx].kind == MediaKind::Image {
                let path = tab.entries[entry_idx].path.clone();
                self.load_selection(tab, &path, true);
                return true;
            }
            pos += step;
        }
        false
    }

    pub(super) fn ensure_details(&mut self, tab: &mut FolderTab, entry: &MediaEntry) {
        if (entry.kind == MediaKind::Video || !is_writable_extension(&entry.ext))
            && tab.detail_tab == DetailTab::Edit
        {
            tab.detail_tab = DetailTab::Info;
        }
        if tab
            .details
            .as_ref()
            .is_some_and(|details| details.path == entry.path)
            || tab.details_request.as_ref() == Some(&entry.path)
        {
            return;
        }
        tab.details = None;
        if entry.kind == MediaKind::Video {
            tab.details_request = None;
            tab.details = Some(details::build_details(entry));
            return;
        }
        tab.details_request = Some(entry.path.clone());
        self.detail_loader.request(tab.id, entry.clone());
    }

    fn poll_details(&mut self, ctx: &egui::Context) {
        for result in self.detail_loader.poll() {
            let Some(tab) = self.tabs.iter_mut().find(|tab| tab.id == result.tab_id) else {
                continue;
            };
            if tab.details_request.as_ref() != Some(&result.path) {
                continue;
            }
            tab.details_request = None;
            if tab.selected.as_ref() == Some(&result.path) {
                tab.details = Some(result.details);
            }
            ctx.request_repaint();
        }
    }

    pub(super) fn start_vision(&mut self, tab: &mut FolderTab) {
        if tab.vision.is_some() {
            return;
        }
        tab.vision_error = None;
        tab.vision_progress = None;
        let analyzable = tab
            .entries
            .iter()
            .filter(|entry| {
                entry.kind == MediaKind::Image && vision::is_visual_extension(&entry.ext)
            })
            .count();
        if analyzable == 0 {
            tab.vision_attempted = true;
            tab.vision_error = Some(
                i18n::tr(
                    "没有可分析的图片（支持 JPEG、PNG、TIFF、WebP、BMP、GIF）",
                    "No analyzable images (supports JPEG, PNG, TIFF, WebP, BMP, GIF)",
                )
                .to_string(),
            );
            return;
        }
        tab.vision_attempted = true;
        match vision::start_entries(
            &tab.entries,
            self.vision_cache.clone(),
            self.settings.duplicates_sensitivity,
        ) {
            Some(handle) => {
                tab.vision_progress = Some((0, analyzable));
                tab.vision = Some(handle);
            }
            None => {
                tab.vision_error =
                    Some(i18n::tr("没有可分析的图片", "No analyzable images").to_string());
            }
        }
    }

    pub(super) fn restart_vision(&mut self, tab: &mut FolderTab) {
        tab.vision = None;
        tab.vision_report = None;
        tab.vision_progress = None;
        tab.vision_error = None;
        tab.vision_attempted = false;
        tab.duplicate_focused = None;
        tab.duplicate_compare = None;
        tab.favorites_dirty = true;
        tab.touch_duplicates();
        tab.vision_start_at = 0.0;
    }

    pub(super) fn cancel_vision(&mut self, tab: &mut FolderTab) {
        tab.vision = None;
        tab.vision_progress = None;
        tab.vision_report = None;
        tab.vision_error = Some(
            i18n::tr(
                "视觉分析已取消，可随时重新分析",
                "Visual analysis cancelled — click Re-analyze anytime",
            )
            .to_string(),
        );
        tab.vision_attempted = true;
        tab.favorites_dirty = true;
        tab.touch_duplicates();
    }

    fn poll_vision(&mut self, ctx: &egui::Context) {
        let mut changed = false;
        for tab in &mut self.tabs {
            let (messages, disconnected) = {
                let Some(handle) = tab.vision.as_ref() else {
                    continue;
                };
                let mut messages = Vec::new();
                let mut disconnected = false;
                loop {
                    match handle.rx.try_recv() {
                        Ok(message) => messages.push(message),
                        Err(TryRecvError::Empty) => break,
                        Err(TryRecvError::Disconnected) => {
                            disconnected = true;
                            break;
                        }
                    }
                }
                (messages, disconnected)
            };
            if messages.is_empty() && !disconnected {
                continue;
            }
            changed = true;
            let mut finished = false;
            for message in messages {
                match message {
                    VisionMsg::Progress { done, total } => {
                        tab.vision_progress = Some((done, total));
                    }
                    VisionMsg::Finished(report) => {
                        tab.vision_progress = None;
                        let group_count = report.groups.len();
                        tab.vision_report = Some(report);
                        tab.favorites_dirty = true;
                        tab.touch_duplicates();
                        tab.duplicates_notice = Some((
                            if i18n::is_en() {
                                format!("Analysis complete · {group_count} group(s)")
                            } else {
                                format!("分析完成 · 共 {group_count} 个相似组")
                            },
                            Instant::now(),
                        ));
                        tab.filter_dirty = true;
                        finished = true;
                    }
                    VisionMsg::Failed(error) => {
                        tab.vision_progress = None;
                        tab.vision_error = Some(error);
                        finished = true;
                    }
                }
            }
            if finished || disconnected {
                tab.vision = None;
                if disconnected && tab.vision_report.is_none() {
                    tab.vision_error = Some(
                        i18n::tr(
                            "视觉分析线程意外结束",
                            "Visual analysis worker terminated unexpectedly",
                        )
                        .to_string(),
                    );
                }
            }
        }
        if changed {
            ctx.request_repaint();
        }
    }

    pub(super) fn request_preview(&mut self, entry: &MediaEntry) {
        let key = entry_key(entry, PREVIEW_VARIANT);
        self.preview = PreviewState {
            path: Some(entry.path.clone()),
            key,
            ..Default::default()
        };
        if entry.kind == MediaKind::Video {
            if !crate::model::is_video_extension(&entry.ext) {
                self.preview.error = Some(
                    i18n::tr(
                        "此视频容器暂不支持生成封面，仍可查看容器元数据。",
                        "Video poster generation is unsupported for this container; metadata is still available.",
                    )
                    .to_string(),
                );
                return;
            }
            self.preview.loading = true;
            self.previews.request(ImageJob {
                path: entry.path.clone(),
                max_size: PREVIEW_MAX,
                orientation: 1,
                cache_key: key,
            });
            return;
        }
        if !is_previewable(&entry.ext) {
            self.preview.error = Some(
                i18n::tr(
                    "此格式暂不支持内置预览，但 EXIF 信息仍可查看。",
                    "Built-in preview is unsupported for this format; EXIF metadata is still readable.",
                )
                .to_string(),
            );
            return;
        }
        let orientation = entry
            .image
            .as_ref()
            .map(|info| info.orientation)
            .unwrap_or(1);
        self.preview.loading = true;
        self.previews.request(ImageJob {
            path: entry.path.clone(),
            max_size: PREVIEW_MAX,
            orientation,
            cache_key: key,
        });
    }

    pub(super) fn save_selected(&mut self, tab: &mut FolderTab) {
        let Some(details) = tab.details.as_ref() else {
            return;
        };
        let Some(fields) = details.editable.clone() else {
            return;
        };
        let path = details.path.clone();
        let outcome = match exif_io::save_edits_with_baseline(
            &path,
            &fields,
            details.original.as_ref(),
            self.settings.backup,
        ) {
            Ok(outcome) => outcome,
            Err(error) => {
                if let Some(details) = tab.details.as_mut() {
                    details.write_error = Some(error.clone());
                }
                self.set_toast(ToastKind::Error, error);
                return;
            }
        };
        let backup_name = outcome
            .backup
            .as_ref()
            .and_then(|path| path.file_name())
            .map(|name| name.to_string_lossy().to_string());

        let old_entry = tab.entry_by_path(&path).cloned();
        self.meta_cache.forget(&path);
        let new_entry = scan::load_entry(&path, &self.meta_cache);
        self.meta_cache.save();
        if let Some(old_entry) = &old_entry {
            self.invalidate_entry_visuals(old_entry);
        }
        if let Some(index) = tab.entries.iter().position(|entry| entry.path == path) {
            tab.entries[index] = new_entry.clone();
        }
        if let Some(old_entry) = &old_entry {
            tab.total_bytes = tab
                .total_bytes
                .saturating_sub(old_entry.size)
                .saturating_add(new_entry.size);
        }
        let mut new_details = details::build_details(&new_entry);
        new_details.last_saved = Some(match &backup_name {
            Some(name) => {
                if i18n::is_en() {
                    format!("Saved · backup {name}")
                } else {
                    format!("已写入文件 · 备份 {name}")
                }
            }
            None => i18n::tr("已写入文件", "Saved").to_string(),
        });
        tab.set_single_selection(path.clone());
        if self.studio.primary_path.as_deref() == Some(path.as_path()) {
            self.studio.meta = Some(FrameMetadata::from_entry(&new_entry));
            self.studio.preview_dirty = true;
        }
        tab.details_request = None;
        tab.details = Some(new_details);
        tab.detail_tab = DetailTab::Edit;
        tab.filter_dirty = true;
        tab.stats_dirty = true;
        self.request_preview(&new_entry);
        self.api_dirty = true;

        let message = match backup_name {
            Some(name) => {
                if i18n::is_en() {
                    format!("EXIF saved (backup: {name})")
                } else {
                    format!("EXIF 已保存，原文件备份为 {name}")
                }
            }
            None => i18n::tr("EXIF 已保存", "EXIF saved").to_string(),
        };
        self.set_toast(ToastKind::Success, message);
    }

    pub(super) fn reload_selected(&mut self, tab: &mut FolderTab) {
        if tab.edit_is_dirty() {
            self.set_toast(
                ToastKind::Info,
                i18n::tr(
                    "存在未保存的修改，请先保存或撤销后再重新读取。",
                    "Unsaved edits exist — save or revert before reloading.",
                ),
            );
            return;
        }
        let Some(path) = tab.selected.clone() else {
            return;
        };
        let old_entry = tab.entry_by_path(&path).cloned();
        self.meta_cache.forget(&path);
        let new_entry = scan::load_entry(&path, &self.meta_cache);
        if let Some(old_entry) = &old_entry {
            self.invalidate_entry_visuals(old_entry);
        }
        if let Some(index) = tab.entries.iter().position(|entry| entry.path == path) {
            tab.entries[index] = new_entry.clone();
        }
        if let Some(old_entry) = &old_entry {
            tab.total_bytes = tab
                .total_bytes
                .saturating_sub(old_entry.size)
                .saturating_add(new_entry.size);
        }
        if self.studio.primary_path.as_deref() == Some(path.as_path()) {
            self.studio.meta = Some(FrameMetadata::from_entry(&new_entry));
            self.studio.preview_dirty = true;
        }
        tab.details_request = None;
        tab.details = Some(details::build_details(&new_entry));
        tab.filter_dirty = true;
        tab.stats_dirty = true;
        self.request_preview(&new_entry);
        self.api_dirty = true;
        self.set_toast(
            ToastKind::Info,
            i18n::tr("已重新读取文件元数据", "Reloaded file metadata"),
        );
    }

    pub(super) fn invalidate_entry_visuals(&mut self, entry: &MediaEntry) {
        for variant in [THUMB_VARIANT, THUMB_LARGE_VARIANT] {
            let key = entry_key(entry, variant);
            self.thumb_pending.remove(&key);
            self.thumb_failed.remove(&key);
            self.thumb_ready.retain(|(queued, _)| *queued != key);
            if self.thumb_textures.remove(&key).is_some() {
                self.thumb_lru.retain(|item| *item != key);
            }
        }
        for variant in COMPARE_VARIANTS {
            let hd_key = entry_key(entry, variant);
            self.compare_pending.remove(&hd_key);
            self.compare_failed.remove(&hd_key);
            if self.compare_textures.remove(&hd_key).is_some() {
                self.compare_lru.retain(|item| *item != hd_key);
            }
        }
    }

    fn poll_scans(&mut self, ctx: &egui::Context) {
        let active_id = self
            .active
            .and_then(|index| self.tabs.get(index))
            .map(|tab| tab.id);
        let mut active_finished: Option<(String, usize, Duration, Option<String>)> = None;
        let mut messages_received = false;
        let mut api_changed = false;
        let ratings = &self.ratings;
        let photo_sort = self.settings.photo_sort;
        let hidden_subfolders = self.settings.hide_output_subfolders.then_some((
            self.settings.quarantine_folder.as_str(),
            self.settings.watermark_folder.as_str(),
            self.settings.frame_folder.as_str(),
        ));

        for tab in &mut self.tabs {
            let (messages, disconnected) = {
                let Some(handle) = tab.scan.as_ref() else {
                    continue;
                };
                let mut messages = Vec::new();
                let mut disconnected = false;
                loop {
                    if messages.len() >= MAX_SCAN_BATCHES_PER_FRAME {
                        break;
                    }
                    match handle.rx.try_recv() {
                        Ok(message) => messages.push(message),
                        Err(TryRecvError::Empty) => break,
                        Err(TryRecvError::Disconnected) => {
                            disconnected = true;
                            break;
                        }
                    }
                }
                (messages, disconnected)
            };
            if messages.is_empty() && !disconnected {
                continue;
            }
            messages_received = true;

            let mut finished = false;
            let mut failure = None;
            let mut total = 0usize;
            let mut elapsed = Duration::ZERO;
            for message in messages {
                match message {
                    ScanMsg::Discovering { files } => {
                        tab.scan_discovered = files;
                    }
                    ScanMsg::Started { total: count } => {
                        tab.scan_total = count;
                        tab.scan_discovered = count;
                    }
                    ScanMsg::Entries(batch) => {
                        let filtered_batch: Vec<MediaEntry> = if let Some(scope) = tab.date_filter {
                            batch.into_iter().filter(|e| scope.matches(e)).collect()
                        } else {
                            batch
                        };
                        tab.scan_done += filtered_batch.len();
                        for entry in &filtered_batch {
                            if entry.kind == MediaKind::Image {
                                tab.image_count += 1;
                            }
                            tab.total_bytes = tab.total_bytes.saturating_add(entry.size);
                        }
                        if !filtered_batch.is_empty() {
                            tab.entries.extend(filtered_batch);
                            tab.filter_dirty = true;
                            tab.favorites_dirty = true;
                            tab.folder_groups_dirty = true;
                            tab.entry_index_dirty = true;
                            tab.stats_dirty = true;
                            api_changed = true;
                        }
                    }
                    ScanMsg::Finished {
                        total: count,
                        elapsed: time,
                    } => {
                        finished = true;
                        total = count;
                        elapsed = time;
                        tab.scan_done = count;
                        tab.scan_discovered = count;
                        tab.scanning = false;
                    }
                    ScanMsg::Failed(error) => {
                        failure = Some(error);
                        tab.scanning = false;
                    }
                }
            }
            if disconnected && !finished && failure.is_none() {
                failure = Some(
                    i18n::tr(
                        "扫描线程意外结束",
                        "Folder scan worker terminated unexpectedly",
                    )
                    .to_string(),
                );
            }
            if finished || failure.is_some() {
                tab.scan = None;
                tab.scan_queued = false;
                tab.scanning = false;
                tab.favorites_dirty = true;
                tab.folder_groups_dirty = true;
                tab.entry_index_dirty = true;
                refresh_filter(tab, ratings, photo_sort, hidden_subfolders);
                tab.stats_dirty = true;
                if let Some(path) = tab.pending_select.take()
                    && tab.entries.iter().any(|entry| entry.path == path)
                {
                    tab.set_single_selection(path);
                }
                if tab.selected.is_none()
                    && let Some(&first) = tab.filtered.first()
                {
                    let p = tab.entries[first].path.clone();
                    tab.set_single_selection(p);
                }
                tab.details = None;
                if Some(tab.id) == active_id {
                    let name = folder_title(&tab.folder);
                    active_finished = Some((name, total, elapsed, failure));
                }
                api_changed = true;
            }
        }

        if api_changed {
            self.api_dirty = true;
        }
        if messages_received {
            self.launch_queued_scans();
            if let Some((name, total, elapsed, failure)) = active_finished {
                if let Some(error) = failure {
                    self.set_toast(ToastKind::Error, error);
                } else if total == 0 {
                    self.set_toast(
                        ToastKind::Info,
                        if i18n::is_en() {
                            format!("No supported photos or videos found in {name}")
                        } else {
                            format!("{name} 中没有找到支持的图片或视频")
                        },
                    );
                } else {
                    self.set_toast(
                        ToastKind::Success,
                        if i18n::is_en() {
                            format!(
                                "{name} scanned · {total} files · {:.1}s",
                                elapsed.as_secs_f64()
                            )
                        } else {
                            format!(
                                "{name} 扫描完成 · {total} 个文件 · {:.1} 秒",
                                elapsed.as_secs_f64()
                            )
                        },
                    );
                }
            }
            ctx.request_repaint();
        }
    }

    fn poll_images(&mut self, ctx: &egui::Context) {
        for result in self.thumbs.poll() {
            if !self.thumb_pending.remove(&result.cache_key) {
                continue;
            }
            match result.result {
                Ok(color) => {
                    self.thumb_failed.remove(&result.cache_key);
                    self.thumb_ready.push_back((result.cache_key, color));
                }
                Err(_) => {
                    self.thumb_failed.insert(result.cache_key);
                }
            }
        }
        for _ in 0..MAX_TEXTURE_UPLOADS_PER_FRAME {
            let Some((key, color)) = self.thumb_ready.pop_front() else {
                break;
            };
            let texture = ctx.load_texture(
                format!("thumb-{key:016x}"),
                color,
                egui::TextureOptions::LINEAR,
            );
            self.insert_thumb(key, texture);
        }

        for result in self.previews.poll() {
            if result.max_size != PREVIEW_MAX
                || self.preview.key != result.cache_key
                || self.preview.path.as_ref() != Some(&result.path)
            {
                continue;
            }
            self.preview.loading = false;
            match result.result {
                Ok(color) => {
                    self.preview.texture = Some(ctx.load_texture(
                        format!("preview-{:016x}", result.cache_key),
                        color,
                        egui::TextureOptions::LINEAR,
                    ));
                    self.preview.error = None;
                }
                Err(error) => {
                    self.preview.texture = None;
                    self.preview.error = Some(error);
                }
            }
        }

        // 轮询独立高清对比图通道（1600px 真高清纹理）
        for result in self.compare_loader.poll() {
            if !self.compare_pending.remove(&result.cache_key) {
                continue;
            }
            match result.result {
                Ok(color) => {
                    self.compare_failed.remove(&result.cache_key);
                    let texture = ctx.load_texture(
                        format!("compare-hd-{:016x}", result.cache_key),
                        color,
                        egui::TextureOptions::LINEAR,
                    );
                    self.compare_textures.insert(result.cache_key, texture);
                    self.compare_lru.retain(|k| *k != result.cache_key);
                    self.compare_lru.push_back(result.cache_key);
                    while self.compare_textures.len() > MAX_COMPARE_TEXTURES {
                        let Some(oldest) = self.compare_lru.pop_front() else {
                            break;
                        };
                        self.compare_textures.remove(&oldest);
                    }
                    ctx.request_repaint();
                }
                Err(_) => {
                    self.compare_failed.insert(result.cache_key);
                }
            }
        }
        self.enforce_thumb_budget();
    }

    fn insert_thumb(&mut self, key: u64, texture: egui::TextureHandle) {
        self.thumb_textures.insert(key, texture);
        self.thumb_lru.retain(|item| *item != key);
        self.thumb_lru.push_back(key);
    }

    pub(super) fn touch_thumb(&mut self, key: u64) {
        if !self.thumb_textures.contains_key(&key) {
            return;
        }
        self.thumb_lru.retain(|item| *item != key);
        self.thumb_lru.push_back(key);
    }

    fn enforce_thumb_budget(&mut self) {
        while self.thumb_textures.len() > MAX_THUMB_TEXTURES {
            let Some(key) = self.thumb_lru.pop_front() else {
                break;
            };
            self.thumb_textures.remove(&key);
        }
    }

    pub(super) fn set_toast(&mut self, kind: ToastKind, text: impl Into<String>) {
        self.toast = Some(Toast {
            kind,
            text: text.into(),
            created: Instant::now(),
        });
    }

    fn handle_shortcuts(&mut self, ctx: &egui::Context) {
        let open = ctx.input_mut(|input| input.consume_key(egui::Modifiers::COMMAND, egui::Key::O));
        if open {
            self.choose_folder(ctx);
            return;
        }
        if ctx.input_mut(|input| input.consume_key(egui::Modifiers::COMMAND, egui::Key::Comma)) {
            self.open_settings();
            return;
        }
        let Some(index) = self.active else {
            return;
        };
        if self.pending_action.is_some() {
            return;
        }
        let typing = ctx.egui_wants_keyboard_input();
        let popup_open = egui::Popup::is_any_open(ctx);

        let rescan = ctx.input_mut(|input| input.consume_key(egui::Modifiers::NONE, egui::Key::F5));
        let close =
            ctx.input_mut(|input| input.consume_key(egui::Modifiers::COMMAND, egui::Key::W));
        let save = ctx.input_mut(|input| input.consume_key(egui::Modifiers::COMMAND, egui::Key::S));
        let next_tab =
            ctx.input_mut(|input| input.consume_key(egui::Modifiers::COMMAND, egui::Key::Tab));
        let select_all = !typing
            && !popup_open
            && ctx.input_mut(|input| input.consume_key(egui::Modifiers::COMMAND, egui::Key::A));

        let views = [
            (egui::Key::Num1, ViewTab::Browse),
            (egui::Key::Num2, ViewTab::Studio),
            (egui::Key::Num3, ViewTab::Stats),
            (egui::Key::Num4, ViewTab::Duplicates),
        ];
        let mut requested_view = None;
        for (key, view) in views {
            if ctx.input_mut(|input| input.consume_key(egui::Modifiers::COMMAND, key)) {
                requested_view = Some(view);
            }
        }

        if let Some(view) = requested_view
            && let Some(tab) = self.tabs.get_mut(index)
            && tab.view != view
        {
            tab.view = view;
            tab.bump_transition();
            if view == ViewTab::Stats {
                tab.stats_dirty = true;
            } else if view == ViewTab::Duplicates {
                tab.duplicates_page = 0;
                tab.duplicates_loaded = DUPLICATES_WATERFALL_CHUNK;
                tab.duplicates_scroll_top = true;
                tab.vision_start_at = ctx.input(|input| input.time) + 0.12;
            }
        }

        // 沉浸式查重对比 / 浏览与画框工坊 / 查重分页翻页键（弹出菜单打开时不抢键盘）
        if !typing
            && !popup_open
            && self
                .tabs
                .get(index)
                .is_some_and(|t| t.view == ViewTab::Duplicates && t.duplicate_compare.is_some())
        {
            let back = ctx.input_mut(|i| {
                i.consume_key(egui::Modifiers::NONE, egui::Key::Escape)
                    || i.consume_key(egui::Modifiers::ALT, egui::Key::ArrowLeft)
            }) || ctx.input(|i| i.pointer.button_clicked(egui::PointerButton::Extra1));
            let prev_c =
                ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowLeft));
            let next_c =
                ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowRight));
            let prev_g =
                ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::OpenBracket));
            let next_g =
                ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::CloseBracket));
            let reset_z = ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Num0));

            if let Some(tab) = self.tabs.get_mut(index) {
                if back {
                    tab.duplicate_compare = None;
                    tab.bump_transition();
                } else if let Some(mut cmp) = tab.duplicate_compare.clone() {
                    let count = tab
                        .vision_report
                        .as_ref()
                        .and_then(|r| r.groups.get(cmp.group_index))
                        .map(|g| g.items.len())
                        .unwrap_or(0);
                    if reset_z {
                        cmp.reset_view();
                        tab.duplicate_compare = Some(cmp);
                    } else if (prev_c || next_c) && count >= 2 {
                        let delta = if prev_c { -1 } else { 1 };
                        cmp.candidate_index =
                            next_candidate_index(count, cmp.base_index, cmp.candidate_index, delta);
                        cmp.reset_view();
                        tab.duplicate_compare = Some(cmp);
                    } else if (prev_g || next_g)
                        && let Some(pos) = tab
                            .duplicate_order
                            .iter()
                            .position(|&g| g == cmp.group_index)
                    {
                        let delta: isize = if prev_g { -1 } else { 1 };
                        let next_pos = (pos as isize + delta)
                            .clamp(0, (tab.duplicate_order.len().saturating_sub(1)) as isize)
                            as usize;
                        if let Some(&ng) = tab.duplicate_order.get(next_pos)
                            && ng != cmp.group_index
                        {
                            let seq = tab.bump_transition();
                            tab.duplicate_compare = Some(DuplicateCompare::new(ng, 1, seq));
                        }
                    }
                }
            }
        } else if !typing
            && !popup_open
            && self
                .tabs
                .get(index)
                .is_some_and(|t| matches!(t.view, ViewTab::Browse | ViewTab::Studio))
        {
            let cols = self.tabs[index].browse_columns.max(1) as isize;
            let step: isize = if ctx
                .input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowLeft))
            {
                -1
            } else if ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowRight))
            {
                1
            } else if ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowUp)) {
                -cols
            } else if ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowDown))
            {
                cols
            } else {
                0
            };
            if step != 0 {
                let _ = self.with_tab_mut(index, |app, _, tab| {
                    app.step_filtered_selection(tab, step);
                });
            }
            if ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Space))
                && let Some(tab) = self.tabs.get_mut(index)
                && !tab.is_multi_selected()
                && tab
                    .selected_entry()
                    .is_some_and(|e| e.kind == MediaKind::Image)
            {
                tab.lightbox = Some(LightboxState::default());
            }
            if ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape))
                && let Some(tab) = self.tabs.get_mut(index)
                && tab.is_multi_selected()
                && let Some(primary) = tab.selected.clone()
            {
                tab.set_single_selection(primary);
            }
            if ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::S))
                && let Some(tab) = self.tabs.get_mut(index)
                && let Some(path) = tab.selected.clone()
            {
                let auto = tab
                    .vision_report
                    .as_ref()
                    .is_some_and(|r| r.preferred.contains(&path));
                self.ratings.toggle(&path, auto);
                tab.filter_dirty = true;
                tab.favorites_dirty = true;
            }
            if select_all && let Some(tab) = self.tabs.get_mut(index) {
                if tab.edit_is_dirty() {
                    self.set_toast(
                        ToastKind::Info,
                        i18n::tr(
                            "当前有未保存的单图修改，请先保存或撤销后再全选",
                            "Save or revert your unsaved edits before selecting all",
                        ),
                    );
                } else {
                    tab.select_all_filtered();
                }
            }
        } else if !popup_open
            && let Some(tab) = self.tabs.get_mut(index)
            && tab.view == ViewTab::Duplicates
            && tab.duplicate_compare.is_none()
            && self.settings.duplicates_layout == DuplicatesLayout::Paged
        {
            let total = duplicates_total_pages(tab.duplicate_order.len());
            if total > 1 {
                let page = tab.duplicates_page.min(total - 1);
                let mouse_previous =
                    ctx.input(|input| input.pointer.button_clicked(egui::PointerButton::Extra1));
                let mouse_next =
                    ctx.input(|input| input.pointer.button_clicked(egui::PointerButton::Extra2));
                let key_previous = !typing
                    && ctx.input_mut(|input| {
                        input.consume_key(egui::Modifiers::NONE, egui::Key::PageUp)
                    });
                let key_next = !typing
                    && ctx.input_mut(|input| {
                        input.consume_key(egui::Modifiers::NONE, egui::Key::PageDown)
                    });
                if mouse_previous || key_previous {
                    go_duplicates_page(tab, page.saturating_sub(1), total);
                } else if mouse_next || key_next {
                    go_duplicates_page(tab, page + 1, total);
                }
            }
        }

        if rescan {
            self.request_action_at(index, TabAction::Rescan);
        }
        if close {
            self.request_close_tab(index);
        }
        if next_tab && !self.tabs.is_empty() {
            self.active = Some((index + 1) % self.tabs.len());
        }
        if save {
            let _ = self.with_tab_mut(index, |app, _is_active, tab| {
                if tab.view == ViewTab::Browse && !tab.is_multi_selected() && tab.edit_is_dirty() {
                    app.save_selected(tab);
                }
            });
        }
    }

    fn handle_dropped_files(&mut self, ctx: &egui::Context) {
        let dropped = ctx.input(|input| input.raw.dropped_files.clone());
        for file in dropped {
            let path = file.path().to_path_buf();
            if path.is_dir() {
                self.open_folder(path, None);
            } else if path.is_file() {
                let parent = path
                    .parent()
                    .map(Path::to_path_buf)
                    .unwrap_or_else(|| PathBuf::from("."));
                self.open_folder(parent, Some(path));
            }
        }
    }

    pub(super) fn open_settings(&mut self) {
        self.settings_draft = self.settings.clone();
        self.show_settings = true;
    }

    fn modal_open(&self) -> bool {
        let lightbox_open = self
            .active
            .and_then(|i| self.tabs.get(i))
            .is_some_and(|t| t.lightbox.is_some());
        self.show_settings
            || self.show_onboarding_guide
            || self.pending_action.is_some()
            || self.pending_open_video.is_some()
            || self.pending_quarantine.is_some()
            || self.pending_delete.is_some()
            || self.pending_batch_exif.is_some()
            || self.bg_task.is_some()
            || self.map_modal.is_some()
            || lightbox_open
    }

    pub(super) fn open_map_picker(&mut self, target: MapPickerTarget, initial: MapViewState) {
        self.map_service.cancel_search();
        self.map_modal_seq = self.map_modal_seq.wrapping_add(1);
        let mut state = initial;
        state.search_hits.clear();
        state.search_error = None;
        state.search_busy = false;
        self.map_modal = Some(MapPickerModal {
            target,
            state,
            opened_at_seq: self.map_modal_seq,
        });
    }

    fn handle_modal_back_shortcuts(&mut self, ctx: &egui::Context) {
        // Lightbox 与 MapPickerModal 各自在组件内部处理返回；后台进度弹窗期间不吞后退键直接关闭
        let lightbox_open = self
            .active
            .and_then(|i| self.tabs.get(i))
            .is_some_and(|t| t.lightbox.is_some());
        if self.map_modal.is_some() || lightbox_open || self.bg_task.is_some() {
            return;
        }
        let back = ctx.input_mut(|i| i.consume_key(egui::Modifiers::ALT, egui::Key::ArrowLeft))
            || ctx.input(|i| i.pointer.button_clicked(egui::PointerButton::Extra1));
        if !back {
            return;
        }
        if self.pending_batch_exif.is_some() {
            self.pending_batch_exif = None;
        } else if self.pending_delete.is_some() {
            self.pending_delete = None;
        } else if self.pending_quarantine.is_some() {
            self.pending_quarantine = None;
        } else if self.pending_open_video.is_some() {
            self.pending_open_video = None;
        } else if self.pending_action.is_some() {
            self.pending_action = None;
        } else if self.show_settings {
            self.show_settings = false;
        }
    }

    pub(super) fn clear_caches(&mut self) {
        self.cache.clear_files();
        self.meta_cache.clear();
        self.vision_cache.clear();
        self.map_service.clear_cache();
        self.studio.clear_preview_state();
        for tab in &mut self.tabs {
            tab.vision = None;
            tab.vision_report = None;
            tab.vision_progress = None;
            tab.vision_error = Some(
                i18n::tr(
                    "视觉缓存已清理，点击「重新分析」可重新计算",
                    "Visual cache cleared — click Re-analyze to recompute",
                )
                .to_string(),
            );
            tab.vision_attempted = true;
            tab.duplicate_focused = None;
            tab.duplicate_compare = None;
            tab.touch_duplicates();
        }
        self.thumb_pending.clear();
        self.thumb_failed.clear();
        self.thumb_ready.clear();
        self.thumb_textures.clear();
        self.thumb_lru.clear();
        self.compare_pending.clear();
        self.compare_failed.clear();
        self.compare_textures.clear();
        self.compare_lru.clear();
        self.preview = PreviewState::default();
    }

    fn recreate_image_services(&mut self) {
        self.thumbs =
            ImageService::new("exif-thumbnails", image_worker_count(), self.cache.clone());
        self.previews = ImageService::new_coalescing("exif-preview", self.cache.clone());
        self.compare_loader = ImageService::new("exif-compare-hd", 2, self.cache.clone());
        self.thumb_pending.clear();
        self.thumb_failed.clear();
        self.thumb_ready.clear();
        self.compare_pending.clear();
        self.compare_failed.clear();
        self.compare_textures.clear();
        self.compare_lru.clear();
        self.preview = PreviewState::default();
    }

    fn restart_api(&mut self) -> Result<(), String> {
        self.api_server = None;
        self.api_error = None;
        if !self.settings.api_enabled {
            return Ok(());
        }
        if self.settings.api_token.is_empty() {
            self.settings.ensure_api_token();
            self.save_settings();
        }
        match ApiServer::start(
            self.settings.api_port,
            self.settings.api_token.clone(),
            self.settings.api_allow_annotations,
            self.api_registry.clone(),
            self.annotations.clone(),
        ) {
            Ok(server) => {
                self.api_server = Some(server);
                self.api_dirty = true;
                self.publish_api(true);
                Ok(())
            }
            Err(error) => {
                self.api_error = Some(error.clone());
                Err(error)
            }
        }
    }

    fn api_folders(&self) -> Vec<ApiFolder> {
        self.tabs
            .iter()
            .enumerate()
            .map(|(idx, tab)| {
                let is_active = self.active == Some(idx);
                let auto_pref = tab.vision_report.as_ref().map(|r| &r.preferred);
                ApiFolder {
                    id: tab.id,
                    path: tab.folder.to_string_lossy().into_owned(),
                    scanning: tab.scanning,
                    active: is_active,
                    files: tab
                        .entries
                        .iter()
                        .map(|entry| {
                            let selected = tab.selected_set.contains(&entry.path)
                                || tab.selected.as_deref() == Some(entry.path.as_path());
                            let is_auto = auto_pref.is_some_and(|set| set.contains(&entry.path));
                            let favorite = self.ratings.is_favorite(&entry.path, is_auto);
                            let annotation = self.annotations.get(&entry.path);
                            ApiFile::from_entry(entry, selected, favorite, annotation)
                        })
                        .collect(),
                }
            })
            .collect()
    }

    fn publish_api(&mut self, force: bool) {
        if self.api_server.is_none() {
            // 未启用本地 API 时务必清空 dirty，避免主循环每 1 秒无效定时重绘
            self.api_dirty = false;
            return;
        }
        if !force && (!self.api_dirty || self.api_last_publish.elapsed() < API_PUBLISH_INTERVAL) {
            return;
        }
        self.api_registry.publish(self.api_folders());
        self.api_dirty = false;
        self.api_last_publish = Instant::now();
    }

    pub(super) fn apply_settings(&mut self, ctx: &egui::Context) {
        let mut next = self.settings_draft.clone();
        next.normalize();
        if next.api_enabled {
            next.ensure_api_token();
        }

        let cache_dir_changed = next.cache_dir != self.settings.cache_dir;
        let cache_limit_changed = next.cache_limit_bytes() != self.settings.cache_limit_bytes();
        if cache_dir_changed
            && (self.tabs.iter().any(|tab| tab.scanning)
                || self.tabs.iter().any(|tab| tab.vision.is_some()))
        {
            self.set_toast(
                ToastKind::Error,
                i18n::tr(
                    "仍有扫描或视觉分析在进行，请等待结束后再更改缓存目录。",
                    "Wait for active scans or visual analysis to finish before changing the cache directory.",
                ),
            );
            return;
        }
        if cache_dir_changed {
            let root = next.cache_dir();
            if let Err(error) = std::fs::create_dir_all(&root) {
                self.set_toast(
                    ToastKind::Error,
                    format!(
                        "{}{error}",
                        i18n::tr("无法创建缓存目录：", "Failed to create cache directory: ")
                    ),
                );
                return;
            }
            self.meta_cache.save();
            self.vision_cache.save();
            self.cache = Arc::new(CacheStore::new(root.clone(), next.cache_limit_bytes()));
            self.map_service.set_cache_root(root.clone());
            self.meta_cache = Arc::new(MetadataCache::load(metadata_cache_path(&root)));
            self.vision_cache = Arc::new(VisionCache::load(vision_cache_path(&root)));
            self.recreate_image_services();
        } else if cache_limit_changed {
            self.cache.set_limit_bytes(next.cache_limit_bytes());
        }

        let previous = self.settings.clone();
        let api_changed = previous.api_enabled != next.api_enabled
            || previous.api_allow_annotations != next.api_allow_annotations
            || previous.api_port != next.api_port
            || previous.api_token != next.api_token;
        let api_retry = next.api_enabled && self.api_server.is_none();

        if previous.theme != next.theme {
            self.cli_theme_override = None;
            self.persisted_theme = next.theme;
        }
        if previous.language != next.language {
            self.cli_lang_override = None;
            self.persisted_lang = next.language;
        }
        self.settings = next.clone();
        self.settings_draft = next;
        self.save_settings();
        self.studio.sync_from_settings(&self.settings);
        self.api_dirty = true;

        if previous.theme != self.settings.theme {
            widgets::apply_theme(ctx, self.settings.theme);
        }
        if previous.language != self.settings.language {
            i18n::set(self.settings.language);
            ctx.send_viewport_cmd(egui::ViewportCommand::Title(
                self.settings.language.window_title().to_string(),
            ));
        }
        if previous.duplicates_sensitivity != self.settings.duplicates_sensitivity {
            let sens = self.settings.duplicates_sensitivity;
            for tab in &mut self.tabs {
                if let Some(report) = &tab.vision_report {
                    tab.vision_report = Some(report.recluster(sens));
                    tab.favorites_dirty = true;
                    tab.filter_dirty = true;
                    tab.duplicate_focused = None;
                    tab.duplicate_compare = None;
                    tab.touch_duplicates();
                }
            }
        }
        if previous.duplicates_layout != self.settings.duplicates_layout {
            for tab in &mut self.tabs {
                tab.duplicates_page = 0;
                tab.duplicates_start = 0;
                tab.duplicates_loaded = DUPLICATES_WATERFALL_CHUNK;
                tab.duplicates_scroll_top = true;
            }
        }
        if previous.photo_sort != self.settings.photo_sort
            || previous.hide_output_subfolders != self.settings.hide_output_subfolders
            || previous.quarantine_folder != self.settings.quarantine_folder
            || previous.watermark_folder != self.settings.watermark_folder
            || previous.frame_folder != self.settings.frame_folder
        {
            for tab in &mut self.tabs {
                tab.filter_dirty = true;
                tab.reset_list_scroll = true;
            }
        }
        if previous.compare_max_px != self.settings.compare_max_px {
            self.compare_pending.clear();
            self.compare_failed.clear();
            self.compare_textures.clear();
            self.compare_lru.clear();
        }
        if previous.duplicates_sort != self.settings.duplicates_sort {
            for tab in &mut self.tabs {
                tab.touch_duplicates();
            }
        }

        let mut api_failure = None;
        if (api_changed || api_retry)
            && let Err(error) = self.restart_api()
        {
            api_failure = Some(error);
        }
        self.publish_api(true);

        if let Some(error) = api_failure {
            self.show_settings = true;
            self.set_toast(
                ToastKind::Error,
                format!(
                    "{}{error}",
                    i18n::tr("本地 API 启动失败：", "Failed to start local API: ")
                ),
            );
            return;
        }
        self.show_settings = false;
        self.set_toast(
            ToastKind::Success,
            if cache_dir_changed {
                i18n::tr(
                    "设置已保存 · 缓存目录已切换",
                    "Settings saved · Cache directory updated",
                )
            } else {
                i18n::tr("设置已保存", "Settings saved")
            },
        );
    }

    pub(super) fn run_basic_auto_cull(&mut self, tab: &FolderTab) {
        let Some(report) = tab.vision_report.as_ref() else {
            self.set_toast(
                ToastKind::Info,
                i18n::tr(
                    "请先运行视觉分析后再执行基础自动选片",
                    "Run visual analysis first before auto-culling",
                ),
            );
            return;
        };
        let items = report.build_auto_cull_annotations();
        let mut picks = 0usize;
        let mut maybes = 0usize;
        let mut rejects = 0usize;
        for item in &items {
            match item.status {
                Some(crate::annotations::CullStatus::Pick) => picks += 1,
                Some(crate::annotations::CullStatus::Maybe) => maybes += 1,
                Some(crate::annotations::CullStatus::Reject) => rejects += 1,
                None => {}
            }
        }
        self.annotations.clear_source("builtin:auto-cull");
        self.annotations.upsert_many(items);
        self.annotations.save();
        self.api_dirty = true;
        self.set_toast(
            ToastKind::Success,
            if i18n::is_en() {
                format!(
                    "Auto-cull complete: {picks} picks · {maybes} maybe · {rejects} rejects (non-destructive)"
                )
            } else {
                format!(
                    "基础自动选片完成：推荐 {picks} 张 · 待定 {maybes} 张 · 疑似废片 {rejects} 张（仅标注解，不删文件）"
                )
            },
        );
    }

    pub(super) fn start_batch_exif_task(
        &mut self,
        tab_id: u64,
        paths: Vec<PathBuf>,
        draft: BatchEditDraft,
    ) {
        if paths.is_empty() || self.bg_task.is_some() {
            return;
        }
        let total = paths.len();
        let done = Arc::new(AtomicUsize::new(0));
        let cancel = Arc::new(AtomicBool::new(false));
        let done_bg = done.clone();
        let cancel_bg = cancel.clone();
        let make_backup = self.settings.backup;
        let batch_threads = self.settings.batch_write_threads;
        let (tx, rx) = mpsc::channel();
        let started = Instant::now();

        self.bg_task = Some(BackgroundTask {
            title: i18n::tr("批量写入 EXIF", "Batch Writing EXIF").to_string(),
            total,
            done,
            cancel,
            rx,
            started,
        });
        std::thread::Builder::new()
            .name("exif-batch-write".to_string())
            .spawn(move || {
                let workers = if batch_threads > 0 {
                    batch_threads.clamp(1, 16).min(total).max(1)
                } else {
                    std::thread::available_parallelism()
                        .map(|n| n.get())
                        .unwrap_or(4)
                        .min(8)
                        .min(total)
                        .max(1)
                };
                let chunk_size = total.div_ceil(workers);
                let mut ok_paths = Vec::new();
                let mut failed = Vec::new();
                std::thread::scope(|scope| {
                    let mut handles = Vec::with_capacity(workers);
                    for chunk in paths.chunks(chunk_size) {
                        let done_c = &done_bg;
                        let cancel_c = &cancel_bg;
                        let draft_c = &draft;
                        handles.push(scope.spawn(move || {
                            let mut local_ok = Vec::new();
                            let mut local_fail = Vec::new();
                            for path in chunk {
                                if cancel_c.load(Ordering::Relaxed) {
                                    break;
                                }
                                let outcome = if draft_c.strip_all_privacy {
                                    exif_io::strip_all_privacy(path, make_backup).map(|_| ())
                                } else {
                                    exif_io::read_editable(path).and_then(|orig| {
                                        let mut fields = orig.clone();
                                        draft_c.apply_to(&mut fields);
                                        exif_io::save_edits_with_baseline(
                                            path,
                                            &fields,
                                            Some(&orig),
                                            make_backup,
                                        )
                                        .map(|_| ())
                                    })
                                };
                                match outcome {
                                    Ok(()) => local_ok.push(path.clone()),
                                    Err(err) => local_fail.push((path.clone(), err)),
                                }
                                done_c.fetch_add(1, Ordering::Relaxed);
                            }
                            (local_ok, local_fail)
                        }));
                    }
                    for h in handles {
                        if let Ok((lok, lfail)) = h.join() {
                            ok_paths.extend(lok);
                            failed.extend(lfail);
                        }
                    }
                });
                let cancelled = cancel_bg.load(Ordering::Relaxed);
                let _ = tx.send(BackgroundTaskOutcome::BatchExif {
                    tab_id,
                    ok_paths,
                    failed,
                    cancelled,
                    elapsed: started.elapsed(),
                });
            })
            .expect("无法启动批量 EXIF 写入线程");
    }

    pub(super) fn start_delete_task(&mut self, tab_id: u64, paths: Vec<PathBuf>, permanent: bool) {
        if paths.is_empty() || self.bg_task.is_some() {
            return;
        }
        let total = paths.len();
        let done = Arc::new(AtomicUsize::new(0));
        let cancel = Arc::new(AtomicBool::new(false));
        let done_bg = done.clone();
        let cancel_bg = cancel.clone();
        let (tx, rx) = mpsc::channel();
        let started = Instant::now();

        self.bg_task = Some(BackgroundTask {
            title: if permanent {
                i18n::tr("彻底永久删除文件", "Deleting Permanently").to_string()
            } else {
                i18n::tr("移至系统回收站", "Moving to Trash").to_string()
            },
            total,
            done,
            cancel,
            rx,
            started,
        });
        std::thread::Builder::new()
            .name("exif-batch-delete".to_string())
            .spawn(move || {
                let mut deleted = Vec::new();
                let mut failed = Vec::new();
                for path in &paths {
                    if cancel_bg.load(Ordering::Relaxed) {
                        break;
                    }
                    let res = if permanent {
                        std::fs::remove_file(path).map_err(|e| {
                            format!(
                                "{}{e}",
                                i18n::tr("永久删除失败：", "Permanent delete failed: ")
                            )
                        })
                    } else {
                        platform::move_to_trash(path)
                    };
                    match res {
                        Ok(()) => deleted.push(path.clone()),
                        Err(err) => failed.push((path.clone(), err)),
                    }
                    done_bg.fetch_add(1, Ordering::Relaxed);
                }
                let cancelled = cancel_bg.load(Ordering::Relaxed);
                let _ = tx.send(BackgroundTaskOutcome::Delete {
                    tab_id,
                    permanent,
                    deleted,
                    failed,
                    cancelled,
                });
            })
            .expect("无法启动批量删除线程");
    }

    pub(super) fn start_quarantine_task(&mut self, tab_id: u64, paths: Vec<PathBuf>) {
        if paths.is_empty() || self.bg_task.is_some() {
            return;
        }
        let Some(root) = self
            .tabs
            .iter()
            .find(|t| t.id == tab_id)
            .map(|t| t.folder.clone())
        else {
            return;
        };
        let folder_name = self.settings.quarantine_folder.clone();
        let total = paths.len();
        let done = Arc::new(AtomicUsize::new(0));
        let cancel = Arc::new(AtomicBool::new(false));
        let done_bg = done.clone();
        let cancel_bg = cancel.clone();
        let (tx, rx) = mpsc::channel();
        let started = Instant::now();

        self.bg_task = Some(BackgroundTask {
            title: i18n::tr("移入隔离文件夹", "Moving to Quarantine").to_string(),
            total,
            done,
            cancel,
            rx,
            started,
        });
        std::thread::Builder::new()
            .name("exif-quarantine".to_string())
            .spawn(move || {
                let mut moved = Vec::new();
                let mut failed = Vec::new();
                let mut dest_dir = root.join(&folder_name);
                for path in &paths {
                    if cancel_bg.load(Ordering::Relaxed) {
                        break;
                    }
                    let slice = std::slice::from_ref(path);
                    let (d, m, f) = quarantine_files(&root, &folder_name, slice);
                    dest_dir = d;
                    moved.extend(m);
                    failed.extend(f);
                    done_bg.fetch_add(1, Ordering::Relaxed);
                }
                let cancelled = cancel_bg.load(Ordering::Relaxed);
                let _ = tx.send(BackgroundTaskOutcome::Quarantine {
                    tab_id,
                    moved,
                    failed,
                    dest_dir,
                    cancelled,
                });
            })
            .expect("无法启动隔离移动线程");
    }

    pub(super) fn start_manifest_export_task(
        &mut self,
        items: Vec<MediaEntry>,
        include_sha256: bool,
        as_csv: bool,
        output: PathBuf,
    ) {
        if self.bg_task.is_some() {
            return;
        }
        let total = items.len();
        let done = Arc::new(AtomicUsize::new(0));
        let cancel = Arc::new(AtomicBool::new(false));
        let done_bg = done.clone();
        let cancel_bg = cancel.clone();
        let (tx, rx) = mpsc::channel();
        let started = Instant::now();

        self.bg_task = Some(BackgroundTask {
            title: if as_csv {
                i18n::tr("导出 CSV 元数据清单", "Exporting CSV Manifest").to_string()
            } else {
                i18n::tr("导出 JSON 元数据清单", "Exporting JSON Manifest").to_string()
            },
            total,
            done,
            cancel,
            rx,
            started,
        });
        std::thread::Builder::new()
            .name("exif-manifest-export".to_string())
            .spawn(move || {
                let refs: Vec<&MediaEntry> = items.iter().collect();
                let result = if as_csv {
                    export_manifest_csv_with_progress(
                        &refs,
                        include_sha256,
                        &output,
                        Some(done_bg.as_ref()),
                        Some(cancel_bg.as_ref()),
                    )
                } else {
                    export_manifest_json_with_progress(
                        &refs,
                        include_sha256,
                        &output,
                        Some(done_bg.as_ref()),
                        Some(cancel_bg.as_ref()),
                    )
                };
                let cancelled = cancel_bg.load(Ordering::Relaxed);
                let _ = tx.send(BackgroundTaskOutcome::ManifestExport {
                    output,
                    result,
                    cancelled,
                });
            })
            .expect("无法启动清单导出线程");
    }

    fn poll_background_task(&mut self, ctx: &egui::Context) {
        let outcome = if let Some(task) = self.bg_task.as_ref() {
            match task.rx.try_recv() {
                Ok(out) => Some(Some(out)),
                Err(TryRecvError::Empty) => None,
                Err(TryRecvError::Disconnected) => Some(None),
            }
        } else {
            return;
        };
        let Some(outcome) = outcome else {
            return;
        };
        self.bg_task = None;
        let Some(outcome) = outcome else {
            self.set_toast(
                ToastKind::Error,
                i18n::tr(
                    "后台任务线程意外结束",
                    "Background task worker terminated unexpectedly",
                ),
            );
            ctx.request_repaint();
            return;
        };
        match outcome {
            BackgroundTaskOutcome::BatchExif {
                tab_id,
                ok_paths,
                failed,
                cancelled,
                elapsed,
            } => {
                if let Some(tab_idx) = self.tabs.iter().position(|t| t.id == tab_id) {
                    let _ = self.with_tab_mut(tab_idx, |app, _, tab| {
                        for path in &ok_paths {
                            let old_entry = tab.entry_by_path(path).cloned();
                            app.meta_cache.forget(path);
                            let new_entry = scan::load_entry(path, &app.meta_cache);
                            if let Some(old) = &old_entry {
                                app.invalidate_entry_visuals(old);
                                tab.total_bytes = tab
                                    .total_bytes
                                    .saturating_sub(old.size)
                                    .saturating_add(new_entry.size);
                            }
                            if let Some(idx) = tab.entries.iter().position(|e| &e.path == path) {
                                tab.entries[idx] = new_entry.clone();
                            }
                            if app.studio.primary_path.as_deref() == Some(path.as_path()) {
                                app.studio.meta = Some(FrameMetadata::from_entry(&new_entry));
                                app.studio.preview_dirty = true;
                            }
                        }
                        app.meta_cache.save();
                        tab.entry_index_dirty = true;
                        tab.filter_dirty = true;
                        tab.stats_dirty = true;
                        tab.details = None;
                        tab.details_request = None;
                        app.api_dirty = true;
                    });
                }
                let ok_count = ok_paths.len();
                let fail_count = failed.len();
                let secs = elapsed.as_secs_f32();
                if fail_count == 0 && !cancelled {
                    self.set_toast(
                        ToastKind::Success,
                        if i18n::is_en() {
                            format!("Updated {ok_count} photo(s) ({secs:.2}s)")
                        } else {
                            format!("批量写入完成：已更新 {ok_count} 张照片（{secs:.2}s）")
                        },
                    );
                } else if fail_count == 0 && cancelled {
                    self.set_toast(
                        ToastKind::Info,
                        if i18n::is_en() {
                            format!("Cancelled — {ok_count} photo(s) already updated")
                        } else {
                            format!("任务已取消：此前已更新 {ok_count} 张照片")
                        },
                    );
                } else {
                    let (first_path, first_err) = &failed[0];
                    let first_name = first_path
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_else(|| first_path.display().to_string());
                    self.set_toast(
                        ToastKind::Error,
                        if i18n::is_en() {
                            format!(
                                "Updated {ok_count}, {fail_count} failed ({first_name}: {first_err})"
                            )
                        } else {
                            format!(
                                "成功 {ok_count} 张，失败 {fail_count} 张（{first_name}：{first_err}）"
                            )
                        },
                    );
                }
            }
            BackgroundTaskOutcome::Delete {
                tab_id,
                permanent,
                deleted,
                failed,
                cancelled,
            } => {
                if !deleted.is_empty()
                    && let Some(tab_idx) = self.tabs.iter().position(|t| t.id == tab_id)
                {
                    let _ = self.with_tab_mut(tab_idx, |app, _, tab| {
                        for path in &deleted {
                            if let Some(entry) = tab.entry_by_path(path).cloned() {
                                app.invalidate_entry_visuals(&entry);
                            }
                            app.meta_cache.forget(path);
                        }
                        let removed: HashSet<PathBuf> = deleted.iter().cloned().collect();
                        tab.remove_paths(&removed);
                        app.api_dirty = true;
                    });
                }
                let verb = if permanent {
                    i18n::tr("彻底删除", "Permanently deleted")
                } else {
                    i18n::tr("移入回收站", "Moved to Trash")
                };
                if failed.is_empty() {
                    self.set_toast(
                        if cancelled {
                            ToastKind::Info
                        } else {
                            ToastKind::Success
                        },
                        if i18n::is_en() {
                            if cancelled {
                                format!("Cancelled — {verb} {} file(s)", deleted.len())
                            } else {
                                format!("{verb} {} file(s)", deleted.len())
                            }
                        } else if cancelled {
                            format!("任务已取消：已{verb} {} 个文件", deleted.len())
                        } else {
                            format!("已{verb} {} 个文件", deleted.len())
                        },
                    );
                } else {
                    let (first_path, first_err) = &failed[0];
                    let first_name = first_path
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_else(|| first_path.display().to_string());
                    self.set_toast(
                        ToastKind::Error,
                        if i18n::is_en() {
                            format!(
                                "{verb} {}, {} failed ({first_name}: {first_err})",
                                deleted.len(),
                                failed.len()
                            )
                        } else {
                            format!(
                                "{verb} {} 个，{} 个失败（{first_name}：{first_err}）",
                                deleted.len(),
                                failed.len()
                            )
                        },
                    );
                }
            }
            BackgroundTaskOutcome::Quarantine {
                tab_id,
                moved,
                failed,
                dest_dir,
                cancelled,
            } => {
                if !moved.is_empty()
                    && let Some(tab_idx) = self.tabs.iter().position(|t| t.id == tab_id)
                {
                    let _ = self.with_tab_mut(tab_idx, |app, _, tab| {
                        for path in &moved {
                            if let Some(entry) = tab.entry_by_path(path).cloned() {
                                app.invalidate_entry_visuals(&entry);
                            }
                            app.meta_cache.forget(path);
                        }
                        let removed: HashSet<PathBuf> = moved.iter().cloned().collect();
                        tab.remove_paths(&removed);
                        app.api_dirty = true;
                    });
                }
                if failed.is_empty() {
                    self.set_toast(
                        if cancelled {
                            ToastKind::Info
                        } else {
                            ToastKind::Success
                        },
                        if i18n::is_en() {
                            if cancelled {
                                format!(
                                    "Cancelled — moved {} photo(s) to {}",
                                    moved.len(),
                                    dest_dir.display()
                                )
                            } else {
                                format!("Moved {} photo(s) to {}", moved.len(), dest_dir.display())
                            }
                        } else if cancelled {
                            format!(
                                "任务已取消：已移出 {} 张照片到 {}",
                                moved.len(),
                                dest_dir.display()
                            )
                        } else {
                            format!("已安全移出 {} 张照片到 {}", moved.len(), dest_dir.display())
                        },
                    );
                } else {
                    let (first_path, first_err) = &failed[0];
                    let first_name = first_path
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_else(|| first_path.display().to_string());
                    self.set_toast(
                        ToastKind::Error,
                        if i18n::is_en() {
                            format!(
                                "Moved {}, {} failed ({first_name}: {first_err})",
                                moved.len(),
                                failed.len()
                            )
                        } else {
                            format!(
                                "移出 {} 张，{} 张失败（{first_name}：{first_err}）",
                                moved.len(),
                                failed.len()
                            )
                        },
                    );
                }
            }
            BackgroundTaskOutcome::ManifestExport {
                output,
                result,
                cancelled,
            } => match result {
                Ok(count) => self.set_toast(
                    ToastKind::Success,
                    if i18n::is_en() {
                        format!("Exported {count} record(s) to {}", output.display())
                    } else {
                        format!("已导出 {count} 条记录到 {}", output.display())
                    },
                ),
                Err(err) => self.set_toast(
                    if cancelled {
                        ToastKind::Info
                    } else {
                        ToastKind::Error
                    },
                    err,
                ),
            },
        }
        ctx.request_repaint();
    }

    fn register_watermark_output(&mut self, tab_id: u64, path: &Path) {
        if self.settings.hide_output_subfolders {
            return;
        }
        let Some(tab) = self.tabs.iter_mut().find(|tab| tab.id == tab_id) else {
            return;
        };
        if !path.starts_with(&tab.folder)
            || (!tab.recursive && path.parent() != Some(tab.folder.as_path()))
            || tab.entries.iter().any(|entry| entry.path == path)
        {
            return;
        }
        let entry = scan::load_entry(path, &self.meta_cache);
        if entry.kind == MediaKind::Image {
            tab.image_count += 1;
        }
        tab.total_bytes = tab.total_bytes.saturating_add(entry.size);
        tab.entries.push(entry);
        tab.entries
            .sort_by_cached_key(|entry| (entry.name.to_lowercase(), entry.path.clone()));
        tab.entry_index_dirty = true;
        tab.filter_dirty = true;
        tab.favorites_dirty = true;
        tab.folder_groups_dirty = true;
        tab.stats_dirty = true;
        tab.mark_selection_dirty();
        self.api_dirty = true;
    }

    fn show_workspace_for(&mut self, root: &mut Ui, tab: &mut FolderTab, is_active: bool) {
        self.sync_tab_content(tab, is_active);
        if matches!(tab.view, ViewTab::Browse | ViewTab::Studio) {
            self.show_left_panel(root, tab);
        }
        let view_t = widgets::transition_progress(
            root.ctx(),
            Id::unique(("view-fade", tab.id, tab.view_transition_seq)),
        );
        egui::CentralPanel::default()
            .frame(
                Frame::new()
                    .fill(Color32::TRANSPARENT)
                    .inner_margin(Margin::symmetric(18, 14)),
            )
            .show(root, |ui| {
                if view_t < 1.0 {
                    ui.set_opacity(0.25 + 0.75 * view_t);
                    ui.add_space((1.0 - view_t) * 6.0);
                }
                match tab.view {
                    ViewTab::Browse => self.central_browse(ui, tab),
                    ViewTab::Studio => self.central_studio(ui, tab),
                    ViewTab::Stats => self.central_stats(ui, tab),
                    ViewTab::Duplicates => self.central_duplicates(ui, tab),
                }
            });
    }

    fn sync_tab_content(&mut self, tab: &mut FolderTab, is_active: bool) {
        if tab.filter_dirty
            && (!tab.scanning || tab.last_filter_refresh.elapsed() >= SCAN_FILTER_INTERVAL)
        {
            let hidden = self.settings.hide_output_subfolders.then_some((
                self.settings.quarantine_folder.as_str(),
                self.settings.watermark_folder.as_str(),
                self.settings.frame_folder.as_str(),
            ));
            refresh_filter(tab, &self.ratings, self.settings.photo_sort, hidden);
        }
        if !tab.scanning && tab.entry_index_dirty {
            tab.rebuild_entry_index();
        }
        let selection_missing = tab
            .selected
            .as_ref()
            .is_some_and(|path| tab.entry_by_path(path).is_none());
        if selection_missing {
            tab.clear_selection();
        }
        if tab.selected.is_none()
            && !tab.scanning
            && let Some(path) = tab
                .filtered
                .first()
                .map(|index| tab.entries[*index].path.clone())
        {
            self.load_selection(tab, &path, is_active);
        }
        if let Some(path) = tab.selected.clone() {
            if let Some(entry) = tab.entry_by_path(&path).cloned() {
                self.ensure_details(tab, &entry);
            } else {
                tab.clear_selection();
            }
        } else {
            tab.details = None;
            tab.details_request = None;
        }

        if !tab.scanning
            && !tab.vision_cache_loaded
            && !tab.vision_attempted
            && !tab.entries.is_empty()
        {
            tab.vision_cache_loaded = true;
            tab.vision_report = vision::cached_report(
                &tab.entries,
                &self.vision_cache,
                self.settings.duplicates_sensitivity,
            );
            if tab.vision_report.is_some() {
                tab.favorites_dirty = true;
                tab.touch_duplicates();
            }
        }

        if is_active {
            if let Some(entry) = tab.selected_entry().cloned() {
                let key = entry_key(&entry, PREVIEW_VARIANT);
                if self.preview.path.as_ref() != Some(&entry.path) || self.preview.key != key {
                    self.request_preview(&entry);
                }
            } else if self.preview.path.is_some() {
                self.preview = PreviewState::default();
            }
        }
    }
}

impl Drop for ExifStudioApp {
    fn drop(&mut self) {
        self.meta_cache.save();
        self.vision_cache.save();
        self.watermark_index.save();
        self.annotations.save();
        self.save_settings();
    }
}

impl eframe::App for ExifStudioApp {
    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        if self.pending_close_viewport {
            self.pending_close_viewport = false;
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            return;
        }
        if ctx.input(|i| i.viewport().close_requested()) && !self.allow_close {
            if let Some(dirty_tab_id) = self
                .tabs
                .iter()
                .find(|tab| tab.edit_is_dirty())
                .map(|tab| tab.id)
            {
                ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
                self.pending_action = Some(PendingAction {
                    tab_id: dirty_tab_id,
                    action: TabAction::CloseApp,
                });
            }
        }
        // 底层「白露未晞」双瞳柔光氛围画布（画在根 ui.painter()，确保严格位于各 Panel 之下）
        widgets::paint_ambient_canvas(ui, self.settings.theme);

        let modal_open = self.modal_open();
        ctx.data_mut(|data| data.insert_temp(Id::unique("exif-modal-open"), modal_open));
        if modal_open {
            self.handle_modal_back_shortcuts(&ctx);
        } else {
            self.handle_shortcuts(&ctx);
        }
        self.handle_dropped_files(&ctx);
        self.poll_folder_picker(&ctx);
        self.poll_scans(&ctx);
        self.poll_details(&ctx);
        self.poll_vision(&ctx);
        self.poll_studio(&ctx);
        self.poll_background_task(&ctx);
        self.poll_images(&ctx);
        let cur_ann_rev = self.annotations.revision();
        if cur_ann_rev != self.annotations_seen_rev {
            self.annotations_seen_rev = cur_ann_rev;
            self.api_dirty = true;
            ctx.request_repaint();
        }
        if let Some(geo_res) = self.map_service.poll(&ctx)
            && let Some(modal) = self.map_modal.as_mut()
        {
            modal.state.search_busy = false;
            match geo_res {
                Ok(hits) if hits.is_empty() => {
                    modal.state.search_hits.clear();
                    modal.state.search_error = Some(
                        i18n::tr(
                            "未找到匹配地点，可尝试更具体的城市或地标名",
                            "No matching places found — try a more specific city or landmark",
                        )
                        .to_string(),
                    );
                }
                Ok(hits) => {
                    modal.state.search_error = None;
                    if hits.len() == 1 {
                        modal.state.jump_to(hits[0].lat, hits[0].lon, Some(15.0));
                        modal.state.search_hits.clear();
                    } else {
                        modal.state.jump_to(hits[0].lat, hits[0].lon, Some(13.0));
                        modal.state.search_hits = hits;
                    }
                }
                Err(err) => {
                    modal.state.search_hits.clear();
                    modal.state.search_error = Some(err);
                }
            }
        }

        self.show_top_bar(ui);
        self.show_tab_strip(ui);
        self.show_status_bar(ui);

        if let Some(index) = self.active {
            let _ = self.with_tab_mut(index, |app, is_active, tab| {
                app.show_workspace_for(ui, tab, is_active);
            });
        } else {
            egui::CentralPanel::default()
                .frame(
                    Frame::new()
                        .fill(Color32::TRANSPARENT)
                        .inner_margin(Margin::symmetric(18, 14)),
                )
                .show(ui, |ui| self.show_welcome(ui));
        }
        if let Some((src_id, filter)) = self.pending_date_session.take() {
            self.open_date_session(src_id, filter);
        }

        let non_lightbox_modal = self.show_settings
            || self.show_onboarding_guide
            || self.pending_action.is_some()
            || self.pending_open_video.is_some()
            || self.pending_quarantine.is_some()
            || self.pending_delete.is_some()
            || self.pending_batch_exif.is_some()
            || self.bg_task.is_some();
        if non_lightbox_modal {
            widgets::modal_scrim(&ctx);
        }

        if let Some(index) = self.active {
            let _ = self.with_tab_mut(index, |app, _, tab| {
                app.show_lightbox(&ctx, tab);
            });
        }

        self.show_settings_window(&ctx);
        self.show_onboarding_overlay(&ctx);
        self.show_unsaved_dialog(&ctx);
        self.show_external_open_dialog(&ctx);
        self.show_quarantine_dialog(&ctx);
        self.show_delete_dialog(&ctx);
        self.show_batch_exif_confirm_dialog(&ctx);
        self.show_background_task_modal(&ctx);
        if let Some(mut modal) = self.map_modal.take() {
            match map_picker::show_map_picker_modal(&ctx, &mut self.map_service, &mut modal) {
                MapModalAction::None => {
                    self.map_modal = Some(modal);
                }
                MapModalAction::Close => {
                    self.map_service.cancel_search();
                }
                MapModalAction::Confirm(lat, lon) => {
                    self.map_service.cancel_search();
                    modal.state.wheel_armed = false;
                    modal.state.hover_entered_at = None;
                    let lat_str = trim_float(lat, 6);
                    let lon_str = trim_float(lon, 6);
                    match modal.target {
                        MapPickerTarget::SingleEdit { tab_id } => {
                            if let Some(tab) = self.tabs.iter_mut().find(|t| t.id == tab_id) {
                                if let Some(details) = tab.details.as_mut()
                                    && let Some(editable) = details.editable.as_mut()
                                {
                                    editable.gps_latitude = lat_str.clone();
                                    editable.gps_longitude = lon_str.clone();
                                }
                                tab.edit_map = modal.state;
                            }
                        }
                        MapPickerTarget::BatchEdit { tab_id } => {
                            if let Some(tab) = self.tabs.iter_mut().find(|t| t.id == tab_id) {
                                tab.batch_draft.apply_gps = true;
                                tab.batch_draft.clear_gps = false;
                                tab.batch_draft.gps_latitude = lat_str.clone();
                                tab.batch_draft.gps_longitude = lon_str.clone();
                                tab.batch_map = modal.state;
                            }
                        }
                    }
                    self.set_toast(
                        ToastKind::Success,
                        if i18n::is_en() {
                            format!("Applied map coordinates: {lat_str}, {lon_str}")
                        } else {
                            format!("已从地图填入坐标：{lat_str}, {lon_str}")
                        },
                    );
                }
            }
        }
        self.show_toast(&ctx);

        if self.tabs.iter().any(|tab| tab.scan_queued) {
            self.launch_queued_scans();
        }
        self.publish_api(false);

        let vision_busy = self.tabs.iter().any(|tab| tab.vision.is_some());
        let fast_busy = self.tabs.iter().any(|tab| tab.scanning)
            || self.tabs.iter().any(|tab| tab.details_request.is_some())
            || self.studio.is_busy()
            || self.bg_task.is_some()
            || self.folder_picker.is_some()
            || !self.thumb_pending.is_empty()
            || !self.thumb_ready.is_empty()
            || !self.compare_pending.is_empty()
            || self.map_service.has_inflight()
            || self.preview.loading;
        if fast_busy {
            ctx.request_repaint_after(Duration::from_millis(80));
        } else if vision_busy {
            // 纯 CPU 视觉查重期间仅按 4 FPS 节流刷新进度条，彻底消除白吃 12–14% 的 GPU 3D 空转
            ctx.request_repaint_after(Duration::from_millis(250));
        }
        if self.api_dirty && self.api_server.is_some() {
            ctx.request_repaint_after(API_PUBLISH_INTERVAL);
        }
    }
}

fn install_fonts(ctx: &egui::Context) {
    let mut fonts = FontDefinitions::default();
    for candidate in platform::cjk_font_candidates() {
        if let Ok(bytes) = std::fs::read(candidate) {
            fonts
                .font_data
                .insert("cjk".to_string(), Arc::new(FontData::from_owned(bytes)));
            if let Some(family) = fonts.families.get_mut(&FontFamily::Proportional) {
                family.insert(0, "cjk".to_string());
            }
            if let Some(family) = fonts.families.get_mut(&FontFamily::Monospace) {
                family.insert(1.min(family.len()), "cjk".to_string());
            }
            break;
        }
    }
    ctx.set_fonts(fonts);
}

fn image_worker_count() -> usize {
    std::thread::available_parallelism()
        .map(|value| value.get())
        .unwrap_or(4)
        .div_ceil(2)
        .clamp(4, 8)
}

fn metadata_cache_path(root: &Path) -> PathBuf {
    root.join("metadata.json")
}

fn vision_cache_path(root: &Path) -> PathBuf {
    root.join("vision.json")
}
