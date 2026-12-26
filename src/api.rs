use std::collections::HashMap;
use std::hash::{BuildHasher, Hasher};
use std::io::Read;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, RwLock};
use std::thread::JoinHandle;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use tiny_http::{Header, Method, Request, Response, Server, StatusCode};

use crate::annotations::{AnnotationStore, PhotoAnnotation};
use crate::model::{MediaEntry, MediaKind, format_datetime};

const DEFAULT_LIMIT: usize = 200;
const MAX_LIMIT: usize = 1000;
const MAX_BODY_BYTES: usize = 4 * 1024 * 1024;
const MAX_CONCURRENT_API_REQUESTS: usize = 8;

#[derive(Clone, Serialize)]
pub struct ApiFile {
    pub path: String,
    pub name: String,
    pub kind: String,
    pub format: String,
    pub size: u64,
    pub modified: Option<String>,
    pub resolution: Option<String>,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub camera: Option<String>,
    pub lens: Option<String>,
    pub taken_at: Option<String>,
    pub iso: Option<u32>,
    pub aperture: Option<f64>,
    pub exposure_time: Option<f64>,
    pub focal_length: Option<f64>,
    pub gps: Option<(f64, f64)>,
    pub codec: Option<String>,
    pub container: Option<String>,
    pub fps: Option<f64>,
    pub duration_secs: Option<f64>,
    pub read_error: Option<String>,
    pub selected: bool,
    pub favorite: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub annotation: Option<PhotoAnnotation>,
}

impl ApiFile {
    pub(crate) fn from_entry(
        entry: &MediaEntry,
        selected: bool,
        favorite: bool,
        annotation: Option<PhotoAnnotation>,
    ) -> Self {
        let image = entry.image.as_ref();
        let video = entry.video.as_ref();
        ApiFile {
            path: entry.path.to_string_lossy().into_owned(),
            name: entry.name.clone(),
            kind: match entry.kind {
                MediaKind::Image => "image".to_string(),
                MediaKind::Video => "video".to_string(),
            },
            format: entry.format_label(),
            size: entry.size,
            modified: entry.modified.map(|value| value.to_rfc3339()),
            resolution: entry.resolution_label(),
            width: image
                .and_then(|i| i.width)
                .or_else(|| video.and_then(|v| v.width)),
            height: image
                .and_then(|i| i.height)
                .or_else(|| video.and_then(|v| v.height)),
            camera: entry.camera_label(),
            lens: image.and_then(|i| i.lens.clone()),
            taken_at: entry.taken_at().map(|value| format_datetime(&value)),
            iso: image.and_then(|i| i.iso),
            aperture: image.and_then(|i| i.f_number),
            exposure_time: image.and_then(|i| i.exposure_time),
            focal_length: image.and_then(|i| i.focal_length),
            gps: image
                .and_then(|i| i.gps)
                .or_else(|| video.and_then(|v| v.gps)),
            codec: video.and_then(|v| v.codec.clone()),
            container: video.and_then(|v| v.container.clone()),
            fps: video.and_then(|v| v.fps),
            duration_secs: video.and_then(|v| v.duration_secs),
            read_error: entry.read_error.clone(),
            selected,
            favorite,
            annotation,
        }
    }
}

#[derive(Clone, Serialize)]
pub struct ApiFolder {
    pub id: u64,
    pub path: String,
    pub scanning: bool,
    pub active: bool,
    pub files: Vec<ApiFile>,
}

#[derive(Clone, Serialize)]
struct ApiFolderSummary {
    id: u64,
    path: String,
    scanning: bool,
    active: bool,
    file_count: usize,
}

#[derive(Clone, Serialize)]
struct ApiSelection {
    folder_id: Option<u64>,
    folder_path: Option<String>,
    selected: Vec<ApiFile>,
}

#[derive(Default)]
pub struct ApiRegistry {
    folders: RwLock<Vec<ApiFolder>>,
}

impl ApiRegistry {
    pub fn publish(&self, folders: Vec<ApiFolder>) {
        let mut guard = self
            .folders
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        *guard = folders;
    }

    fn summaries(&self) -> Vec<ApiFolderSummary> {
        let guard = self
            .folders
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        guard
            .iter()
            .map(|folder| ApiFolderSummary {
                id: folder.id,
                path: folder.path.clone(),
                scanning: folder.scanning,
                active: folder.active,
                file_count: folder.files.len(),
            })
            .collect()
    }

