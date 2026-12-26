use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::i18n;
use crate::model::normalized_path_key;
use crate::platform;

const STORE_VERSION: u32 = 1;
const MAX_STORE_BYTES: u64 = 128 * 1024 * 1024;
const MAX_ANNOTATIONS: usize = 100_000;
const MAX_BADGES: usize = 8;
const MAX_TAGS: usize = 24;
const MAX_TEXT_LEN: usize = 256;

/// 选片 / 插件推荐状态（同时服务于内置零依赖自动选片与外部本地/线上 AI 插件）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CullStatus {
    Pick,
    Maybe,
    Reject,
}

impl CullStatus {
    pub fn label(self) -> &'static str {
        match self {
            Self::Pick => i18n::tr("推荐", "Pick"),
            Self::Maybe => i18n::tr("待定", "Maybe"),
            Self::Reject => i18n::tr("废片", "Reject"),
        }
    }
}

/// 绑定在单张媒体上的非破坏性注解（评分、状态、角标、标签、来源插件名）。
/// 绝不修改原始照片文件，仅保存在本地配置目录，供主界面展示、筛选与采纳。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PhotoAnnotation {
    pub path: String,
    #[serde(default)]
    pub source: String,
    #[serde(default)]
    pub status: Option<CullStatus>,
    /// 标准化质量/美学评分（0.0..=10.0）
    #[serde(default)]
    pub score: Option<f32>,
    /// 短角标列表（例如："闭眼"、"疑似糊片"、"连拍最佳"、"过曝"）
    #[serde(default)]
    pub badges: Vec<String>,
    /// 语义/分类标签（供后续筛选或外部工作流使用）
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub note: Option<String>,
    #[serde(default)]
    pub updated_at: u64,
}

impl PhotoAnnotation {
    pub fn sanitized(mut self) -> Option<Self> {
        let path = self.path.trim().to_string();
        if path.is_empty() {
            return None;
        }
        self.path = path;
        let source = self.source.trim().to_string();
        self.source = if source.is_empty() {
            "plugin".to_string()
        } else {
            truncate_chars(&source, 64)
        };
        self.score = self
            .score
            .filter(|s| s.is_finite())
            .map(|s| s.clamp(0.0, 10.0));
        self.badges = self
            .badges
            .into_iter()
            .map(|b| truncate_chars(b.trim(), 24))
            .filter(|b| !b.is_empty())
            .take(MAX_BADGES)
            .collect();
        self.tags = self
            .tags
            .into_iter()
            .map(|t| truncate_chars(t.trim(), 32))
            .filter(|t| !t.is_empty())
            .take(MAX_TAGS)
            .collect();
        self.note = self
            .note
            .map(|n| truncate_chars(n.trim(), MAX_TEXT_LEN))
            .filter(|n| !n.is_empty());
        if self.updated_at == 0 {
            self.updated_at = unix_seconds();
        }
        Some(self)
    }
}

#[derive(Serialize, Deserialize)]
struct StoreFile {
    version: u32,
    items: Vec<PhotoAnnotation>,
}

struct StoreInner {
    by_key: HashMap<String, PhotoAnnotation>,
    dirty: bool,
    revision: u64,
}

static TMP_SEQ: AtomicU64 = AtomicU64::new(1);

/// 线程安全、可持久化且被 UI 与本地插件 API 共享的媒体注解库。
pub struct AnnotationStore {
    path: PathBuf,
    inner: RwLock<StoreInner>,
    save_lock: Mutex<()>,
}

impl AnnotationStore {
    pub fn load() -> Arc<Self> {
        Self::load_from(platform::config_dir().join("annotations.json"))
    }

    pub fn load_from(path: PathBuf) -> Arc<Self> {
        let mut by_key = HashMap::new();
        for item in read_store(&path) {
            if let Some(clean) = item.sanitized() {
                by_key.insert(normalized_path_key(Path::new(&clean.path)), clean);
            }
        }
        Arc::new(Self {
            path,
            inner: RwLock::new(StoreInner {
                by_key,
                dirty: false,
                revision: 1,
            }),
            save_lock: Mutex::new(()),
        })
    }

