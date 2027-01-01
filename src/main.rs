#![windows_subsystem = "windows"]
//! WinForge: Windows post-install debloater, optimizer and app bootstrapper.

mod backup;
mod cleaner;
mod devenv;
mod elevation;
mod exec;
mod features;
mod installer;
mod net_bench;
mod network;
mod performance;
mod ports;
mod prefs;
mod programs;
mod reg;
mod setup_file;
mod style;
mod sysinfo;
mod tweaks;
mod ui;
mod walls;
mod worker;

use std::sync::Arc;

use eframe::egui;
use eframe::egui_wgpu::{WgpuSetup, WgpuSetupCreateNew};

/// `--preview` starts read-only without UAC; `--page <name>` opens a page;
/// `--target-sid <SID>` is passed internally across the UAC restart.
#[derive(Default)]
struct Args {
    preview: bool,
    page: Option<String>,
    target_sid: Option<String>,
}

fn parse_args() -> Args {
    let mut a = Args::default();
    let mut it = std::env::args().skip(1);
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "--preview" => a.preview = true,
            "--page" => a.page = it.next().filter(|p| ui::Tab::parse(p).is_some()),
            "--target-sid" => a.target_sid = it.next().filter(|s| elevation::valid_user_sid(s)),
            _ => {}
        }
    }
    a
}

fn main() {
    let args = parse_args();
    let elevated = elevation::is_elevated();
    // `target_sid` means we already went through UAC once: never loop.
    if !elevated
        && !args.preview
        && args.target_sid.is_none()
        && let Some(sid) = elevation::current_sid()
        && elevation::relaunch_elevated(&sid, args.page.as_deref())
    {
        return;
    }
    if elevated && let Err(e) = backup::prepare_data_dir() {
        elevation::error_box(&format!("WinForge cannot create its backup folder, so it will not start.\n\n{e}"));
        return;
    }

    let env = Arc::new(sysinfo::Env::detect(elevated, args.target_sid));
    let tab = args.page.as_deref().and_then(ui::Tab::parse).unwrap_or(ui::Tab::Dashboard);

    // DX12 falls back to the WARP software renderer, so the window opens even on a clean
    // install that has no GPU driver yet. OpenGL would not.
    let mut setup = WgpuSetupCreateNew::without_display_handle();
    setup.instance_descriptor.backends = eframe::wgpu::Backends::DX12;
    let mut options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("WinForge")
            // The app draws its own title bar; see ui/titlebar.rs.
            .with_decorations(false)
            .with_inner_size([1180.0, 780.0])
            .with_min_inner_size([900.0, 600.0])
            .with_icon(Arc::new(ui::theme::window_icon())),
        centered: true,
        ..Default::default()
    };
    options.wgpu_options.wgpu_setup = WgpuSetup::CreateNew(setup);

    let r = eframe::run_native(
        "WinForge",
        options,
        Box::new(move |cc| Ok(Box::new(ui::App::new(cc, env, tab)))),
    );
    if let Err(e) = r {
        elevation::error_box(&format!("WinForge could not open its window.\n\n{e}"));
    }
}