    fn selection(&self, annotations: &AnnotationStore) -> ApiSelection {
        let guard = self
            .folders
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let Some(active) = guard.iter().find(|f| f.active) else {
            return ApiSelection {
                folder_id: None,
                folder_path: None,
                selected: Vec::new(),
            };
        };
        let selected = active
            .files
            .iter()
            .filter(|f| f.selected)
            .cloned()
            .map(|mut f| {
                f.annotation = annotations.get(Path::new(&f.path));
                f
            })
            .collect();
        ApiSelection {
            folder_id: Some(active.id),
            folder_path: Some(active.path.clone()),
            selected,
        }
    }

    fn files(
        &self,
        folder: Option<u64>,
        query: &str,
        kind: Option<&str>,
        limit: usize,
        offset: usize,
        annotations: &AnnotationStore,
    ) -> Option<(usize, Vec<ApiFile>)> {
        let guard = self
            .folders
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let folders: Vec<&ApiFolder> = match folder {
            Some(id) => {
                let found = guard.iter().find(|item| item.id == id)?;
                vec![found]
            }
            None => guard.iter().collect(),
        };
        let needle = query.to_lowercase();
        let mut total = 0usize;
        let mut files = Vec::new();
        for item in folders {
            for file in &item.files {
                if let Some(kind) = kind
                    && !file.kind.eq_ignore_ascii_case(kind)
                {
                    continue;
                }
                if !needle.is_empty() && !matches_query(file, &needle) {
                    continue;
                }
                if total >= offset && files.len() < limit {
                    let mut cloned = file.clone();
                    cloned.annotation = annotations.get(Path::new(&cloned.path));
                    files.push(cloned);
                }
                total += 1;
            }
        }
        Some((total, files))
    }

    fn file(&self, path: &str, annotations: &AnnotationStore) -> Option<ApiFile> {
        let guard = self
            .folders
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        guard
            .iter()
            .flat_map(|folder| folder.files.iter())
            .find(|file| same_path_str(&file.path, path))
            .cloned()
            .map(|mut f| {
                f.annotation = annotations.get(Path::new(&f.path));
                f
            })
    }

    fn resolve_path(&self, path: &str) -> Option<String> {
        let guard = self
            .folders
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        guard
            .iter()
            .flat_map(|folder| folder.files.iter())
            .find(|file| same_path_str(&file.path, path))
            .map(|file| file.path.clone())
    }
}

fn same_path_str(left: &str, right: &str) -> bool {
    if cfg!(windows) {
        left.replace('/', "\\")
            .eq_ignore_ascii_case(&right.replace('/', "\\"))
    } else {
        left == right
    }
}

fn matches_query(file: &ApiFile, needle: &str) -> bool {
    file.name.to_lowercase().contains(needle)
        || file.path.to_lowercase().contains(needle)
        || file
            .camera
            .as_deref()
            .map(|value| value.to_lowercase().contains(needle))
            .unwrap_or(false)
        || file
            .lens
            .as_deref()
            .map(|value| value.to_lowercase().contains(needle))
            .unwrap_or(false)
}

#[derive(Deserialize)]
#[serde(untagged)]
enum AnnotationPostBody {
    Wrapped { items: Vec<PhotoAnnotation> },
    List(Vec<PhotoAnnotation>),
    Single(PhotoAnnotation),
}

impl AnnotationPostBody {
    fn into_vec(self) -> Vec<PhotoAnnotation> {
        match self {
            Self::Wrapped { items } => items,
            Self::List(items) => items,
            Self::Single(item) => vec![item],
        }
    }
}

pub struct ApiServer {
    server: Arc<Server>,
    stop: Arc<AtomicBool>,
    join: Option<JoinHandle<()>>,
    pub port: u16,
    pub allow_annotations_write: bool,
}

