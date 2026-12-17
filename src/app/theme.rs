//! Look and feel: a Windows 11 (Fluent) inspired palette for dark and light
//! mode, egui visuals built from it, and the system UI font.
//!
//! Custom painters call [`pal`] so every surface uses the same colours.

use super::Settings;
use crate::settings::Theme;
use eframe::egui::{
    self, Color32, CornerRadius, FontData, FontFamily, FontId, Margin, Shadow, Stroke, TextStyle,
    Ui, Visuals,
};

/// Semibold family for titles and emphasis (falls back to the regular one).
pub const SEMIBOLD: &str = "semibold";

pub const RADIUS: u8 = 6;
pub const CARD_RADIUS: u8 = 8;

/// Windows draws Mica behind the window: leave the backdrop unpainted.
pub static MICA: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub fn mica() -> bool {
    MICA.load(std::sync::atomic::Ordering::Relaxed)
}

/// Glass look on: translucent cards over the soft backdrop.
pub static GLASS: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);

pub fn glass() -> bool {
    GLASS.load(std::sync::atomic::Ordering::Relaxed)
}

/// One soft glow of the backdrop: x, y, radius, colour, strength.
type Glow = (f32, f32, f32, Color32, f32);

/// The window backdrop for the glass look: warm orange and graphite glows
/// melting into each other (a vertex-coloured mesh, so it is smooth at any
/// size and costs next to nothing). Translucent cards over it read as
/// frosted glass, because the backdrop itself is already soft.
pub fn paint_backdrop(ctx: &egui::Context, rect: egui::Rect, dark: bool) {
    // (x, y, radius, colour, strength), in units of the window's longer side.
    let (base, blobs): (Color32, [Glow; 4]) = if dark {
        (
            rgb(0x151517),
            [
                (0.95, -0.1, 0.55, rgb(0xFF8A1F), 0.30),
                (0.1, 1.0, 0.6, rgb(0x4A4B50), 0.55),
                (0.45, 0.55, 0.35, rgb(0x5A3A1E), 0.35),
                (-0.1, 0.05, 0.4, rgb(0x2E2F33), 0.6),
            ],
        )
    } else {
        (
            rgb(0xE7E1D8),
            [
                (0.0, 0.0, 0.55, rgb(0xF5A04A), 0.55),
                (1.0, 1.0, 0.6, rgb(0x8E8F94), 0.45),
                (0.5, 0.85, 0.35, rgb(0xF2C04C), 0.35),
                (0.95, 0.05, 0.35, rgb(0xF3EEE7), 0.6),
            ],
        )
    };
    let (cols, rows) = (32usize, 20usize);
    let side = rect.width().max(rect.height()).max(1.0);
    let mut mesh = egui::Mesh::default();
    for j in 0..=rows {
        for i in 0..=cols {
            let u = i as f32 / cols as f32;
            let v = j as f32 / rows as f32;
            let pos = rect.min + egui::vec2(u * rect.width(), v * rect.height());
            let (px, py) = (u * rect.width() / side, v * rect.height() / side);
            let mut c = [base.r() as f32, base.g() as f32, base.b() as f32];
            for (bx, by, r, col, k) in blobs {
                let (dx, dy) = (
                    px - bx * rect.width() / side,
                    py - by * rect.height() / side,
                );
                let t = (-(dx * dx + dy * dy) / (r * r)).exp() * k;
                c[0] += (col.r() as f32 - c[0]) * t;
                c[1] += (col.g() as f32 - c[1]) * t;
                c[2] += (col.b() as f32 - c[2]) * t;
            }
            mesh.colored_vertex(pos, Color32::from_rgb(c[0] as u8, c[1] as u8, c[2] as u8));
        }
    }
    let w = (cols + 1) as u32;
    for j in 0..rows as u32 {
        for i in 0..cols as u32 {
            let a = j * w + i;
            mesh.add_triangle(a, a + 1, a + w);
            mesh.add_triangle(a + 1, a + w + 1, a + w);
        }
    }
    ctx.layer_painter(egui::LayerId::background()).add(mesh);
}

