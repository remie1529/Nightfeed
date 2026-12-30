//! Nightfeed Rust Design System — Warm Obsidian + Luminous Cinema Gold.
//! True Regular / Semibold / Bold / Mono font hierarchy, GPU-rounded cover-cropped images,
//! ambient artwork hero backdrops, crisp vector icons, padded inputs, and crafted UI primitives.

use egui::{
    epaint::{Mesh, RectShape, Vertex},
    pos2, Align, Color32, FontData, FontDefinitions, FontFamily, FontId, Frame, Layout, Margin,
    Painter, Pos2, Rect, RichText, Rounding, Shadow, Shape, Stroke, TextStyle, TextureId, Ui,
    Vec2, Visuals,
};

// Core surfaces (Warm Obsidian hierarchy)
pub const BG_MAIN: Color32 = Color32::from_rgb(15, 16, 19);
pub const BG_SIDEBAR: Color32 = Color32::from_rgb(10, 11, 13);
pub const BG_CARD: Color32 = Color32::from_rgb(22, 23, 28);
pub const BG_ELEVATED: Color32 = Color32::from_rgb(29, 31, 38);
pub const BG_HOVER: Color32 = Color32::from_rgb(36, 39, 48);
pub const BG_INPUT: Color32 = Color32::from_rgb(12, 13, 16);
pub const BG_TABLE_HEAD: Color32 = Color32::from_rgb(18, 19, 24);
pub const BG_ROW_HOVER: Color32 = Color32::from_rgb(29, 31, 38);

// Borders
pub const BORDER: Color32 = Color32::from_rgb(38, 40, 49);
pub const BORDER_SUBTLE: Color32 = Color32::from_rgb(30, 32, 39);
pub const BORDER_STRONG: Color32 = Color32::from_rgb(56, 60, 72);

// Typography
pub const TEXT_PRIMARY: Color32 = Color32::from_rgb(242, 240, 236);
pub const TEXT_SECONDARY: Color32 = Color32::from_rgb(160, 157, 150);
pub const TEXT_MUTED: Color32 = Color32::from_rgb(110, 108, 102);

// Brand accent (Cinema Gold)
pub const GOLD: Color32 = Color32::from_rgb(224, 168, 28);
pub const GOLD_DIM: Color32 = Color32::from_rgb(162, 121, 18);
pub const GOLD_SOFT: Color32 = Color32::from_rgb(38, 31, 16);
pub const GOLD_INK: Color32 = Color32::from_rgb(22, 17, 5);

// Semantic colors
pub const OK_GREEN: Color32 = Color32::from_rgb(138, 218, 156);
pub const WARN_RED: Color32 = Color32::from_rgb(238, 148, 148);
pub const INFO_BLUE: Color32 = Color32::from_rgb(142, 186, 234);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NavIcon {
    Library,
    Calendar,
    Movies,
    Downloads,
    Requests,
    LiveTv,
    Addons,
    Settings,
    Logs,
}

pub fn font_semibold() -> FontFamily {
    FontFamily::Name("semibold".into())
}

pub fn font_bold() -> FontFamily {
    FontFamily::Name("bold".into())
}

pub fn text_bold(s: impl Into<String>, size: f32) -> RichText {
    RichText::new(s)
        .family(font_bold())
        .size(size)
        .color(TEXT_PRIMARY)
}

pub fn text_semibold(s: impl Into<String>, size: f32) -> RichText {
    RichText::new(s)
        .family(font_semibold())
        .size(size)
        .color(TEXT_PRIMARY)
}

pub fn text_dim(s: impl Into<String>, size: f32) -> RichText {
    RichText::new(s).size(size).color(TEXT_SECONDARY)
}

pub fn text_muted(s: impl Into<String>, size: f32) -> RichText {
    RichText::new(s).size(size).color(TEXT_MUTED)
}

pub fn text_mono(s: impl Into<String>, size: f32, color: Color32) -> RichText {
    RichText::new(s)
        .family(FontFamily::Monospace)
        .size(size)
        .color(color)
}

