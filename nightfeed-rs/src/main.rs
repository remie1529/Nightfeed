#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod addons;
mod app;
mod ftp;
mod hunt;
mod imdb;
mod library_scan;
mod live_tv;
mod mcp;
mod nfo;
mod plex_control;
mod poster_cache;
mod search;
mod store;
mod sys_win;
mod telegram;
mod theme;
mod torrent_engine;
mod tvmaze;
mod types;
mod updater;
mod vpn;
mod web_portal;
mod webclaw;

use app::{AppRuntimes, NightfeedApp};
use std::sync::Arc;

const APP_ICON_PNG: &[u8] = include_bytes!("../../build/icon.png");

fn load_app_icon() -> Option<Arc<egui::IconData>> {
    let img = image::load_from_memory(APP_ICON_PNG).ok()?.to_rgba8();
    let (width, height) = img.dimensions();
    Some(Arc::new(egui::IconData {
        rgba: img.into_raw(),
        width,
        height,
    }))
}

fn build_named_runtime(name: &'static str, workers: usize) -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_multi_thread()
        .thread_name(name)
        .worker_threads(workers)
        .enable_all()
        .build()
        .unwrap_or_else(|e| panic!("Failed to start Tokio runtime {}: {}", name, e))
}

fn main() -> eframe::Result<()> {
    // Handle crash-watchdog invocation from Windows Task Scheduler immediately without opening a window
    if std::env::args().any(|a| a == "--crash-watchdog") {
        sys_win::run_crash_watchdog_check();
        return Ok(());
    }

    // Prevent launching duplicate instances (matches Electron's requestSingleInstanceLock)
    let _instance_guard = match sys_win::SingleInstanceGuard::acquire() {
        Some(g) => g,
        None => return Ok(()),
    };
    sys_win::write_session_lock();
    store::prune_old_logs();

    // Isolate heavy subsystems onto dedicated OS thread pools (matching Electron's split processes):
    // 1. `nf-torrent`  — librqbit peer I/O, DHT/trackers, piece hashing, cross-drive file moves
    // 2. `nf-services` — Live TV HDHomeRun/FFmpeg, OpenVPN manager, Telegram, Web Portal, MCP
    // 3. `nf-media`    — TVMaze/IMDb, torrent indexers, Auto-Hunt, poster cache, updates, disk saves
    let torrent_rt = build_named_runtime("nf-torrent", 4);
    let services_rt = build_named_runtime("nf-services", 3);
    let media_rt = build_named_runtime("nf-media", 4);

    let runtimes = AppRuntimes {
        torrent: torrent_rt.handle().clone(),
        services: services_rt.handle().clone(),
        media: media_rt.handle().clone(),
    };

    let mut viewport = egui::ViewportBuilder::default()
        .with_title(format!("Nightfeed (Rust Beta v{})", types::APP_VERSION))
        .with_inner_size([1340.0, 860.0])
        .with_min_inner_size([980.0, 640.0]);
    if let Some(icon) = load_app_icon() {
        viewport = viewport.with_icon(icon);
    }

    let options = eframe::NativeOptions {
        viewport,
        ..Default::default()
    };

    let res = eframe::run_native(
        "Nightfeed",
        options,
        Box::new(move |cc| {
            theme::apply_theme(&cc.egui_ctx);
            Ok(Box::new(NightfeedApp::new(runtimes)))
        }),
    );

    // Keep runtimes alive until the UI exits cleanly, then remove crash-watchdog lock.
    drop(media_rt);
    drop(services_rt);
    drop(torrent_rt);
    sys_win::clear_session_lock();
    res
}