/// A card's fill: translucent in the glass look.
pub fn card_fill(p: &Pal) -> Color32 {
    if glass() {
        p.content.gamma_multiply(if p.dark { 0.72 } else { 0.7 })
    } else {
        p.content
    }
}

/// A floating card: soft shadow, (glass) fill, a faint edge and a bright
/// top edge like light catching glass.
pub fn paint_card(painter: &egui::Painter, r: egui::Rect, p: &Pal) {
    let cr = CornerRadius::same(CARD_RADIUS);
    painter.add(
        Shadow {
            offset: [0, 6],
            blur: 22,
            spread: 0,
            color: black(if p.dark { 90 } else { 26 }),
        }
        .as_shape(r, cr),
    );
    painter.rect(
        r,
        cr,
        card_fill(p),
        Stroke::new(1.0, card_edge(p)),
        egui::StrokeKind::Inside,
    );
    card_highlight(painter, r, p);
}

/// The bright line along a card's top edge.
pub fn card_highlight(painter: &egui::Painter, r: egui::Rect, p: &Pal) {
    let inset = CARD_RADIUS as f32;
    painter.hline(
        (r.left() + inset)..=(r.right() - inset),
        r.top() + 0.5,
        Stroke::new(1.0, white(if p.dark { 34 } else { 235 })),
    );
}

/// Frame for a card-shaped panel (pair with `card_highlight`).
pub fn card_frame(p: &Pal) -> egui::Frame {
    egui::Frame::new()
        .fill(card_fill(p))
        .stroke(Stroke::new(1.0, card_edge(p)))
        .corner_radius(CornerRadius::same(CARD_RADIUS))
        .shadow(Shadow {
            offset: [0, 6],
            blur: 22,
            spread: 0,
            color: black(if p.dark { 90 } else { 26 }),
        })
}
/// Space between panels.
pub const GAP: i8 = 6;

/// "Workbench": a pro-tool look. Square panels separated by 1 px gaps,
/// each with a labelled header strip; graphite greys with a safety-orange
/// accent; colour-coded file types.
#[derive(Clone, Copy, Debug)]
pub struct Pal {
    pub dark: bool,
    /// Panels: toolbar, browser, inspector, transfers.
    pub chrome: Color32,
    /// The file list.
    pub content: Color32,
    /// Panel header strips and the status bar.
    pub header: Color32,
    /// The 1 px gaps between panels (window background).
    pub gap: Color32,
    pub card_stroke: Color32,
    /// Inset fields: address bar, search, values.
    pub field: Color32,
    pub field_hover: Color32,
    pub field_stroke: Color32,
    /// Raised buttons.
    pub button: Color32,
    pub text: Color32,
    pub text2: Color32,
    pub text3: Color32,
    pub accent: Color32,
    /// Text drawn on an accent fill.
    pub on_accent: Color32,
    pub hover: Color32,
    pub pressed: Color32,
    pub selected: Color32,
    pub selected_hover: Color32,
    pub divider: Color32,
    pub danger: Color32,
}

fn rgb(v: u32) -> Color32 {
    Color32::from_rgb((v >> 16) as u8, (v >> 8) as u8, v as u8)
}

fn white(a: u8) -> Color32 {
    Color32::from_white_alpha(a)
}

fn black(a: u8) -> Color32 {
    Color32::from_black_alpha(a)
}

/// Blend `c` over `base` with weight `t` (0..1), opaque result.
pub fn mix(base: Color32, c: Color32, t: f32) -> Color32 {
    let l = |a: u8, b: u8| (a as f32 + (b as f32 - a as f32) * t).round() as u8;
    Color32::from_rgb(l(base.r(), c.r()), l(base.g(), c.g()), l(base.b(), c.b()))
}

/// Custom accent: 0 = default, else 0x01RRGGBB.
static ACCENT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

pub fn set_accent(c: Option<[u8; 3]>) {
    let v = c.map_or(0, |[r, g, b]| {
        0x0100_0000 | (r as u32) << 16 | (g as u32) << 8 | b as u32
    });
    ACCENT.store(v, std::sync::atomic::Ordering::Relaxed);
}