/// Configure Windows Segoe UI Regular / Semibold / Bold + Consolas + Segoe UI Symbol
/// and refined Warm Obsidian Visuals (keeping `widgets.active.fg_stroke` crisp white
/// so egui's `strong_text_color()` NEVER tints headings yellow, and disabling bright white scrollbars).
pub fn apply_theme(ctx: &egui::Context) {
    let mut fonts = FontDefinitions::default();

    let regular_bytes = std::fs::read(r"C:\Windows\Fonts\segoeui.ttf")
        .or_else(|_| std::fs::read(r"C:\Windows\Fonts\arial.ttf"))
        .ok();
    let semibold_bytes = std::fs::read(r"C:\Windows\Fonts\seguisb.ttf")
        .ok()
        .or_else(|| regular_bytes.clone());
    let bold_bytes = std::fs::read(r"C:\Windows\Fonts\segoeuib.ttf")
        .ok()
        .or_else(|| semibold_bytes.clone());
    let mono_bytes = std::fs::read(r"C:\Windows\Fonts\consola.ttf").ok();
    let sym_bytes = std::fs::read(r"C:\Windows\Fonts\seguisym.ttf").ok();

    if let Some(b) = sym_bytes {
        fonts
            .font_data
            .insert("segoe_sym".into(), FontData::from_owned(b));
    }
    if let Some(b) = regular_bytes {
        fonts
            .font_data
            .insert("segoe_reg".into(), FontData::from_owned(b));
        let fam = fonts.families.entry(FontFamily::Proportional).or_default();
        fam.insert(0, "segoe_reg".into());
        if fonts.font_data.contains_key("segoe_sym") {
            fam.insert(1, "segoe_sym".into());
        }
    }
    if let Some(b) = semibold_bytes {
        fonts
            .font_data
            .insert("segoe_semi".into(), FontData::from_owned(b));
        let mut list = vec!["segoe_semi".to_string()];
        if fonts.font_data.contains_key("segoe_reg") {
            list.push("segoe_reg".into());
        }
        if fonts.font_data.contains_key("segoe_sym") {
            list.push("segoe_sym".into());
        }
        fonts.families.insert(font_semibold(), list);
    }
    if let Some(b) = bold_bytes {
        fonts
            .font_data
            .insert("segoe_bold".into(), FontData::from_owned(b));
        let mut list = vec!["segoe_bold".to_string()];
        if fonts.font_data.contains_key("segoe_semi") {
            list.push("segoe_semi".into());
        }
        if fonts.font_data.contains_key("segoe_sym") {
            list.push("segoe_sym".into());
        }
        fonts.families.insert(font_bold(), list);
    }
    if let Some(b) = mono_bytes {
        fonts
            .font_data
            .insert("consolas".into(), FontData::from_owned(b));
        let fam = fonts.families.entry(FontFamily::Monospace).or_default();
        fam.insert(0, "consolas".into());
        if fonts.font_data.contains_key("segoe_sym") {
            fam.push("segoe_sym".into());
        }
    }

    ctx.set_fonts(fonts);

    let mut visuals = Visuals::dark();
    visuals.override_text_color = Some(TEXT_PRIMARY);
    visuals.panel_fill = BG_MAIN;
    visuals.window_fill = BG_CARD;
    visuals.faint_bg_color = BG_TABLE_HEAD;
    visuals.extreme_bg_color = BG_INPUT;
    visuals.hyperlink_color = GOLD;
    visuals.selection.bg_fill = GOLD_SOFT;
    visuals.selection.stroke = Stroke::new(1.0_f32, GOLD_DIM);
    visuals.window_rounding = Rounding::same(10.0);
    visuals.window_stroke = Stroke::new(1.0_f32, BORDER_STRONG);
    visuals.window_shadow = Shadow {
        offset: Vec2::new(0.0, 12.0),
        blur: 32.0,
        spread: 0.0,
        color: Color32::from_black_alpha(155),
    };
    visuals.popup_shadow = Shadow {
        offset: Vec2::new(0.0, 8.0),
        blur: 22.0,
        spread: 0.0,
        color: Color32::from_black_alpha(160),
    };

    visuals.widgets.noninteractive.bg_fill = BG_CARD;
    visuals.widgets.noninteractive.weak_bg_fill = BG_CARD;
    visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0_f32, BORDER);
    visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0_f32, TEXT_PRIMARY);
    visuals.widgets.noninteractive.rounding = Rounding::same(7.0);

    // Soft modern default controls (crisp 4.5px rounding keeps checkboxes rounded-square, not circles!)
    visuals.widgets.inactive.bg_fill = BG_ELEVATED;
    visuals.widgets.inactive.weak_bg_fill = BG_ELEVATED;
    visuals.widgets.inactive.bg_stroke = Stroke::new(1.0_f32, Color32::from_rgb(66, 70, 84));
    visuals.widgets.inactive.fg_stroke = Stroke::new(1.0_f32, TEXT_PRIMARY);
    visuals.widgets.inactive.rounding = Rounding::same(4.5);

    visuals.widgets.hovered.bg_fill = BG_HOVER;
    visuals.widgets.hovered.weak_bg_fill = BG_HOVER;
    visuals.widgets.hovered.bg_stroke = Stroke::new(1.0_f32, Color32::from_rgb(138, 114, 52));
    visuals.widgets.hovered.fg_stroke = Stroke::new(1.0_f32, Color32::WHITE);
    visuals.widgets.hovered.rounding = Rounding::same(4.5);
    visuals.widgets.hovered.expansion = 0.0;

    // Keep active fg_stroke crisp WHITE (egui uses this for strong_text_color()!)
    visuals.widgets.active.bg_fill = Color32::from_rgb(44, 47, 58);
    visuals.widgets.active.weak_bg_fill = Color32::from_rgb(44, 47, 58);
    visuals.widgets.active.bg_stroke = Stroke::new(1.0_f32, GOLD_DIM);
    visuals.widgets.active.fg_stroke = Stroke::new(1.0_f32, Color32::WHITE);
    visuals.widgets.active.rounding = Rounding::same(4.5);
    visuals.widgets.active.expansion = 0.0;

    visuals.widgets.open.bg_fill = BG_HOVER;
    visuals.widgets.open.weak_bg_fill = BG_HOVER;
    visuals.widgets.open.bg_stroke = Stroke::new(1.0_f32, GOLD_DIM);
    visuals.widgets.open.fg_stroke = Stroke::new(1.0_f32, TEXT_PRIMARY);
    visuals.widgets.open.rounding = Rounding::same(4.5);

    let mut style = (*ctx.style()).clone();
    style.visuals = visuals;
    style.spacing.item_spacing = Vec2::new(8.0, 8.0);
    style.spacing.button_padding = Vec2::new(12.0, 6.0);
    style.spacing.interact_size = Vec2::new(36.0, 30.0);
    style.spacing.combo_width = 160.0;

    // Sleek unobtrusive dark scrollbar (never glaring white!)
    style.spacing.scroll.foreground_color = false;
    style.spacing.scroll.floating = true;
    style.spacing.scroll.bar_width = 6.0;
    style.spacing.scroll.bar_inner_margin = 4.0;
    style.spacing.scroll.bar_outer_margin = 2.0;
    style.spacing.scroll.floating_width = 3.0;

    style
        .text_styles
        .insert(TextStyle::Heading, FontId::new(24.0, font_bold()));
    style
        .text_styles
        .insert(TextStyle::Body, FontId::proportional(13.5));
    style
        .text_styles
        .insert(TextStyle::Button, FontId::new(13.0, font_semibold()));
    style
        .text_styles
        .insert(TextStyle::Small, FontId::proportional(11.5));
    style
        .text_styles
        .insert(TextStyle::Monospace, FontId::monospace(12.0));
    ctx.set_style(style);
}

