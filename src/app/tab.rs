use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::details::DetailsState;
use crate::map_picker::MapViewState;
use crate::model::MediaEntry;
use crate::scan::ScanHandle;
use crate::settings::DuplicateSort;
use crate::stats::Stats;
use crate::vision::{DuplicateKind, VisionHandle, VisionReport};

pub const SCAN_FILTER_INTERVAL: Duration = Duration::from_millis(700);
pub const SCAN_CHIP_INTERVAL: Duration = Duration::from_millis(900);
pub const FAVORITE_REFRESH_INTERVAL: Duration = Duration::from_millis(900);
pub const DUPLICATES_WATERFALL_CHUNK: usize = 24;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DateScopeFilter {
    Year(i32),
    Month(u32),
}

impl DateScopeFilter {
    pub fn label(self) -> String {
        const MONTHS_EN: [&str; 12] = [
            "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
        ];
        match self {
            Self::Year(year) => {
                if crate::i18n::is_en() {
                    year.to_string()
                } else {
                    format!("{year} 年")
                }
            }
            Self::Month(month) => {
                let idx = month.saturating_sub(1).min(11) as usize;
                if crate::i18n::is_en() {
                    MONTHS_EN[idx].to_string()
                } else {
                    format!("{month}月")
                }
            }
        }
    }

