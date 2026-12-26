use std::path::{Path, PathBuf};
use std::process::Command;

use crate::i18n;

const APP_DIR: &str = "exif-studio";

pub fn config_dir() -> PathBuf {
    dirs::config_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join(APP_DIR)
}

pub fn default_cache_dir() -> PathBuf {
    dirs::cache_dir()
        .unwrap_or_else(std::env::temp_dir)
        .join(APP_DIR)
}

pub fn cjk_font_candidates() -> &'static [&'static str] {
    #[cfg(target_os = "windows")]
    {
        &[
            // 优先使用清晰的现代无衬线字体，避免低字号下等线发虚
            r"C:\Windows\Fonts\msyh.ttc",
            r"C:\Windows\Fonts\msyh.ttf",
            r"C:\Windows\Fonts\Deng.ttf",
            r"C:\Windows\Fonts\simhei.ttf",
        ]
    }
    #[cfg(target_os = "macos")]
    {
        &[
            "/System/Library/Fonts/PingFang.ttc",
            "/System/Library/Fonts/STHeiti Light.ttc",
            "/System/Library/Fonts/Hiragino Sans GB.ttc",
            "/Library/Fonts/Arial Unicode.ttf",
        ]
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        &[
            "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc",
            "/usr/share/fonts/truetype/noto/NotoSansCJK-Regular.ttc",
            "/usr/share/fonts/google-noto-cjk/NotoSansCJK-Regular.ttc",
            "/usr/share/fonts/truetype/wqy/wqy-microhei.ttc",
            "/usr/share/fonts/truetype/wqy/wqy-zenhei.ttc",
            "/usr/share/fonts/opentype/noto/NotoSansCJKsc-Regular.otf",
        ]
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos", unix)))]
    {
        &[]
    }
}

pub(crate) fn clean_windows_path(path: &Path) -> String {
    let raw = path.to_string_lossy();
    clean_windows_path_str(&raw)
}

fn clean_windows_path_str(raw: &str) -> String {
    if let Some(rest) = raw
        .strip_prefix(r"\\?\UNC\")
        .or_else(|| raw.strip_prefix(r"\\?\unc\"))
    {
        format!(r"\\{rest}")
    } else if let Some(rest) = raw.strip_prefix(r"\\?\") {
        rest.to_string()
    } else {
        raw.to_string()
    }
}

fn is_unc_path_str(cleaned: &str) -> bool {
    cleaned.starts_with(r"\\") || cleaned.starts_with("//")
}

#[cfg(target_os = "windows")]
fn windows_drive_root(cleaned: &str) -> Option<String> {
    let bytes = cleaned.as_bytes();
    if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        Some(format!(r"{}:\", (bytes[0] as char).to_ascii_uppercase()))
    } else {
        None
    }
}

/// 判断目标路径所在卷是否支持系统回收站（避免 Windows 对 SMB/SD 卡静默永久删除）。
pub fn supports_trash(path: &Path) -> bool {
    #[cfg(target_os = "windows")]
    {
        use std::mem::size_of;
        use windows::Win32::UI::Shell::{SHQUERYRBINFO, SHQueryRecycleBinW};
        use windows::core::HSTRING;

        let abs = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
        let cleaned = clean_windows_path(&abs);
        if is_unc_path_str(&cleaned) {
            return false;
        }
        let Some(root) = windows_drive_root(&cleaned) else {
            return false;
        };
        let root_w = HSTRING::from(root);
        let mut info = SHQUERYRBINFO {
            cbSize: size_of::<SHQUERYRBINFO>() as u32,
            ..Default::default()
        };
        unsafe { SHQueryRecycleBinW(&root_w, &mut info).is_ok() }
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = path;
        true
    }
}

pub fn reveal_in_file_manager(path: &Path) {
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        let abs = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
        let cleaned = clean_windows_path(&abs).replace('"', "");
        let _ = Command::new("explorer")
            .raw_arg(format!("/select,\"{cleaned}\""))
            .spawn();
    }
    #[cfg(target_os = "macos")]
    {
        let _ = Command::new("open").args(["-R", "--"]).arg(path).spawn();
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let target = path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        let _ = Command::new("xdg-open").arg("--").arg(target).spawn();
    }
}

pub fn open_directory(path: &Path) {
    #[cfg(target_os = "windows")]
    {
        let cleaned = clean_windows_path(path);
        let _ = Command::new("explorer").arg(cleaned).spawn();
    }
    #[cfg(target_os = "macos")]
    {
        let _ = Command::new("open").arg("--").arg(path).spawn();
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let _ = Command::new("xdg-open").arg("--").arg(path).spawn();
    }
}

pub fn open_file(path: &Path) {
    #[cfg(target_os = "windows")]
    {
        let cleaned = clean_windows_path(path);
        let _ = Command::new("explorer").arg(cleaned).spawn();
    }
    #[cfg(target_os = "macos")]
    {
        let _ = Command::new("open").arg("--").arg(path).spawn();
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let _ = Command::new("xdg-open").arg("--").arg(path).spawn();
    }
}

/// 将文件移入系统回收站（安全可恢复）；不支持回收站的卷（SMB/SD/U盘）明确拒绝而不静默硬删。
pub fn move_to_trash(path: &Path) -> Result<(), String> {
    if !path.exists() {
        return Err(i18n::tr("文件不存在", "File does not exist").to_string());
    }
    #[cfg(target_os = "windows")]
    {
        use windows::Win32::System::Com::{
            CLSCTX_ALL, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize,
        };
        use windows::Win32::UI::Shell::{
            FOF_NO_UI, FOFX_RECYCLEONDELETE, FileOperation, IFileOperation, IShellItem,
            SHCreateItemFromParsingName,
        };
        use windows::core::HSTRING;

        if !supports_trash(path) {
            return Err(i18n::tr(
                "该路径所在卷（网络共享或移动存储）不支持系统回收站，已中止以防永久删除；请改用安全隔离文件夹",
                "This volume (network share or removable drive) does not support the Recycle Bin; aborted to prevent permanent deletion. Use the quarantine folder instead.",
            )
            .to_string());
        }

        struct ComGuard(bool);
        impl Drop for ComGuard {
            fn drop(&mut self) {
                if self.0 {
                    unsafe { CoUninitialize() };
                }
            }
        }

        let abs = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
        let cleaned = clean_windows_path(&abs);
        let wide = HSTRING::from(cleaned);
        unsafe {
            let init = CoInitializeEx(None, COINIT_APARTMENTTHREADED).is_ok();
            let _com = ComGuard(init);
            let op: IFileOperation = CoCreateInstance(&FileOperation, None, CLSCTX_ALL)
                .map_err(|e| format!("无法初始化系统回收站组件：{e}"))?;
            op.SetOperationFlags(FOFX_RECYCLEONDELETE | FOF_NO_UI)
                .map_err(|e| format!("无法配置回收站操作标志：{e}"))?;
            let item: IShellItem = SHCreateItemFromParsingName(&wide, None)
                .map_err(|e| format!("无法定位待删除文件：{e}"))?;
            op.DeleteItem(&item, None)
                .map_err(|e| format!("无法将文件加入回收站队列：{e}"))?;
            op.PerformOperations()
                .map_err(|e| format!("移入回收站失败（已拒绝永久删除）：{e}"))?;
            let aborted = op
                .GetAnyOperationsAborted()
                .map(|b| b.as_bool())
                .unwrap_or(false);
            if aborted {
                return Err(i18n::tr(
                    "移入回收站操作被系统中止（可能不支持回收站）",
                    "Move to Recycle Bin was aborted by the system",
                )
                .to_string());
            }
        }
        Ok(())
    }
    #[cfg(target_os = "macos")]
    {
        let Some(home) = dirs::home_dir() else {
            return Err("无法定位用户目录".to_string());
        };
        let trash = home.join(".Trash");
        move_into_dir_unique(path, &trash, None)
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let status = Command::new("gio").args(["trash", "--"]).arg(path).status();
        if let Ok(s) = status
            && s.success()
        {
            return Ok(());
        }
        let Some(data_local) = dirs::data_local_dir() else {
            return Err("无法定位系统回收站目录".to_string());
        };
        let trash_root = data_local.join("Trash");
        let trash_files = trash_root.join("files");
        let trash_info = trash_root.join("info");
        move_into_dir_unique(path, &trash_files, Some(&trash_info))
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos", unix)))]
    {
        let _ = path;
        Err("当前平台暂不支持系统回收站".to_string())
    }
}

#[cfg(unix)]
fn move_into_dir_unique(src: &Path, dir: &Path, info_dir: Option<&Path>) -> Result<(), String> {
    std::fs::create_dir_all(dir).map_err(|e| format!("无法访问回收站目录：{e}"))?;
    if let Some(info_dir) = info_dir {
        std::fs::create_dir_all(info_dir).map_err(|e| format!("无法访问回收站信息目录：{e}"))?;
    }
    let name = src.file_name().ok_or_else(|| "无效文件名".to_string())?;
    let mut target = dir.join(name);
    if target.exists() {
        let stem = src
            .file_stem()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_else(|| "file".to_string());
        let ext = src.extension().map(|e| e.to_string_lossy().to_string());
        let mut found = None;
        for i in 1..10_000u32 {
            let candidate = match &ext {
                Some(ext) => dir.join(format!("{stem}_{i}.{ext}")),
                None => dir.join(format!("{stem}_{i}")),
            };
            if !candidate.exists() {
                found = Some(candidate);
                break;
            }
        }
        target = found.ok_or_else(|| "回收站存在过多同名文件，已中止".to_string())?;
    }
    if let Some(info_dir) = info_dir
        && let Some(file_name) = target.file_name().and_then(|n| n.to_str())
    {
        let abs = std::path::absolute(src).unwrap_or_else(|_| src.to_path_buf());
        let encoded_path = percent_encode_path(&abs);
        let deleted_at = chrono::Local::now().format("%Y-%m-%dT%H:%M:%S");
        let trashinfo = format!("[Trash Info]\nPath={encoded_path}\nDeletionDate={deleted_at}\n");
        let info_path = info_dir.join(format!("{file_name}.trashinfo"));
        let _ = std::fs::write(&info_path, trashinfo);
    }
    match std::fs::rename(src, &target) {
        Ok(()) => Ok(()),
        Err(_) => {
            if let Err(err) = std::fs::copy(src, &target) {
                let _ = std::fs::remove_file(&target);
                return Err(format!("移入回收站失败：{err}"));
            }
            if let Err(err) = std::fs::remove_file(src) {
                let _ = std::fs::remove_file(&target);
                return Err(format!("移入回收站失败：{err}"));
            }
            Ok(())
        }
    }
}

#[cfg(unix)]
fn percent_encode_path(path: &Path) -> String {
    let mut out = String::new();
    for &b in path.as_os_str().as_encoded_bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'/' | b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cleans_windows_extended_and_unc_paths() {
        assert_eq!(
            clean_windows_path_str(r"\\?\UNC\nas\share\a.jpg"),
            r"\\nas\share\a.jpg"
        );
        assert_eq!(
            clean_windows_path_str(r"\\?\unc\nas\share\a.jpg"),
            r"\\nas\share\a.jpg"
        );
        assert_eq!(
            clean_windows_path_str(r"\\?\D:\My Photos\a,b.jpg"),
            r"D:\My Photos\a,b.jpg"
        );
        assert_eq!(
            clean_windows_path_str(r"D:\Photos\a.jpg"),
            r"D:\Photos\a.jpg"
        );
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn unc_paths_report_no_trash_support() {
        assert!(!supports_trash(Path::new(r"\\server\share\photo.jpg")));
        assert!(!supports_trash(Path::new(
            r"\\?\UNC\server\share\photo.jpg"
        )));
    }
}