// ---------------------------------------------------------------------------
// Geometry, Image Cropping & Atmospheric Gradient Painters
// ---------------------------------------------------------------------------

/// Compute CSS `object-fit: cover` UV coordinates so artwork never stretches or squishes.
pub fn cover_uv(tex_size: Vec2, target_size: Vec2) -> Rect {
    if tex_size.x <= 0.0 || tex_size.y <= 0.0 || target_size.x <= 0.0 || target_size.y <= 0.0 {
        return Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
    }
    let tex_aspect = tex_size.x / tex_size.y;
    let dst_aspect = target_size.x / target_size.y;
    if tex_aspect > dst_aspect {
        // Texture is wider than target -> crop left/right symmetrically
        let keep = (dst_aspect / tex_aspect).clamp(0.01, 1.0);
        let pad = (1.0 - keep) * 0.5;
        Rect::from_min_max(pos2(pad, 0.0), pos2(1.0 - pad, 1.0))
    } else {
        // Texture is taller than target -> crop slightly biased toward upper third (keeps faces framed!)
        let keep = (tex_aspect / dst_aspect).clamp(0.01, 1.0);
        let top = ((1.0 - keep) * 0.3).clamp(0.0, 1.0 - keep);
        Rect::from_min_max(pos2(0.0, top), pos2(1.0, top + keep))
    }
}

/// Draw a GPU-clipped rounded rectangle textured with `cover_uv` aspect preservation.
pub fn paint_rounded_image(
    painter: &Painter,
    rect: Rect,
    rounding: Rounding,
    tex_id: TextureId,
    tex_size: Vec2,
    tint: Color32,
) {
    let uv = cover_uv(tex_size, rect.size());
    let mut shape = RectShape::filled(rect, rounding, tint);
    shape.fill_texture_id = tex_id;
    shape.uv = uv;
    painter.add(Shape::Rect(shape));
}

/// Paint a smooth vertical color gradient quad (used for poster vignettes & cinematic hero fades).
pub fn paint_vertical_gradient(painter: &Painter, rect: Rect, top_col: Color32, bottom_col: Color32) {
    let mut mesh = Mesh::default();
    let white_uv = pos2(0.0, 0.0);
    mesh.vertices.push(Vertex {
        pos: rect.left_top(),
        uv: white_uv,
        color: top_col,
    });
    mesh.vertices.push(Vertex {
        pos: rect.right_top(),
        uv: white_uv,
        color: top_col,
    });
    mesh.vertices.push(Vertex {
        pos: rect.right_bottom(),
        uv: white_uv,
        color: bottom_col,
    });
    mesh.vertices.push(Vertex {
        pos: rect.left_bottom(),
        uv: white_uv,
        color: bottom_col,
    });
    mesh.indices.extend_from_slice(&[0, 1, 2, 0, 2, 3]);
    painter.add(Shape::mesh(mesh));
}

/// Build a composite `Shape::Vec` for Show / Movie Hero Banner backdrops:
/// faint cropped artwork veiled smoothly into warm obsidian + crisp top gold highlight.
/// Designed to be inserted into a pre-allocated `painter.add(Shape::Noop)` slot so it sits
/// cleanly behind all hero text & controls at the exact final card height.
pub fn hero_backdrop_shape(
    card_rect: Rect,
    rounding: Rounding,
    tex: Option<(TextureId, Vec2)>,
) -> Shape {
    let mut shapes = Vec::with_capacity(3);
    if let Some((tex_id, tex_size)) = tex {
        let uv = cover_uv(tex_size, card_rect.size());
        let mut img = RectShape::filled(
            card_rect,
            rounding,
            Color32::from_rgba_unmultiplied(255, 255, 255, 38),
        );
        img.fill_texture_id = tex_id;
        img.uv = uv;
        shapes.push(Shape::Rect(img));
        // Smooth dark obsidian veil fading left-to-right & top-to-bottom so white text pops cleanly
        let r = card_rect;
        let mut mesh = Mesh::default();
        let w_uv = pos2(0.0, 0.0);
        mesh.vertices.push(Vertex {
            pos: r.left_top(),
            uv: w_uv,
            color: Color32::from_rgba_unmultiplied(22, 23, 28, 170),
        });
        mesh.vertices.push(Vertex {
            pos: r.right_top(),
            uv: w_uv,
            color: Color32::from_rgba_unmultiplied(22, 23, 28, 228),
        });
        mesh.vertices.push(Vertex {
            pos: r.right_bottom(),
            uv: w_uv,
            color: Color32::from_rgba_unmultiplied(22, 23, 28, 255),
        });
        mesh.vertices.push(Vertex {
            pos: r.left_bottom(),
            uv: w_uv,
            color: Color32::from_rgba_unmultiplied(22, 23, 28, 252),
        });
        mesh.indices.extend_from_slice(&[0, 1, 2, 0, 2, 3]);
        shapes.push(Shape::mesh(mesh));
    }
    let bar = Rect::from_min_size(
        pos2(card_rect.left() + 14.0, card_rect.top()),
        Vec2::new((card_rect.width() - 28.0).max(0.0), 2.0),
    );
    shapes.push(Shape::Rect(RectShape::filled(
        bar,
        Rounding::same(1.0),
        Color32::from_rgba_unmultiplied(224, 168, 28, 165),
    )));
    Shape::Vec(shapes)
}

