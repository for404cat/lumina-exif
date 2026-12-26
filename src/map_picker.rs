use std::collections::{HashMap, HashSet, VecDeque};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use eframe::egui::{
    self, Align, Align2, Color32, ColorImage, CornerRadius, FontId, Frame, Id, Key, Layout, Margin,
    Modifiers, Order, PointerButton, Pos2, Rect, RichText, Sense, Stroke, StrokeKind, TextEdit,
    TextureHandle, TextureOptions, Ui, Vec2,
};

use crate::i18n;
use crate::settings::ThemeMode;
use crate::widgets;

use std::sync::atomic::{AtomicU64, Ordering};

static TILE_TMP_SEQ: AtomicU64 = AtomicU64::new(1);

const TILE_SIZE: f64 = 256.0;
const MIN_ZOOM: f64 = 2.0;
const MAX_ZOOM: f64 = 18.0;
const MAX_TILE_TEXTURES: usize = 220;
const MAX_TILE_UPLOADS_PER_FRAME: usize = 8;
const MAX_QUEUE_LEN: usize = 48;
const USER_AGENT: &str =
    "LuminaEXIF/0.2 (local EXIF workbench; +https://github.com/for404cat/lumina-exif)";

/// 地图视觉样式：100% 免费免 Key 公共瓦片源，深色默认「黑金道路」（致敬 Cellular-Z GOLDEN），浅色默认「晨露」。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum MapStyle {
    GoldenDark,
    ArcGisDark,
    ArcGisLight,
    OsmStandard,
    ArcGisImagery,
}

impl MapStyle {
    pub fn default_for(theme: ThemeMode) -> Self {
        match theme {
            ThemeMode::Dark => Self::GoldenDark,
            ThemeMode::Light => Self::ArcGisLight,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::GoldenDark => i18n::tr("黑金", "Noir Gold"),
            Self::ArcGisDark => i18n::tr("夜露", "Dark"),
            Self::ArcGisLight => i18n::tr("晨露", "Light"),
            Self::OsmStandard => i18n::tr("详图", "OSM"),
            Self::ArcGisImagery => i18n::tr("卫星", "Satellite"),
        }
    }

    pub fn tooltip(self) -> &'static str {
        match self {
            Self::GoldenDark => i18n::tr(
                "深碳夜蓝 + 暖金主干道（Cellular-Z 黑金道路风，基于 OpenStreetMap）",
                "Deep charcoal navy with warm amber roads (OpenStreetMap)",
            ),
            Self::ArcGisDark => i18n::tr(
                "Esri ArcGIS 极简暗灰底图（零杂讯建筑与道路）",
                "Esri ArcGIS minimal dark gray canvas",
            ),
            Self::ArcGisLight => i18n::tr(
                "Esri ArcGIS 极简浅灰底图（适配浅色晨露模式）",
                "Esri ArcGIS minimal light gray canvas",
            ),
            Self::OsmStandard => i18n::tr(
                "OpenStreetMap 原色详图（含完整中文路名与地标）",
                "Standard OpenStreetMap street map",
            ),
            Self::ArcGisImagery => i18n::tr(
                "Esri World Imagery 高清卫星航拍图",
                "Esri World Imagery satellite view",
            ),
        }
    }

    /// 磁盘缓存子目录：GoldenDark 与 OsmStandard 共用 OSM 原始瓦片，切换零重复下载。
    fn raw_cache_bucket(self) -> &'static str {
        match self {
            Self::GoldenDark | Self::OsmStandard => "osm_standard",
            Self::ArcGisDark => "arcgis_dark_gray",
            Self::ArcGisLight => "arcgis_light_gray",
            Self::ArcGisImagery => "arcgis_imagery",
        }
    }

    fn tile_url(self, z: u8, x: u32, y: u32) -> String {
        match self {
            Self::GoldenDark | Self::OsmStandard => {
                format!("https://tile.openstreetmap.org/{z}/{x}/{y}.png")
            }
            // 注意：ArcGIS MapServer 瓦片路径顺序为 /{z}/{y}/{x}
            Self::ArcGisDark => format!(
                "https://services.arcgisonline.com/arcgis/rest/services/Canvas/World_Dark_Gray_Base/MapServer/tile/{z}/{y}/{x}"
            ),
            Self::ArcGisLight => format!(
                "https://services.arcgisonline.com/arcgis/rest/services/Canvas/World_Light_Gray_Base/MapServer/tile/{z}/{y}/{x}"
            ),
            Self::ArcGisImagery => format!(
                "https://services.arcgisonline.com/arcgis/rest/services/World_Imagery/MapServer/tile/{z}/{y}/{x}"
            ),
        }
    }

    fn bg_fill(self) -> Color32 {
        match self {
            Self::GoldenDark => Color32::from_rgb(20, 28, 42),
            Self::ArcGisDark => Color32::from_rgb(28, 30, 34),
            Self::ArcGisLight => Color32::from_rgb(235, 239, 245),
            Self::OsmStandard => Color32::from_rgb(228, 235, 238),
            Self::ArcGisImagery => Color32::from_rgb(16, 22, 32),
        }
    }

    fn grid_color(self) -> Color32 {
        match self {
            Self::GoldenDark => Color32::from_rgba_unmultiplied(158, 125, 96, 28),
            Self::ArcGisDark | Self::ArcGisImagery => {
                Color32::from_rgba_unmultiplied(120, 145, 185, 24)
            }
            Self::ArcGisLight | Self::OsmStandard => {
                Color32::from_rgba_unmultiplied(110, 128, 156, 32)
            }
        }
    }

    pub const ALL: [Self; 5] = [
        Self::GoldenDark,
        Self::ArcGisDark,
        Self::ArcGisLight,
        Self::OsmStandard,
        Self::ArcGisImagery,
    ];
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct TileKey {
    style: MapStyle,
    z: u8,
    x: u32,
    y: u32,
}

struct TileResult {
    key: TileKey,
    image: Result<ColorImage, String>,
}

#[derive(Clone, Debug)]
pub struct GeoHit {
    pub display_name: String,
    pub lat: f64,
    pub lon: f64,
}

/// 地图视口与选点状态（同时服务于内嵌预览与全屏地图选点）。
#[derive(Clone, Debug)]
pub struct MapViewState {
    pub center_lat: f64,
    pub center_lon: f64,
    pub zoom: f64,
    pub marker: Option<(f64, f64)>,
    pub style: MapStyle,
    pub style_user_chosen: bool,
    pub search_query: String,
    pub search_hits: Vec<GeoHit>,
    pub search_busy: bool,
    pub search_error: Option<String>,
    pub last_synced_marker: Option<(f64, f64)>,
    pub wheel_armed: bool,
    pub hover_entered_at: Option<f64>,
}

impl Default for MapViewState {
    fn default() -> Self {
        Self {
            // 默认落在东亚核心城市视角，用户选点或已有 GPS 会自动居中
            center_lat: 31.2304,
            center_lon: 121.4737,
            zoom: 11.0,
            marker: None,
            style: MapStyle::GoldenDark,
            style_user_chosen: false,
            search_query: String::new(),
            search_hits: Vec::new(),
            search_busy: false,
            search_error: None,
            last_synced_marker: None,
            wheel_armed: false,
            hover_entered_at: None,
        }
    }
}

impl MapViewState {
    pub fn sync_external_coord(&mut self, coord: Option<(f64, f64)>, theme: ThemeMode) {
        if !self.style_user_chosen {
            self.style = MapStyle::default_for(theme);
        }
        if coord != self.last_synced_marker {
            self.last_synced_marker = coord;
            self.marker = coord;
            if let Some((lat, lon)) = coord {
                self.center_lat = lat.clamp(-85.0, 85.0);
                self.center_lon = normalize_lon(lon);
                if self.zoom < 11.0 {
                    self.zoom = 13.0;
                }
            }
        }
    }

    pub fn jump_to(&mut self, lat: f64, lon: f64, zoom: Option<f64>) {
        let lat = lat.clamp(-85.0, 85.0);
        let lon = normalize_lon(lon);
        self.center_lat = lat;
        self.center_lon = lon;
        self.marker = Some((lat, lon));
        self.last_synced_marker = Some((lat, lon));
        if let Some(z) = zoom {
            self.zoom = z.clamp(MIN_ZOOM, MAX_ZOOM);
        }
    }

    pub fn sync_theme(&mut self, theme: ThemeMode) {
        if !self.style_user_chosen {
            self.style = MapStyle::default_for(theme);
        }
    }

    /// 按一组经纬度自动居中并计算合适的 Web Mercator 缩放等级，使所有足迹带舒适呼吸边距完整落入画布内。
    pub fn fit_points(&mut self, points: &[(f64, f64)], viewport_w: f32, viewport_h: f32) {
        if points.is_empty() {
            return;
        }
        if points.len() == 1 {
            let (lat, lon) = points[0];
            self.center_lat = lat.clamp(-85.0, 85.0);
            self.center_lon = normalize_lon(lon);
            self.zoom = 11.0;
            return;
        }
        // 在 zoom=0 基准世界坐标 [0, TILE_SIZE] 下求包围盒；经度对比常规跨度与跨 ±180° 跨度取更窄者
        let (mut min_x, mut max_x) = (f64::MAX, f64::MIN);
        let (mut min_xw, mut max_xw) = (f64::MAX, f64::MIN);
        let (mut min_y, mut max_y) = (f64::MAX, f64::MIN);
        for &(lat, lon) in points {
            if !lat.is_finite() || !lon.is_finite() {
                continue;
            }
            let (wx, wy) = lat_lon_to_world(lat, lon, 0.0);
            min_x = min_x.min(wx);
            max_x = max_x.max(wx);
            let shifted_x = if wx < TILE_SIZE * 0.5 {
                wx + TILE_SIZE
            } else {
                wx
            };
            min_xw = min_xw.min(shifted_x);
            max_xw = max_xw.max(shifted_x);
            min_y = min_y.min(wy);
            max_y = max_y.max(wy);
        }
        if min_y > max_y {
            return;
        }
        let normal_span = max_x - min_x;
        let wrapped_span = max_xw - min_xw;
        let (cx, span_x) = if wrapped_span < normal_span {
            let mut c = (min_xw + max_xw) * 0.5;
            if c >= TILE_SIZE {
                c -= TILE_SIZE;
            }
            (c, wrapped_span.max(1e-6))
        } else {
            ((min_x + max_x) * 0.5, normal_span.max(1e-6))
        };
        let cy = (min_y + max_y) * 0.5;
        let (clat, clon) = world_to_lat_lon(cx, cy, 0.0);
        self.center_lat = clat;
        self.center_lon = clon;

        let span_y = (max_y - min_y).max(1e-6);
        // 上下留出 HUD 工具条与气泡的呼吸空间
        let usable_w = (viewport_w as f64 * 0.68).max(120.0);
        let usable_h = (viewport_h as f64 * 0.56).max(90.0);
        let zx = (usable_w / span_x).log2();
        let zy = (usable_h / span_y).log2();
        self.zoom = zx.min(zy).clamp(MIN_ZOOM, 12.5);
    }
}

/// 全屏地图选点弹窗的目标回填位置。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MapPickerTarget {
    SingleEdit { tab_id: u64 },
    BatchEdit { tab_id: u64 },
}

pub struct MapPickerModal {
    pub target: MapPickerTarget,
    pub state: MapViewState,
    pub opened_at_seq: u64,
}

struct GeoResult {
    seq: u64,
    hits: Result<Vec<GeoHit>, String>,
}

/// 异步在线开源地图瓦片 + Nominatim 地理编码服务。
pub struct MapService {
    cache_root: Arc<Mutex<PathBuf>>,
    queue: Arc<(Mutex<VecDeque<TileKey>>, Condvar)>,
    tile_rx: Receiver<TileResult>,
    textures: HashMap<TileKey, TextureHandle>,
    lru: VecDeque<TileKey>,
    pending: HashSet<TileKey>,
    failed: HashMap<TileKey, Instant>,
    ready: VecDeque<(TileKey, ColorImage)>,
    ready_keys: HashSet<TileKey>,
    pub last_network_error: Option<String>,
    geocode_tx: Sender<GeoResult>,
    geocode_rx: Receiver<GeoResult>,
    search_seq: u64,
    search_last_at: Option<Instant>,
}