/// Accent presets offered in Settings (the first is the default).
pub const ACCENTS: [(&str, [u8; 3]); 8] = [
    ("Orange", [0xFF, 0x8A, 0x1F]),
    ("Amber", [0xF5, 0xB7, 0x00]),
    ("Lime", [0x8B, 0xC3, 0x4A]),
    ("Teal", [0x1F, 0xB8, 0xA6]),
    ("Blue", [0x3B, 0x8E, 0xF0]),
    ("Violet", [0x9B, 0x6B, 0xF2]),
    ("Pink", [0xEC, 0x5B, 0x9C]),
    ("Red", [0xE5, 0x48, 0x4D]),
];

pub fn palette(dark: bool) -> Pal {
    let mut p = base_palette(dark);
    let v = ACCENT.load(std::sync::atomic::Ordering::Relaxed);
    if v != 0 {
        let c = rgb(v & 0xFF_FFFF);
        let lum = 0.2126 * c.r() as f32 + 0.7152 * c.g() as f32 + 0.0722 * c.b() as f32;
        p.accent = c;
        p.on_accent = if lum > 140.0 {
            rgb(0x18191B)
        } else {
            rgb(0xFFFFFF)
        };
        // A soft tint of the accent (text stays normal on it).
        p.selected = mix(p.content, c, if dark { 0.26 } else { 0.2 });
        p.selected_hover = mix(p.content, c, if dark { 0.33 } else { 0.27 });
    }
    p
}

fn base_palette(dark: bool) -> Pal {
    // "Mica": a warm, quiet backdrop (Windows 11's Mica shows through it
    // where available), one content layer for files, and the orange accent
    // used for focus and selection only.
    if dark {
        Pal {
            dark,
            chrome: rgb(0x2A2A2D),
            content: rgb(0x2C2D30),
            header: rgb(0x2C2D30),
            gap: rgb(0x1F1F21),
            card_stroke: rgb(0x3A3B3F),
            field: rgb(0x323336),
            field_hover: rgb(0x38393C),
            field_stroke: rgb(0x3A3B3F),
            button: rgb(0x36373A),
            text: rgb(0xE8E8E5),
            text2: rgb(0xA9AAAD),
            text3: rgb(0x8F9093),
            accent: rgb(0xFF8A1F),
            on_accent: rgb(0x18191B),
            hover: white(12),
            pressed: white(6),
            selected: rgb(0x55391F),
            selected_hover: rgb(0x634224),
            divider: rgb(0x38393C),
            danger: rgb(0xFF6B6B),
        }
    } else {
        Pal {
            dark,
            chrome: rgb(0xF6F3EF),
            content: rgb(0xFBFAF8),
            header: rgb(0xFBFAF8),
            gap: rgb(0xEDE7E0),
            card_stroke: rgb(0xDCD7D1),
            field: rgb(0xFFFFFF),
            field_hover: rgb(0xFFFFFF),
            field_stroke: rgb(0xD6D1CB),
            button: rgb(0xFFFFFF),
            text: rgb(0x1E1F21),
            text2: rgb(0x4A4B4F),
            text3: rgb(0x606165),
            accent: rgb(0xF07A0C),
            on_accent: rgb(0x18191B),
            hover: black(10),
            pressed: black(18),
            selected: rgb(0xF9DEC5),
            selected_hover: rgb(0xF7D3B1),
            divider: rgb(0xE7E2DC),
            danger: rgb(0xC42B1C),
        }
    }
}

/// Palette for the current theme.
pub fn pal(ui: &Ui) -> Pal {
    palette(ui.visuals().dark_mode)
}

pub fn pal_ctx(ctx: &egui::Context) -> Pal {
    palette(ctx.global_style().visuals.dark_mode)
}