/// Crisp vector-drawn sidebar icon (zero emoji/font dependency, razor sharp at any DPI).
pub fn draw_nav_icon(painter: &Painter, center: Pos2, icon: NavIcon, color: Color32) {
    let s = Stroke::new(1.4_f32, color);
    let r = |dx: f32, dy: f32, w: f32, h: f32| {
        Rect::from_min_size(pos2(center.x + dx, center.y + dy), Vec2::new(w, h))
    };
    match icon {
        NavIcon::Library => {
            painter.rect_stroke(r(-6.0, -6.0, 5.0, 5.0), Rounding::same(1.3), s);
            painter.rect_stroke(r(1.0, -6.0, 5.0, 5.0), Rounding::same(1.3), s);
            painter.rect_stroke(r(-6.0, 1.0, 5.0, 5.0), Rounding::same(1.3), s);
            painter.rect_stroke(r(1.0, 1.0, 5.0, 5.0), Rounding::same(1.3), s);
        }
        NavIcon::Calendar => {
            painter.rect_stroke(r(-6.0, -4.5, 12.0, 10.5), Rounding::same(2.0), s);
            painter.line_segment([pos2(center.x - 6.0, center.y - 1.0), pos2(center.x + 6.0, center.y - 1.0)], s);
            painter.line_segment([pos2(center.x - 3.0, center.y - 6.5), pos2(center.x - 3.0, center.y - 3.5)], s);
            painter.line_segment([pos2(center.x + 3.0, center.y - 6.5), pos2(center.x + 3.0, center.y - 3.5)], s);
            painter.circle_filled(pos2(center.x - 2.5, center.y + 2.5), 1.1, color);
            painter.circle_filled(pos2(center.x + 2.0, center.y + 2.5), 1.1, color);
        }
        NavIcon::Movies => {
            painter.rect_stroke(r(-6.5, -5.0, 13.0, 10.0), Rounding::same(2.0), s);
            painter.line_segment([pos2(center.x - 3.0, center.y - 5.0), pos2(center.x - 3.0, center.y + 5.0)], s);
            painter.line_segment([pos2(center.x + 3.0, center.y - 5.0), pos2(center.x + 3.0, center.y + 5.0)], s);
            painter.line_segment([pos2(center.x - 6.5, center.y), pos2(center.x - 3.0, center.y)], s);
            painter.line_segment([pos2(center.x + 3.0, center.y), pos2(center.x + 6.5, center.y)], s);
        }
        NavIcon::Downloads => {
            painter.line_segment([pos2(center.x, center.y - 6.0), pos2(center.x, center.y + 2.5)], s);
            painter.line_segment([pos2(center.x - 3.5, center.y - 0.5), pos2(center.x, center.y + 2.8)], s);
            painter.line_segment([pos2(center.x + 3.5, center.y - 0.5), pos2(center.x, center.y + 2.8)], s);
            painter.line_segment([pos2(center.x - 5.5, center.y + 5.5), pos2(center.x + 5.5, center.y + 5.5)], s);
        }
        NavIcon::Requests => {
            painter.rect_stroke(r(-6.5, -4.5, 13.0, 9.0), Rounding::same(2.0), s);
            painter.line_segment([pos2(center.x - 5.5, center.y - 3.5), pos2(center.x, center.y + 0.8)], s);
            painter.line_segment([pos2(center.x + 5.5, center.y - 3.5), pos2(center.x, center.y + 0.8)], s);
        }
        NavIcon::LiveTv => {
            painter.rect_stroke(r(-6.5, -3.5, 13.0, 9.0), Rounding::same(2.0), s);
            painter.line_segment([pos2(center.x - 2.5, center.y - 6.5), pos2(center.x, center.y - 3.5)], s);
            painter.line_segment([pos2(center.x + 2.5, center.y - 6.5), pos2(center.x, center.y - 3.5)], s);
            painter.circle_filled(pos2(center.x + 3.5, center.y + 1.0), 1.0, color);
        }
        NavIcon::Addons => {
            painter.rect_stroke(r(-5.5, -5.5, 11.0, 11.0), Rounding::same(2.5), s);
            painter.line_segment([pos2(center.x, center.y - 3.0), pos2(center.x, center.y + 3.0)], s);
            painter.line_segment([pos2(center.x - 3.0, center.y), pos2(center.x + 3.0, center.y)], s);
        }
        NavIcon::Settings => {
            painter.line_segment([pos2(center.x - 6.0, center.y - 4.0), pos2(center.x + 6.0, center.y - 4.0)], s);
            painter.line_segment([pos2(center.x - 6.0, center.y), pos2(center.x + 6.0, center.y)], s);
            painter.line_segment([pos2(center.x - 6.0, center.y + 4.0), pos2(center.x + 6.0, center.y + 4.0)], s);
            painter.circle_filled(pos2(center.x - 2.0, center.y - 4.0), 2.0, color);
            painter.circle_filled(pos2(center.x + 2.5, center.y), 2.0, color);
            painter.circle_filled(pos2(center.x - 1.0, center.y + 4.0), 2.0, color);
        }
        NavIcon::Logs => {
            painter.rect_stroke(r(-6.5, -5.0, 13.0, 10.0), Rounding::same(2.0), s);
            painter.line_segment([pos2(center.x - 3.5, center.y - 2.0), pos2(center.x - 1.0, center.y)], s);
            painter.line_segment([pos2(center.x - 3.5, center.y + 2.0), pos2(center.x - 1.0, center.y)], s);
            painter.line_segment([pos2(center.x + 0.5, center.y + 2.0), pos2(center.x + 3.8, center.y + 2.0)], s);
        }
    }
}

// ---------------------------------------------------------------------------
// Reusable High-Craft Nightfeed UI Components
// ---------------------------------------------------------------------------

pub fn divider(ui: &mut Ui) {
    let rect = ui.available_rect_before_wrap();
    ui.painter().line_segment(
        [pos2(rect.left(), rect.top()), pos2(rect.right(), rect.top())],
        Stroke::new(1.0_f32, BORDER_SUBTLE),
    );
}

