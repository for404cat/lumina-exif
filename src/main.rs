#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::path::PathBuf;

use eframe::egui;
use exif_studio::app::{ExifStudioApp, LaunchOptions, ViewTab};
use exif_studio::i18n::{self, Language};
use exif_studio::settings::{Settings, ThemeMode};

fn main() -> eframe::Result<()> {
    let mut launch = LaunchOptions::default();
    let mut prefer_vulkan = false;
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "-h" | "--help" => {
                println!(
                    "Lumina EXIF v{}\n\
                     Usage: exif-studio [OPTIONS] [PATH...]\n\n\
                     Options:\n\
                       --stats              Open Analytics view\n\
                       --duplicates         Open Duplicates view\n\
                       --studio, --watermark Open Frames & Marks studio\n\
                       --settings[=TAB]     Open Settings (general|perf|workflow|api)\n\
                       --light | --dark     Temporary theme override (non-persistent)\n\
                       --zh | --en          Temporary language override (non-persistent)\n\
                       --lang <CODE>        Temporary language override (zh-CN|en)\n\
                       --vulkan             Use Vulkan backend instead of DX12 on Windows\n\
                       -V, --version        Print version and exit\n\
                       -h, --help           Print this help message and exit",
                    env!("CARGO_PKG_VERSION")
                );
                return Ok(());
            }
            "-V" | "--version" => {
                println!("Lumina EXIF v{}", env!("CARGO_PKG_VERSION"));
                return Ok(());
            }
            "--stats" => launch.initial_view = Some(ViewTab::Stats),
            "--duplicates" => launch.initial_view = Some(ViewTab::Duplicates),
            "--studio" | "--watermark" => launch.initial_view = Some(ViewTab::Studio),
            "--light" => launch.theme_override = Some(ThemeMode::Light),
            "--dark" => launch.theme_override = Some(ThemeMode::Dark),
            "--en" => launch.lang_override = Some(Language::En),
            "--zh" => launch.lang_override = Some(Language::ZhCn),
            "--vulkan" => prefer_vulkan = true,
            "--settings" => launch.open_settings = true,
            _ if arg.starts_with("--settings=") => {
                launch.open_settings = true;
                launch.settings_tab = Some(arg["--settings=".len()..].to_string());
            }
            "--lang" => {
                if let Some(code) = args.next()
                    && let Some(lang) = Language::from_arg(&code)
                {
                    launch.lang_override = Some(lang);
                }
            }
            _ if arg.starts_with("--lang=") => {
                if let Some(lang) = Language::from_arg(&arg["--lang=".len()..]) {
                    launch.lang_override = Some(lang);
                }
            }
            _ if !arg.starts_with('-') => {
                launch.initial_paths.push(PathBuf::from(arg));
            }
            _ => {}
        }
    }

    let settings = Settings::load();
    let initial_lang = launch.lang_override.unwrap_or(settings.language);
    launch.initial_settings = Some(settings);
    i18n::set(initial_lang);

    // Windows 上强制优先原生 DX12（避免 Intel Arc Vulkan ICD 与 DWM 合成失步导致拖动撕裂/闪黑和 3D 自旋）；
    // 同时禁用 WGL 以避免部分 Intel 驱动栈溢出，保留 --vulkan 供排障切换。
    let mut wgpu_setup = eframe::egui_wgpu::WgpuSetupCreateNew::without_display_handle();
    wgpu_setup.instance_descriptor.backends = if prefer_vulkan {
        eframe::wgpu::Backends::VULKAN
    } else if cfg!(target_os = "windows") {
        eframe::wgpu::Backends::DX12
    } else {
        eframe::wgpu::Backends::PRIMARY
    };
    wgpu_setup.power_preference = eframe::wgpu::PowerPreference::LowPower;

    let mut viewport = egui::ViewportBuilder::default()
        .with_title(initial_lang.window_title())
        .with_inner_size([1380.0, 900.0])
        .with_min_inner_size([1080.0, 700.0]);
    if let Some(icon) = load_app_icon() {
        viewport = viewport.with_icon(std::sync::Arc::new(icon));
    }

    let options = eframe::NativeOptions {
        viewport,
        wgpu_options: eframe::egui_wgpu::WgpuConfiguration {
            surface: eframe::egui_wgpu::SurfaceConfig {
                present_mode: eframe::wgpu::PresentMode::Fifo,
                desired_maximum_frame_latency: Some(2),
            },
            wgpu_setup: eframe::egui_wgpu::WgpuSetup::CreateNew(wgpu_setup),
            ..Default::default()
        },
        ..Default::default()
    };

    eframe::run_native(
        "Lumina EXIF",
        options,
        Box::new(move |cc| Ok(Box::new(ExifStudioApp::with_options(cc, launch)))),
    )
}

fn load_app_icon() -> Option<egui::IconData> {
    let bytes = include_bytes!("../assets/icon_128.png");
    let rgba = image::load_from_memory(bytes).ok()?.to_rgba8();
    let (width, height) = rgba.dimensions();
    Some(egui::IconData {
        rgba: rgba.into_raw(),
        width,
        height,
    })
}
