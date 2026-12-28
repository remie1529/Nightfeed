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
use egui::{Color32, FontData, FontDefinitions, FontFamily, FontId, Rounding, Stroke, TextStyle, Vec2, Visuals};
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

fn configure_fonts_and_style(ctx: &egui::Context) {
    // Load crisp Windows system fonts (Segoe UI + Consolas) so UI matches Electron typography
    // and never shows tofu boxes for arrows, bullets, or Unicode punctuation.
    let mut fonts = FontDefinitions::default();
    if let Ok(bytes) = std::fs::read(r"C:\Windows\Fonts\segoeui.ttf")
        .or_else(|_| std::fs::read(r"C:\Windows\Fonts\arial.ttf"))
    {
        fonts
            .font_data
            .insert("segoe_ui".into(), FontData::from_owned(bytes));
        if let Some(fam) = fonts.families.get_mut(&FontFamily::Proportional) {
            fam.insert(0, "segoe_ui".into());
        }
    }
    if let Ok(bytes) = std::fs::read(r"C:\Windows\Fonts\consola.ttf") {
        fonts
            .font_data
            .insert("consolas".into(), FontData::from_owned(bytes));
        if let Some(fam) = fonts.families.get_mut(&FontFamily::Monospace) {
            fam.insert(0, "consolas".into());
        }
    }
    ctx.set_fonts(fonts);

    let bg = Color32::from_rgb(18, 18, 18); // --bg: #121212
    let elevated = Color32::from_rgb(26, 26, 26); // --bg-elevated: #1a1a1a
    let hover = Color32::from_rgb(34, 34, 34); // --bg-hover: #222222
    let input_bg = Color32::from_rgb(14, 14, 14); // --bg-input: #0e0e0e
    let border = Color32::from_rgb(42, 42, 42); // --border: #2a2a2a
    let border_strong = Color32::from_rgb(58, 58, 58); // --border-strong: #3a3a3a
    let text = Color32::from_rgb(232, 230, 227); // --text: #e8e6e3
    let accent = Color32::from_rgb(212, 160, 23); // --accent: #d4a017
    let accent_dim = Color32::from_rgb(166, 124, 15); // --accent-dim: #a67c0f
    let accent_soft = Color32::from_rgb(42, 34, 16);

    let mut visuals = Visuals::dark();
    visuals.override_text_color = Some(text);
    visuals.panel_fill = bg;
    visuals.window_fill = elevated;
    visuals.faint_bg_color = Color32::from_rgb(21, 21, 21);
    visuals.extreme_bg_color = input_bg;
    visuals.hyperlink_color = accent;
    visuals.selection.bg_fill = accent_soft;
    visuals.selection.stroke = Stroke::new(1.0_f32, accent);
    visuals.window_rounding = Rounding::same(8.0);
    visuals.window_stroke = Stroke::new(1.0_f32, border_strong);

    visuals.widgets.noninteractive.bg_fill = elevated;
    visuals.widgets.noninteractive.weak_bg_fill = elevated;
    visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0_f32, border);
    visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0_f32, text);
    visuals.widgets.noninteractive.rounding = Rounding::same(6.0);

    visuals.widgets.inactive.bg_fill = elevated;
    visuals.widgets.inactive.weak_bg_fill = elevated;
    visuals.widgets.inactive.bg_stroke = Stroke::new(1.0_f32, border_strong);
    visuals.widgets.inactive.fg_stroke = Stroke::new(1.0_f32, text);
    visuals.widgets.inactive.rounding = Rounding::same(6.0);

    visuals.widgets.hovered.bg_fill = hover;
    visuals.widgets.hovered.weak_bg_fill = hover;
    visuals.widgets.hovered.bg_stroke = Stroke::new(1.0_f32, accent_dim);
    visuals.widgets.hovered.fg_stroke = Stroke::new(1.0_f32, Color32::WHITE);
    visuals.widgets.hovered.rounding = Rounding::same(6.0);
    visuals.widgets.hovered.expansion = 0.0;

    visuals.widgets.active.bg_fill = accent_soft;
    visuals.widgets.active.weak_bg_fill = accent_soft;
    visuals.widgets.active.bg_stroke = Stroke::new(1.0_f32, accent);
    visuals.widgets.active.fg_stroke = Stroke::new(1.0_f32, accent);
    visuals.widgets.active.rounding = Rounding::same(6.0);
    visuals.widgets.active.expansion = 0.0;

    visuals.widgets.open.bg_fill = hover;
    visuals.widgets.open.weak_bg_fill = hover;
    visuals.widgets.open.bg_stroke = Stroke::new(1.0_f32, accent_dim);
    visuals.widgets.open.fg_stroke = Stroke::new(1.0_f32, text);
    visuals.widgets.open.rounding = Rounding::same(6.0);

    let mut style = (*ctx.style()).clone();
    style.visuals = visuals;
    style.spacing.item_spacing = Vec2::new(8.0, 8.0);
    style.spacing.button_padding = Vec2::new(12.0, 6.0);
    style.spacing.interact_size = Vec2::new(40.0, 30.0);
    style.spacing.combo_width = 160.0;
    style.spacing.scroll.bar_width = 8.0;
    style.spacing.scroll.floating = false;
    style.text_styles.insert(TextStyle::Heading, FontId::proportional(24.0));
    style.text_styles.insert(TextStyle::Body, FontId::proportional(14.0));
    style.text_styles.insert(TextStyle::Button, FontId::proportional(13.5));
    style.text_styles.insert(TextStyle::Small, FontId::proportional(12.0));
    style.text_styles.insert(TextStyle::Monospace, FontId::monospace(12.5));
    ctx.set_style(style);
}

fn main() -> eframe::Result<()> {
    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .expect("Failed to start Tokio runtime");
    let handle = rt.handle().clone();

    let mut viewport = egui::ViewportBuilder::default()
        .with_title(format!("Nightfeed (Rust Beta v{})", types::APP_VERSION))
        .with_inner_size([1320.0, 860.0])
        .with_min_inner_size([960.0, 640.0]);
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
            configure_fonts_and_style(&cc.egui_ctx);
            Ok(Box::new(NightfeedApp::new(handle)))
        }),
    )
}