pub fn card(ui: &mut Ui, add_contents: impl FnOnce(&mut Ui)) {
    let w = ui.available_width();
    Frame::none()
        .fill(BG_CARD)
        .rounding(Rounding::same(10.0))
        .stroke(Stroke::new(1.0_f32, BORDER))
        .inner_margin(Margin::symmetric(18.0, 15.0))
        .show(ui, |ui| {
            ui.set_width((w - 36.0).max(100.0));
            ui.vertical(add_contents);
        });
}

/// Padded dark obsidian single-line text input (matching Electron's spacious inputs).
pub fn input_singleline<'a>(
    text: &'a mut String,
    hint: &'a str,
    width: f32,
) -> egui::TextEdit<'a> {
    egui::TextEdit::singleline(text)
        .hint_text(hint)
        .margin(Margin::symmetric(10.0, 7.0))
        .desired_width(width)
}

pub fn field_label(ui: &mut Ui, text: &str) {
    ui.label(
        RichText::new(text.to_ascii_uppercase())
            .family(font_semibold())
            .size(10.5)
            .color(TEXT_MUTED),
    );
}

pub fn badge_colors(kind: &str) -> (Color32, Color32, Color32) {
    match kind {
        "downloaded" | "approved" | "online" | "connected" | "running" => (
            OK_GREEN,
            Color32::from_rgb(20, 38, 26),
            Color32::from_rgb(40, 82, 54),
        ),
        "downloading" | "pending" | "library" | "gold" | "connecting" => (
            Color32::from_rgb(240, 201, 101),
            Color32::from_rgb(40, 33, 16),
            Color32::from_rgb(94, 74, 24),
        ),
        "missing" | "denied" | "error" => (
            WARN_RED,
            Color32::from_rgb(42, 21, 23),
            Color32::from_rgb(92, 43, 47),
        ),
        "aired" | "info" | "queued" => (
            INFO_BLUE,
            Color32::from_rgb(20, 31, 43),
            Color32::from_rgb(40, 66, 94),
        ),
        _ => (
            TEXT_SECONDARY,
            Color32::from_rgb(29, 31, 38),
            Color32::from_rgb(50, 54, 66),
        ),
    }
}

pub fn badge(ui: &mut Ui, text: &str, kind: &str) {
    let (fg, bg, border) = badge_colors(kind);
    let label = text.to_ascii_uppercase();
    let galley = ui.painter().layout_no_wrap(
        label,
        FontId::new(9.5, font_semibold()),
        fg,
    );
    let pad_x = 9.0;
    let h = 21.0;
    let w = (galley.size().x + pad_x * 2.0).max(36.0);
    let (rect, _) = ui.allocate_exact_size(Vec2::new(w, h), egui::Sense::hover());
    ui.painter().rect_filled(rect, Rounding::same(99.0), bg);
    ui.painter()
        .rect_stroke(rect, Rounding::same(99.0), Stroke::new(1.0_f32, border));
    ui.painter().galley(
        pos2(
            rect.center().x - galley.size().x * 0.5,
            rect.center().y - galley.size().y * 0.5,
        ),
        galley,
        fg,
    );
}

pub fn primary_btn(ui: &mut Ui, text: &str) -> egui::Response {
    let resp = ui.add(
        egui::Button::new(
            RichText::new(text)
                .family(font_semibold())
                .size(13.0)
                .color(GOLD_INK),
        )
        .fill(GOLD)
        .stroke(Stroke::new(1.0_f32, GOLD))
        .rounding(Rounding::same(7.0)),
    );
    if resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    resp
}

pub fn soft_btn(ui: &mut Ui, text: &str) -> egui::Response {
    let resp = ui.add(
        egui::Button::new(
            RichText::new(text)
                .family(font_semibold())
                .size(13.0)
                .color(TEXT_PRIMARY),
        )
        .fill(BG_ELEVATED)
        .stroke(Stroke::new(1.0_f32, BORDER_STRONG))
        .rounding(Rounding::same(7.0)),
    );
    if resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    resp
}

pub fn ghost_btn(ui: &mut Ui, text: &str) -> egui::Response {
    let resp = ui.add(
        egui::Button::new(
            RichText::new(text)
                .family(font_semibold())
                .size(13.0)
                .color(TEXT_SECONDARY),
        )
        .fill(Color32::TRANSPARENT)
        .stroke(Stroke::NONE)
        .rounding(Rounding::same(7.0)),
    );
    if resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    resp
}

pub fn danger_btn(ui: &mut Ui, text: &str) -> egui::Response {
    let resp = ui.add(
        egui::Button::new(
            RichText::new(text)
                .family(font_semibold())
                .size(13.0)
                .color(WARN_RED),
        )
        .fill(Color32::from_rgb(38, 20, 22))
        .stroke(Stroke::new(1.0_f32, Color32::from_rgb(96, 44, 48)))
        .rounding(Rounding::same(7.0)),
    );
    if resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    resp
}

/// Compact sleek buttons designed specifically for dense table rows (26px tall).
pub fn small_primary_btn(ui: &mut Ui, text: &str) -> egui::Response {
    let resp = ui
        .scope(|ui| {
            ui.spacing_mut().button_padding = Vec2::new(10.0, 4.0);
            ui.spacing_mut().interact_size.y = 24.0;
            ui.add(
                egui::Button::new(
                    RichText::new(text)
                        .family(font_semibold())
                        .size(12.0)
                        .color(GOLD_INK),
                )
                .fill(GOLD)
                .stroke(Stroke::new(1.0_f32, GOLD))
                .rounding(Rounding::same(6.0)),
            )
        })
        .inner;
    if resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    resp
}

pub fn small_soft_btn(ui: &mut Ui, text: &str) -> egui::Response {
    let resp = ui
        .scope(|ui| {
            ui.spacing_mut().button_padding = Vec2::new(10.0, 4.0);
            ui.spacing_mut().interact_size.y = 24.0;
            ui.add(
                egui::Button::new(
                    RichText::new(text)
                        .family(font_semibold())
                        .size(12.0)
                        .color(TEXT_PRIMARY),
                )
                .fill(BG_ELEVATED)
                .stroke(Stroke::new(1.0_f32, BORDER_STRONG))
                .rounding(Rounding::same(6.0)),
            )
        })
        .inner;
    if resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    resp
}