impl MapService {
    pub fn new(cache_root: PathBuf) -> Self {
        let cache_root = Arc::new(Mutex::new(cache_root));
        let queue: Arc<(Mutex<VecDeque<TileKey>>, Condvar)> =
            Arc::new((Mutex::new(VecDeque::new()), Condvar::new()));
        let (tile_tx, tile_rx) = mpsc::channel();
        let (geocode_tx, geocode_rx) = mpsc::channel();

        for idx in 0..4 {
            let q = queue.clone();
            let tx = tile_tx.clone();
            let root = cache_root.clone();
            let _ = std::thread::Builder::new()
                .name(format!("exif-map-tile-{idx}"))
                .spawn(move || tile_worker_loop(q, root, tx));
        }

        Self {
            cache_root,
            queue,
            tile_rx,
            textures: HashMap::new(),
            lru: VecDeque::new(),
            pending: HashSet::new(),
            failed: HashMap::new(),
            ready: VecDeque::new(),
            ready_keys: HashSet::new(),
            last_network_error: None,
            geocode_tx,
            geocode_rx,
            search_seq: 0,
            search_last_at: None,
        }
    }

    pub fn set_cache_root(&mut self, cache_root: PathBuf) {
        if let Ok(mut guard) = self.cache_root.lock() {
            *guard = cache_root;
        }
    }

    pub fn clear_cache(&mut self) {
        self.textures.clear();
        self.lru.clear();
        self.pending.clear();
        self.failed.clear();
        self.ready.clear();
        self.ready_keys.clear();
        if let Ok(root) = self.cache_root.lock() {
            let _ = fs::remove_dir_all(root.join("map_tiles"));
        }
    }

    pub fn cancel_search(&mut self) {
        self.search_seq = self.search_seq.wrapping_add(1);
    }

    pub fn has_inflight(&self) -> bool {
        !self.pending.is_empty() || !self.ready.is_empty()
    }

    pub fn poll(&mut self, ctx: &egui::Context) -> Option<Result<Vec<GeoHit>, String>> {
        while let Ok(msg) = self.tile_rx.try_recv() {
            self.pending.remove(&msg.key);
            match msg.image {
                Ok(img) => {
                    self.failed.remove(&msg.key);
                    self.last_network_error = None;
                    if self.ready_keys.insert(msg.key) {
                        self.ready.push_back((msg.key, img));
                    }
                }
                Err(err) => {
                    if self.failed.len() >= 2048 {
                        self.failed
                            .retain(|_, at| at.elapsed() < Duration::from_secs(25));
                        if self.failed.len() >= 2048 {
                            self.failed.clear();
                        }
                    }
                    self.failed.insert(msg.key, Instant::now());
                    self.last_network_error = Some(err);
                }
            }
        }

        let mut uploaded = 0;
        while uploaded < MAX_TILE_UPLOADS_PER_FRAME
            && let Some((key, img)) = self.ready.pop_front()
        {
            self.ready_keys.remove(&key);
            let name = format!("map-{:?}-{}-{}-{}", key.style, key.z, key.x, key.y);
            let handle = ctx.load_texture(name, img, TextureOptions::LINEAR);
            self.textures.insert(key, handle);
            self.touch_lru(key);
            uploaded += 1;
        }
        if uploaded > 0 || !self.ready.is_empty() {
            ctx.request_repaint();
        }

        let mut geo_out = None;
        while let Ok(res) = self.geocode_rx.try_recv() {
            if res.seq == self.search_seq {
                geo_out = Some(res.hits);
            }
        }
        if geo_out.is_some() {
            ctx.request_repaint();
        }
        geo_out
    }

    pub fn start_search(&mut self, query: String) {
        if let Some(last) = self.search_last_at
            && last.elapsed() < Duration::from_millis(1000)
        {
            return;
        }
        self.search_last_at = Some(Instant::now());
        self.search_seq = self.search_seq.wrapping_add(1);
        let seq = self.search_seq;
        let tx = self.geocode_tx.clone();
        let _ = std::thread::Builder::new()
            .name("exif-map-geocode".to_string())
            .spawn(move || {
                let hits = geocode_nominatim(&query);
                let _ = tx.send(GeoResult { seq, hits });
            });
    }

    fn request_tile(&mut self, key: TileKey) {
        if self.textures.contains_key(&key)
            || self.pending.contains(&key)
            || self.ready_keys.contains(&key)
        {
            return;
        }
        if let Some(failed_at) = self.failed.get(&key)
            && failed_at.elapsed() < Duration::from_secs(25)
        {
            return;
        }
        self.pending.insert(key);
        let (lock, cvar) = &*self.queue;
        if let Ok(mut q) = lock.lock() {
            if q.len() >= MAX_QUEUE_LEN
                && let Some(dropped) = q.pop_front()
            {
                self.pending.remove(&dropped);
            }
            q.push_back(key);
            cvar.notify_one();
        }
    }

    fn get_texture(&mut self, key: TileKey) -> Option<&TextureHandle> {
        if self.textures.contains_key(&key) {
            self.touch_lru(key);
            return self.textures.get(&key);
        }
        self.request_tile(key);
        None
    }

    fn touch_lru(&mut self, key: TileKey) {
        self.lru.retain(|k| *k != key);
        self.lru.push_back(key);
        while self.lru.len() > MAX_TILE_TEXTURES {
            if let Some(oldest) = self.lru.pop_front() {
                self.textures.remove(&oldest);
            }
        }
    }
}

fn tile_worker_loop(
    queue: Arc<(Mutex<VecDeque<TileKey>>, Condvar)>,
    cache_root: Arc<Mutex<PathBuf>>,
    tx: Sender<TileResult>,
) {
    loop {
        let key = {
            let (lock, cvar) = &*queue;
            let Ok(mut guard) = lock.lock() else {
                return;
            };
            while guard.is_empty() {
                match cvar.wait(guard) {
                    Ok(g) => guard = g,
                    Err(_) => return,
                }
            }
            // LIFO：优先加载最新视口中的瓦片，拖拽缩放不积压过期请求
            guard.pop_back()
        };
        let Some(key) = key else {
            continue;
        };
        let root = cache_root
            .lock()
            .map(|g| g.clone())
            .unwrap_or_else(|_| std::env::temp_dir());
        let image = fetch_and_decode_tile(&root, key);
        if tx.send(TileResult { key, image }).is_err() {
            return;
        }
    }
}

fn parse_https_url(url: &str) -> Result<(bool, String, u16, String), String> {
    let (https, rest) = if let Some(r) = url.strip_prefix("https://") {
        (true, r)
    } else if let Some(r) = url.strip_prefix("http://") {
        (false, r)
    } else {
        return Err("仅支持 HTTP/HTTPS 瓦片地址".to_string());
    };
    let (authority, path) = match rest.find('/') {
        Some(idx) => (&rest[..idx], &rest[idx..]),
        None => (rest, "/"),
    };
    let (host, port) = match authority.rsplit_once(':') {
        Some((h, p)) if p.chars().all(|c| c.is_ascii_digit()) => {
            let port = p.parse::<u16>().map_err(|_| "端口无效".to_string())?;
            (h.to_string(), port)
        }
        _ => (authority.to_string(), if https { 443 } else { 80 }),
    };
    Ok((https, host, port, path.to_string()))
}

#[cfg(target_os = "windows")]
fn http_get_bytes(url: &str) -> Result<Vec<u8>, String> {
    use std::ffi::c_void;
    use windows::Win32::Networking::WinHttp::{
        WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, WINHTTP_FLAG_SECURE, WINHTTP_QUERY_FLAG_NUMBER,
        WINHTTP_QUERY_STATUS_CODE, WinHttpCloseHandle, WinHttpConnect, WinHttpOpen,
        WinHttpOpenRequest, WinHttpQueryDataAvailable, WinHttpQueryHeaders, WinHttpReadData,
        WinHttpReceiveResponse, WinHttpSendRequest, WinHttpSetTimeouts,
    };
    use windows::core::{PCWSTR, w};

    struct WinHttpHandle(*mut c_void);
    impl Drop for WinHttpHandle {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe {
                    let _ = WinHttpCloseHandle(self.0);
                }
            }
        }
    }

    fn to_wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    let (https, host, port, path) = parse_https_url(url)?;
    let ua = to_wide(USER_AGENT);
    let host_w = to_wide(&host);
    let path_w = to_wide(&path);

    unsafe {
        let session = WinHttpOpen(
            PCWSTR(ua.as_ptr()),
            WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
            PCWSTR::null(),
            PCWSTR::null(),
            0,
        );
        if session.is_null() {
            return Err("WinHTTP 会话初始化失败".to_string());
        }
        let _session_guard = WinHttpHandle(session);
        let _ = WinHttpSetTimeouts(session, 5000, 6000, 6000, 9000);

        let connect = WinHttpConnect(session, PCWSTR(host_w.as_ptr()), port, 0);
        if connect.is_null() {
            return Err(format!("无法连接 {host}"));
        }
        let _connect_guard = WinHttpHandle(connect);

        let flags = if https {
            WINHTTP_FLAG_SECURE
        } else {
            Default::default()
        };
        let request = WinHttpOpenRequest(
            connect,
            w!("GET"),
            PCWSTR(path_w.as_ptr()),
            PCWSTR::null(),
            PCWSTR::null(),
            std::ptr::null(),
            flags,
        );
        if request.is_null() {
            return Err("创建 HTTP 请求失败".to_string());
        }
        let _req_guard = WinHttpHandle(request);

        WinHttpSendRequest(request, None, None, 0, 0, 0)
            .map_err(|e| format!("网络请求失败：{e}"))?;
        WinHttpReceiveResponse(request, std::ptr::null_mut())
            .map_err(|e| format!("等待服务器响应失败：{e}"))?;

        let mut status: u32 = 0;
        let mut status_len = std::mem::size_of::<u32>() as u32;
        WinHttpQueryHeaders(
            request,
            WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
            PCWSTR::null(),
            Some((&mut status as *mut u32).cast()),
            &mut status_len,
            std::ptr::null_mut(),
        )
        .map_err(|e| format!("读取 HTTP 状态码失败：{e}"))?;
        if !(200..300).contains(&status) {
            return Err(format!("服务器返回 HTTP {status}"));
        }

        let mut out = Vec::new();
        loop {
            let mut avail: u32 = 0;
            WinHttpQueryDataAvailable(request, &mut avail)
                .map_err(|e| format!("读取响应长度失败：{e}"))?;
            if avail == 0 {
                break;
            }
            if out.len() + avail as usize > 4 * 1024 * 1024 {
                return Err("响应体积超出上限".to_string());
            }
            let start = out.len();
            out.resize(start + avail as usize, 0);
            let mut read: u32 = 0;
            WinHttpReadData(request, out[start..].as_mut_ptr().cast(), avail, &mut read)
                .map_err(|e| format!("读取响应数据失败：{e}"))?;
            out.truncate(start + read as usize);
            if read == 0 {
                break;
            }
        }
        Ok(out)
    }
}