impl ApiServer {
    pub fn start(
        port: u16,
        token: String,
        allow_annotations_write: bool,
        registry: Arc<ApiRegistry>,
        annotations: Arc<AnnotationStore>,
    ) -> Result<Self, String> {
        let server = Arc::new(
            Server::http(("127.0.0.1", port))
                .map_err(|error| format!("无法监听 127.0.0.1:{port}：{error}"))?,
        );
        let thread_server = server.clone();
        let stop = Arc::new(AtomicBool::new(false));
        let thread_stop = stop.clone();
        let inflight = Arc::new(AtomicUsize::new(0));
        let join = std::thread::Builder::new()
            .name("exif-api".to_string())
            .spawn(move || {
                while !thread_stop.load(Ordering::Relaxed) {
                    let request = match thread_server.recv() {
                        Ok(req) => req,
                        Err(_) => break,
                    };
                    if thread_stop.load(Ordering::Relaxed) {
                        break;
                    }
                    let current = inflight.fetch_add(1, Ordering::AcqRel);
                    if current >= MAX_CONCURRENT_API_REQUESTS {
                        inflight.fetch_sub(1, Ordering::AcqRel);
                        respond_json(
                            request,
                            503,
                            &serde_json::json!({"error": "busy: too many concurrent requests"}),
                        );
                        continue;
                    }
                    let tok = token.clone();
                    let reg = registry.clone();
                    let ann = annotations.clone();
                    let count = inflight.clone();
                    let spawned = std::thread::Builder::new()
                        .name("exif-api-req".to_string())
                        .spawn(move || {
                            struct Decrement(Arc<AtomicUsize>);
                            impl Drop for Decrement {
                                fn drop(&mut self) {
                                    self.0.fetch_sub(1, Ordering::AcqRel);
                                }
                            }
                            let _guard = Decrement(count);
                            handle_request(request, &tok, allow_annotations_write, &reg, &ann);
                        });
                    if spawned.is_err() {
                        inflight.fetch_sub(1, Ordering::AcqRel);
                    }
                }
            })
            .map_err(|error| format!("无法启动 API 线程：{error}"))?;
        Ok(Self {
            server,
            stop,
            join: Some(join),
            port,
            allow_annotations_write,
        })
    }
}

impl Drop for ApiServer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        self.server.unblock();
        if let Some(join) = self.join.take() {
            let _ = join.join();
        }
    }
}