pub fn small_ghost_btn(ui: &mut Ui, text: &str) -> egui::Response {
    let resp = ui
        .scope(|ui| {
            ui.spacing_mut().button_padding = Vec2::new(10.0, 4.0);
            ui.spacing_mut().interact_size.y = 24.0;
            ui.add(
                egui::Button::new(
                    RichText::new(text)
                        .family(font_semibold())
                        .size(12.0)
                        .color(TEXT_SECONDARY),
                )
                .fill(Color32::TRANSPARENT)
                .stroke(Stroke::new(1.0_f32, BORDER_SUBTLE))
                .rounding(Rounding::same(6.0)),
            )
        })
        .inner;
    if resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    resp
}

pub fn filter_pill(ui: &mut Ui, active: bool, label: &str) -> egui::Response {
    let (fill, stroke, col) = if active {
        (GOLD, Stroke::new(1.0_f32, GOLD), GOLD_INK)
    } else {
        (BG_ELEVATED, Stroke::new(1.0_f32, BORDER), TEXT_SECONDARY)
    };
    let resp = ui.add(
        egui::Button::new(
            RichText::new(label)
                .family(font_semibold())
                .size(12.5)
                .color(col),
        )
        .fill(fill)
        .stroke(stroke)
        .rounding(Rounding::same(99.0)),
    );
    if resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    resp
}

pub fn slim_progress(ui: &mut Ui, fraction: f32, width: f32) {
    let f = fraction.clamp(0.0, 1.0);
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, 6.0), egui::Sense::hover());
    let p = ui.painter();
    p.rect_filled(rect, Rounding::same(3.0), BG_INPUT);
    p.rect_stroke(rect, Rounding::same(3.0), Stroke::new(1.0_f32, BORDER_SUBTLE));
    if f > 0.0 {
        let fill_w = (rect.width() * f).max(6.0).min(rect.width());
        let fill_rect = Rect::from_min_size(rect.min, Vec2::new(fill_w, rect.height()));
        let col = if f >= 0.999 { OK_GREEN } else { GOLD };
        p.rect_filled(fill_rect, Rounding::same(3.0), col);
    }
}

pub fn humanize_addon_key(key: &str) -> String {
    match key {
        "musicRoot" => "Music folder".into(),
        "linkPlaylistAlbum" => "Link playlist as album".into(),
        "clearAlbums" => "Clear album folder".into(),
        other => other.to_string(),
    }
}

/// Smooth 60fps animated sliding pill toggle switch (Cinema Gold when ON, Obsidian when OFF).
pub fn toggle_switch(ui: &mut Ui, on: &mut bool) -> egui::Response {
    let desired = Vec2::new(40.0, 22.0);
    let (rect, mut resp) = ui.allocate_exact_size(desired, egui::Sense::click());
    if resp.clicked() {
        *on = !*on;
        resp.mark_changed();
    }
    if resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    let how_on = ui.ctx().animate_bool(resp.id, *on);
    let radius = rect.height() * 0.5;
    let lerp_u8 = |a: u8, b: u8, t: f32| -> u8 { (a as f32 + (b as f32 - a as f32) * t).round() as u8 };
    let track_bg = Color32::from_rgb(
        lerp_u8(34, 224, how_on),
        lerp_u8(36, 168, how_on),
        lerp_u8(45, 28, how_on),
    );
    let track_stroke = if *on {
        GOLD
    } else if resp.hovered() {
        BORDER_STRONG
    } else {
        Color32::from_rgb(60, 64, 78)
    };
    ui.painter()
        .rect_filled(rect, Rounding::same(radius), track_bg);
    ui.painter()
        .rect_stroke(rect, Rounding::same(radius), Stroke::new(1.0_f32, track_stroke));

    let knob_x = egui::lerp((rect.left() + radius)..=(rect.right() - radius), how_on);
    let knob_center = pos2(knob_x, rect.center().y);
    let knob_col = if *on {
        Color32::from_rgb(24, 19, 6)
    } else {
        Color32::from_rgb(218, 215, 208)
    };
    ui.painter().circle_filled(knob_center, radius - 3.2, knob_col);
    resp
}

/// Clean card container with structured title, optional subtitle, and optional right status pill.
pub fn section_card(
    ui: &mut Ui,
    title: &str,
    subtitle: Option<&str>,
    status_pill: Option<(&str, &str)>,
    add_contents: impl FnOnce(&mut Ui),
) {
    let w = ui.available_width();
    let inner_w = (w - 42.0).max(160.0);
    Frame::none()
        .fill(BG_CARD)
        .rounding(Rounding::same(11.0))
        .stroke(Stroke::new(1.0_f32, BORDER))
        .inner_margin(Margin::symmetric(20.0, 18.0))
        .show(ui, |ui| {
            ui.set_width(inner_w);
            ui.set_max_width(inner_w);
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 6.0;
                ui.horizontal_top(|ui| {
                    ui.set_width(inner_w);
                    ui.vertical(|ui| {
                        let left_max = if status_pill.is_some() {
                            (inner_w - 140.0).max(160.0)
                        } else {
                            inner_w
                        };
                        ui.set_max_width(left_max);
                        ui.spacing_mut().item_spacing.y = 2.0;
                        ui.label(text_semibold(title, 15.0));
                        if let Some(sub) = subtitle {
                            ui.label(text_dim(sub, 12.0));
                        }
                    });
                    if let Some((ptxt, pkind)) = status_pill {
                        ui.with_layout(Layout::right_to_left(Align::Min), |ui| {
                            badge(ui, ptxt, pkind);
                        });
                    }
                });
                ui.add_space(4.0);
                divider(ui);
                ui.add_space(6.0);
                add_contents(ui);
            });
        });
}

