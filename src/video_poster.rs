use std::io::Read;
use std::path::Path;
use std::process::{Command, Stdio};
#[cfg(unix)]
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use image::DynamicImage;

const POSTER_TIMEOUT: Duration = Duration::from_secs(15);
#[cfg(unix)]
static TEMP_SEQ: AtomicU64 = AtomicU64::new(1);

fn run_with_timeout(cmd: &mut Command, timeout: Duration) -> Result<Vec<u8>, String> {
    cmd.stdout(Stdio::piped()).stderr(Stdio::null());
    let mut child = cmd
        .spawn()
        .map_err(|error| format!("无法启动外部命令：{error}"))?;
    let mut stdout = child
        .stdout
        .take()
        .ok_or_else(|| "无法读取外部命令输出".to_string())?;
    let reader = std::thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = stdout.read_to_end(&mut buf);
        buf
    });
    let deadline = Instant::now() + timeout;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                let bytes = reader.join().unwrap_or_default();
                if status.success() && !bytes.is_empty() {
                    return Ok(bytes);
                }
                return Err("外部命令未能提取视频封面".to_string());
            }
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    let _ = reader.join();
                    return Err("提取视频封面超时".to_string());
                }
                std::thread::sleep(Duration::from_millis(25));
            }
            Err(error) => {
                let _ = child.kill();
                let _ = child.wait();
                let _ = reader.join();
                return Err(format!("等待外部命令失败：{error}"));
            }
        }
    }
}

#[cfg(unix)]
fn run_status_with_timeout(cmd: &mut Command, timeout: Duration) -> Result<bool, String> {
    cmd.stdout(Stdio::null()).stderr(Stdio::null());
    let mut child = cmd
        .spawn()
        .map_err(|error| format!("无法启动外部命令：{error}"))?;
    let deadline = Instant::now() + timeout;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return Ok(status.success()),
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err("提取视频封面超时".to_string());
                }
                std::thread::sleep(Duration::from_millis(25));
            }
            Err(error) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("等待外部命令失败：{error}"));
            }
        }
    }
}

/// Extract a poster frame for a video. On Windows the shell thumbnail cache is
/// used (it handles hardware codecs without shipping one); macOS falls back to
/// Quick Look and Linux to ffmpeg/ffmpegthumbnailer when available.
pub fn load_poster(path: &Path, max_size: u32) -> Result<DynamicImage, String> {
    let size = max_size.clamp(96, 2048);

    #[cfg(target_os = "windows")]
    {
        let shell = windows_shell::load(path, size);
        if shell.is_ok() {
            return shell;
        }
        ffmpeg(path, size).map_err(|_| {
            shell
                .err()
                .unwrap_or_else(|| "系统未提供可用的视频解码器".to_string())
        })
    }

    #[cfg(target_os = "macos")]
    {
        let quick = quicklook(path, size);
        if quick.is_ok() {
            return quick;
        }
        ffmpeg(path, size).map_err(|_| {
            quick
                .err()
                .unwrap_or_else(|| "Quick Look 无法生成视频封面".to_string())
        })
    }

    #[cfg(all(unix, not(target_os = "macos")))]
    {
        ffmpeg(path, size).or_else(|_| ffmpeg_thumbnailer(path, size))
    }

    #[cfg(not(any(target_os = "windows", target_os = "macos", unix)))]
    {
        let _ = (path, size);
        Err("当前平台暂不支持视频封面".to_string())
    }
}

fn read_image(bytes: &[u8]) -> Result<DynamicImage, String> {
    image::load_from_memory(bytes).map_err(|error| format!("无法解码视频封面：{error}"))
}

#[cfg(any(
    target_os = "windows",
    target_os = "macos",
    all(unix, not(target_os = "macos"))
))]
fn ffmpeg(path: &Path, size: u32) -> Result<DynamicImage, String> {
    ffmpeg_at(path, size, "1").or_else(|_| ffmpeg_at(path, size, "0"))
}

#[cfg(any(
    target_os = "windows",
    target_os = "macos",
    all(unix, not(target_os = "macos"))
))]
fn ffmpeg_at(path: &Path, size: u32, seek: &str) -> Result<DynamicImage, String> {
    let filter =
        format!("scale='if(gt(iw,ih),min({size},iw),-2)':'if(gt(iw,ih),-2,min({size},ih))'");
    let mut cmd = Command::new("ffmpeg");
    cmd.args(["-v", "error", "-ss", seek, "-i"])
        .arg(path)
        .args([
            "-frames:v",
            "1",
            "-vf",
            &filter,
            "-f",
            "image2pipe",
            "-vcodec",
            "png",
            "-",
        ]);
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000);
    }
    let stdout = run_with_timeout(&mut cmd, POSTER_TIMEOUT)?;
    read_image(&stdout)
}

#[cfg(all(unix, not(target_os = "macos")))]
fn ffmpeg_thumbnailer(path: &Path, size: u32) -> Result<DynamicImage, String> {
    let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let target = std::env::temp_dir().join(format!(
        "exif-studio-poster-{}-{seq}.png",
        std::process::id(),
    ));
    let mut cmd = Command::new("ffmpegthumbnailer");
    cmd.arg("-i")
        .arg(path)
        .args(["-s", &size.to_string(), "-o"])
        .arg(&target);
    let res = (|| {
        let ok = run_status_with_timeout(&mut cmd, POSTER_TIMEOUT)?;
        if !ok {
            return Err("ffmpegthumbnailer 未能提取视频封面".to_string());
        }
        let bytes = std::fs::read(&target).map_err(|error| format!("无法读取视频封面：{error}"))?;
        read_image(&bytes)
    })();
    let _ = std::fs::remove_file(&target);
    res
}

