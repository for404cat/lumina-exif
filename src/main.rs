#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::path::PathBuf;

use eframe::egui;
use exif_studio::app::{ExifStudioApp, LaunchOptions, ViewTab};
use exif_studio::i18n::{self, Language};
use exif_studio::settings::{Settings, ThemeMode};

fn main() -> eframe::Result<()> {
    let mut launch = LaunchOptions::default();
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--stats" => launch.initial_view = Some(ViewTab::Stats),
            "--duplicates" => launch.initial_view = Some(ViewTab::Duplicates),
            "--light" => launch.theme_override = Some(ThemeMode::Light),
            "--dark" => launch.theme_override = Some(ThemeMode::Dark),
            "--en" => launch.lang_override = Some(Language::En),
            "--zh" => launch.lang_override = Some(Language::ZhCn),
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
            _ if !arg.starts_with('-') && launch.initial.is_none() => {
                launch.initial = Some(PathBuf::from(arg));
            }
            _ => {}
        }
    }

    let initial_lang = launch
        .lang_override
        .unwrap_or_else(|| Settings::load().language);
    i18n::set(initial_lang);

    // 部分 Intel 驱动上 wgpu 的 WGL 后端会栈溢出，仅启用 DX12/Vulkan。
    let mut wgpu_setup = eframe::egui_wgpu::WgpuSetupCreateNew::without_display_handle();
    wgpu_setup.instance_descriptor.backends = eframe::wgpu::Backends::PRIMARY;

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