/// Modern 2-column setting row: crisp label + muted description on left, control on right.
pub fn setting_row(
    ui: &mut Ui,
    title: &str,
    hint: Option<&str>,
    control: impl FnOnce(&mut Ui),
) {
    let total_w = ui.available_width();
    ui.horizontal(|ui| {
        ui.set_width(total_w);
        ui.vertical(|ui| {
            ui.set_max_width((total_w * 0.60).max(180.0));
            ui.spacing_mut().item_spacing.y = 2.0;
            ui.label(text_semibold(title, 13.5));
            if let Some(h) = hint {
                ui.label(text_dim(h, 11.8));
            }
        });
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            control(ui);
        });
    });
}

/// Modern toggle setting row with an animated sliding pill switch on the right.
pub fn setting_toggle_row(ui: &mut Ui, title: &str, hint: Option<&str>, value: &mut bool) -> bool {
    let mut changed = false;
    setting_row(ui, title, hint, |ui| {
        if toggle_switch(ui, value).changed() {
            changed = true;
        }
    });
    changed
}

/// Clean padded numeric input box (feels like an HTML `<input type="number">`, never a bare DragValue).
pub fn num_edit_u64(ui: &mut Ui, id_salt: &str, value: &mut u64, min: u64, max: u64, width: f32) -> bool {
    let id = ui.make_persistent_id(id_salt);
    let mut draft = ui
        .data_mut(|d| d.get_temp::<String>(id))
        .unwrap_or_else(|| value.to_string());
    // Sync draft when not focused and external value changed
    let has_focus = ui.memory(|m| m.has_focus(id));
    if !has_focus && draft != value.to_string() {
        draft = value.to_string();
    }
    let resp = ui.add(
        egui::TextEdit::singleline(&mut draft)
            .id(id)
            .margin(Margin::symmetric(9.0, 6.0))
            .desired_width(width)
            .font(TextStyle::Monospace),
    );
    let mut changed = false;
    if resp.changed() {
        let digits: String = draft.chars().filter(|c| c.is_ascii_digit()).collect();
        draft = digits;
        if let Ok(parsed) = draft.parse::<u64>() {
            let clamped = parsed.clamp(min, max);
            if clamped != *value {
                *value = clamped;
                changed = true;
            }
        } else if draft.is_empty() && min == 0 && *value != 0 {
            *value = 0;
            changed = true;
        }
    }
    if resp.lost_focus() {
        draft = value.to_string();
    }
    ui.data_mut(|d| d.insert_temp(id, draft));
    changed
}

pub fn num_edit_i32(ui: &mut Ui, id_salt: &str, value: &mut i32, min: i32, max: i32, width: f32) -> bool {
    let mut v = (*value).max(min) as u64;
    let changed = num_edit_u64(ui, id_salt, &mut v, min.max(0) as u64, max.max(0) as u64, width);
    if changed {
        *value = v as i32;
    }
    changed
}

pub fn num_edit_u16(ui: &mut Ui, id_salt: &str, value: &mut u16, min: u16, max: u16, width: f32) -> bool {
    let mut v = *value as u64;
    let changed = num_edit_u64(ui, id_salt, &mut v, min as u64, max as u64, width);
    if changed {
        *value = v as u16;
    }
    changed
}

pub fn num_edit_usize(ui: &mut Ui, id_salt: &str, value: &mut usize, min: usize, max: usize, width: f32) -> bool {
    let mut v = *value as u64;
    let changed = num_edit_u64(ui, id_salt, &mut v, min as u64, max as u64, width);
    if changed {
        *value = v as usize;
    }
    changed
}

pub fn num_edit_u32(ui: &mut Ui, id_salt: &str, value: &mut u32, min: u32, max: u32, width: f32) -> bool {
    let mut v = *value as u64;
    let changed = num_edit_u64(ui, id_salt, &mut v, min as u64, max as u64, width);
    if changed {
        *value = v as u32;
    }
    changed
}

pub fn num_edit_u8(ui: &mut Ui, id_salt: &str, value: &mut u8, min: u8, max: u8, width: f32) -> bool {
    let mut v = *value as u64;
    let changed = num_edit_u64(ui, id_salt, &mut v, min as u64, max as u64, width);
    if changed {
        *value = v as u8;
    }
    changed
}

/// Settings left-rail category item with optional live status dot.
pub fn settings_nav_item(
    ui: &mut Ui,
    active: bool,
    label: &str,
    dot_color: Option<Color32>,
) -> egui::Response {
    let (rect, resp) =
        ui.allocate_exact_size(Vec2::new(ui.available_width(), 34.0), egui::Sense::click());
    let hovered = resp.hovered();
    if active {
        ui.painter().rect_filled(rect, Rounding::same(8.0), GOLD_SOFT);
        ui.painter().rect_stroke(
            rect,
            Rounding::same(8.0),
            Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(224, 168, 28, 60)),
        );
        let bar = Rect::from_min_size(
            pos2(rect.left() + 1.0, rect.top() + 8.0),
            Vec2::new(3.0, rect.height() - 16.0),
        );
        ui.painter().rect_filled(bar, Rounding::same(2.0), GOLD);
    } else if hovered {
        ui.painter().rect_filled(rect, Rounding::same(8.0), BG_HOVER);
    }
    let col = if active {
        GOLD
    } else if hovered {
        TEXT_PRIMARY
    } else {
        TEXT_SECONDARY
    };
    ui.painter().text(
        pos2(rect.left() + 13.0, rect.center().y),
        egui::Align2::LEFT_CENTER,
        label,
        FontId::new(
            13.0,
            if active {
                font_semibold()
            } else {
                FontFamily::Proportional
            },
        ),
        col,
    );
    if let Some(dc) = dot_color {
        ui.painter()
            .circle_filled(pos2(rect.right() - 12.0, rect.center().y), 3.5, dc);
    }
    if hovered {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    resp
}