    pub fn matches(self, entry: &MediaEntry) -> bool {
        if entry.kind != crate::model::MediaKind::Image {
            return false;
        }
        let Some(at) = entry.image.as_ref().and_then(|i| i.taken_at) else {
            return false;
        };
        use chrono::Datelike;
        match self {
            Self::Year(year) => at.year() == year,
            Self::Month(month) => at.month() == month,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StatsBarKey {
    Year(i32),
    Month(u32),
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ViewTab {
    Browse,
    Studio,
    Stats,
    Duplicates,
}

/// 批量工作台 O(1) 选区摘要缓存：仅在选区或 entries 集合变更时重算一次，
/// 彻底根治全选 39,496 个文件后每帧深拷贝 PathBuf / MediaEntry 导致的严重卡顿。
#[derive(Clone, Debug, Default)]
pub struct BatchSelectionSummary {
    pub revision: u64,
    pub total_count: usize,
    pub total_bytes: u64,
    pub writable_count: usize,
    pub image_count: usize,
    pub preview_indices: Vec<usize>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum DetailTab {
    Info,
    Edit,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum KindFilter {
    All,
    Images,
    Videos,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum DuplicateKindFilter {
    All,
    ExactOnly,
    PerceptualOnly,
}

impl DuplicateKindFilter {
    pub fn matches(self, kind: DuplicateKind) -> bool {
        match self {
            Self::All => true,
            Self::ExactOnly => kind == DuplicateKind::Exact,
            Self::PerceptualOnly => kind != DuplicateKind::Exact,
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct BatchEditDraft {
    pub apply_artist: bool,
    pub artist: String,
    pub apply_copyright: bool,
    pub copyright: String,
    pub apply_description: bool,
    pub description: String,
    pub apply_software: bool,
    pub software: String,
    pub apply_user_comment: bool,
    pub user_comment: String,
    pub apply_make: bool,
    pub make: String,
    pub apply_model: bool,
    pub model: String,
    pub apply_lens_make: bool,
    pub lens_make: String,
    pub apply_lens_model: bool,
    pub lens_model: String,
    pub apply_focal_length: bool,
    pub focal_length: String,
    pub apply_focal_length_35mm: bool,
    pub focal_length_35mm: String,
    pub apply_date_time: bool,
    pub date_time_original: String,
    pub offset_time_original: String,
    /// 拍摄时间相对偏移（±天/时/分/秒），适合时区误设与双机位校时。
    pub apply_time_shift: bool,
    pub shift_days: i32,
    pub shift_hours: i32,
    pub shift_minutes: i32,
    pub shift_seconds: i32,
    pub apply_gps: bool,
    pub gps_latitude: String,
    pub gps_longitude: String,
    pub gps_altitude: String,
    pub clear_gps: bool,
    /// 一键全量隐私脱敏（清空 GPS、设备型号、镜头与署名信息，保留像素与拍摄方向）。
    pub strip_all_privacy: bool,
}

impl BatchEditDraft {
    pub fn total_shift_seconds(&self) -> i64 {
        self.shift_days as i64 * 86_400
            + self.shift_hours as i64 * 3_600
            + self.shift_minutes as i64 * 60
            + self.shift_seconds as i64
    }

    pub fn has_any_change(&self) -> bool {
        self.apply_artist
            || self.apply_copyright
            || self.apply_description
            || self.apply_software
            || self.apply_user_comment
            || self.apply_make
            || self.apply_model
            || self.apply_lens_make
            || self.apply_lens_model
            || self.apply_focal_length
            || self.apply_focal_length_35mm
            || self.apply_date_time
            || (self.apply_time_shift && self.total_shift_seconds() != 0)
            || self.apply_gps
            || self.clear_gps
            || self.strip_all_privacy
    }

    /// 将当前批量草稿应用到单张图片的 `EditFields`。
    pub fn apply_to(&self, fields: &mut crate::exif_io::EditFields) {
        if self.strip_all_privacy {
            fields.artist.clear();
            fields.copyright.clear();
            fields.description.clear();
            fields.software.clear();
            fields.user_comment.clear();
            fields.make.clear();
            fields.model.clear();
            fields.lens_make.clear();
            fields.lens_model.clear();
            fields.gps_latitude.clear();
            fields.gps_longitude.clear();
            fields.gps_altitude.clear();
            return;
        }
        if self.apply_artist {
            fields.artist = self.artist.clone();
        }
        if self.apply_copyright {
            fields.copyright = self.copyright.clone();
        }
        if self.apply_description {
            fields.description = self.description.clone();
        }
        if self.apply_software {
            fields.software = self.software.clone();
        }
        if self.apply_user_comment {
            fields.user_comment = self.user_comment.clone();
        }
        if self.apply_make {
            fields.make = self.make.clone();
        }
        if self.apply_model {
            fields.model = self.model.clone();
        }
        if self.apply_lens_make {
            fields.lens_make = self.lens_make.clone();
        }
        if self.apply_lens_model {
            fields.lens_model = self.lens_model.clone();
        }
        if self.apply_focal_length {
            fields.focal_length = self.focal_length.clone();
        }
        if self.apply_focal_length_35mm {
            fields.focal_length_35mm = self.focal_length_35mm.clone();
        }
        if self.apply_date_time {
            fields.date_time_original = self.date_time_original.clone();
            if !self.offset_time_original.trim().is_empty() {
                fields.offset_time_original = self.offset_time_original.clone();
            }
        } else if self.apply_time_shift {
            let delta = self.total_shift_seconds();
            if delta != 0
                && let Some(shifted) = shift_exif_datetime(&fields.date_time_original, delta)
            {
                fields.date_time_original = shifted;
            }
        }
        if self.clear_gps {
            fields.gps_latitude.clear();
            fields.gps_longitude.clear();
            fields.gps_altitude.clear();
        } else if self.apply_gps {
            fields.gps_latitude = self.gps_latitude.clone();
            fields.gps_longitude = self.gps_longitude.clone();
            if !self.gps_altitude.trim().is_empty() {
                fields.gps_altitude = self.gps_altitude.clone();
            }
        }
    }

    /// 从单张已读取的 `EditFields` 提取非空参数填充批量草稿（类似 Photo Mechanic 样板提取）。
    pub fn load_template_from(&mut self, fields: &crate::exif_io::EditFields) -> usize {
        self.apply_artist = false;
        self.apply_copyright = false;
        self.apply_description = false;
        self.apply_software = false;
        self.apply_user_comment = false;
        self.apply_make = false;
        self.apply_model = false;
        self.apply_lens_make = false;
        self.apply_lens_model = false;
        self.apply_focal_length = false;
        self.apply_focal_length_35mm = false;
        self.apply_date_time = false;
        self.apply_time_shift = false;
        self.apply_gps = false;
        self.clear_gps = false;
        self.strip_all_privacy = false;
        let mut loaded = 0usize;
        if !fields.artist.trim().is_empty() {
            self.apply_artist = true;
            self.artist = fields.artist.clone();
            loaded += 1;
        }
        if !fields.copyright.trim().is_empty() {
            self.apply_copyright = true;
            self.copyright = fields.copyright.clone();
            loaded += 1;
        }
        if !fields.make.trim().is_empty() {
            self.apply_make = true;
            self.make = fields.make.clone();
            loaded += 1;
        }
        if !fields.model.trim().is_empty() {
            self.apply_model = true;
            self.model = fields.model.clone();
            loaded += 1;
        }
        if !fields.lens_make.trim().is_empty() {
            self.apply_lens_make = true;
            self.lens_make = fields.lens_make.clone();
            loaded += 1;
        }
        if !fields.lens_model.trim().is_empty() {
            self.apply_lens_model = true;
            self.lens_model = fields.lens_model.clone();
            loaded += 1;
        }
        if !fields.focal_length.trim().is_empty() {
            self.apply_focal_length = true;
            self.focal_length = fields.focal_length.clone();
            loaded += 1;
        }
        if !fields.focal_length_35mm.trim().is_empty() {
            self.apply_focal_length_35mm = true;
            self.focal_length_35mm = fields.focal_length_35mm.clone();
            loaded += 1;
        }
        if !fields.gps_latitude.trim().is_empty() && !fields.gps_longitude.trim().is_empty() {
            self.apply_gps = true;
            self.clear_gps = false;
            self.gps_latitude = fields.gps_latitude.clone();
            self.gps_longitude = fields.gps_longitude.clone();
            self.gps_altitude = fields.gps_altitude.clone();
            loaded += 1;
        }
        self.strip_all_privacy = false;
        loaded
    }
}

pub fn shift_exif_datetime(raw: &str, delta_seconds: i64) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let dt = chrono::NaiveDateTime::parse_from_str(trimmed, "%Y:%m:%d %H:%M:%S")
        .or_else(|_| chrono::NaiveDateTime::parse_from_str(trimmed, "%Y-%m-%d %H:%M:%S"))
        .ok()?;
    let shifted = dt + chrono::Duration::seconds(delta_seconds);
    Some(shifted.format("%Y:%m:%d %H:%M:%S").to_string())
}

#[derive(Clone, Debug)]
pub struct LightboxState {
    pub zoom: f32,
    pub pan: eframe::egui::Vec2,
    pub show_hud: bool,
}

impl Default for LightboxState {
    fn default() -> Self {
        Self {
            zoom: 1.0,
            pan: eframe::egui::Vec2::ZERO,
            show_hud: true,
        }
    }
}

/// 沉浸式全幅画质对比工作台状态（取代突脸弹窗，支持任意切换组内基准图与候选图 + 同步缩放）。
#[derive(Clone, Debug)]
pub struct DuplicateCompare {
    pub group_index: usize,
    pub base_index: usize,
    pub candidate_index: usize,
    pub zoom: f32,
    pub pan: eframe::egui::Vec2,
    pub transition_seq: u64,
}

impl DuplicateCompare {
    pub fn new(group_index: usize, candidate_index: usize, transition_seq: u64) -> Self {
        Self {
            group_index,
            base_index: 0,
            candidate_index: candidate_index.max(1),
            zoom: 1.0,
            pan: eframe::egui::Vec2::ZERO,
            transition_seq,
        }
    }

    pub fn reset_view(&mut self) {
        self.zoom = 1.0;
        self.pan = eframe::egui::Vec2::ZERO;
    }
}

#[derive(Clone, Debug)]
pub struct QuarantineRequest {
    pub tab_id: u64,
    pub paths: Vec<PathBuf>,
    pub total_bytes: u64,
    pub title: String,
}

/// 批量删除二次确认请求：支持安全移入系统回收站或显式确认后的永久删除。
#[derive(Clone, Debug)]
pub struct DeleteRequest {
    pub tab_id: u64,
    pub paths: Vec<PathBuf>,
    pub total_bytes: u64,
    pub title: String,
    pub confirm_permanent: bool,
}

pub struct FolderTab {
    pub id: u64,
    pub folder: PathBuf,
    pub canonical: PathBuf,
    pub entries: Vec<MediaEntry>,
    pub filtered: Vec<usize>,
    pub filter_dirty: bool,
    pub favorites_only: bool,
    pub folder_filter: Option<PathBuf>,
    pub folder_groups_expanded: bool,
    pub search: String,
    pub kind_filter: KindFilter,
    pub selected: Option<PathBuf>,
    pub selected_set: BTreeSet<PathBuf>,
    pub selection_anchor: Option<PathBuf>,
    pub selection_revision: u64,
    pub batch_summary: Option<BatchSelectionSummary>,
    pub browse_columns: usize,
    pub batch_draft: BatchEditDraft,
    pub info_map: MapViewState,
    pub edit_map: MapViewState,
    pub batch_map: MapViewState,
    pub stats_map: MapViewState,
    pub stats_map_sig: u64,
    pub stats_map_selected: Option<usize>,
    pub lightbox: Option<LightboxState>,
    pub scan: Option<ScanHandle>,
    pub scanning: bool,
    pub scan_queued: bool,
    pub scan_total: usize,
    pub scan_done: usize,
    pub scan_discovered: usize,
    pub image_count: usize,
    pub total_bytes: u64,
    pub favorites_dirty: bool,
    pub favorite_count: usize,
    pub favorites_built_at: Instant,
    pub folder_group_cache: Vec<(PathBuf, String, usize)>,
    pub folder_groups_dirty: bool,
    pub folder_groups_built_at: Instant,
    pub last_filter_refresh: Instant,
    pub filtered_time_range: Option<(i64, i64)>,
    pub browse_time_cursor: f32,
    pub entry_index: Arc<HashMap<PathBuf, usize>>,
    pub entry_index_dirty: bool,
    pub pending_select: Option<PathBuf>,
    pub recursive: bool,
    pub view: ViewTab,
    pub view_transition_seq: u64,
    pub detail_tab: DetailTab,
    pub details: Option<DetailsState>,
    pub details_request: Option<PathBuf>,
    pub vision: Option<VisionHandle>,
    pub vision_report: Option<VisionReport>,
    pub vision_progress: Option<(usize, usize)>,
    pub vision_error: Option<String>,
    pub vision_attempted: bool,
    pub stats: Option<Stats>,
    pub stats_dirty: bool,
    pub reset_list_scroll: bool,
    pub duplicates_page: usize,
    pub duplicates_scroll_top: bool,
    pub duplicates_notice: Option<(String, Instant)>,
    pub duplicates_loaded: usize,
    pub duplicates_start: usize,
    pub duplicates_revision: u64,
    pub duplicate_kind_filter: DuplicateKindFilter,
    pub duplicate_order: Vec<usize>,
    pub duplicate_order_revision: u64,
    pub duplicate_order_sort: DuplicateSort,
    pub duplicate_order_kind: DuplicateKindFilter,
    pub duplicate_group_times: Vec<i64>,
    pub duplicate_group_pixels: Vec<u64>,
    pub duplicate_time_range: Option<(i64, i64)>,
    pub duplicates_time_cursor: f32,
    pub duplicates_cursor_anchor: (usize, usize),
    /// 在查重列表中轻点预选的 (group_index, item_index)，不再突脸弹窗。
    pub duplicate_focused: Option<(usize, usize)>,
    pub duplicate_compare: Option<DuplicateCompare>,
    pub vision_start_at: f64,
    pub vision_cache_loaded: bool,
    pub date_filter: Option<DateScopeFilter>,
    pub stats_bar_hover: Option<(StatsBarKey, f64)>,
    pub stats_bar_pinned: Option<StatsBarKey>,
    pub duplicates_page_input: String,
    pub duplicates_waterfall_heights: HashMap<usize, f32>,
    pub duplicates_waterfall_width_sig: u32,
    pub stats_clusters_wheel_armed: bool,
    pub stats_clusters_hover_at: Option<f64>,
    pub duplicates_scroll_anim: Option<(f32, f64)>,
}

impl FolderTab {
    pub fn new(id: u64, folder: PathBuf, canonical: PathBuf) -> Self {
        Self {
            id,
            folder,
            canonical,
            entries: Vec::new(),
            filtered: Vec::new(),
            filter_dirty: true,
            favorites_only: false,
            folder_filter: None,
            folder_groups_expanded: false,
            search: String::new(),
            kind_filter: KindFilter::All,
            selected: None,
            selected_set: BTreeSet::new(),
            selection_anchor: None,
            selection_revision: 1,
            batch_summary: None,
            browse_columns: 2,
            batch_draft: BatchEditDraft::default(),
            info_map: MapViewState {
                zoom: 13.0,
                ..Default::default()
            },
            edit_map: MapViewState::default(),
            batch_map: MapViewState::default(),
            stats_map: MapViewState::default(),
            stats_map_sig: 0,
            stats_map_selected: None,
            lightbox: None,
            scan: None,
            scanning: false,
            scan_queued: false,
            scan_total: 0,
            scan_done: 0,
            scan_discovered: 0,
            image_count: 0,
            total_bytes: 0,
            favorites_dirty: true,
            favorite_count: 0,
            favorites_built_at: Instant::now() - FAVORITE_REFRESH_INTERVAL,
            folder_group_cache: Vec::new(),
            folder_groups_dirty: false,
            folder_groups_built_at: Instant::now() - SCAN_CHIP_INTERVAL,
            last_filter_refresh: Instant::now() - SCAN_FILTER_INTERVAL,
            filtered_time_range: None,
            browse_time_cursor: 1.0,
            entry_index: Arc::new(HashMap::new()),
            entry_index_dirty: true,
            pending_select: None,
            recursive: true,
            view: ViewTab::Browse,
            view_transition_seq: 1,
            detail_tab: DetailTab::Info,
            details: None,
            details_request: None,
            vision: None,
            vision_report: None,
            vision_progress: None,
            vision_error: None,
            vision_attempted: false,
            stats: None,
            stats_dirty: true,
            reset_list_scroll: true,
            duplicates_page: 0,
            duplicates_scroll_top: false,
            duplicates_notice: None,
            duplicates_loaded: DUPLICATES_WATERFALL_CHUNK,
            duplicates_start: 0,
            duplicates_revision: 0,
            duplicate_kind_filter: DuplicateKindFilter::All,
            duplicate_order: Vec::new(),
            duplicate_order_revision: u64::MAX,
            duplicate_order_sort: DuplicateSort::Count,
            duplicate_order_kind: DuplicateKindFilter::All,
            duplicate_group_times: Vec::new(),
            duplicate_group_pixels: Vec::new(),
            duplicate_time_range: None,
            duplicates_time_cursor: 0.5,
            duplicates_cursor_anchor: (usize::MAX, usize::MAX),
            duplicate_focused: None,
            duplicate_compare: None,
            vision_start_at: 0.0,
            vision_cache_loaded: false,
            date_filter: None,
            stats_bar_hover: None,
            stats_bar_pinned: None,
            duplicates_page_input: String::new(),
            duplicates_waterfall_heights: HashMap::new(),
            duplicates_waterfall_width_sig: 0,
            stats_clusters_wheel_armed: false,
            stats_clusters_hover_at: None,
            duplicates_scroll_anim: None,
        }
    }

    pub fn display_title(&self) -> String {
        let base = super::helpers::folder_title(&self.folder);
        if let Some(filter) = self.date_filter {
            format!("{base} · {}", filter.label())
        } else {
            base
        }
    }

    pub fn placeholder() -> Self {
        Self::new(0, PathBuf::new(), PathBuf::new())
    }

    pub fn bump_transition(&mut self) -> u64 {
        self.view_transition_seq = self.view_transition_seq.wrapping_add(1);
        self.view_transition_seq
    }

    pub fn edit_is_dirty(&self) -> bool {
        self.details
            .as_ref()
            .map(|details| details.editable.is_some() && details.editable != details.original)
            .unwrap_or(false)
    }

    pub fn is_multi_selected(&self) -> bool {
        self.selected_set.len() >= 2
    }

    pub fn mark_selection_dirty(&mut self) {
        self.selection_revision = self.selection_revision.wrapping_add(1);
        self.batch_summary = None;
    }

    pub fn batch_selection_summary(&mut self) -> BatchSelectionSummary {
        if let Some(cached) = &self.batch_summary
            && cached.revision == self.selection_revision
        {
            return cached.clone();
        }
        let mut total_count = 0usize;
        let mut total_bytes = 0u64;
        let mut writable_count = 0usize;
        let mut image_count = 0usize;
        let mut preview_indices = Vec::with_capacity(40);
        for (idx, entry) in self.entries.iter().enumerate() {
            if !self.selected_set.contains(&entry.path) {
                continue;
            }
            total_count += 1;
            total_bytes += entry.size;
            if entry.kind == crate::model::MediaKind::Image {
                image_count += 1;
                if crate::model::is_writable_extension(&entry.ext) {
                    writable_count += 1;
                }
            }
            if preview_indices.len() < 40 {
                preview_indices.push(idx);
            }
        }
        let summary = BatchSelectionSummary {
            revision: self.selection_revision,
            total_count,
            total_bytes,
            writable_count,
            image_count,
            preview_indices,
        };
        self.batch_summary = Some(summary.clone());
        summary
    }

    pub fn selected_paths_vec(&self) -> Vec<PathBuf> {
        self.selected_set.iter().cloned().collect()
    }

    pub fn selected_writable_paths(&self) -> Vec<PathBuf> {
        self.entries
            .iter()
            .filter(|e| {
                e.kind == crate::model::MediaKind::Image
                    && crate::model::is_writable_extension(&e.ext)
                    && self.selected_set.contains(&e.path)
            })
            .map(|e| e.path.clone())
            .collect()
    }

    pub fn selected_image_paths(&self) -> Vec<PathBuf> {
        self.entries
            .iter()
            .filter(|e| {
                e.kind == crate::model::MediaKind::Image && self.selected_set.contains(&e.path)
            })
            .map(|e| e.path.clone())
            .collect()
    }

    pub fn set_single_selection(&mut self, path: PathBuf) {
        self.selected_set.clear();
        self.selected_set.insert(path.clone());
        self.selection_anchor = Some(path.clone());
        self.selected = Some(path);
        self.mark_selection_dirty();
    }

    pub fn clear_selection(&mut self) {
        self.selected = None;
        self.selected_set.clear();
        self.selection_anchor = None;
        self.details = None;
        self.details_request = None;
        self.mark_selection_dirty();
    }

    pub fn toggle_multi_selection(&mut self, path: &Path) {
        if self.selected_set.contains(path) {
            if self.selected_set.len() > 1 {
                self.selected_set.remove(path);
                if self.selected.as_deref() == Some(path) {
                    self.selected = self.selected_set.iter().next().cloned();
                }
                self.mark_selection_dirty();
            }
        } else {
            self.selected_set.insert(path.to_path_buf());
            self.selected = Some(path.to_path_buf());
            self.selection_anchor = Some(path.to_path_buf());
            self.mark_selection_dirty();
        }
    }

    pub fn select_range_to(&mut self, target: &Path) {
        let Some(target_pos) = self
            .filtered
            .iter()
            .position(|&idx| self.entries[idx].path == target)
        else {
            self.set_single_selection(target.to_path_buf());
            return;
        };
        let anchor_pos = self
            .selection_anchor
            .as_ref()
            .or(self.selected.as_ref())
            .and_then(|anchor| {
                self.filtered
                    .iter()
                    .position(|&idx| &self.entries[idx].path == anchor)
            })
            .unwrap_or(target_pos);
        let (lo, hi) = if anchor_pos <= target_pos {
            (anchor_pos, target_pos)
        } else {
            (target_pos, anchor_pos)
        };
        self.selected_set.clear();
        for &idx in &self.filtered[lo..=hi] {
            self.selected_set.insert(self.entries[idx].path.clone());
        }
        self.selected = Some(target.to_path_buf());
        self.mark_selection_dirty();
    }

    pub fn select_all_filtered(&mut self) {
        self.selected_set.clear();
        for &idx in &self.filtered {
            self.selected_set.insert(self.entries[idx].path.clone());
        }
        if self.filtered.is_empty() {
            self.selected = None;
            self.selection_anchor = None;
        } else if self
            .selected
            .as_ref()
            .is_none_or(|p| !self.selected_set.contains(p))
            && let Some(&first) = self.filtered.first()
        {
            self.selected = Some(self.entries[first].path.clone());
        }
        self.mark_selection_dirty();
    }

    pub fn selected_entry(&self) -> Option<&MediaEntry> {
        let selected = self.selected.as_ref()?;
        if !self.entry_index_dirty
            && let Some(&index) = self.entry_index.get(selected)
        {
            return self.entries.get(index);
        }
        self.entries.iter().find(|entry| &entry.path == selected)
    }

    pub fn entry_by_path(&self, path: &Path) -> Option<&MediaEntry> {
        if !self.entry_index_dirty
            && let Some(&index) = self.entry_index.get(path)
        {
            return self.entries.get(index);
        }
        self.entries.iter().find(|entry| entry.path == path)
    }

    pub fn rebuild_entry_index(&mut self) {
        self.entry_index = Arc::new(
            self.entries
                .iter()
                .enumerate()
                .map(|(index, entry)| (entry.path.clone(), index))
                .collect(),
        );
        self.entry_index_dirty = false;
    }

    pub fn remove_paths(&mut self, removed: &HashSet<PathBuf>) {
        if removed.is_empty() {
            return;
        }
        self.entries.retain(|entry| !removed.contains(&entry.path));
        self.image_count = self
            .entries
            .iter()
            .filter(|entry| entry.kind == crate::model::MediaKind::Image)
            .count();
        self.total_bytes = self.entries.iter().map(|entry| entry.size).sum();
        self.selected_set.retain(|path| !removed.contains(path));
        if self
            .selected
            .as_ref()
            .is_some_and(|path| removed.contains(path))
        {
            self.selected = self.selected_set.iter().next().cloned();
            self.details = None;
            self.details_request = None;
        }
        self.entry_index_dirty = true;
        self.filtered.clear();
        self.last_filter_refresh = Instant::now() - SCAN_FILTER_INTERVAL;
        self.filter_dirty = true;
        self.favorites_dirty = true;
        self.folder_groups_dirty = true;
        self.stats_dirty = true;
        self.mark_selection_dirty();
        let compare_snapshot = self.duplicate_compare.as_ref().and_then(|cmp| {
            let group = self.vision_report.as_ref()?.groups.get(cmp.group_index)?;
            let base_path = group.items.get(cmp.base_index).map(|i| i.path.clone());
            let cand_path = group.items.get(cmp.candidate_index).map(|i| i.path.clone());
            let members: HashSet<PathBuf> = group.items.iter().map(|i| i.path.clone()).collect();
            Some((cmp.clone(), base_path, cand_path, members))
        });
        if let Some(report) = &self.vision_report {
            self.vision_report = Some(report.without_paths(removed));
        }
        self.duplicate_focused = None;
        self.duplicate_compare = None;
        // 按文件路径重新定位对比组与基准/候选索引，避免前序组被删后索引错位
        if let Some((mut cmp, old_base, old_cand, old_members)) = compare_snapshot
            && let Some(report) = &self.vision_report
        {
            let target_group = report
                .groups
                .iter()
                .position(|g| {
                    g.items.len() >= 2
                        && old_base
                            .as_ref()
                            .is_some_and(|bp| g.items.iter().any(|i| &i.path == bp))
                })
                .or_else(|| {
                    report.groups.iter().position(|g| {
                        g.items.len() >= 2 && g.items.iter().any(|i| old_members.contains(&i.path))
                    })
                });
            if let Some(new_group_idx) = target_group {
                let group = &report.groups[new_group_idx];
                let new_base = old_base
                    .as_ref()
                    .and_then(|bp| group.items.iter().position(|i| &i.path == bp))
                    .unwrap_or(0);
                let new_cand = old_cand
                    .as_ref()
                    .and_then(|cp| group.items.iter().position(|i| &i.path == cp))
                    .filter(|&idx| idx != new_base)
                    .or_else(|| (0..group.items.len()).find(|&idx| idx != new_base))
                    .unwrap_or(0);
                cmp.group_index = new_group_idx;
                cmp.base_index = new_base;
                cmp.candidate_index = new_cand;
                self.duplicate_compare = Some(cmp);
            }
        }
        self.touch_duplicates();
    }

    pub fn touch_duplicates(&mut self) {
        self.duplicates_revision = self.duplicates_revision.wrapping_add(1);
        self.duplicate_order_revision = u64::MAX;
        self.duplicates_start = 0;
        self.duplicates_page = 0;
        self.duplicates_loaded = DUPLICATES_WATERFALL_CHUNK;
        self.duplicates_scroll_top = true;
        self.duplicates_time_cursor = 0.5;
        self.duplicates_cursor_anchor = (usize::MAX, usize::MAX);
        self.duplicates_waterfall_heights.clear();
        self.duplicates_page_input.clear();
        self.duplicates_scroll_anim = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::exif_io::EditFields;

    #[test]
    fn batch_time_shift_preserves_intervals_and_handles_negative_offset() {
        let mut fields = EditFields {
            date_time_original: "2025:05:25 01:10:00".to_string(),
            ..Default::default()
        };
        let draft = BatchEditDraft {
            apply_time_shift: true,
            shift_hours: -2,
            shift_minutes: 15,
            ..Default::default()
        };
        draft.apply_to(&mut fields);
        assert_eq!(fields.date_time_original, "2025:05:24 23:25:00");
    }

    #[test]
    fn batch_privacy_strip_clears_sensitive_fields_but_keeps_orientation() {
        let mut fields = EditFields {
            artist: "Alice".to_string(),
            make: "SONY".to_string(),
            model: "ILCE-7M4".to_string(),
            lens_model: "FE 35mm F1.4 GM".to_string(),
            gps_latitude: "31.23".to_string(),
            gps_longitude: "121.47".to_string(),
            orientation: 6,
            ..Default::default()
        };
        let draft = BatchEditDraft {
            strip_all_privacy: true,
            ..Default::default()
        };
        draft.apply_to(&mut fields);
        assert!(fields.artist.is_empty());
        assert!(fields.make.is_empty());
        assert!(fields.lens_model.is_empty());
        assert!(fields.gps_latitude.is_empty());
        assert_eq!(fields.orientation, 6);
    }

    #[test]
    fn batch_template_loads_non_empty_gear_and_gps() {
        let src = EditFields {
            make: "Panasonic".to_string(),
            model: "DC-S1".to_string(),
            focal_length: "50".to_string(),
            gps_latitude: "36.0663".to_string(),
            gps_longitude: "120.3777".to_string(),
            ..Default::default()
        };
        let mut draft = BatchEditDraft::default();
        let count = draft.load_template_from(&src);
        assert_eq!(count, 4);
        assert!(draft.apply_make && draft.make == "Panasonic");
        assert!(draft.apply_gps && draft.gps_latitude == "36.0663");
    }

    #[test]
    fn batch_selection_summary_caches_and_invalidates_on_change() {
        let mut tab = FolderTab::new(1, PathBuf::from("D:/p"), PathBuf::from("D:/p"));
        let make_entry = |name: &str, ext: &str, size: u64, kind| MediaEntry {
            path: PathBuf::from(format!("D:/p/{name}")),
            name: name.to_string(),
            ext: ext.to_string(),
            kind,
            size,
            modified: None,
            image: None,
            video: None,
            read_error: None,
        };
        tab.entries.push(make_entry(
            "a.jpg",
            "jpg",
            1000,
            crate::model::MediaKind::Image,
        ));
        tab.entries.push(make_entry(
            "b.mp4",
            "mp4",
            5000,
            crate::model::MediaKind::Video,
        ));
        tab.entries.push(make_entry(
            "c.png",
            "png",
            2000,
            crate::model::MediaKind::Image,
        ));
        tab.filtered = vec![0, 1, 2];

        tab.select_all_filtered();
        let s1 = tab.batch_selection_summary();
        assert_eq!(s1.total_count, 3);
        assert_eq!(s1.total_bytes, 8000);
        assert_eq!(s1.writable_count, 2);
        assert_eq!(s1.image_count, 2);
        assert_eq!(s1.preview_indices, vec![0, 1, 2]);
        let rev1 = s1.revision;

        // 未变动选区直接命中同一 revision 缓存
        let s2 = tab.batch_selection_summary();
        assert_eq!(s2.revision, rev1);

        // 切换选区后立即失效并重新计算
        tab.toggle_multi_selection(Path::new("D:/p/b.mp4"));
        let s3 = tab.batch_selection_summary();
        assert_ne!(s3.revision, rev1);
        assert_eq!(s3.total_count, 2);
        assert_eq!(s3.total_bytes, 3000);
    }

    #[test]
    fn date_scope_filter_matches_year_and_month_images() {
        use chrono::NaiveDate;
        let dt_2024_jun = NaiveDate::from_ymd_opt(2024, 6, 15)
            .unwrap()
            .and_hms_opt(10, 30, 0)
            .unwrap();
        let dt_2025_jan = NaiveDate::from_ymd_opt(2025, 1, 2)
            .unwrap()
            .and_hms_opt(8, 0, 0)
            .unwrap();
        let img_2024 = MediaEntry {
            path: PathBuf::from("D:/p/a.jpg"),
            name: "a.jpg".to_string(),
            ext: "jpg".to_string(),
            kind: crate::model::MediaKind::Image,
            size: 100,
            modified: None,
            image: Some(crate::model::ImageInfo {
                taken_at: Some(dt_2024_jun),
                ..Default::default()
            }),
            video: None,
            read_error: None,
        };
        let img_2025 = MediaEntry {
            path: PathBuf::from("D:/p/b.jpg"),
            name: "b.jpg".to_string(),
            ext: "jpg".to_string(),
            kind: crate::model::MediaKind::Image,
            size: 100,
            modified: None,
            image: Some(crate::model::ImageInfo {
                taken_at: Some(dt_2025_jan),
                ..Default::default()
            }),
            video: None,
            read_error: None,
        };
        let vid_2024 = MediaEntry {
            path: PathBuf::from("D:/p/c.mp4"),
            name: "c.mp4".to_string(),
            ext: "mp4".to_string(),
            kind: crate::model::MediaKind::Video,
            size: 500,
            modified: None,
            image: None,
            video: None,
            read_error: None,
        };
        assert!(DateScopeFilter::Year(2024).matches(&img_2024));
        assert!(!DateScopeFilter::Year(2024).matches(&img_2025));
        assert!(!DateScopeFilter::Year(2024).matches(&vid_2024));
        assert!(DateScopeFilter::Month(6).matches(&img_2024));
        assert!(!DateScopeFilter::Month(6).matches(&img_2025));
        assert!(DateScopeFilter::Month(1).matches(&img_2025));
    }

    #[test]
    fn load_template_clears_stale_apply_flags() {
        let mut draft = BatchEditDraft {
            apply_artist: true,
            artist: "Old".to_string(),
            apply_software: true,
            software: "OldApp".to_string(),
            clear_gps: true,
            strip_all_privacy: true,
            apply_time_shift: true,
            shift_hours: 2,
            ..Default::default()
        };
        let src = EditFields {
            make: "NIKON".to_string(),
            ..Default::default()
        };
        let count = draft.load_template_from(&src);
        assert_eq!(count, 1);
        assert!(draft.apply_make && draft.make == "NIKON");
        assert!(!draft.apply_artist);
        assert!(!draft.apply_software);
        assert!(!draft.clear_gps);
        assert!(!draft.strip_all_privacy);
        assert!(!draft.apply_time_shift);
    }

    #[test]
    fn remove_paths_clears_filtered_and_remaps_duplicate_compare_by_path() {
        use crate::vision::{DuplicateGroup, DuplicateSensitivity};

        let make_entry = |name: &str| MediaEntry {
            path: PathBuf::from(format!("D:/p/{name}")),
            name: name.to_string(),
            ext: "jpg".to_string(),
            kind: crate::model::MediaKind::Image,
            size: 100,
            modified: None,
            image: None,
            video: None,
            read_error: None,
        };
        let make_item = |name: &str| crate::vision::DuplicateItem {
            path: PathBuf::from(format!("D:/p/{name}")),
            file_size: 100,
            width: 1000,
            height: 800,
            sharpness: 0.5,
            exposure: 0.5,
            contrast: 0.5,
            preference_score: 0.5,
            similarity: 100,
            exact_match: true,
        };

        let make_fp =
            |hash_byte: u8, phash: u64, dhash_h: u64, rgb: [u8; 3]| crate::vision::Fingerprint {
                size: 100,
                modified_ns: 0,
                content_hash: Some([hash_byte; 32]),
                features: crate::vision::VisualFeatures {
                    phash,
                    dhash_h,
                    dhash_v: dhash_h,
                    width: 1000,
                    height: 800,
                    aspect: 1.25,
                    color_grid: vec![rgb[0]; 48],
                    avg_rgb: rgb,
                    sharpness: 0.5,
                    brightness: 0.5,
                    contrast: 0.2,
                    clipped: 0.0,
                    highlight_clip: 0.0,
                    shadow_clip: 0.0,
                    quality: 0.6,
                },
            };
        let fingerprints = Arc::new(vec![
            (
                PathBuf::from("D:/p/a1.jpg"),
                make_fp(
                    1,
                    0x0000_0000_0000_0000,
                    0x0000_0000_0000_0000,
                    [10, 10, 10],
                ),
            ),
            (
                PathBuf::from("D:/p/a2.jpg"),
                make_fp(
                    1,
                    0x0000_0000_0000_0000,
                    0x0000_0000_0000_0000,
                    [10, 10, 10],
                ),
            ),
            (
                PathBuf::from("D:/p/b1.jpg"),
                make_fp(
                    2,
                    0xFFFF_FFFF_0000_0000,
                    0x0000_FFFF_FFFF_0000,
                    [200, 200, 200],
                ),
            ),
            (
                PathBuf::from("D:/p/b2.jpg"),
                make_fp(
                    2,
                    0xFFFF_FFFF_0000_0000,
                    0x0000_FFFF_FFFF_0000,
                    [200, 200, 200],
                ),
            ),
            (
                PathBuf::from("D:/p/b3.jpg"),
                make_fp(
                    2,
                    0xFFFF_FFFF_0000_0000,
                    0x0000_FFFF_FFFF_0000,
                    [200, 200, 200],
                ),
            ),
        ]);

        let mut tab = FolderTab::new(1, PathBuf::from("D:/p"), PathBuf::from("D:/p"));
        tab.entries = vec![
            make_entry("a1.jpg"),
            make_entry("a2.jpg"),
            make_entry("b1.jpg"),
            make_entry("b2.jpg"),
            make_entry("b3.jpg"),
        ];
        tab.filtered = vec![0, 1, 2, 3, 4];
        tab.vision_report = Some(VisionReport {
            groups: vec![
                DuplicateGroup {
                    kind: DuplicateKind::Exact,
                    items: vec![make_item("a1.jpg"), make_item("a2.jpg")],
                    paths: vec![PathBuf::from("D:/p/a1.jpg"), PathBuf::from("D:/p/a2.jpg")],
                    preferred: PathBuf::from("D:/p/a1.jpg"),
                    preferred_reason: String::new(),
                    similarity: 100,
                    min_similarity: 100,
                    reclaimable_bytes: 100,
                },
                DuplicateGroup {
                    kind: DuplicateKind::Exact,
                    items: vec![
                        make_item("b1.jpg"),
                        make_item("b2.jpg"),
                        make_item("b3.jpg"),
                    ],
                    paths: vec![
                        PathBuf::from("D:/p/b1.jpg"),
                        PathBuf::from("D:/p/b2.jpg"),
                        PathBuf::from("D:/p/b3.jpg"),
                    ],
                    preferred: PathBuf::from("D:/p/b1.jpg"),
                    preferred_reason: String::new(),
                    similarity: 100,
                    min_similarity: 100,
                    reclaimable_bytes: 200,
                },
            ],
            preferred: HashSet::new().into(),
            sensitivity: DuplicateSensitivity::Balanced,
            analyzed: 5,
            failed: 0,
            total: 5,
            reclaimable_bytes: 300,
            exact_group_count: 2,
            fingerprints,
        });
        tab.duplicate_compare = Some(DuplicateCompare {
            group_index: 1,
            base_index: 0,
            candidate_index: 2,
            zoom: 1.0,
            pan: eframe::egui::Vec2::ZERO,
            transition_seq: 1,
        });

        // 删除第一组一张（使第一组解散）以及第二组中间项 b2.jpg
        let removed: HashSet<PathBuf> =
            [PathBuf::from("D:/p/a1.jpg"), PathBuf::from("D:/p/b2.jpg")]
                .into_iter()
                .collect();
        tab.remove_paths(&removed);

        assert!(
            tab.filtered.is_empty(),
            "filtered must be cleared immediately"
        );
        let cmp = tab
            .duplicate_compare
            .as_ref()
            .expect("group B still has 2 surviving items");
        assert_eq!(cmp.group_index, 0);
        assert_eq!(cmp.base_index, 0);
        assert_eq!(cmp.candidate_index, 1);

        // 再删掉 b3.jpg 后，第二组仅剩 1 张，对比状态应退出
        let removed2: HashSet<PathBuf> = [PathBuf::from("D:/p/b3.jpg")].into_iter().collect();
        tab.remove_paths(&removed2);
        assert!(tab.duplicate_compare.is_none());
    }
}
