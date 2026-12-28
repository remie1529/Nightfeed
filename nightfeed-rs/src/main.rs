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
mod torrent_engine;
mod tvmaze;
mod types;
mod updater;
mod vpn;
mod web_portal;

use app::NightfeedApp;
use egui::{Color32, Visuals};

fn main() -> eframe::Result<()> {
    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .expect("Failed to start Tokio runtime");
    let handle = rt.handle().clone();

    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title(format!("Nightfeed (Rust Beta v{})", types::APP_VERSION))
            .with_inner_size([1280.0, 820.0])
            .with_min_inner_size([920.0, 620.0]),
        ..Default::default()
    };

    eframe::run_native(
        "Nightfeed",
        options,
        Box::new(move |cc| {
            let mut visuals = Visuals::dark();
            visuals.panel_fill = Color32::from_rgb(18, 18, 18);
            visuals.window_fill = Color32::from_rgb(24, 24, 24);
            visuals.selection.bg_fill = Color32::from_rgb(95, 74, 24);
            visuals.hyperlink_color = Color32::from_rgb(212, 160, 23);
            cc.egui_ctx.set_visuals(visuals);
            Ok(Box::new(NightfeedApp::new(handle)))
        }),
    )
}