/// Sleek segmented sub-tab pill (used inside Live TV for IPTV / Custom / Source).
pub fn subtab_pill(ui: &mut Ui, active: bool, label: &str, count: Option<&str>) -> egui::Response {
    let text = match count {
        Some(c) => format!("{}  ({})", label, c),
        None => label.to_string(),
    };
    let (fill, stroke, col) = if active {
        (
            GOLD_SOFT,
            Stroke::new(1.0_f32, GOLD_DIM),
            GOLD,
        )
    } else {
        (BG_CARD, Stroke::new(1.0_f32, BORDER), TEXT_SECONDARY)
    };
    let resp = ui.add(
        egui::Button::new(
            RichText::new(text)
                .family(font_semibold())
                .size(13.0)
                .color(col),
        )
        .fill(fill)
        .stroke(stroke)
        .rounding(Rounding::same(8.0)),
    );
    if resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    resp
}

/// Interactive selectable torrent indexer card (matching Electron `.source-card`).
pub fn indexer_card(ui: &mut Ui, enabled: &mut bool, label: &str, hint: &str) -> bool {
    let w = ui.available_width();
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, 52.0), egui::Sense::click());
    let mut changed = false;
    if resp.clicked() {
        *enabled = !*enabled;
        changed = true;
    }
    if resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    let fill = if *enabled {
        Color32::from_rgb(31, 28, 20)
    } else if resp.hovered() {
        BG_HOVER
    } else {
        BG_INPUT
    };
    let stroke = if *enabled {
        Stroke::new(1.0_f32, GOLD_DIM)
    } else if resp.hovered() {
        Stroke::new(1.0_f32, BORDER_STRONG)
    } else {
        Stroke::new(1.0_f32, BORDER_SUBTLE)
    };
    ui.painter().rect_filled(rect, Rounding::same(8.0), fill);
    ui.painter().rect_stroke(rect, Rounding::same(8.0), stroke);

    // Check indicator circle/box on left
    let box_rect = Rect::from_center_size(pos2(rect.left() + 18.0, rect.center().y), Vec2::splat(16.0));
    if *enabled {
        ui.painter().rect_filled(box_rect, Rounding::same(4.5), GOLD);
        let p = ui.painter();
        let ck = Stroke::new(1.8_f32, GOLD_INK);
        p.line_segment(
            [
                pos2(box_rect.left() + 3.5, box_rect.center().y + 0.5),
                pos2(box_rect.center().x - 0.5, box_rect.bottom() - 4.0),
            ],
            ck,
        );
        p.line_segment(
            [
                pos2(box_rect.center().x - 0.5, box_rect.bottom() - 4.0),
                pos2(box_rect.right() - 3.5, box_rect.top() + 4.2),
            ],
            ck,
        );
    } else {
        ui.painter().rect_filled(box_rect, Rounding::same(4.5), BG_CARD);
        ui.painter()
            .rect_stroke(box_rect, Rounding::same(4.5), Stroke::new(1.0_f32, BORDER_STRONG));
    }

    // Label + hint
    ui.painter().text(
        pos2(rect.left() + 36.0, rect.top() + 17.0),
        egui::Align2::LEFT_CENTER,
        label,
        FontId::new(13.0, font_semibold()),
        if *enabled { TEXT_PRIMARY } else { TEXT_SECONDARY },
    );
    ui.painter().text(
        pos2(rect.left() + 36.0, rect.top() + 35.0),
        egui::Align2::LEFT_CENTER,
        hint,
        FontId::proportional(11.0),
        TEXT_MUTED,
    );
    changed
}

/// Grayed-out / locked indexer toggle card shown when a required companion tool (e.g. Webclaw)
/// is not yet installed.
pub fn indexer_card_locked(ui: &mut Ui, label: &str, hint: &str, tooltip: &str) {
    let w = ui.available_width();
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, 52.0), egui::Sense::hover());
    ui.painter()
        .rect_filled(rect, Rounding::same(8.0), Color32::from_rgb(18, 18, 22));
    ui.painter().rect_stroke(
        rect,
        Rounding::same(8.0),
        Stroke::new(1.0_f32, Color32::from_rgb(34, 34, 42)),
    );

    let box_rect = Rect::from_center_size(pos2(rect.left() + 18.0, rect.center().y), Vec2::splat(16.0));
    ui.painter()
        .rect_filled(box_rect, Rounding::same(4.5), Color32::from_rgb(24, 24, 28));
    ui.painter().rect_stroke(
        box_rect,
        Rounding::same(4.5),
        Stroke::new(1.0_f32, Color32::from_rgb(48, 48, 56)),
    );

    ui.painter().text(
        pos2(rect.left() + 36.0, rect.top() + 17.0),
        egui::Align2::LEFT_CENTER,
        label,
        FontId::new(13.0, font_semibold()),
        TEXT_MUTED,
    );
    ui.painter().text(
        pos2(rect.left() + 36.0, rect.top() + 35.0),
        egui::Align2::LEFT_CENTER,
        hint,
        FontId::proportional(11.0),
        Color32::from_rgb(95, 95, 108),
    );
    let badge_rect = Rect::from_min_size(pos2(rect.right() - 108.0, rect.top() + 15.0), Vec2::new(98.0, 22.0));
    ui.painter()
        .rect_filled(badge_rect, Rounding::same(5.0), Color32::from_rgb(28, 28, 34));
    ui.painter().text(
        badge_rect.center(),
        egui::Align2::CENTER_CENTER,
        "Needs Webclaw",
        FontId::proportional(10.5),
        TEXT_MUTED,
    );
    resp.on_hover_text(tooltip);
}
