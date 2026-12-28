//! Nightfeed Rust Design System — Warm Obsidian + Luminous Cinema Gold.
//! True Regular / Semibold / Bold / Mono font hierarchy, GPU-rounded cover-cropped images,
//! ambient artwork hero backdrops, crisp vector icons, padded inputs, and crafted UI primitives.

use egui::{
    epaint::{Mesh, RectShape, Vertex},
    pos2, Align, Color32, FontData, FontDefinitions, FontFamily, FontId, Frame, Layout, Margin,
    Painter, Pos2, Rect, RichText, Rounding, Shadow, Shape, Stroke, TextStyle, TextureId, Ui,
    UiBuilder, Vec2, Visuals,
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

/// Crisp vector-drawn chevron for collapsible accordions.
pub fn draw_chevron(painter: &Painter, center: Pos2, down: bool, color: Color32) {
    let s = Stroke::new(1.5_f32, color);
    if down {
        painter.line_segment(
            [pos2(center.x - 4.0, center.y - 2.0), pos2(center.x, center.y + 2.2)],
            s,
        );
        painter.line_segment(
            [pos2(center.x + 4.0, center.y - 2.0), pos2(center.x, center.y + 2.2)],
            s,
        );
    } else {
        painter.line_segment(
            [pos2(center.x - 2.0, center.y - 4.0), pos2(center.x + 2.2, center.y)],
            s,
        );
        painter.line_segment(
            [pos2(center.x - 2.0, center.y + 4.0), pos2(center.x + 2.2, center.y)],
            s,
        );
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

/// Clean collapsible Settings accordion matching Electron `.settings-fold`, with a live
/// right-aligned status pill and crisp vector chevron right in the header bar.
pub fn collapsible_section(
    ui: &mut Ui,
    id_salt: &str,
    title: &str,
    default_open: bool,
    status_pill: Option<(&str, &str)>,
    add_contents: impl FnOnce(&mut Ui),
) {
    let id = ui.make_persistent_id(id_salt);
    let mut open = ui.data_mut(|d| d.get_temp::<bool>(id).unwrap_or(default_open));
    let w = ui.available_width();

    Frame::none()
        .fill(BG_CARD)
        .rounding(Rounding::same(10.0))
        .stroke(Stroke::new(1.0_f32, BORDER))
        .inner_margin(0.0)
        .show(ui, |ui| {
            ui.set_width(w);
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                let (h_rect, h_resp) =
                    ui.allocate_exact_size(Vec2::new(w, 46.0), egui::Sense::click());
                if h_resp.hovered() {
                    ui.painter().rect_filled(
                        h_rect,
                        Rounding {
                            nw: 10.0,
                            ne: 10.0,
                            sw: if open { 0.0 } else { 10.0 },
                            se: if open { 0.0 } else { 10.0 },
                        },
                        BG_ROW_HOVER,
                    );
                    ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                }
                if h_resp.clicked() {
                    open = !open;
                    ui.data_mut(|d| d.insert_temp(id, open));
                }

                // Header title + optional live status pill + crisp vector chevron
                let inner_rect = h_rect.shrink2(Vec2::new(18.0, 0.0));
                ui.allocate_new_ui(UiBuilder::new().max_rect(inner_rect), |ui| {
                    ui.horizontal_centered(|ui| {
                        ui.label(
                            RichText::new(title)
                                .family(font_bold())
                                .size(11.5)
                                .color(GOLD),
                        );
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            let (chev_rect, _) =
                                ui.allocate_exact_size(Vec2::new(16.0, 16.0), egui::Sense::hover());
                            draw_chevron(ui.painter(), chev_rect.center(), open, TEXT_MUTED);
                            if let Some((pill_txt, pill_kind)) = status_pill {
                                ui.add_space(10.0);
                                badge(ui, pill_txt, pill_kind);
                            }
                        });
                    });
                });

                if open {
                    divider(ui);
                    Frame::none()
                        .inner_margin(Margin::symmetric(18.0, 16.0))
                        .show(ui, |ui| {
                            ui.set_width((w - 36.0).max(100.0));
                            ui.vertical(|ui| {
                                ui.spacing_mut().item_spacing.y = 8.0;
                                add_contents(ui);
                            });
                        });
                }
            });
        });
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
        "aired" | "info" => (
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