fn visuals(p: &Pal) -> Visuals {
    let mut v = if p.dark {
        Visuals::dark()
    } else {
        Visuals::light()
    };
    let r = CornerRadius::same(RADIUS);
    v.panel_fill = p.chrome;
    v.window_fill = p.chrome;
    v.window_stroke = Stroke::new(1.0, p.card_stroke);
    v.window_corner_radius = CornerRadius::same(CARD_RADIUS);
    v.window_shadow = Shadow {
        offset: [0, 8],
        blur: 24,
        spread: 0,
        color: black(if p.dark { 140 } else { 50 }),
    };
    v.popup_shadow = Shadow {
        offset: [0, 4],
        blur: 16,
        spread: 0,
        color: black(if p.dark { 100 } else { 32 }),
    };
    v.menu_corner_radius = CornerRadius::same(CARD_RADIUS);
    v.extreme_bg_color = p.field;
    v.text_edit_bg_color = Some(p.field);
    v.faint_bg_color = p.hover;
    v.hyperlink_color = p.accent;
    v.warn_fg_color = rgb(0xF7B955);
    v.error_fg_color = p.danger;
    v.selection.bg_fill = p.accent;
    // egui draws selected text (and selected-button text) in this colour.
    v.selection.stroke = Stroke::new(1.0, p.on_accent);
    v.button_frame = true;
    v.collapsing_header_frame = false;
    v.indent_has_left_vline = false;
    v.slider_trailing_fill = true;
    v.handle_shape = egui::style::HandleShape::Circle;

    let w = &mut v.widgets;
    w.noninteractive.bg_fill = p.content;
    w.noninteractive.weak_bg_fill = p.content;
    w.noninteractive.bg_stroke = Stroke::new(1.0, p.divider);
    w.noninteractive.fg_stroke = Stroke::new(1.0, p.text2);
    w.noninteractive.corner_radius = r;

    let button = p.button;
    let button_hover = mix(p.button, p.text, 0.08);
    let button_stroke = Stroke::new(1.0, p.card_stroke).color;
    w.inactive.bg_fill = p.field;
    w.inactive.weak_bg_fill = button;
    w.inactive.bg_stroke = Stroke::new(1.0, button_stroke);
    w.inactive.fg_stroke = Stroke::new(1.0, p.text);
    w.inactive.corner_radius = r;
    w.inactive.expansion = 0.0;

    w.hovered.bg_fill = p.field_hover;
    w.hovered.weak_bg_fill = button_hover;
    w.hovered.bg_stroke = Stroke::new(1.0, button_stroke);
    w.hovered.fg_stroke = Stroke::new(1.0, p.text);
    w.hovered.corner_radius = r;
    w.hovered.expansion = 0.0;

    w.active.bg_fill = p.field;
    w.active.weak_bg_fill = mix(p.button, p.gap, 0.3);
    w.active.bg_stroke = Stroke::new(1.0, p.accent);
    w.active.fg_stroke = Stroke::new(1.0, p.text);
    w.active.corner_radius = r;
    w.active.expansion = 0.0;

    w.open.bg_fill = p.field_hover;
    w.open.weak_bg_fill = button_hover;
    w.open.bg_stroke = Stroke::new(1.0, button_stroke);
    w.open.fg_stroke = Stroke::new(1.0, p.text);
    w.open.corner_radius = r;
    v
}

/// Apply theme, sizes and spacing for both light and dark mode.
pub fn apply(ctx: &egui::Context, s: &Settings) {
    set_accent(s.accent);
    super::view::set_row_height(s.density.row_height());
    super::view::set_drag_anywhere(s.drag_anywhere);
    super::view::set_icon_px(s.icon_size.px());
    super::view::set_click_options(s.check_boxes, s.single_click);
    ctx.set_theme(match s.theme {
        Theme::Dark => egui::ThemePreference::Dark,
        Theme::Light => egui::ThemePreference::Light,
        Theme::System => egui::ThemePreference::System,
    });
    ctx.set_zoom_factor(s.ui_scale);
    for theme in [egui::Theme::Dark, egui::Theme::Light] {
        let p = palette(theme == egui::Theme::Dark);
        ctx.style_mut_of(theme, |style| {
            style.visuals = visuals(&p);
            let sp = &mut style.spacing;
            sp.item_spacing = egui::vec2(8.0, 6.0);
            sp.button_padding = egui::vec2(10.0, 5.0);
            sp.interact_size.y = 28.0;
            sp.menu_margin = Margin::same(6);
            sp.window_margin = Margin::same(16);
            // Menus, windows and panels ease in and out (0 = instant).
            style.animation_time = if s.animations { 0.16 } else { 0.0 };
            sp.indent = 16.0;
            sp.icon_width = 16.0;
            sp.icon_width_inner = 9.0;
            sp.combo_height = 300.0;
            style.interaction.tooltip_delay = 0.4;
            style.text_styles = [
                (TextStyle::Small, FontId::proportional(12.0)),
                (TextStyle::Body, FontId::proportional(14.0)),
                (TextStyle::Button, FontId::proportional(14.0)),
                (
                    TextStyle::Heading,
                    FontId::new(17.0, FontFamily::Name(SEMIBOLD.into())),
                ),
                (TextStyle::Monospace, FontId::monospace(13.0)),
            ]
            .into();
        });
    }
}