#[cfg(not(target_os = "windows"))]
fn http_get_bytes(url: &str) -> Result<Vec<u8>, String> {
    let _ = parse_https_url(url)?;
    let output = std::process::Command::new("curl")
        .args([
            "-fsSL",
            "--max-time",
            "9",
            "--max-redirs",
            "3",
            "--max-filesize",
            "4194304",
            "-A",
            USER_AGENT,
            url,
        ])
        .output()
        .map_err(|e| format!("调用 curl 失败：{e}"))?;
    if !output.status.success() {
        return Err(format!(
            "网络请求失败（HTTP 状态异常）：{}",
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    Ok(output.stdout)
}

fn fetch_and_decode_tile(cache_root: &Path, key: TileKey) -> Result<ColorImage, String> {
    let disk_path = cache_root
        .join("map_tiles")
        .join(key.style.raw_cache_bucket())
        .join(key.z.to_string())
        .join(key.x.to_string())
        .join(format!("{}.png", key.y));

    let bytes = if let Ok(cached) = fs::read(&disk_path)
        && !cached.is_empty()
    {
        cached
    } else {
        let url = key.style.tile_url(key.z, key.x, key.y);
        let data = http_get_bytes(&url)?;
        if let Some(parent) = disk_path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        let seq = TILE_TMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let tmp = disk_path.with_extension(format!("png.tmp-{}-{seq}", std::process::id()));
        if fs::write(&tmp, &data).is_ok() {
            if fs::rename(&tmp, &disk_path).is_err() {
                let _ = fs::remove_file(&tmp);
            }
        } else {
            let _ = fs::remove_file(&tmp);
        }
        data
    };

    let decoded = image::load_from_memory(&bytes)
        .map_err(|e| format!("瓦片解码失败：{e}"))?
        .to_rgba8();
    let (w, h) = decoded.dimensions();
    let mut pixels = decoded.into_raw();
    if key.style == MapStyle::GoldenDark {
        apply_golden_dark_lut(&mut pixels);
    }
    Ok(ColorImage::from_rgba_unmultiplied(
        [w as usize, h as usize],
        &pixels,
    ))
}

/// 基于 OpenStreetMap 原色瓦片实时平滑着色的 Cellular-Z「GOLDEN」黑金道路风格：
/// 深海夜蓝水系 (#162237) × 深碳灰陆地 (#252A33) × 暖金棕主干道 (#9E7D60 → #DFAA6B) × 暖米金路名。
fn apply_golden_dark_lut(rgba: &mut [u8]) {
    for px in rgba.chunks_exact_mut(4) {
        let rf = px[0] as f32 / 255.0;
        let gf = px[1] as f32 / 255.0;
        let bf = px[2] as f32 / 255.0;
        let luma = 0.299 * rf + 0.587 * gf + 0.114 * bf;
        let mx = rf.max(gf).max(bf);
        let mn = rf.min(gf).min(bf);
        let sat = (mx - mn) / mx.max(1e-5);

        // 基础暗化陆地与建筑块
        let inv = 1.0 - luma;
        let land_t = smoothstep(0.0, 0.45, inv);
        let mut nr = lerp(0.145, 0.235, land_t);
        let mut ng = lerp(0.160, 0.240, land_t);
        let mut nb = lerp(0.195, 0.255, land_t);

        // 柔和白色次干道
        let w_road = smoothstep(0.93, 0.99, luma) * (1.0 - smoothstep(0.03, 0.10, sat));
        nr = lerp(nr, 0.36, w_road);
        ng = lerp(ng, 0.31, w_road);
        nb = lerp(nb, 0.25, w_road);

        // 水系（蓝色高于红色且中等以上亮度）→ 深海夜蓝
        let w_water = smoothstep(0.05, 0.14, bf - rf) * smoothstep(0.45, 0.72, luma);
        nr = lerp(nr, 0.088, w_water);
        ng = lerp(ng, 0.135, w_water);
        nb = lerp(nb, 0.215, w_water);

        // 绿地/公园 → 克制深冷灰绿
        let w_green =
            smoothstep(0.025, 0.09, gf - rf) * smoothstep(0.02, 0.08, gf - bf) * (1.0 - w_water);
        nr = lerp(nr, 0.132, w_green);
        ng = lerp(ng, 0.168, w_green);
        nb = lerp(nb, 0.175, w_green);

        // 橙黄/红主干道与高速 → 暖金棕 ~ 琥珀金
        let warm_excess = rf - bf;
        let w_highway = smoothstep(0.08, 0.24, warm_excess)
            * smoothstep(0.42, 0.72, luma)
            * smoothstep(0.12, 0.30, sat);
        let hi_t = smoothstep(0.16, 0.45, warm_excess);
        nr = lerp(nr, lerp(0.58, 0.86, hi_t), w_highway);
        ng = lerp(ng, lerp(0.46, 0.66, hi_t), w_highway);
        nb = lerp(nb, lerp(0.34, 0.42, hi_t), w_highway);

        // 深色文字标注 → 清晰柔暖米金（平滑抗锯齿）
        let w_ink = smoothstep(0.46, 0.14, luma) * (1.0 - w_water * 0.45);
        nr = lerp(nr, 0.88, w_ink);
        ng = lerp(ng, 0.74, w_ink);
        nb = lerp(nb, 0.54, w_ink);

        px[0] = (nr.clamp(0.0, 1.0) * 255.0).round() as u8;
        px[1] = (ng.clamp(0.0, 1.0) * 255.0).round() as u8;
        px[2] = (nb.clamp(0.0, 1.0) * 255.0).round() as u8;
    }
}

#[inline]
fn smoothstep(edge0: f32, edge1: f32, x: f32) -> f32 {
    let t = ((x - edge0) / (edge1 - edge0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

#[inline]
fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

fn geocode_nominatim(query: &str) -> Result<Vec<GeoHit>, String> {
    let encoded = percent_encode(query.trim());
    let url = format!(
        "https://nominatim.openstreetmap.org/search?format=json&limit=6&accept-language=zh-CN,en&q={encoded}"
    );
    let data = http_get_bytes(&url)?;
    let body = String::from_utf8(data).map_err(|e| format!("搜索响应编码异常：{e}"))?;
    let raw: Vec<serde_json::Value> =
        serde_json::from_str(&body).map_err(|e| format!("搜索结果解析失败：{e}"))?;
    let mut hits = Vec::new();
    for item in raw {
        let Some(name) = item.get("display_name").and_then(|v| v.as_str()) else {
            continue;
        };
        let lat = item
            .get("lat")
            .and_then(|v| v.as_str())
            .and_then(|s| s.parse::<f64>().ok());
        let lon = item
            .get("lon")
            .and_then(|v| v.as_str())
            .and_then(|s| s.parse::<f64>().ok());
        if let (Some(lat), Some(lon)) = (lat, lon) {
            hits.push(GeoHit {
                display_name: name.to_string(),
                lat,
                lon,
            });
        }
    }
    Ok(hits)
}

fn percent_encode(input: &str) -> String {
    let mut out = String::with_capacity(input.len() * 2);
    for b in input.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else if b == b' ' {
            out.push_str("%20");
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// 解析直接输入的「纬度, 经度」坐标字符串。
pub fn parse_direct_lat_lon(input: &str) -> Option<(f64, f64)> {
    let cleaned = input.trim().replace(['，', ';'], ",");
    let parts: Vec<&str> = if cleaned.contains(',') {
        cleaned.split(',').collect()
    } else {
        cleaned.split_whitespace().collect()
    };
    if parts.len() != 2 {
        return None;
    }
    let lat: f64 = parts[0].trim().parse().ok()?;
    let lon: f64 = parts[1].trim().parse().ok()?;
    if (-90.0..=90.0).contains(&lat) && (-180.0..=180.0).contains(&lon) {
        Some((lat, lon))
    } else {
        None
    }
}

pub fn normalize_lon(lon: f64) -> f64 {
    let mut v = (lon + 180.0).rem_euclid(360.0) - 180.0;
    if v == -180.0 && lon > 0.0 {
        v = 180.0;
    }
    v
}

/// Web Mercator (EPSG:3857) 经纬度 → 世界像素坐标。
pub fn lat_lon_to_world(lat: f64, lon: f64, zoom: f64) -> (f64, f64) {
    let scale = TILE_SIZE * 2.0_f64.powf(zoom);
    let x = ((normalize_lon(lon) + 180.0) / 360.0) * scale;
    let lat_rad = lat.clamp(-85.05112878, 85.05112878).to_radians();
    let y = (1.0 - (lat_rad.tan() + 1.0 / lat_rad.cos()).ln() / std::f64::consts::PI) * 0.5 * scale;
    (x, y)
}

/// Web Mercator (EPSG:3857) 世界像素坐标 → 经纬度。
pub fn world_to_lat_lon(wx: f64, wy: f64, zoom: f64) -> (f64, f64) {
    let scale = TILE_SIZE * 2.0_f64.powf(zoom);
    let lon = normalize_lon((wx / scale) * 360.0 - 180.0);
    let n = std::f64::consts::PI - 2.0 * std::f64::consts::PI * (wy / scale).clamp(0.0, 1.0);
    let lat = n
        .sinh()
        .atan()
        .to_degrees()
        .clamp(-85.05112878, 85.05112878);
    (lat, lon)
}

pub struct MapCanvasOutcome {
    pub picked: Option<(f64, f64)>,
    pub open_fullscreen: bool,
}

/// 防硬控滚轮守卫：内嵌地图默认放行外层页面滚动；点击/拖拽地图或静止停留 1.5s 后才解锁滚轮缩放，移出自动释放。
fn update_map_wheel_guard(
    ctx: &egui::Context,
    rect: Rect,
    response: &egui::Response,
    state: &mut MapViewState,
) -> bool {
    const EMBEDDED_WHEEL_DWELL_SECS: f64 = 1.5;
    let pointer_in_map = ctx
        .input(|i| i.pointer.hover_pos())
        .is_some_and(|pos| rect.contains(pos));
    let now = ctx.input(|i| i.time);
    if !pointer_in_map {
        state.wheel_armed = false;
        state.hover_entered_at = None;
    } else if response.clicked()
        || response.dragged_by(PointerButton::Primary)
        || ctx.input(|i| i.pointer.primary_pressed())
    {
        state.wheel_armed = true;
    } else if !state.wheel_armed {
        let scrolling_now = ctx.input(|i| {
            i.raw
                .events
                .iter()
                .any(|e| matches!(e, egui::Event::MouseWheel { .. }))
        });
        if scrolling_now {
            // 路过滚动时重置停留计时，防止滚过地图时突然锁死
            state.hover_entered_at = Some(now);
        } else {
            let entered = *state.hover_entered_at.get_or_insert(now);
            if now - entered >= EMBEDDED_WHEEL_DWELL_SECS {
                state.wheel_armed = true;
            } else {
                ctx.request_repaint_after(Duration::from_millis(120));
            }
        }
    }
    state.wheel_armed
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum MapCanvasMode {
    InlineEdit,
    ModalPicker,
    ReadOnlyInline,
}

/// 渲染交互式开源地图画布（可用于表单内嵌预览，也可用于全屏选点弹窗）。
pub fn render_map_canvas(
    ui: &mut Ui,
    service: &mut MapService,
    state: &mut MapViewState,
    height: f32,
    show_expand_btn: bool,
) -> MapCanvasOutcome {
    let mode = if show_expand_btn {
        MapCanvasMode::InlineEdit
    } else {
        MapCanvasMode::ModalPicker
    };
    render_map_canvas_inner(ui, service, state, height, mode)
}

/// 渲染只读内嵌位置预览地图（不可落点修改坐标，保留 1.5s 停留 / 点击解锁滚轮守卫、拖拽与样式切换）。
pub fn render_readonly_map(
    ui: &mut Ui,
    service: &mut MapService,
    state: &mut MapViewState,
    height: f32,
) {
    let _ = render_map_canvas_inner(ui, service, state, height, MapCanvasMode::ReadOnlyInline);
}

fn render_map_canvas_inner(
    ui: &mut Ui,
    service: &mut MapService,
    state: &mut MapViewState,
    height: f32,
    mode: MapCanvasMode,
) -> MapCanvasOutcome {
    let show_expand_btn = mode == MapCanvasMode::InlineEdit;
    let guard_wheel = matches!(
        mode,
        MapCanvasMode::InlineEdit | MapCanvasMode::ReadOnlyInline
    );
    let allow_pick = mode != MapCanvasMode::ReadOnlyInline;

    let p = widgets::palette(ui);
    let width = ui.available_width().max(200.0);
    let (rect, response) =
        ui.allocate_exact_size(Vec2::new(width, height), Sense::click_and_drag());

    let mut picked = None;
    let mut open_fullscreen = false;
    let mut zoom_delta_btn: f64 = 0.0;
    let mut recenter_marker = false;

    // 1. 内嵌地图启用 1.5s 停留 / 点击解锁守卫；全屏大地图弹窗立即可缩放
    let wheel_armed = if guard_wheel {
        update_map_wheel_guard(ui.ctx(), rect, &response, state)
    } else {
        true
    };
    if response.hovered() && wheel_armed {
        let scroll_y = ui.ctx().input_mut(|i| {
            let y = i.smooth_scroll_delta.y;
            if i.smooth_scroll_delta != Vec2::ZERO {
                i.smooth_scroll_delta = Vec2::ZERO;
            }
            y
        });
        if scroll_y.abs() > 0.2 {
            let old_zoom = state.zoom;
            let new_zoom = (old_zoom + (scroll_y as f64) * 0.0065).clamp(MIN_ZOOM, MAX_ZOOM);
            if (new_zoom - old_zoom).abs() > 1e-4 {
                if let Some(pointer) = response.hover_pos() {
                    let (cx, cy) = lat_lon_to_world(state.center_lat, state.center_lon, old_zoom);
                    let dx = (pointer.x - rect.center().x) as f64;
                    let dy = (pointer.y - rect.center().y) as f64;
                    let (plat, plon) = world_to_lat_lon(cx + dx, cy + dy, old_zoom);
                    let (nx, ny) = lat_lon_to_world(plat, plon, new_zoom);
                    let (nlat, nlon) = world_to_lat_lon(nx - dx, ny - dy, new_zoom);
                    state.center_lat = nlat;
                    state.center_lon = nlon;
                }
                state.zoom = new_zoom;
            }
        }
    }

    // 2. 左键拖拽平移地图
    if response.dragged_by(PointerButton::Primary) {
        let delta = response.drag_delta();
        if delta.length_sq() > 0.0 {
            let (cx, cy) = lat_lon_to_world(state.center_lat, state.center_lon, state.zoom);
            let (nlat, nlon) =
                world_to_lat_lon(cx - delta.x as f64, cy - delta.y as f64, state.zoom);
            state.center_lat = nlat;
            state.center_lon = nlon;
        }
        ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
    } else if response.hovered() {
        ui.ctx().set_cursor_icon(if allow_pick {
            egui::CursorIcon::Crosshair
        } else {
            egui::CursorIcon::Grab
        });
    }

    // 3. 底图背景 + 暗格网 + 开源瓦片绘制
    let painter = ui.painter().with_clip_rect(rect);
    painter.rect_filled(rect, CornerRadius::same(10), state.style.bg_fill());

    // 细腻参考格网（瓦片未到时优雅过渡）
    let grid_step = 40.0;
    let grid_stroke = Stroke::new(0.8, state.style.grid_color());
    let mut gx = rect.left() + grid_step;
    while gx < rect.right() {
        painter.line_segment(
            [Pos2::new(gx, rect.top()), Pos2::new(gx, rect.bottom())],
            grid_stroke,
        );
        gx += grid_step;
    }
    let mut gy = rect.top() + grid_step;
    while gy < rect.bottom() {
        painter.line_segment(
            [Pos2::new(rect.left(), gy), Pos2::new(rect.right(), gy)],
            grid_stroke,
        );
        gy += grid_step;
    }

    let tile_z = state.zoom.floor().clamp(MIN_ZOOM, MAX_ZOOM) as u8;
    let zoom_scale = 2.0_f64.powf(state.zoom - tile_z as f64);
    let draw_tile_size = (TILE_SIZE * zoom_scale) as f32;
    let (center_wx, center_wy) =
        lat_lon_to_world(state.center_lat, state.center_lon, tile_z as f64);
    let top_left_wx = center_wx - (rect.width() as f64 * 0.5) / zoom_scale;
    let top_left_wy = center_wy - (rect.height() as f64 * 0.5) / zoom_scale;
    let bot_right_wx = center_wx + (rect.width() as f64 * 0.5) / zoom_scale;
    let bot_right_wy = center_wy + (rect.height() as f64 * 0.5) / zoom_scale;

    let max_tiles = 1_i64 << tile_z;
    let tx_min = (top_left_wx / TILE_SIZE).floor() as i64;
    let tx_max = (bot_right_wx / TILE_SIZE).floor() as i64;
    let ty_min = ((top_left_wy / TILE_SIZE).floor() as i64).clamp(0, max_tiles - 1);
    let ty_max = ((bot_right_wy / TILE_SIZE).floor() as i64).clamp(0, max_tiles - 1);

    let mut missing_tiles = 0usize;
    for ty in ty_min..=ty_max {
        for tx in tx_min..=tx_max {
            let wrapped_x = tx.rem_euclid(max_tiles) as u32;
            let key = TileKey {
                style: state.style,
                z: tile_z,
                x: wrapped_x,
                y: ty as u32,
            };
            let screen_x =
                rect.left() + ((tx as f64 * TILE_SIZE - top_left_wx) * zoom_scale) as f32;
            let screen_y = rect.top() + ((ty as f64 * TILE_SIZE - top_left_wy) * zoom_scale) as f32;
            let tile_rect = Rect::from_min_size(
                Pos2::new(screen_x.floor(), screen_y.floor()),
                Vec2::splat(draw_tile_size.ceil() + 0.5),
            );
            if let Some(tex) = service.get_texture(key) {
                painter.image(
                    tex.id(),
                    tile_rect,
                    Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                    Color32::WHITE,
                );
            } else {
                missing_tiles += 1;
            }
        }
    }

    // 4. 坐标选点标记（双瞳风图钉：冰蓝柔光环 + 暖珀高光点 + 极细准星）
    if let Some((mlat, mlon)) = state.marker {
        let world_w = TILE_SIZE * 2.0_f64.powf(state.zoom);
        let (mwx, mwy) = lat_lon_to_world(mlat, mlon, state.zoom);
        let (cwx, cwy) = lat_lon_to_world(state.center_lat, state.center_lon, state.zoom);
        let dx = (mwx - cwx + world_w * 0.5).rem_euclid(world_w) - world_w * 0.5;
        let sx = rect.center().x + dx as f32;
        let sy = rect.center().y + (mwy - cwy) as f32;
        let pin = Pos2::new(sx, sy);
        if rect.expand(24.0).contains(pin) {
            let cross_stroke = Stroke::new(1.0, widgets::color_soft(p.amber, 115));
            painter.line_segment(
                [
                    Pos2::new(pin.x - 16.0, pin.y),
                    Pos2::new(pin.x - 6.0, pin.y),
                ],
                cross_stroke,
            );
            painter.line_segment(
                [
                    Pos2::new(pin.x + 6.0, pin.y),
                    Pos2::new(pin.x + 16.0, pin.y),
                ],
                cross_stroke,
            );
            painter.line_segment(
                [
                    Pos2::new(pin.x, pin.y - 16.0),
                    Pos2::new(pin.x, pin.y - 6.0),
                ],
                cross_stroke,
            );
            painter.line_segment(
                [
                    Pos2::new(pin.x, pin.y + 6.0),
                    Pos2::new(pin.x, pin.y + 16.0),
                ],
                cross_stroke,
            );
            painter.circle_filled(pin, 11.0, widgets::color_soft(p.ice, 48));
            painter.circle_stroke(pin, 7.2, Stroke::new(2.0, p.ice));
            painter.circle_filled(pin, 3.6, p.amber);
        }
    }

    // 5. 地图悬浮控件（右上样式与缩放 + 放大按钮）
    let mut overlay_rects: Vec<Rect> = Vec::new();
    let dark_map = matches!(
        state.style,
        MapStyle::GoldenDark | MapStyle::ArcGisDark | MapStyle::ArcGisImagery
    );
    let hud_bg = if dark_map {
        Color32::from_rgba_unmultiplied(15, 19, 29, 208)
    } else {
        Color32::from_rgba_unmultiplied(249, 251, 255, 224)
    };
    let hud_fg = if dark_map {
        Color32::from_rgb(232, 238, 248)
    } else {
        Color32::from_rgb(28, 35, 50)
    };
    let hud_border = if dark_map {
        Color32::from_rgba_unmultiplied(158, 125, 96, 90)
    } else {
        Color32::from_rgba_unmultiplied(104, 122, 156, 100)
    };

    // 左上角：样式切换胶囊条（5 种免 Key 地图样式）
    let top_left_rect = Rect::from_min_size(
        rect.left_top() + Vec2::new(10.0, 10.0),
        Vec2::new(if i18n::is_en() { 330.0 } else { 260.0 }, 28.0),
    );
    let mut style_ui = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(top_left_rect)
            .layout(Layout::left_to_right(Align::Center)),
    );
    let style_frame = Frame::new()
        .fill(hud_bg)
        .stroke(Stroke::new(1.0, hud_border))
        .corner_radius(8)
        .inner_margin(Margin::symmetric(4, 3))
        .show(&mut style_ui, |ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            for style in MapStyle::ALL {
                let selected = state.style == style;
                let resp = ui.add(
                    egui::Button::new(RichText::new(style.label()).size(11.0).color(if selected {
                        if dark_map { p.amber } else { p.ice }
                    } else {
                        hud_fg
                    }))
                    .fill(if selected {
                        widgets::color_soft(if dark_map { p.amber } else { p.ice }, 34)
                    } else {
                        Color32::TRANSPARENT
                    })
                    .stroke(Stroke::NONE)
                    .corner_radius(6)
                    .min_size(Vec2::new(38.0, 22.0)),
                );
                if resp.hovered() {
                    ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                }
                if resp.on_hover_text(style.tooltip()).clicked() {
                    state.style = style;
                    state.style_user_chosen = true;
                }
            }
        });
    overlay_rects.push(style_frame.response.rect);

    // 右上角：缩放 / 居中 / 展开全屏
    let right_bar_w = if show_expand_btn {
        if i18n::is_en() { 196.0 } else { 176.0 }
    } else {
        96.0
    };
    let top_right_rect = Rect::from_min_size(
        Pos2::new(rect.right() - right_bar_w - 10.0, rect.top() + 10.0),
        Vec2::new(right_bar_w, 28.0),
    );
    let mut ctrl_ui = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(top_right_rect)
            .layout(Layout::right_to_left(Align::Center)),
    );
    let ctrl_frame = Frame::new()
        .fill(hud_bg)
        .stroke(Stroke::new(1.0, hud_border))
        .corner_radius(8)
        .inner_margin(Margin::symmetric(4, 3))
        .show(&mut ctrl_ui, |ui| {
            ui.spacing_mut().item_spacing.x = 3.0;
            if show_expand_btn {
                let expand = ui.add(
                    egui::Button::new(
                        RichText::new(i18n::tr("大地图选点", "Full Map"))
                            .size(11.0)
                            .color(p.ice),
                    )
                    .fill(widgets::color_soft(p.ice, 28))
                    .stroke(Stroke::NONE)
                    .corner_radius(6)
                    .min_size(Vec2::new(72.0, 22.0)),
                );
                if expand.hovered() {
                    ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                }
                if expand
                    .on_hover_text(i18n::tr(
                        "展开全屏地图搜索地名并精准选点",
                        "Open full-screen map with place search",
                    ))
                    .clicked()
                {
                    open_fullscreen = true;
                }
            }
            let z_in = ui.add(
                egui::Button::new(RichText::new("+").size(13.0).strong().color(hud_fg))
                    .fill(Color32::TRANSPARENT)
                    .stroke(Stroke::NONE)
                    .corner_radius(6)
                    .min_size(Vec2::new(24.0, 22.0)),
            );
            if z_in.hovered() {
                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
            }
            if z_in.on_hover_text(i18n::tr("放大", "Zoom in")).clicked() {
                zoom_delta_btn = 1.0;
            }
            let z_out = ui.add(
                egui::Button::new(RichText::new("−").size(13.0).strong().color(hud_fg))
                    .fill(Color32::TRANSPARENT)
                    .stroke(Stroke::NONE)
                    .corner_radius(6)
                    .min_size(Vec2::new(24.0, 22.0)),
            );
            if z_out.hovered() {
                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
            }
            if z_out.on_hover_text(i18n::tr("缩小", "Zoom out")).clicked() {
                zoom_delta_btn = -1.0;
            }
            if state.marker.is_some() {
                let loc = ui.add(
                    egui::Button::new(RichText::new("◎").size(12.0).color(p.amber))
                        .fill(Color32::TRANSPARENT)
                        .stroke(Stroke::NONE)
                        .corner_radius(6)
                        .min_size(Vec2::new(24.0, 22.0)),
                );
                if loc.hovered() {
                    ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                }
                if loc
                    .on_hover_text(i18n::tr("居中到当前坐标点", "Center on marker"))
                    .clicked()
                {
                    recenter_marker = true;
                }
            }
        });
    overlay_rects.push(ctrl_frame.response.rect);

    if zoom_delta_btn != 0.0 {
        state.zoom = (state.zoom + zoom_delta_btn).clamp(MIN_ZOOM, MAX_ZOOM);
    }
    if recenter_marker && let Some((lat, lon)) = state.marker {
        state.center_lat = lat;
        state.center_lon = lon;
    }

    // 6. 左键单击落点（只读模式与悬浮按钮区跳过）
    if allow_pick
        && response.clicked_by(PointerButton::Primary)
        && let Some(pos) = response.interact_pointer_pos()
        && !overlay_rects.iter().any(|r| r.contains(pos))
    {
        let (cx, cy) = lat_lon_to_world(state.center_lat, state.center_lon, state.zoom);
        let dx = (pos.x - rect.center().x) as f64;
        let dy = (pos.y - rect.center().y) as f64;
        let (lat, lon) = world_to_lat_lon(cx + dx, cy + dy, state.zoom);
        state.marker = Some((lat, lon));
        state.last_synced_marker = Some((lat, lon));
        picked = Some((lat, lon));
    }

    // 7. 底部状态提示与开源地图版权归属
    let footer_left = if let Some((lat, lon)) = state.marker {
        if guard_wheel {
            let wheel_hint = if wheel_armed {
                i18n::tr(
                    "滚轮缩放已启用（移出释放）",
                    "Scroll zoom active (leave to release)",
                )
            } else {
                i18n::tr(
                    "点击或停留 1.5s 启用滚轮缩放",
                    "Click or hover 1.5s to zoom",
                )
            };
            format!("{lat:.6}, {lon:.6}  ·  Z{:.0}  ·  {wheel_hint}", state.zoom)
        } else {
            format!("{lat:.6}, {lon:.6}  ·  Z{:.0}", state.zoom)
        }
    } else if missing_tiles > 0 && service.has_inflight() {
        i18n::tr(
            "正在加载在线开源瓦片…  点击地图任意位置落点",
            "Loading open map tiles… Click anywhere to drop a pin",
        )
        .to_string()
    } else if let Some(err) = &service.last_network_error {
        format!(
            "{}{}",
            i18n::tr(
                "离线/网络受限（仍可点击落点）：",
                "Offline / limited network (still clickable): "
            ),
            widgets::truncate(err, 28)
        )
    } else if guard_wheel {
        if wheel_armed {
            i18n::tr(
                "左键点击选点 · 拖拽平移 · 滚轮缩放已启用（移出释放）",
                "Click to pick · Drag to pan · Scroll zoom active (leave to release)",
            )
            .to_string()
        } else {
            i18n::tr(
                "左键点击选点 · 拖拽平移 · 点击或停留 1.5s 启用滚轮缩放",
                "Click to pick · Drag to pan · Click or hover 1.5s to zoom",
            )
            .to_string()
        }
    } else {
        i18n::tr(
            "左键点击选点 · 拖拽平移 · 滚轮缩放",
            "Click to pick · Drag to pan · Scroll to zoom",
        )
        .to_string()
    };
    let pill_h = 22.0;
    let footer_bg = Rect::from_min_max(
        Pos2::new(rect.left() + 8.0, rect.bottom() - pill_h - 8.0),
        Pos2::new(rect.right() - 8.0, rect.bottom() - 8.0),
    );
    painter.rect_filled(footer_bg, 6, hud_bg);
    painter.rect_stroke(
        footer_bg,
        6,
        Stroke::new(0.8, hud_border),
        StrokeKind::Inside,
    );
    painter.text(
        Pos2::new(footer_bg.left() + 8.0, footer_bg.center().y),
        Align2::LEFT_CENTER,
        footer_left,
        FontId::monospace(10.0),
        hud_fg,
    );
    painter.text(
        Pos2::new(footer_bg.right() - 8.0, footer_bg.center().y),
        Align2::RIGHT_CENTER,
        "© OSM · Esri",
        FontId::proportional(9.5),
        widgets::color_soft(hud_fg, 155),
    );

    // 外框柔和描边（内嵌地图解锁滚轮后亮冰蓝边框提示）
    painter.rect_stroke(
        rect,
        CornerRadius::same(10),
        Stroke::new(
            if guard_wheel && wheel_armed { 1.2 } else { 1.0 },
            if guard_wheel && wheel_armed {
                p.ice
            } else {
                p.border_strong
            },
        ),
        StrokeKind::Inside,
    );

    MapCanvasOutcome {
        picked,
        open_fullscreen,
    }
}

/// 统计页「摄影足迹地图」：直接复用开源免 Key 瓦片引擎绘制所有 GPS 足迹聚点气泡，
/// 支持滚轮缩放、拖拽平移、5 套样式切换、一键「全景」框选，以及点击气泡联动右侧列表。
pub fn render_footprint_map(
    ui: &mut Ui,
    service: &mut MapService,
    state: &mut MapViewState,
    clusters: &[crate::stats::GpsCluster],
    selected_idx: Option<usize>,
    height: f32,
) -> Option<usize> {
    let p = widgets::palette(ui);
    let width = ui.available_width().max(240.0);
    let (rect, response) =
        ui.allocate_exact_size(Vec2::new(width, height), Sense::click_and_drag());

    let mut zoom_delta_btn: f64 = 0.0;
    let mut fit_all_clicked = false;

    // 1. 防硬控滚轮守卫：默认放行外层统计页滚动；点击地图或静止停留 1.5s 后才解锁滚轮缩放，移出自动释放
    let wheel_armed = update_map_wheel_guard(ui.ctx(), rect, &response, state);
    if response.hovered() && wheel_armed {
        let scroll_y = ui.ctx().input_mut(|i| {
            let y = i.smooth_scroll_delta.y;
            if i.smooth_scroll_delta != Vec2::ZERO {
                i.smooth_scroll_delta = Vec2::ZERO;
            }
            y
        });
        if scroll_y.abs() > 0.2 {
            let old_zoom = state.zoom;
            let new_zoom = (old_zoom + (scroll_y as f64) * 0.0065).clamp(MIN_ZOOM, MAX_ZOOM);
            if (new_zoom - old_zoom).abs() > 1e-4 {
                if let Some(pointer) = response.hover_pos() {
                    let (cx, cy) = lat_lon_to_world(state.center_lat, state.center_lon, old_zoom);
                    let dx = (pointer.x - rect.center().x) as f64;
                    let dy = (pointer.y - rect.center().y) as f64;
                    let (plat, plon) = world_to_lat_lon(cx + dx, cy + dy, old_zoom);
                    let (nx, ny) = lat_lon_to_world(plat, plon, new_zoom);
                    let (nlat, nlon) = world_to_lat_lon(nx - dx, ny - dy, new_zoom);
                    state.center_lat = nlat;
                    state.center_lon = nlon;
                }
                state.zoom = new_zoom;
            }
        }
    }

    // 2. 左键拖拽平移
    if response.dragged_by(PointerButton::Primary) {
        let delta = response.drag_delta();
        if delta.length_sq() > 0.0 {
            let (cx, cy) = lat_lon_to_world(state.center_lat, state.center_lon, state.zoom);
            let (nlat, nlon) =
                world_to_lat_lon(cx - delta.x as f64, cy - delta.y as f64, state.zoom);
            state.center_lat = nlat;
            state.center_lon = nlon;
        }
        ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
    }

    // 3. 底图背景 + 参考格网 + 开源瓦片
    let painter = ui.painter().with_clip_rect(rect);
    painter.rect_filled(rect, CornerRadius::same(10), state.style.bg_fill());

    let grid_step = 44.0;
    let grid_stroke = Stroke::new(0.8, state.style.grid_color());
    let mut gx = rect.left() + grid_step;
    while gx < rect.right() {
        painter.line_segment(
            [Pos2::new(gx, rect.top()), Pos2::new(gx, rect.bottom())],
            grid_stroke,
        );
        gx += grid_step;
    }
    let mut gy = rect.top() + grid_step;
    while gy < rect.bottom() {
        painter.line_segment(
            [Pos2::new(rect.left(), gy), Pos2::new(rect.right(), gy)],
            grid_stroke,
        );
        gy += grid_step;
    }

    let tile_z = state.zoom.floor().clamp(MIN_ZOOM, MAX_ZOOM) as u8;
    let zoom_scale = 2.0_f64.powf(state.zoom - tile_z as f64);
    let draw_tile_size = (TILE_SIZE * zoom_scale) as f32;
    let (center_wx, center_wy) =
        lat_lon_to_world(state.center_lat, state.center_lon, tile_z as f64);
    let top_left_wx = center_wx - (rect.width() as f64 * 0.5) / zoom_scale;
    let top_left_wy = center_wy - (rect.height() as f64 * 0.5) / zoom_scale;
    let bot_right_wx = center_wx + (rect.width() as f64 * 0.5) / zoom_scale;
    let bot_right_wy = center_wy + (rect.height() as f64 * 0.5) / zoom_scale;

    let max_tiles = 1_i64 << tile_z;
    let tx_min = (top_left_wx / TILE_SIZE).floor() as i64;
    let tx_max = (bot_right_wx / TILE_SIZE).floor() as i64;
    let ty_min = ((top_left_wy / TILE_SIZE).floor() as i64).clamp(0, max_tiles - 1);
    let ty_max = ((bot_right_wy / TILE_SIZE).floor() as i64).clamp(0, max_tiles - 1);

    let mut missing_tiles = 0usize;
    for ty in ty_min..=ty_max {
        for tx in tx_min..=tx_max {
            let wrapped_x = tx.rem_euclid(max_tiles) as u32;
            let key = TileKey {
                style: state.style,
                z: tile_z,
                x: wrapped_x,
                y: ty as u32,
            };
            let screen_x =
                rect.left() + ((tx as f64 * TILE_SIZE - top_left_wx) * zoom_scale) as f32;
            let screen_y = rect.top() + ((ty as f64 * TILE_SIZE - top_left_wy) * zoom_scale) as f32;
            let tile_rect = Rect::from_min_size(
                Pos2::new(screen_x.floor(), screen_y.floor()),
                Vec2::splat(draw_tile_size.ceil() + 0.5),
            );
            if let Some(tex) = service.get_texture(key) {
                painter.image(
                    tex.id(),
                    tile_rect,
                    Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                    Color32::WHITE,
                );
            } else {
                missing_tiles += 1;
            }
        }
    }

    // 4. 绘制全部足迹聚点气泡（先画非选中点，再画选中/悬停点保证高亮在顶层）
    let (cwx, cwy) = lat_lon_to_world(state.center_lat, state.center_lon, state.zoom);
    let pointer = response.hover_pos();
    let mut hovered_cluster: Option<(usize, Pos2)> = None;
    let mut screen_pts: Vec<(usize, Pos2, f32)> = Vec::with_capacity(clusters.len());
    let world_w = TILE_SIZE * 2.0_f64.powf(state.zoom);
    for (idx, cluster) in clusters.iter().enumerate() {
        let (mwx, mwy) = lat_lon_to_world(cluster.lat, cluster.lon, state.zoom);
        let dx = (mwx - cwx + world_w * 0.5).rem_euclid(world_w) - world_w * 0.5;
        let sx = rect.center().x + dx as f32;
        let sy = rect.center().y + (mwy - cwy) as f32;
        let pos = Pos2::new(sx, sy);
        let radius = (8.5 + (cluster.count as f32).ln_1p() * 3.0).clamp(8.5, 16.5);
        if rect.expand(24.0).contains(pos) {
            if let Some(pt) = pointer
                && pt.distance(pos) <= radius + 6.0
            {
                hovered_cluster = Some((idx, pos));
            }
            screen_pts.push((idx, pos, radius));
        }
    }

    for &(idx, pos, radius) in &screen_pts {
        let is_selected = selected_idx == Some(idx);
        let is_hovered = hovered_cluster.map(|(h, _)| h) == Some(idx);
        let halo_col = if is_selected || is_hovered {
            p.amber
        } else {
            p.teal
        };
        let core_col = if is_selected || is_hovered {
            p.amber
        } else {
            p.ice
        };
        painter.circle_filled(
            pos,
            radius + if is_selected || is_hovered { 8.0 } else { 5.0 },
            widgets::color_soft(halo_col, if is_selected || is_hovered { 68 } else { 44 }),
        );
        painter.circle_filled(pos, radius, core_col);
        painter.circle_stroke(
            pos,
            radius,
            Stroke::new(
                if is_selected || is_hovered { 2.0 } else { 1.4 },
                Color32::from_rgba_unmultiplied(255, 255, 255, 230),
            ),
        );
        let count_text = if clusters[idx].count > 999 {
            "999+".to_string()
        } else {
            clusters[idx].count.to_string()
        };
        painter.text(
            pos,
            Align2::CENTER_CENTER,
            count_text,
            FontId::monospace(if radius >= 12.0 { 10.0 } else { 9.0 }),
            Color32::from_rgb(16, 20, 28),
        );
    }

    // 5. 悬浮 HUD 控件（左上 5 样式切换 + 右上「全景 / + / -」）
    let mut overlay_rects: Vec<Rect> = Vec::new();
    let dark_map = matches!(
        state.style,
        MapStyle::GoldenDark | MapStyle::ArcGisDark | MapStyle::ArcGisImagery
    );
    let hud_bg = if dark_map {
        Color32::from_rgba_unmultiplied(15, 19, 29, 208)
    } else {
        Color32::from_rgba_unmultiplied(249, 251, 255, 224)
    };
    let hud_fg = if dark_map {
        Color32::from_rgb(232, 238, 248)
    } else {
        Color32::from_rgb(28, 35, 50)
    };
    let hud_border = if dark_map {
        Color32::from_rgba_unmultiplied(158, 125, 96, 90)
    } else {
        Color32::from_rgba_unmultiplied(104, 122, 156, 100)
    };

    let top_left_rect = Rect::from_min_size(
        rect.left_top() + Vec2::new(10.0, 10.0),
        Vec2::new(if i18n::is_en() { 320.0 } else { 256.0 }, 28.0),
    );
    let mut style_ui = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(top_left_rect)
            .layout(Layout::left_to_right(Align::Center)),
    );
    let style_frame = Frame::new()
        .fill(hud_bg)
        .stroke(Stroke::new(1.0, hud_border))
        .corner_radius(8)
        .inner_margin(Margin::symmetric(4, 3))
        .show(&mut style_ui, |ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            for style in MapStyle::ALL {
                let selected = state.style == style;
                let resp = ui.add(
                    egui::Button::new(RichText::new(style.label()).size(11.0).color(if selected {
                        if dark_map { p.amber } else { p.ice }
                    } else {
                        hud_fg
                    }))
                    .fill(if selected {
                        widgets::color_soft(if dark_map { p.amber } else { p.ice }, 34)
                    } else {
                        Color32::TRANSPARENT
                    })
                    .stroke(Stroke::NONE)
                    .corner_radius(6)
                    .min_size(Vec2::new(36.0, 22.0)),
                );
                if resp.hovered() {
                    ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                }
                if resp.on_hover_text(style.tooltip()).clicked() {
                    state.style = style;
                    state.style_user_chosen = true;
                }
            }
        });
    overlay_rects.push(style_frame.response.rect);

    let right_bar_w = if i18n::is_en() { 118.0 } else { 110.0 };
    let top_right_rect = Rect::from_min_size(
        Pos2::new(rect.right() - right_bar_w - 10.0, rect.top() + 10.0),
        Vec2::new(right_bar_w, 28.0),
    );
    let mut ctrl_ui = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(top_right_rect)
            .layout(Layout::right_to_left(Align::Center)),
    );
    let ctrl_frame = Frame::new()
        .fill(hud_bg)
        .stroke(Stroke::new(1.0, hud_border))
        .corner_radius(8)
        .inner_margin(Margin::symmetric(4, 3))
        .show(&mut ctrl_ui, |ui| {
            ui.spacing_mut().item_spacing.x = 3.0;
            let fit_btn = ui.add(
                egui::Button::new(
                    RichText::new(i18n::tr("全景", "Fit"))
                        .size(11.0)
                        .color(p.ice),
                )
                .fill(widgets::color_soft(p.ice, 26))
                .stroke(Stroke::NONE)
                .corner_radius(6)
                .min_size(Vec2::new(40.0, 22.0)),
            );
            if fit_btn.hovered() {
                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
            }
            if fit_btn
                .on_hover_text(i18n::tr(
                    "重置视野以框住全部拍摄足迹",
                    "Reset view to fit all footprints",
                ))
                .clicked()
            {
                fit_all_clicked = true;
            }
            let z_in = ui.add(
                egui::Button::new(RichText::new("+").size(13.0).strong().color(hud_fg))
                    .fill(Color32::TRANSPARENT)
                    .stroke(Stroke::NONE)
                    .corner_radius(6)
                    .min_size(Vec2::new(24.0, 22.0)),
            );
            if z_in.hovered() {
                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
            }
            if z_in.clicked() {
                zoom_delta_btn += 1.0;
            }
            let z_out = ui.add(
                egui::Button::new(RichText::new("−").size(13.0).strong().color(hud_fg))
                    .fill(Color32::TRANSPARENT)
                    .stroke(Stroke::NONE)
                    .corner_radius(6)
                    .min_size(Vec2::new(24.0, 22.0)),
            );
            if z_out.hovered() {
                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
            }
            if z_out.clicked() {
                zoom_delta_btn -= 1.0;
            }
        });
    overlay_rects.push(ctrl_frame.response.rect);

    if zoom_delta_btn.abs() > 0.0 {
        state.zoom = (state.zoom + zoom_delta_btn).clamp(MIN_ZOOM, MAX_ZOOM);
    }
    if fit_all_clicked {
        let pts: Vec<(f64, f64)> = clusters.iter().map(|c| (c.lat, c.lon)).collect();
        state.fit_points(&pts, rect.width(), rect.height());
    }

    // 悬停气泡时绘制精美浮卡并切换手型光标
    let mut clicked_cluster = None;
    let pointer_on_overlay =
        pointer.is_some_and(|pos| overlay_rects.iter().any(|r| r.contains(pos)));
    if !pointer_on_overlay && let Some((idx, pos)) = hovered_cluster {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        let c = &clusters[idx];
        let tip = if i18n::is_en() {
            format!("{}  ·  {} file(s)", c.label, c.count)
        } else {
            format!("{}  ·  {} 个文件", c.label, c.count)
        };
        let tip_w = (tip.len() as f32 * 6.8 + 18.0).clamp(110.0, 220.0);
        let tip_x = (pos.x - tip_w * 0.5).clamp(rect.left() + 8.0, rect.right() - tip_w - 8.0);
        let tip_y = if pos.y - 36.0 > rect.top() + 42.0 {
            pos.y - 38.0
        } else {
            pos.y + 18.0
        };
        let tip_rect = Rect::from_min_size(Pos2::new(tip_x, tip_y), Vec2::new(tip_w, 24.0));
        painter.rect_filled(tip_rect, 6, hud_bg);
        painter.rect_stroke(tip_rect, 6, Stroke::new(1.0, p.amber), StrokeKind::Inside);
        painter.text(
            tip_rect.center(),
            Align2::CENTER_CENTER,
            tip,
            FontId::monospace(10.5),
            hud_fg,
        );
        if response.clicked() {
            clicked_cluster = Some(idx);
        }
    }

    // 6. 底部状态条
    let footer_left = if missing_tiles > 0 && service.has_inflight() {
        i18n::tr("正在加载开源地图瓦片…", "Loading open map tiles…").to_string()
    } else if let Some(err) = &service.last_network_error {
        format!(
            "{}{}",
            i18n::tr("离线底图模式：", "Offline mode: "),
            widgets::truncate(err, 28)
        )
    } else if state.wheel_armed {
        if i18n::is_en() {
            format!(
                "{} cluster(s)  ·  Z{:.0}  ·  Scroll zoom active (leave to release)",
                clusters.len(),
                state.zoom
            )
        } else {
            format!(
                "共 {} 处拍摄足迹  ·  Z{:.0}  ·  滚轮缩放已启用（移出释放）",
                clusters.len(),
                state.zoom
            )
        }
    } else if i18n::is_en() {
        format!(
            "{} cluster(s)  ·  Z{:.0}  ·  Click or hover 1.5s to zoom",
            clusters.len(),
            state.zoom
        )
    } else {
        format!(
            "共 {} 处拍摄足迹  ·  Z{:.0}  ·  点击或停留 1.5s 启用滚轮缩放",
            clusters.len(),
            state.zoom
        )
    };
    let pill_h = 22.0;
    let footer_bg = Rect::from_min_max(
        Pos2::new(rect.left() + 8.0, rect.bottom() - pill_h - 8.0),
        Pos2::new(rect.right() - 8.0, rect.bottom() - 8.0),
    );
    painter.rect_filled(footer_bg, 6, hud_bg);
    painter.rect_stroke(
        footer_bg,
        6,
        Stroke::new(0.8, hud_border),
        StrokeKind::Inside,
    );
    painter.text(
        Pos2::new(footer_bg.left() + 8.0, footer_bg.center().y),
        Align2::LEFT_CENTER,
        footer_left,
        FontId::monospace(10.0),
        hud_fg,
    );
    painter.text(
        Pos2::new(footer_bg.right() - 8.0, footer_bg.center().y),
        Align2::RIGHT_CENTER,
        "© OSM · Esri",
        FontId::proportional(9.5),
        widgets::color_soft(hud_fg, 155),
    );

    painter.rect_stroke(
        rect,
        CornerRadius::same(10),
        Stroke::new(
            if state.wheel_armed { 1.2 } else { 1.0 },
            if state.wheel_armed {
                p.ice
            } else {
                p.border_strong
            },
        ),
        StrokeKind::Inside,
    );

    clicked_cluster
}

pub enum MapModalAction {
    None,
    Confirm(f64, f64),
    Close,
}

/// 沉浸式大地图选点工作台（铺满主窗口大部分区域，支持地名搜索、侧键/Alt+←/点击空白返回）。
pub fn show_map_picker_modal(
    ctx: &egui::Context,
    service: &mut MapService,
    modal: &mut MapPickerModal,
) -> MapModalAction {
    let p = widgets::palette_ctx(ctx);
    let screen = ctx.content_rect();
    let mut action = MapModalAction::None;

    let back_key = ctx.input_mut(|i| {
        i.consume_key(Modifiers::NONE, Key::Escape) || i.consume_key(Modifiers::ALT, Key::ArrowLeft)
    });
    let side_back = ctx.input(|i| i.pointer.button_clicked(PointerButton::Extra1));
    if back_key || side_back {
        return MapModalAction::Close;
    }

    let anim_t = widgets::transition_progress(ctx, Id::unique(("map-modal", modal.opened_at_seq)));

    // 半透明暗遮罩：点击四周空白区直接关闭返回
    let mut scrim_clicked = false;
    let card_size = Vec2::new(
        (screen.width() * 0.88).clamp(620.0, 1180.0),
        (screen.height() * 0.86).clamp(480.0, 820.0),
    );
    let card_rect = Rect::from_center_size(screen.center(), card_size);

    egui::Area::new(Id::unique("exif-map-modal-scrim"))
        .order(Order::Foreground)
        .fixed_pos(screen.min)
        .interactable(true)
        .show(ctx, |ui| {
            let (bg, resp) = ui.allocate_exact_size(screen.size(), Sense::click());
            ui.painter().rect_filled(bg, 0, p.scrim);
            if resp.clicked_by(PointerButton::Primary)
                && resp
                    .interact_pointer_pos()
                    .is_some_and(|pos| !card_rect.contains(pos))
            {
                scrim_clicked = true;
            }
        });

    if scrim_clicked {
        return MapModalAction::Close;
    }

    egui::Area::new(Id::unique("exif-map-modal-card"))
        .order(Order::Foreground)
        .fixed_pos(card_rect.min)
        .show(ctx, |ui| {
            if anim_t < 1.0 {
                ui.set_opacity(0.25 + 0.75 * anim_t);
            }
            Frame::new()
                .fill(p.surface_solid)
                .stroke(Stroke::new(1.0, p.border_strong))
                .corner_radius(14)
                .inner_margin(Margin::same(14))
                .show(ui, |ui| {
                    ui.set_min_size(card_size - Vec2::splat(28.0));
                    ui.set_max_size(card_size - Vec2::splat(28.0));

                    // 顶部工具栏：标题 + 搜索框 + 确认/取消
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new(i18n::tr("在线地图选点", "GPS Map Picker"))
                                .size(16.0)
                                .strong()
                                .color(p.text),
                        );
                        ui.add_space(6.0);
                        widgets::pill(ui, "OSM · Esri", p.ice);
                        ui.add_space(8.0);

                        let search_resp = ui.add(
                            TextEdit::singleline(&mut modal.state.search_query)
                                .hint_text(i18n::tr(
                                    "搜索地名或直接输入「纬度, 经度」后回车…",
                                    "Search place or enter \"lat, lon\" and press Enter…",
                                ))
                                .desired_width((ui.available_width() - 320.0).clamp(160.0, 380.0)),
                        );
                        let trigger_search = (search_resp.lost_focus()
                            && ui.input(|i| i.key_pressed(Key::Enter)))
                            || widgets::btn_secondary(ui, i18n::tr("定位", "Go")).clicked();

                        if trigger_search && !modal.state.search_query.trim().is_empty() {
                            if let Some((lat, lon)) =
                                parse_direct_lat_lon(&modal.state.search_query)
                            {
                                modal.state.jump_to(lat, lon, Some(15.0));
                                modal.state.search_hits.clear();
                                modal.state.search_error = None;
                            } else {
                                modal.state.search_busy = true;
                                modal.state.search_error = None;
                                service.start_search(modal.state.search_query.clone());
                            }
                        }
                        if modal.state.search_busy {
                            widgets::spinner(ui, 15.0);
                        }

                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if widgets::btn_secondary(ui, i18n::tr("取消", "Cancel")).clicked() {
                                action = MapModalAction::Close;
                            }
                            let can_confirm = modal.state.marker.is_some();
                            let confirm = ui.add_enabled(
                                can_confirm,
                                widgets::button_primary_widget(
                                    ui,
                                    i18n::tr("使用所选坐标", "Use Coordinates"),
                                ),
                            );
                            if confirm.clicked()
                                && let Some((lat, lon)) = modal.state.marker
                            {
                                action = MapModalAction::Confirm(lat, lon);
                            }
                        });
                    });

                    // 搜索候选列表或错误提示
                    if let Some(err) = &modal.state.search_error {
                        ui.add_space(4.0);
                        ui.label(RichText::new(err).size(11.0).color(p.red));
                    } else if !modal.state.search_hits.is_empty() {
                        ui.add_space(6.0);
                        let mut picked_hit = None;
                        ui.horizontal_wrapped(|ui| {
                            ui.spacing_mut().item_spacing = Vec2::new(6.0, 4.0);
                            for (i, hit) in modal.state.search_hits.iter().enumerate() {
                                let short = widgets::truncate(&hit.display_name, 34);
                                if widgets::btn_ghost(ui, &short)
                                    .on_hover_text(&hit.display_name)
                                    .clicked()
                                {
                                    picked_hit = Some(i);
                                }
                            }
                        });
                        if let Some(idx) = picked_hit {
                            let hit = modal.state.search_hits[idx].clone();
                            modal.state.jump_to(hit.lat, hit.lon, Some(15.0));
                            modal.state.search_hits.clear();
                        }
                    }

                    ui.add_space(8.0);
                    let canvas_h = (ui.available_height() - 32.0).max(260.0);
                    render_map_canvas(ui, service, &mut modal.state, canvas_h, false);

                    ui.add_space(6.0);
                    ui.horizontal(|ui| {
                        let coord_text = match modal.state.marker {
                            Some((lat, lon)) => {
                                if i18n::is_en() {
                                    format!("Selected: Lat {lat:.6}  ·  Lon {lon:.6}")
                                } else {
                                    format!("已选坐标：纬度 {lat:.6}  ·  经度 {lon:.6}")
                                }
                            }
                            None => i18n::tr(
                                "在地图上单击即可选取经纬度坐标",
                                "Click anywhere on the map to pick coordinates",
                            )
                            .to_string(),
                        };
                        ui.label(
                            RichText::new(coord_text)
                                .size(11.5)
                                .monospace()
                                .color(p.text),
                        );
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            ui.label(
                                RichText::new(i18n::tr(
                                    "滚轮缩放 · 拖拽平移 · 点击遮罩空白 / 鼠标侧键 / Esc 返回",
                                    "Wheel zoom · Drag pan · Click backdrop / Mouse Back / Esc to close",
                                ))
                                .size(10.5)
                                .color(p.coffee),
                            );
                        });
                    });
                });
        });

    action
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mercator_roundtrip_preserves_coordinates() {
        for (lat, lon, zoom) in [
            (31.2304, 121.4737, 12.0),
            (35.658034, 139.701636, 15.0),
            (-33.8688, 151.2093, 8.0),
            (48.8566, 2.3522, 10.5),
        ] {
            let (wx, wy) = lat_lon_to_world(lat, lon, zoom);
            let (rlat, rlon) = world_to_lat_lon(wx, wy, zoom);
            assert!((lat - rlat).abs() < 1e-6, "lat mismatch: {lat} vs {rlat}");
            assert!((lon - rlon).abs() < 1e-6, "lon mismatch: {lon} vs {rlon}");
        }
    }

    #[test]
    fn parses_direct_coordinate_inputs() {
        let (lat, lon) = parse_direct_lat_lon("31.2304, 121.4737").unwrap();
        assert!((lat - 31.2304).abs() < 1e-6);
        assert!((lon - 121.4737).abs() < 1e-6);
        assert!(parse_direct_lat_lon("35.6580，139.7016").is_some());
        assert!(parse_direct_lat_lon("95.0, 120.0").is_none());
        assert!(parse_direct_lat_lon("上海外滩").is_none());
    }

    #[test]
    fn golden_lut_maps_dark_roads_to_warm_amber() {
        // 模拟 OSM 原色水系 (#aad3df)、陆地 (#f2efe9)、橙黄主干道 (#f7b267)
        let mut px = [
            170, 211, 223, 255, // OSM water -> deep navy (B > R)
            242, 239, 233, 255, // OSM land -> dark charcoal
            247, 178, 103, 255, // OSM highway -> warm golden amber (R > G > B)
        ];
        apply_golden_dark_lut(&mut px);
        assert!(px[2] > px[0] && px[0] < 45, "water should map to deep navy");
        assert!(px[4] < 70 && px[5] < 70, "land should map to dark charcoal");
        assert!(
            px[8] > px[9] && px[9] > px[10] && px[8] > 140,
            "highway should map to warm golden amber"
        );
    }

    #[test]
    fn map_wheel_zoom_consumes_scroll_without_chaining_parent_scroll_area() {
        let dir = tempfile::tempdir().unwrap();
        let mut service = MapService::new(dir.path().to_path_buf());
        let mut state = MapViewState {
            zoom: 10.0,
            ..Default::default()
        };
        let ctx = egui::Context::default();
        let mut map_center = Pos2::ZERO;

        // 第 1 帧：建立布局并获取地图中心位置
        let mut out1 = ctx.run_ui(egui::RawInput::default(), |ui| {
            egui::CentralPanel::default().show(ui, |ui| {
                egui::ScrollArea::vertical()
                    .id_salt("parent-scroll-test")
                    .show(ui, |ui| {
                        let start = ui.cursor().min;
                        render_map_canvas(ui, &mut service, &mut state, 220.0, false);
                        map_center = Pos2::new(start.x + 120.0, start.y + 110.0);
                        ui.add_space(1200.0);
                    });
            });
        });
        out1.textures_delta.clear();

        // 第 2 帧：把指针悬停在地图中心并发送向下滚轮事件
        let mut input = egui::RawInput::default();
        input.events.push(egui::Event::PointerMoved(map_center));
        input.events.push(egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: Vec2::new(0.0, -60.0),
            modifiers: Modifiers::NONE,
            phase: egui::TouchPhase::Move,
            source: egui::MouseWheelSource::Unknown,
        });
        let mut parent_offset_y: f32 = 0.0;
        let mut out2 = ctx.run_ui(input, |ui| {
            egui::CentralPanel::default().show(ui, |ui| {
                let sa = egui::ScrollArea::vertical()
                    .id_salt("parent-scroll-test")
                    .show(ui, |ui| {
                        render_map_canvas(ui, &mut service, &mut state, 220.0, false);
                        ui.add_space(1200.0);
                    });
                parent_offset_y = sa.state.clamped_offset().y;
            });
        });
        out2.textures_delta.clear();

        assert!(
            state.zoom < 10.0,
            "地图应响应滚轮缩小，实际 zoom={}",
            state.zoom
        );
        assert!(
            parent_offset_y.abs() < 0.01,
            "外层 ScrollArea 不应被滚动穿透，实际 offset_y={parent_offset_y}"
        );
    }

    #[test]
    fn footprint_map_guards_scroll_until_clicked_or_hovered() {
        let dir = tempfile::tempdir().unwrap();
        let mut service = MapService::new(dir.path().to_path_buf());
        let mut state = MapViewState {
            center_lat: 36.0663,
            center_lon: 120.3777,
            zoom: 10.0,
            ..Default::default()
        };
        let clusters = vec![crate::stats::GpsCluster {
            label: "36.07, 120.38".to_string(),
            lat: 36.0663,
            lon: 120.3777,
            count: 5,
        }];
        let ctx = egui::Context::default();
        let mut map_center = Pos2::ZERO;

        let run_frame = |mut raw: egui::RawInput,
                         svc: &mut MapService,
                         st: &mut MapViewState,
                         center: &mut Pos2|
         -> f32 {
            raw.screen_rect = Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(800.0, 500.0)));
            let mut offset_y = 0.0;
            let mut out = ctx.run_ui(raw, |ui| {
                egui::CentralPanel::default().show(ui, |ui| {
                    let sa = egui::ScrollArea::vertical()
                        .id_salt("footprint-scroll-guard-test")
                        .show(ui, |ui| {
                            let start = ui.cursor().min;
                            render_footprint_map(ui, svc, st, &clusters, None, 220.0);
                            *center = Pos2::new(start.x + 120.0, start.y + 110.0);
                            ui.add_space(1200.0);
                        });
                    offset_y = sa.state.clamped_offset().y;
                });
            });
            out.textures_delta.clear();
            offset_y
        };

        // Frame 1: layout
        let r0 = egui::RawInput {
            time: Some(0.0),
            ..Default::default()
        };
        run_frame(r0, &mut service, &mut state, &mut map_center);

        // Frame 2: immediately scroll over map -> should scroll parent, NOT zoom map
        let mut r1 = egui::RawInput {
            time: Some(0.1),
            ..Default::default()
        };
        r1.events.push(egui::Event::PointerMoved(map_center));
        r1.events.push(egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: Vec2::new(0.0, -80.0),
            modifiers: Modifiers::NONE,
            phase: egui::TouchPhase::Move,
            source: egui::MouseWheelSource::Unknown,
        });
        let offset_unarmed = run_frame(r1, &mut service, &mut state, &mut map_center);
        assert!(!state.wheel_armed, "刚移入并滚动时不应立即锁住滚轮");
        assert!(
            (state.zoom - 10.0).abs() < 1e-4,
            "未解锁时地图 zoom 不应改变，实际={}",
            state.zoom
        );
        assert!(
            offset_unarmed > 0.0,
            "未解锁时滚轮应放行外层页面滚动，实际 offset_y={offset_unarmed}"
        );

        // Frame 3: settle pointer inside map with no scroll (start dwell timer)
        let mut r2a = egui::RawInput {
            time: Some(0.25),
            ..Default::default()
        };
        r2a.events.push(egui::Event::PointerMoved(map_center));
        run_frame(r2a, &mut service, &mut state, &mut map_center);

        // Frame 4: keep hovering without scrolling for 1.65s -> arms zoom
        let mut r2b = egui::RawInput {
            time: Some(1.9),
            ..Default::default()
        };
        r2b.events.push(egui::Event::PointerMoved(map_center));
        run_frame(r2b, &mut service, &mut state, &mut map_center);
        assert!(
            state.wheel_armed,
            "静止悬停超过 1.5s 后应解锁滚轮缩放 (hover_entered_at={:?}, map_center={map_center:?})",
            state.hover_entered_at
        );

        // Frame 5: move pointer outside -> disarms zoom
        let mut r3 = egui::RawInput {
            time: Some(2.0),
            ..Default::default()
        };
        r3.events
            .push(egui::Event::PointerMoved(Pos2::new(10.0, 480.0)));
        run_frame(r3, &mut service, &mut state, &mut map_center);
        assert!(!state.wheel_armed, "指针移出地图后应自动释放滚轮");

        // Frame 6: click inside map -> arms immediately
        let mut r4 = egui::RawInput {
            time: Some(2.1),
            ..Default::default()
        };
        r4.events.push(egui::Event::PointerMoved(map_center));
        r4.events.push(egui::Event::PointerButton {
            pos: map_center,
            button: PointerButton::Primary,
            pressed: true,
            modifiers: Modifiers::NONE,
        });
        r4.events.push(egui::Event::PointerButton {
            pos: map_center,
            button: PointerButton::Primary,
            pressed: false,
            modifiers: Modifiers::NONE,
        });
        run_frame(r4, &mut service, &mut state, &mut map_center);
        assert!(state.wheel_armed, "点击地图任意位置后应立即解锁滚轮");
    }

    #[test]
    fn inline_map_canvas_guards_scroll_until_clicked_or_hovered() {
        let dir = tempfile::tempdir().unwrap();
        let mut service = MapService::new(dir.path().to_path_buf());
        let mut state = MapViewState {
            center_lat: 31.2304,
            center_lon: 121.4737,
            zoom: 10.0,
            ..Default::default()
        };
        let ctx = egui::Context::default();
        let mut map_center = Pos2::ZERO;

        let run_frame = |mut raw: egui::RawInput,
                         svc: &mut MapService,
                         st: &mut MapViewState,
                         center: &mut Pos2|
         -> f32 {
            raw.screen_rect = Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(800.0, 500.0)));
            let mut offset_y = 0.0;
            let mut out = ctx.run_ui(raw, |ui| {
                egui::CentralPanel::default().show(ui, |ui| {
                    let sa = egui::ScrollArea::vertical()
                        .id_salt("inline-map-scroll-guard-test")
                        .show(ui, |ui| {
                            let start = ui.cursor().min;
                            render_map_canvas(ui, svc, st, 220.0, true);
                            *center = Pos2::new(start.x + 120.0, start.y + 110.0);
                            ui.add_space(1200.0);
                        });
                    offset_y = sa.state.clamped_offset().y;
                });
            });
            out.textures_delta.clear();
            offset_y
        };

        // 1. 布局帧
        run_frame(
            egui::RawInput {
                time: Some(0.0),
                ..Default::default()
            },
            &mut service,
            &mut state,
            &mut map_center,
        );

        // 2. 刚移入立刻滚轮 -> 放行外层页面滚动，不改 zoom
        let mut r1 = egui::RawInput {
            time: Some(0.1),
            ..Default::default()
        };
        r1.events.push(egui::Event::PointerMoved(map_center));
        r1.events.push(egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: Vec2::new(0.0, -80.0),
            modifiers: Modifiers::NONE,
            phase: egui::TouchPhase::Move,
            source: egui::MouseWheelSource::Unknown,
        });
        let offset_unarmed = run_frame(r1, &mut service, &mut state, &mut map_center);
        assert!(!state.wheel_armed, "内嵌地图刚移入并滚动时不应锁住滚轮");
        assert!(
            (state.zoom - 10.0).abs() < 1e-4,
            "未解锁时内嵌地图 zoom 不应改变，实际={}",
            state.zoom
        );
        assert!(
            offset_unarmed > 0.0,
            "未解锁时滚轮应放行外层 ScrollArea，实际 offset_y={offset_unarmed}"
        );

        // 3. 静止悬停超过 1.5s -> 解锁滚轮缩放
        let mut r2a = egui::RawInput {
            time: Some(0.25),
            ..Default::default()
        };
        r2a.events.push(egui::Event::PointerMoved(map_center));
        run_frame(r2a, &mut service, &mut state, &mut map_center);

        let mut r2b = egui::RawInput {
            time: Some(1.9),
            ..Default::default()
        };
        r2b.events.push(egui::Event::PointerMoved(map_center));
        let offset_before = run_frame(r2b, &mut service, &mut state, &mut map_center);
        assert!(state.wheel_armed, "静止停留超过 1.5s 后应解锁内嵌地图滚轮");

        // 解锁后滚轮应缩放地图且不再带动外层 ScrollArea
        let mut r2c = egui::RawInput {
            time: Some(1.95),
            ..Default::default()
        };
        r2c.events.push(egui::Event::PointerMoved(map_center));
        r2c.events.push(egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: Vec2::new(0.0, -60.0),
            modifiers: Modifiers::NONE,
            phase: egui::TouchPhase::Move,
            source: egui::MouseWheelSource::Unknown,
        });
        let offset_armed = run_frame(r2c, &mut service, &mut state, &mut map_center);
        assert!(
            state.zoom < 10.0,
            "解锁后滚轮应缩小内嵌地图，实际 zoom={}",
            state.zoom
        );
        assert!(
            (offset_armed - offset_before).abs() < 0.01,
            "解锁后外层 ScrollArea 不应被滚轮带动，before={offset_before}, after={offset_armed}"
        );

        // 4. 移出地图 -> 自动释放滚轮
        let mut r3 = egui::RawInput {
            time: Some(2.1),
            ..Default::default()
        };
        r3.events
            .push(egui::Event::PointerMoved(Pos2::new(10.0, 480.0)));
        run_frame(r3, &mut service, &mut state, &mut map_center);
        assert!(!state.wheel_armed, "指针移出内嵌地图后应自动释放滚轮");

        // 5. 点击地图 -> 立即解锁
        let mut r4 = egui::RawInput {
            time: Some(2.2),
            ..Default::default()
        };
        r4.events.push(egui::Event::PointerMoved(map_center));
        r4.events.push(egui::Event::PointerButton {
            pos: map_center,
            button: PointerButton::Primary,
            pressed: true,
            modifiers: Modifiers::NONE,
        });
        r4.events.push(egui::Event::PointerButton {
            pos: map_center,
            button: PointerButton::Primary,
            pressed: false,
            modifiers: Modifiers::NONE,
        });
        run_frame(r4, &mut service, &mut state, &mut map_center);
        assert!(state.wheel_armed, "点击内嵌地图后应立即解锁滚轮");
    }

    #[test]
    fn readonly_map_guards_scroll_and_ignores_pick_clicks() {
        let dir = tempfile::tempdir().unwrap();
        let mut service = MapService::new(dir.path().to_path_buf());
        let orig_marker = (31.2304, 121.4737);
        let mut state = MapViewState {
            center_lat: orig_marker.0,
            center_lon: orig_marker.1,
            marker: Some(orig_marker),
            last_synced_marker: Some(orig_marker),
            zoom: 13.0,
            ..Default::default()
        };
        let ctx = egui::Context::default();
        let mut map_center = Pos2::ZERO;

        let run_frame = |mut raw: egui::RawInput,
                         svc: &mut MapService,
                         st: &mut MapViewState,
                         center: &mut Pos2|
         -> f32 {
            raw.screen_rect = Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(800.0, 500.0)));
            let mut offset_y = 0.0;
            let mut out = ctx.run_ui(raw, |ui| {
                egui::CentralPanel::default().show(ui, |ui| {
                    let sa = egui::ScrollArea::vertical()
                        .id_salt("readonly-map-scroll-guard-test")
                        .show(ui, |ui| {
                            let start = ui.cursor().min;
                            render_readonly_map(ui, svc, st, 200.0);
                            *center = Pos2::new(start.x + 120.0, start.y + 100.0);
                            ui.add_space(1200.0);
                        });
                    offset_y = sa.state.clamped_offset().y;
                });
            });
            out.textures_delta.clear();
            offset_y
        };

        // 1. 布局帧
        run_frame(
            egui::RawInput {
                time: Some(0.0),
                ..Default::default()
            },
            &mut service,
            &mut state,
            &mut map_center,
        );

        // 2. 刚移入立刻滚轮 -> 放行外层页面滚动，不改 zoom
        let mut r1 = egui::RawInput {
            time: Some(0.1),
            ..Default::default()
        };
        r1.events.push(egui::Event::PointerMoved(map_center));
        r1.events.push(egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: Vec2::new(0.0, -80.0),
            modifiers: Modifiers::NONE,
            phase: egui::TouchPhase::Move,
            source: egui::MouseWheelSource::Unknown,
        });
        let offset_unarmed = run_frame(r1, &mut service, &mut state, &mut map_center);
        assert!(!state.wheel_armed, "只读地图刚移入并滚动时不应锁住滚轮");
        assert!((state.zoom - 13.0).abs() < 1e-4);
        assert!(offset_unarmed > 0.0);

        // 3. 点击偏离中心的点 -> 立即解锁滚轮，但不改写 marker
        let click_pos = Pos2::new(map_center.x + 48.0, map_center.y - 24.0);
        let mut r2 = egui::RawInput {
            time: Some(0.25),
            ..Default::default()
        };
        r2.events.push(egui::Event::PointerMoved(click_pos));
        r2.events.push(egui::Event::PointerButton {
            pos: click_pos,
            button: PointerButton::Primary,
            pressed: true,
            modifiers: Modifiers::NONE,
        });
        r2.events.push(egui::Event::PointerButton {
            pos: click_pos,
            button: PointerButton::Primary,
            pressed: false,
            modifiers: Modifiers::NONE,
        });
        run_frame(r2, &mut service, &mut state, &mut map_center);
        assert!(state.wheel_armed, "点击只读地图应解锁滚轮");
        assert_eq!(state.marker, Some(orig_marker), "只读地图点击不应修改坐标");

        // 4. 移出地图 -> 自动释放滚轮
        let mut r3 = egui::RawInput {
            time: Some(0.4),
            ..Default::default()
        };
        r3.events
            .push(egui::Event::PointerMoved(Pos2::new(10.0, 480.0)));
        run_frame(r3, &mut service, &mut state, &mut map_center);
        assert!(!state.wheel_armed);

        // 5. 静止悬停超过 1.5s -> 解锁滚轮缩放且不再带动外层 ScrollArea
        let mut r4a = egui::RawInput {
            time: Some(0.5),
            ..Default::default()
        };
        r4a.events.push(egui::Event::PointerMoved(map_center));
        run_frame(r4a, &mut service, &mut state, &mut map_center);

        let mut r4b = egui::RawInput {
            time: Some(2.15),
            ..Default::default()
        };
        r4b.events.push(egui::Event::PointerMoved(map_center));
        let offset_before = run_frame(r4b, &mut service, &mut state, &mut map_center);
        assert!(state.wheel_armed, "只读地图静止停留超过 1.5s 后应解锁滚轮");

        let mut r4c = egui::RawInput {
            time: Some(2.2),
            ..Default::default()
        };
        r4c.events.push(egui::Event::PointerMoved(map_center));
        r4c.events.push(egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: Vec2::new(0.0, -60.0),
            modifiers: Modifiers::NONE,
            phase: egui::TouchPhase::Move,
            source: egui::MouseWheelSource::Unknown,
        });
        let offset_armed = run_frame(r4c, &mut service, &mut state, &mut map_center);
        assert!(state.zoom < 13.0);
        assert!((offset_armed - offset_before).abs() < 0.01);
    }

    #[test]
    #[ignore = "需要外网访问开源瓦片与地理编码接口"]
    fn live_winhttp_fetches_tile_and_nominatim() {
        let dir = tempfile::tempdir().unwrap();
        let key = TileKey {
            style: MapStyle::GoldenDark,
            z: 12,
            x: 3369,
            y: 1682,
        };
        let img = fetch_and_decode_tile(dir.path(), key).expect("WinHTTP 拉取黑金瓦片失败");
        assert_eq!(img.size, [256, 256]);
        let hits = geocode_nominatim("上海外滩").expect("Nominatim 地名搜索失败");
        assert!(!hits.is_empty(), "应返回至少一个候选地点");
        println!(
            "LIVE_MAP_OK: tile={:?}, top_hit={} ({:.5}, {:.5})",
            img.size, hits[0].display_name, hits[0].lat, hits[0].lon
        );
    }

    #[test]
    #[ignore = "使用本机 G:\\DCIM 照片副本验证全字段 EXIF 与 GPS 写入回读"]
    fn live_real_photo_copy_roundtrips_batch_exif_and_gps() {
        let src = Path::new(r"G:\DCIM\DSC03926.JPG");
        if !src.exists() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let copy = dir.path().join("sample_copy.jpg");
        fs::copy(src, &copy).unwrap();

        let mut fields = crate::exif_io::read_editable(&copy).unwrap();
        fields.make = "SONY".to_string();
        fields.model = "ILCE-7M4".to_string();
        fields.lens_make = "SONY".to_string();
        fields.lens_model = "FE 35mm F1.4 GM".to_string();
        fields.focal_length = "35".to_string();
        fields.focal_length_35mm = "35".to_string();
        fields.gps_latitude = "31.240123".to_string();
        fields.gps_longitude = "121.490456".to_string();
        fields.gps_altitude = "15.5".to_string();

        crate::exif_io::save_edits(&copy, &fields, false).expect("写入真实相机照片副本失败");
        let after = crate::exif_io::read_editable(&copy).unwrap();
        assert_eq!(after.make, "SONY");
        assert_eq!(after.model, "ILCE-7M4");
        assert_eq!(after.lens_model, "FE 35mm F1.4 GM");
        assert_eq!(after.focal_length, "35");
        assert_eq!(after.focal_length_35mm, "35");
        let lat: f64 = after.gps_latitude.parse().unwrap();
        let lon: f64 = after.gps_longitude.parse().unwrap();
        assert!((lat - 31.240123).abs() < 1e-4);
        assert!((lon - 121.490456).abs() < 1e-4);
        println!(
            "LIVE_EXIF_OK: make={} model={} lens={} focal={}mm gps=({:.6}, {:.6})",
            after.make, after.model, after.lens_model, after.focal_length, lat, lon
        );
    }

    #[test]
    fn fit_points_frames_multiple_cities_with_margin() {
        let mut state = MapViewState::default();
        // 青岛 + 那曲 跨度约 28° 经度、4° 纬度
        state.fit_points(&[(36.09, 120.41), (32.13, 92.02)], 600.0, 276.0);
        assert!(
            state.center_lat > 33.0 && state.center_lat < 35.5,
            "center_lat={}",
            state.center_lat
        );
        assert!(
            state.center_lon > 104.0 && state.center_lon < 108.0,
            "center_lon={}",
            state.center_lon
        );
        assert!(
            state.zoom >= 3.0 && state.zoom <= 6.5,
            "unexpected zoom={}",
            state.zoom
        );

        let mut single = MapViewState::default();
        single.fit_points(&[(36.09, 120.41)], 600.0, 276.0);
        assert!((single.center_lat - 36.09).abs() < 1e-4);
        assert!((single.zoom - 11.0).abs() < 1e-4);

        // 跨越国际日期变更线（斐济 178° 与夏威夷 -158°）：中心必须落在太平洋而非非洲
        let mut pacific = MapViewState::default();
        pacific.fit_points(&[(18.0, 178.0), (21.0, -158.0)], 600.0, 276.0);
        assert!(
            pacific.center_lon > 160.0 || pacific.center_lon < -160.0,
            "unexpected pacific center_lon={}",
            pacific.center_lon
        );
    }
}
