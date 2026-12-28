#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod addons;
mod app;
mod ftp;
mod hunt;
mod imdb;
mod live_tv;
mod mcp;
mod poster_cache;
mod search;
mod store;
mod telegram;
mod theme;
mod torrent_engine;
mod tvmaze;
mod types;
mod updater;
mod vpn;
mod web_portal;

use app::NightfeedApp;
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

fn main() -> eframe::Result<()> {
    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .expect("Failed to start Tokio runtime");
    let handle = rt.handle().clone();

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

    eframe::run_native(
        "Nightfeed",
        options,
        Box::new(move |cc| {
            theme::apply_theme(&cc.egui_ctx);
            Ok(Box::new(NightfeedApp::new(handle)))
        }),
    )
}