/// Font files for the UI, best first: (regular candidates, semibold).
fn ui_font_files() -> (&'static [&'static str], &'static [&'static str]) {
    if cfg!(windows) {
        (
            &[
                r"C:\Windows\Fonts\segoeui.ttf",
                r"C:\Windows\Fonts\SegUIVar.ttf",
            ],
            &[r"C:\Windows\Fonts\seguisb.ttf"],
        )
    } else {
        (
            &[
                "/usr/share/fonts/opentype/inter/Inter-Regular.otf",
                "/usr/share/fonts/truetype/inter/Inter-Regular.ttf",
                "/usr/share/fonts/truetype/noto/NotoSans-Regular.ttf",
                "/usr/share/fonts/noto/NotoSans-Regular.ttf",
                "/usr/share/fonts/truetype/ubuntu/Ubuntu-R.ttf",
                "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
            ],
            &[
                "/usr/share/fonts/opentype/inter/Inter-SemiBold.otf",
                "/usr/share/fonts/truetype/inter/Inter-SemiBold.ttf",
                "/usr/share/fonts/truetype/noto/NotoSans-SemiBold.ttf",
                "/usr/share/fonts/truetype/noto/NotoSans-Bold.ttf",
                "/usr/share/fonts/noto/NotoSans-SemiBold.ttf",
                "/usr/share/fonts/truetype/ubuntu/Ubuntu-M.ttf",
                "/usr/share/fonts/truetype/dejavu/DejaVuSans-Bold.ttf",
            ],
        )
    }
}

fn first_readable(paths: &[&str]) -> Option<(String, Vec<u8>)> {
    paths.iter().find_map(|p| {
        std::fs::read(p).ok().filter(|b| !b.is_empty()).map(|b| {
            let name = std::path::Path::new(p)
                .file_stem()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_default();
            (name, b)
        })
    })
}

/// Use the system UI font (Segoe UI on Windows) instead of egui's default,
/// plus a semibold face for titles. Missing files keep egui's fonts.
pub fn install_fonts(ctx: &egui::Context) {
    let (regular, semibold) = ui_font_files();
    let mut defs = egui::FontDefinitions::default();
    let mut reg_name = None;
    if let Some((name, bytes)) = first_readable(regular) {
        defs.font_data
            .insert(name.clone(), FontData::from_owned(bytes).into());
        if let Some(f) = defs.families.get_mut(&FontFamily::Proportional) {
            f.insert(0, name.clone());
        }
        reg_name = Some(name);
    }
    let mut sb = defs
        .families
        .get(&FontFamily::Proportional)
        .cloned()
        .unwrap_or_default();
    if let Some((name, bytes)) = first_readable(semibold) {
        defs.font_data
            .insert(name.clone(), FontData::from_owned(bytes).into());
        sb.insert(0, name);
    } else if let Some(r) = reg_name {
        // No semibold file: at least keep the same face.
        sb.retain(|n| n != &r);
        sb.insert(0, r);
    }
    defs.families.insert(FontFamily::Name(SEMIBOLD.into()), sb);
    let mono: &[&str] = if cfg!(windows) {
        &[
            r"C:\Windows\Fonts\CascadiaMono.ttf",
            r"C:\Windows\Fonts\consola.ttf",
        ]
    } else {
        &[
            "/usr/share/fonts/truetype/jetbrains-mono/JetBrainsMono-Regular.ttf",
            "/usr/share/fonts/truetype/dejavu/DejaVuSansMono.ttf",
        ]
    };
    if let Some((name, bytes)) = first_readable(mono) {
        defs.font_data
            .insert(name.clone(), FontData::from_owned(bytes).into());
        if let Some(f) = defs.families.get_mut(&FontFamily::Monospace) {
            f.insert(0, name);
        }
    }
    ctx.set_fonts(defs);
}