    pub fn revision(&self) -> u64 {
        self.inner
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .revision
    }

    pub fn len(&self) -> usize {
        self.inner
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .by_key
            .len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn get(&self, path: &Path) -> Option<PhotoAnnotation> {
        let key = normalized_path_key(path);
        self.inner
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .by_key
            .get(&key)
            .cloned()
    }

    pub fn list(&self, source_filter: Option<&str>) -> Vec<PhotoAnnotation> {
        let guard = self.inner.read().unwrap_or_else(|e| e.into_inner());
        guard
            .by_key
            .values()
            .filter(|item| {
                source_filter
                    .map(|src| item.source.eq_ignore_ascii_case(src))
                    .unwrap_or(true)
            })
            .cloned()
            .collect()
    }

    pub fn upsert_many(&self, items: Vec<PhotoAnnotation>) -> usize {
        let mut guard = self.inner.write().unwrap_or_else(|e| e.into_inner());
        let mut accepted = 0usize;
        for raw in items {
            if let Some(clean) = raw.sanitized() {
                let key = normalized_path_key(Path::new(&clean.path));
                if guard.by_key.len() >= MAX_ANNOTATIONS && !guard.by_key.contains_key(&key) {
                    continue;
                }
                guard.by_key.insert(key, clean);
                accepted += 1;
            }
        }
        if accepted > 0 {
            guard.dirty = true;
            guard.revision = guard.revision.wrapping_add(1);
        }
        accepted
    }

    pub fn remove_by_path(&self, path: &Path) -> bool {
        let key = normalized_path_key(path);
        let mut guard = self.inner.write().unwrap_or_else(|e| e.into_inner());
        let removed = guard.by_key.remove(&key).is_some();
        if removed {
            guard.dirty = true;
            guard.revision = guard.revision.wrapping_add(1);
        }
        removed
    }

    pub fn clear_source(&self, source: &str) -> usize {
        let mut guard = self.inner.write().unwrap_or_else(|e| e.into_inner());
        let before = guard.by_key.len();
        guard
            .by_key
            .retain(|_, item| !item.source.eq_ignore_ascii_case(source));
        let removed = before.saturating_sub(guard.by_key.len());
        if removed > 0 {
            guard.dirty = true;
            guard.revision = guard.revision.wrapping_add(1);
        }
        removed
    }

    pub fn clear_all(&self) -> usize {
        let _save_guard = self.save_lock.lock().unwrap_or_else(|e| e.into_inner());
        let mut guard = self.inner.write().unwrap_or_else(|e| e.into_inner());
        let count = guard.by_key.len();
        guard.by_key.clear();
        guard.dirty = false;
        guard.revision = guard.revision.wrapping_add(1);
        let _ = fs::remove_file(&self.path);
        count
    }

    pub fn save(&self) {
        let _save_guard = self.save_lock.lock().unwrap_or_else(|e| e.into_inner());
        let (snap_rev, mut snapshot) = {
            let guard = self.inner.read().unwrap_or_else(|e| e.into_inner());
            if !guard.dirty {
                return;
            }
            (
                guard.revision,
                guard.by_key.values().cloned().collect::<Vec<_>>(),
            )
        };
        let bytes = loop {
            let payload = StoreFile {
                version: STORE_VERSION,
                items: snapshot.clone(),
            };
            let Ok(encoded) = serde_json::to_vec(&payload) else {
                return;
            };
            if (encoded.len() as u64) <= MAX_STORE_BYTES || snapshot.is_empty() {
                break encoded;
            }
            snapshot.sort_by_key(|item| std::cmp::Reverse(item.updated_at));
            snapshot.truncate(snapshot.len() * 3 / 4);
        };
        let Some(parent) = self.path.parent() else {
            return;
        };
        if fs::create_dir_all(parent).is_err() {
            return;
        }
        let seq = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let temporary = self
            .path
            .with_extension(format!("tmp-{}-{seq}", std::process::id()));
        if write_private_file(&temporary, &bytes).is_err() {
            let _ = fs::remove_file(&temporary);
            return;
        }
        if fs::rename(&temporary, &self.path).is_ok() {
            let mut guard = self.inner.write().unwrap_or_else(|e| e.into_inner());
            if guard.revision == snap_rev {
                guard.dirty = false;
            }
        } else {
            let _ = fs::remove_file(&temporary);
        }
    }
}

fn write_private_file(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    let mut opts = fs::OpenOptions::new();
    opts.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let mut file = opts.open(path)?;
    file.write_all(bytes)?;
    file.sync_all()
}

fn read_store(path: &Path) -> Vec<PhotoAnnotation> {
    let Ok(meta) = fs::metadata(path) else {
        return Vec::new();
    };
    if meta.len() > MAX_STORE_BYTES {
        return Vec::new();
    }
    let Ok(bytes) = fs::read(path) else {
        return Vec::new();
    };
    let Ok(file) = serde_json::from_slice::<StoreFile>(&bytes) else {
        return Vec::new();
    };
    if file.version != STORE_VERSION {
        return Vec::new();
    }
    file.items
}

fn truncate_chars(text: &str, max_chars: usize) -> String {
    text.chars().take(max_chars).collect()
}

fn unix_seconds() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|v| v.as_secs())
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn annotation_store_upserts_filters_and_persists() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("annotations.json");
        let store = AnnotationStore::load_from(file.clone());
        let accepted = store.upsert_many(vec![
            PhotoAnnotation {
                path: "D:/photos/a.jpg".to_string(),
                source: "ai-blink-plugin".to_string(),
                status: Some(CullStatus::Reject),
                score: Some(12.5),
                badges: vec!["闭眼".to_string(), "   ".to_string()],
                tags: vec!["portrait".to_string()],
                note: Some("眼睛闭合".to_string()),
                updated_at: 0,
            },
            PhotoAnnotation {
                path: "D:/photos/b.jpg".to_string(),
                source: "builtin:auto-cull".to_string(),
                status: Some(CullStatus::Pick),
                score: Some(8.6),
                badges: vec!["连拍最佳".to_string()],
                tags: vec![],
                note: None,
                updated_at: 0,
            },
        ]);
        assert_eq!(accepted, 2);
        let a = store.get(Path::new("D:/photos/a.jpg")).unwrap();
        assert_eq!(a.score, Some(10.0));
        assert_eq!(a.badges, vec!["闭眼"]);
        assert_eq!(store.list(Some("ai-blink-plugin")).len(), 1);
        store.save();

        let reloaded = AnnotationStore::load_from(file);
        assert_eq!(reloaded.len(), 2);
        assert_eq!(
            reloaded.get(Path::new("D:/photos/b.jpg")).unwrap().status,
            Some(CullStatus::Pick)
        );
        assert_eq!(reloaded.clear_source("ai-blink-plugin"), 1);
        assert_eq!(reloaded.len(), 1);

        // NaN / 非有限评分必须被清理为 None，避免污染 JSON 序列化
        let nan_item = PhotoAnnotation {
            path: "D:/photos/c.jpg".to_string(),
            source: "test".to_string(),
            status: None,
            score: Some(f32::NAN),
            badges: vec![],
            tags: vec![],
            note: None,
            updated_at: 0,
        }
        .sanitized()
        .unwrap();
        assert_eq!(nan_item.score, None);

        #[cfg(target_os = "windows")]
        {
            let win_store = AnnotationStore::load_from(dir.path().join("win_ann.json"));
            win_store.upsert_many(vec![PhotoAnnotation {
                path: "D:/Photos/IMG_001.JPG".to_string(),
                source: "py".to_string(),
                status: Some(CullStatus::Pick),
                score: Some(9.0),
                badges: vec![],
                tags: vec![],
                note: None,
                updated_at: 0,
            }]);
            assert!(win_store.get(Path::new(r"d:\photos\img_001.jpg")).is_some());
            assert!(win_store.remove_by_path(Path::new(r"D:\Photos\IMG_001.JPG")));
            assert!(win_store.is_empty());
        }
    }
}