fn handle_request(
    mut request: Request,
    token: &str,
    allow_write: bool,
    registry: &ApiRegistry,
    annotations: &AnnotationStore,
) {
    if !authorized(&request, token) {
        let response = Response::from_string("{\"error\":\"unauthorized\"}")
            .with_status_code(StatusCode(401))
            .with_header(json_header())
            .with_header(no_store_header())
            .with_header(
                Header::from_bytes("WWW-Authenticate", "Bearer").expect("static auth header"),
            );
        let _ = request.respond(response);
        return;
    }

    let method = request.method().clone();
    let (path, query) = split_url(request.url());
    let path = path.to_string();

    match (method, path.as_str()) {
        (Method::Get, "/v1/ping") => respond_json(
            request,
            200,
            &serde_json::json!({
                "ok": true,
                "name": "Lumina EXIF",
                "version": env!("CARGO_PKG_VERSION"),
                "protocol": "lumina-plugin/1",
                "capabilities": {
                    "read_metadata": true,
                    "read_selection": true,
                    "read_annotations": true,
                    "write_annotations": allow_write,
                    "modify_original_files": false
                }
            }),
        ),
        (Method::Get, "/v1/folders") => respond_json(
            request,
            200,
            &serde_json::json!({"folders": registry.summaries()}),
        ),
        (Method::Get, "/v1/selection") => {
            respond_json(request, 200, &registry.selection(annotations))
        }
        (Method::Get, "/v1/files") => {
            let folder = match query.get("folder") {
                Some(raw) => match raw.parse::<u64>() {
                    Ok(id) => Some(id),
                    Err(_) => {
                        respond_json(
                            request,
                            400,
                            &serde_json::json!({"error": "invalid folder parameter"}),
                        );
                        return;
                    }
                },
                None => None,
            };
            let kind = match query.get("kind").map(|v| v.to_ascii_lowercase()) {
                Some(ref k) if k == "image" || k == "video" => Some(k.clone()),
                Some(_) => {
                    respond_json(
                        request,
                        400,
                        &serde_json::json!({"error": "invalid kind parameter (expected image|video)"}),
                    );
                    return;
                }
                None => None,
            };
            let text = query.get("q").cloned().unwrap_or_default();
            let limit = query
                .get("limit")
                .and_then(|value| value.parse().ok())
                .unwrap_or(DEFAULT_LIMIT)
                .clamp(1, MAX_LIMIT);
            let offset = query
                .get("offset")
                .and_then(|value| value.parse().ok())
                .unwrap_or(0);
            match registry.files(folder, &text, kind.as_deref(), limit, offset, annotations) {
                Some((total, files)) => respond_json(
                    request,
                    200,
                    &serde_json::json!({"total": total, "files": files}),
                ),
                None => respond_json(request, 404, &serde_json::json!({"error": "文件夹不存在"})),
            }
        }
        (Method::Get, "/v1/file") => {
            let Some(file_path) = query.get("path") else {
                respond_json(
                    request,
                    400,
                    &serde_json::json!({"error": "缺少 path 参数"}),
                );
                return;
            };
            match registry.file(file_path, annotations) {
                Some(file) => respond_json(request, 200, &serde_json::json!({"file": file})),
                None => respond_json(
                    request,
                    404,
                    &serde_json::json!({"error": "文件不在当前打开的文件夹中"}),
                ),
            }
        }
        (Method::Get, "/v1/annotations") => {
            let source = query.get("source").map(String::as_str);
            let items = annotations.list(source);
            respond_json(
                request,
                200,
                &serde_json::json!({
                    "total": items.len(),
                    "items": items
                }),
            );
        }
        (Method::Post, "/v1/annotations") => {
            if !allow_write {
                respond_json(
                    request,
                    403,
                    &serde_json::json!({"error": "插件注解写入未启用（请在设置 → 本地 API 开启）"}),
                );
                return;
            }
            let body = match read_limited_body(&mut request, MAX_BODY_BYTES) {
                Ok(bytes) => bytes,
                Err((status, msg)) => {
                    respond_json(request, status, &serde_json::json!({"error": msg}));
                    return;
                }
            };
            let parsed: AnnotationPostBody = match serde_json::from_slice(&body) {
                Ok(v) => v,
                Err(err) => {
                    respond_json(
                        request,
                        400,
                        &serde_json::json!({"error": format!("JSON 解析失败：{err}")}),
                    );
                    return;
                }
            };
            let incoming = parsed.into_vec();
            let mut valid = Vec::with_capacity(incoming.len());
            let mut rejected = 0usize;
            for mut item in incoming {
                if let Some(canonical_path) = registry.resolve_path(&item.path) {
                    item.path = canonical_path;
                    valid.push(item);
                } else {
                    rejected += 1;
                }
            }
            let accepted = annotations.upsert_many(valid);
            if accepted > 0 {
                annotations.save();
            }
            respond_json(
                request,
                200,
                &serde_json::json!({
                    "ok": true,
                    "accepted": accepted,
                    "rejected": rejected
                }),
            );
        }
        (Method::Delete, "/v1/annotations") => {
            if !allow_write {
                respond_json(
                    request,
                    403,
                    &serde_json::json!({"error": "插件注解写入未启用（请在设置 → 本地 API 开启）"}),
                );
                return;
            }
            let removed =
                if let Some(file_path) = query.get("path").filter(|s| !s.trim().is_empty()) {
                    let target = registry
                        .resolve_path(file_path)
                        .unwrap_or_else(|| file_path.clone());
                    usize::from(annotations.remove_by_path(Path::new(&target)))
                } else if let Some(source) = query.get("source").filter(|s| !s.trim().is_empty()) {
                    annotations.clear_source(source)
                } else if query.get("all").is_some_and(|v| v == "true" || v == "1") {
                    annotations.clear_all()
                } else {
                    respond_json(
                        request,
                        400,
                        &serde_json::json!({"error": "请指定 path、source 或 all=true 参数"}),
                    );
                    return;
                };
            annotations.save();
            respond_json(
                request,
                200,
                &serde_json::json!({
                    "ok": true,
                    "removed": removed
                }),
            );
        }
        (Method::Get | Method::Post | Method::Delete, _) => {
            respond_json(request, 404, &serde_json::json!({"error": "未知接口"}));
        }
        _ => respond_json(
            request,
            405,
            &serde_json::json!({"error": "仅支持 GET / POST / DELETE"}),
        ),
    }
}

fn read_limited_body(request: &mut Request, limit: usize) -> Result<Vec<u8>, (u16, String)> {
    let mut buf = Vec::new();
    let mut reader = request.as_reader().take((limit + 1) as u64);
    reader
        .read_to_end(&mut buf)
        .map_err(|e| (400, format!("读取请求体失败：{e}")))?;
    if buf.len() > limit {
        return Err((
            413,
            format!("请求体超出上限（最大 {} MB）", limit / (1024 * 1024)),
        ));
    }
    Ok(buf)
}