/// Semibold font id.
pub fn semibold(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name(SEMIBOLD.into()))
}

/// Monospace font id (paths, sizes, dates).
pub fn mono(size: f32) -> FontId {
    FontId::monospace(size)
}

/// The faint edge of a content card on the backdrop.
pub fn card_edge(p: &Pal) -> Color32 {
    match (p.dark, glass()) {
        (true, _) => Color32::from_white_alpha(18),
        (false, true) => Color32::from_white_alpha(150),
        (false, false) => Color32::from_black_alpha(16),
    }
}

/// A text field's box, Windows 11 style: a light outline, a slightly
/// darker bottom edge, and an accent underline while focused (it fades).
pub fn paint_field(ui: &Ui, rect: egui::Rect, hovered: bool, focused: bool, id: egui::Id) {
    let p = pal(ui);
    let r = CornerRadius::same(8);
    // A soft translucent pill on the backdrop (works over Mica too), a
    // little brighter on hover, solid while typing.
    let fill = if focused {
        p.field
    } else if p.dark {
        Color32::from_white_alpha(if hovered { 22 } else { 13 })
    } else {
        Color32::from_white_alpha(if hovered { 235 } else { 175 })
    };
    ui.painter().rect_filled(rect, r, fill);
    if !focused {
        ui.painter().rect_stroke(
            rect,
            r,
            Stroke::new(1.0, card_edge(&p)),
            egui::StrokeKind::Inside,
        );
    }
    let t = super::fx::fade(ui.ctx(), id.with("focusline"), focused, 0.15);
    if t > 0.0 {
        let w = rect.width() * (0.4 + 0.6 * t);
        let line = egui::Rect::from_center_size(
            egui::pos2(rect.center().x, rect.bottom() - 1.0),
            egui::vec2(w - 16.0, 2.0),
        );
        ui.painter()
            .rect_filled(line, CornerRadius::same(1), p.accent.gamma_multiply(t));
    }
}

/// A panel's header: an icon, a label, a hairline under it, and optional
/// controls on the right. Returns the strip's rect.
pub fn panel_header(
    ui: &mut Ui,
    icon: Option<super::icons::Glyph>,
    title: &str,
    right: impl FnOnce(&mut Ui),
) -> egui::Rect {
    let p = pal(ui);
    let (rect, _) =
        ui.allocate_exact_size(egui::vec2(ui.available_width(), 32.0), egui::Sense::hover());
    ui.painter().hline(
        (rect.left() + 8.0)..=(rect.right() - 8.0),
        rect.bottom() - 0.5,
        Stroke::new(1.0, p.divider),
    );
    // Controls first (right to left), so the title can stop before them.
    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(rect.shrink2(egui::vec2(8.0, 2.0)))
            .layout(egui::Layout::right_to_left(egui::Align::Center)),
    );
    right(&mut child);
    let used = child.min_rect();
    let title_end = if used.width() > 1.0 {
        used.left() - 10.0
    } else {
        rect.right() - 10.0
    };
    let mut x = rect.left() + 10.0;
    if let Some(g) = icon {
        super::icons::glyph(
            ui.painter(),
            egui::Rect::from_min_size(egui::pos2(x, rect.center().y - 6.5), egui::vec2(13.0, 13.0)),
            g,
            p.text3,
        );
        x += 20.0;
    }
    super::view::paint_text(
        ui.painter(),
        egui::Rect::from_min_max(
            egui::pos2(x, rect.top()),
            egui::pos2(title_end.max(x), rect.bottom()),
        ),
        title,
        semibold(12.5),
        p.text2,
        false,
    );
    rect
}