#[cfg(target_os = "macos")]
fn quicklook(path: &Path, size: u32) -> Result<DynamicImage, String> {
    let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let directory =
        std::env::temp_dir().join(format!("exif-studio-ql-{}-{seq}", std::process::id(),));
    std::fs::create_dir_all(&directory).map_err(|error| format!("无法创建临时目录：{error}"))?;
    let mut cmd = Command::new("qlmanage");
    cmd.args(["-t", "-s", &size.to_string(), "-o"])
        .arg(&directory)
        .arg("--")
        .arg(path);
    let result = (|| {
        let ok = run_status_with_timeout(&mut cmd, POSTER_TIMEOUT)?;
        if !ok {
            return Err("Quick Look 未能生成视频封面".to_string());
        }
        let entry = std::fs::read_dir(&directory)
            .map_err(|error| format!("无法读取临时目录：{error}"))?
            .filter_map(Result::ok)
            .map(|entry| entry.path())
            .find(|path| path.extension().is_some_and(|ext| ext == "png"))
            .ok_or_else(|| "Quick Look 没有输出封面图".to_string())?;
        let bytes = std::fs::read(&entry).map_err(|error| format!("无法读取封面：{error}"))?;
        read_image(&bytes)
    })();
    let _ = std::fs::remove_dir_all(&directory);
    result
}

#[cfg(target_os = "windows")]
mod windows_shell {
    use std::ffi::c_void;
    use std::mem::size_of;

    use image::{DynamicImage, RgbaImage};
    use windows::Win32::Foundation::SIZE;
    use windows::Win32::Graphics::Gdi::{
        BI_RGB, BITMAP, BITMAPINFO, BITMAPINFOHEADER, CreateCompatibleDC, DIB_RGB_COLORS, DeleteDC,
        DeleteObject, GetDC, GetDIBits, GetObjectW, HGDIOBJ, ReleaseDC,
    };
    use windows::Win32::System::Com::{
        COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize, IBindCtx,
    };
    use windows::Win32::UI::Shell::{
        IShellItemImageFactory, SHCreateItemFromParsingName, SIIGBF_THUMBNAILONLY,
    };
    use windows::core::HSTRING;

    struct ComGuard(bool);

    impl Drop for ComGuard {
        fn drop(&mut self) {
            if self.0 {
                unsafe { CoUninitialize() };
            }
        }
    }

    pub fn load(path: &std::path::Path, size: u32) -> Result<DynamicImage, String> {
        unsafe {
            let initialized = CoInitializeEx(None, COINIT_APARTMENTTHREADED).is_ok();
            let _guard = ComGuard(initialized);
            let absolute = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
            let cleaned = crate::platform::clean_windows_path(&absolute);
            let wide = HSTRING::from(cleaned);
            let factory: IShellItemImageFactory =
                SHCreateItemFromParsingName(&wide, None::<&IBindCtx>)
                    .map_err(|error| format!("Shell 缩略图不可用：{error}"))?;
            let bitmap = factory
                .GetImage(
                    SIZE {
                        cx: size as i32,
                        cy: size as i32,
                    },
                    SIIGBF_THUMBNAILONLY,
                )
                .map_err(|error| format!("系统无法为视频生成封面：{error}"))?;
            to_image(bitmap)
        }
    }

    unsafe fn to_image(
        bitmap: windows::Win32::Graphics::Gdi::HBITMAP,
    ) -> Result<DynamicImage, String> {
        unsafe {
            let mut info = BITMAP::default();
            if GetObjectW(
                HGDIOBJ(bitmap.0),
                size_of::<BITMAP>() as i32,
                Some((&mut info as *mut BITMAP).cast()),
            ) == 0
            {
                let _ = DeleteObject(HGDIOBJ(bitmap.0));
                return Err("无法读取 Shell 封面尺寸".to_string());
            }
            let width = info.bmWidth.abs();
            let height = info.bmHeight.abs();
            if width <= 0 || height <= 0 || width > 8192 || height > 8192 {
                let _ = DeleteObject(HGDIOBJ(bitmap.0));
                return Err("Shell 封面尺寸无效".to_string());
            }

            let screen = GetDC(None);
            let memory = CreateCompatibleDC(Some(screen));
            let mut header = BITMAPINFO::default();
            header.bmiHeader.biSize = size_of::<BITMAPINFOHEADER>() as u32;
            header.bmiHeader.biWidth = width;
            header.bmiHeader.biHeight = -height;
            header.bmiHeader.biPlanes = 1;
            header.bmiHeader.biBitCount = 32;
            header.bmiHeader.biCompression = BI_RGB.0;

            let mut pixels = vec![0u8; width as usize * height as usize * 4];
            // Per Win32 contract, bitmap must NOT be selected into memory DC during GetDIBits.
            let lines = GetDIBits(
                memory,
                bitmap,
                0,
                height as u32,
                Some(pixels.as_mut_ptr().cast::<c_void>()),
                &mut header,
                DIB_RGB_COLORS,
            );
            let _ = DeleteDC(memory);
            ReleaseDC(None, screen);
            let _ = DeleteObject(HGDIOBJ(bitmap.0));

            if lines == 0 {
                return Err("无法读取 Shell 封面像素".to_string());
            }
            for pixel in pixels.chunks_exact_mut(4) {
                pixel.swap(0, 2);
                pixel[3] = 255;
            }
            RgbaImage::from_raw(width as u32, height as u32, pixels)
                .map(DynamicImage::ImageRgba8)
                .ok_or_else(|| "Shell 封面数据不完整".to_string())
        }
    }
}