fn authorized(request: &Request, token: &str) -> bool {
    request
        .headers()
        .iter()
        .find(|header| header.field.equiv("Authorization"))
        .and_then(|header| header.value.as_str().strip_prefix("Bearer "))
        .map(|provided| constant_time_eq(token.as_bytes(), provided.trim().as_bytes()))
        .unwrap_or(false)
}

fn constant_time_eq(expected: &[u8], provided: &[u8]) -> bool {
    if expected.len() != provided.len() {
        return false;
    }
    let mut difference = 0u8;
    for (left, right) in expected.iter().zip(provided) {
        difference |= left ^ right;
    }
    difference == 0
}

fn respond_json(request: Request, status: u16, value: &impl Serialize) {
    let body = serde_json::to_string(value)
        .unwrap_or_else(|_| "{\"error\":\"serialization failed\"}".to_string());
    let response = Response::from_string(body)
        .with_status_code(StatusCode(status))
        .with_header(json_header())
        .with_header(no_store_header())
        .with_header(
            Header::from_bytes("X-Content-Type-Options", "nosniff")
                .expect("static security header"),
        );
    let _ = request.respond(response);
}

fn json_header() -> Header {
    Header::from_bytes("Content-Type", "application/json; charset=utf-8")
        .expect("static content type")
}

fn no_store_header() -> Header {
    Header::from_bytes("Cache-Control", "no-store").expect("static cache header")
}

fn split_url(url: &str) -> (&str, HashMap<String, String>) {
    let (path, raw_query) = url.split_once('?').unwrap_or((url, ""));
    let mut query = HashMap::new();
    for pair in raw_query.split('&').filter(|pair| !pair.is_empty()) {
        let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
        query.insert(percent_decode(key), percent_decode(value));
    }
    (path, query)
}

fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        match bytes[index] {
            b'%' if index + 2 < bytes.len() => {
                if let (Some(high), Some(low)) = (hex(bytes[index + 1]), hex(bytes[index + 2])) {
                    out.push(high * 16 + low);
                    index += 3;
                    continue;
                }
                out.push(bytes[index]);
            }
            b'+' => out.push(b' '),
            byte => out.push(byte),
        }
        index += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn hex(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

pub fn generate_token() -> String {
    let mut bytes = [0u8; 32];
    if getrandom::fill(&mut bytes).is_err() {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|value| value.as_nanos())
            .unwrap_or(0);
        for chunk in 0..4 {
            let mut hasher = std::collections::hash_map::RandomState::new().build_hasher();
            hasher.write_u128(now);
            hasher.write_u32(std::process::id());
            hasher.write_usize(chunk);
            let value = hasher.finish().to_le_bytes();
            bytes[chunk * 8..chunk * 8 + 8].copy_from_slice(&value);
        }
    }
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_query_values() {
        let (path, query) = split_url("/v1/file?path=C%3A%5CPhotos%5Ca%20b.jpg&x=1");
        assert_eq!(path, "/v1/file");
        assert_eq!(
            query.get("path").map(String::as_str),
            Some(r"C:\Photos\a b.jpg")
        );
    }

    #[test]
    fn compares_tokens_without_prefix_match() {
        assert!(constant_time_eq(b"abc", b"abc"));
        assert!(!constant_time_eq(b"abc", b"abd"));
        assert!(!constant_time_eq(b"abc", b"ab"));
    }

    #[test]
    fn generates_stable_length_tokens() {
        let token = generate_token();
        assert_eq!(token.len(), 64);
        assert!(token.chars().all(|value| value.is_ascii_hexdigit()));
        assert_ne!(token, generate_token());
    }

    #[test]
    fn parses_all_annotation_post_shapes() {
        let single: AnnotationPostBody = serde_json::from_str(
            r#"{"path":"D:/p/a.jpg","source":"ollama","status":"pick","score":9.1,"badges":["构图佳"]}"#,
        )
        .unwrap();
        assert_eq!(single.into_vec().len(), 1);

        let wrapped: AnnotationPostBody = serde_json::from_str(
            r#"{"items":[{"path":"D:/p/a.jpg","source":"onnx","status":"reject","badges":["闭眼"]}]}"#,
        )
        .unwrap();
        assert_eq!(wrapped.into_vec().len(), 1);
    }
}
