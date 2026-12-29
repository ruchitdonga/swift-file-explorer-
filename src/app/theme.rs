//! Look and feel: a Windows 11 (Fluent) inspired palette for dark and light
//! mode, egui visuals built from it, and the system UI font.
//!
//! Custom painters call [`pal`] so every surface uses the same colours.

use super::Settings;
use crate::settings::Theme;
use eframe::egui::{
    self, Color32, CornerRadius, FontData, FontFamily, FontId, Margin, Stroke, TextStyle, Ui,
    Visuals,
};

/// Semibold family for titles and emphasis (falls back to the regular one).
pub const SEMIBOLD: &str = "semibold";

/// Corners of buttons and rows, set by the design.
pub fn radius() -> u8 {
    super::design::now().radius
}

/// Corners of cards, menus and windows.
pub fn card_radius() -> u8 {
    super::design::now().card
}

/// Space between panels.
pub const GAP: i8 = 6;

/// "Workbench": a pro-tool look. Square panels separated by 1 px gaps,
/// each with a labelled header strip; graphite greys with a safety-orange
/// accent; colour-coded file types.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Pal {
    pub dark: bool,
    /// Panels: toolbar, browser, inspector, transfers.
    pub chrome: Color32,
    /// The file list.
    pub content: Color32,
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

pub fn rgb(v: u32) -> Color32 {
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

/// The colours in use, dark and light (`None` until settings are applied).
/// Second: the same without the user's accent.
static LOOK: std::sync::RwLock<Option<[[Pal; 2]; 2]>> = std::sync::RwLock::new(None);

fn set_look(s: &Settings) {
    let look = super::themes::look(&s.colors);
    let own = [true, false].map(|dark| look.pal(dark));
    let pals = [own.map(|p| with_accent(p, s.accent)), own];
    *LOOK.write().unwrap_or_else(|e| e.into_inner()) = Some(pals);
}

pub fn palette(dark: bool) -> Pal {
    let look = LOOK.read().unwrap_or_else(|e| e.into_inner());
    look.map_or_else(|| base_palette(dark), |l| l[0][usize::from(!dark)])
}

/// The accent of the theme itself.
pub fn own_accent(dark: bool) -> Color32 {
    let look = LOOK.read().unwrap_or_else(|e| e.into_inner());
    look.map_or_else(|| base_palette(dark), |l| l[1][usize::from(!dark)])
        .accent
}

/// The palette with the user's own accent colour.
pub fn with_accent(mut p: Pal, accent: Option<[u8; 3]>) -> Pal {
    if let Some([r, g, b]) = accent {
        let c = Color32::from_rgb(r, g, b);
        let lum = 0.2126 * c.r() as f32 + 0.7152 * c.g() as f32 + 0.0722 * c.b() as f32;
        p.accent = c;
        p.on_accent = if lum > 140.0 {
            rgb(0x18191B)
        } else {
            rgb(0xFFFFFF)
        };
        // A soft tint of the accent (text stays normal on it).
        p.selected = mix(p.content, c, if p.dark { 0.12 } else { 0.16 });
        p.selected_hover = mix(p.content, c, if p.dark { 0.17 } else { 0.22 });
    }
    p
}

pub fn base_palette(dark: bool) -> Pal {
    // Dark: "Graphite", a crisp pro-tool look (top bars darkest, sidebar and
    // Inspector a step up, files lightest), 1 px lines, orange for focus.
    // Light: "Clean", Windows 11 whites with warm greys.
    if dark {
        Pal {
            dark,
            chrome: rgb(0x212225),
            content: rgb(0x232428),
            gap: rgb(0x141517),
            card_stroke: rgb(0x2E2F33),
            field: rgb(0x1E1F22),
            field_hover: rgb(0x26272B),
            field_stroke: rgb(0x2E2F33),
            button: rgb(0x26272A),
            text: rgb(0xE6E6E3),
            text2: rgb(0xB4B5B8),
            text3: rgb(0x8F9093),
            accent: rgb(0xFF8A1F),
            on_accent: rgb(0x18191B),
            hover: white(10),
            pressed: white(5),
            selected: rgb(0x33291F),
            selected_hover: rgb(0x3B3023),
            divider: rgb(0x2A2B2F),
            danger: rgb(0xFF6B6B),
        }
    } else {
        Pal {
            dark,
            chrome: rgb(0xFAF9F7),
            content: rgb(0xFFFFFF),
            gap: rgb(0xECEAE6),
            card_stroke: rgb(0xE3E0DB),
            field: rgb(0xFFFFFF),
            field_hover: rgb(0xFFFFFF),
            field_stroke: rgb(0xE0DDD8),
            button: rgb(0xFFFFFF),
            text: rgb(0x1E1F21),
            text2: rgb(0x4A4B4F),
            text3: rgb(0x6B6C70),
            accent: rgb(0xF07A0C),
            on_accent: rgb(0x18191B),
            hover: black(9),
            pressed: black(16),
            selected: rgb(0xFDE9D6),
            selected_hover: rgb(0xFBDFC4),
            divider: rgb(0xECEAE6),
            danger: rgb(0xC42B1C),
        }
    }
}

/// A popup that holds text fields and check boxes. Menus hide the outline of
/// everything in them, which leaves those invisible until they are used.
pub fn form_popup(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui)) {
    let style = ui.ctx().global_style();
    ui.set_style(style);
    egui::Frame::new()
        .inner_margin(egui::Margin::symmetric(8, 6))
        .show(ui, |ui| {
            ui.with_layout(egui::Layout::top_down(egui::Align::Min), add);
        });
}

/// The frame of a dialog in the middle of the window.
pub fn dialog(ctx: &egui::Context) -> egui::Frame {
    egui::Frame::window(&ctx.global_style()).inner_margin(18)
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
    let r = CornerRadius::same(radius());
    v.panel_fill = p.chrome;
    use super::design::Tabs;
    let d = super::design::now();
    v.window_fill = d.float_fill(p);
    v.window_stroke = d.float_line(p);
    v.window_corner_radius = CornerRadius::same(card_radius());
    v.window_shadow = d.float_shadow(p.dark, true);
    v.popup_shadow = d.float_shadow(p.dark, false);
    v.menu_corner_radius = CornerRadius::same(card_radius());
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

    // A step lighter where menus and dialogs are lighter themselves.
    let lighter = p.dark && matches!(d.tabs, Tabs::Joined | Tabs::Capsule);
    let button = if lighter {
        mix(p.button, p.text, 0.07)
    } else {
        p.button
    };
    let button_hover = mix(button, p.text, 0.08);
    let button_stroke = Stroke::new(1.0, p.card_stroke).color;
    // Check boxes, radio circles and slider tracks: clear even when off.
    w.inactive.bg_fill = mix(p.field, p.text, 0.18);
    w.inactive.weak_bg_fill = button;
    w.inactive.bg_stroke = Stroke::new(1.0, button_stroke);
    w.inactive.fg_stroke = Stroke::new(1.0, p.text);
    w.inactive.corner_radius = r;
    w.inactive.expansion = 0.0;

    w.hovered.bg_fill = mix(p.field, p.text, 0.28);
    w.hovered.weak_bg_fill = button_hover;
    w.hovered.bg_stroke = Stroke::new(1.0, button_stroke);
    w.hovered.fg_stroke = Stroke::new(1.0, p.text);
    w.hovered.corner_radius = r;
    w.hovered.expansion = 0.0;

    w.active.bg_fill = mix(p.field, p.text, 0.28);
    w.active.weak_bg_fill = mix(p.button, p.gap, 0.3);
    w.active.bg_stroke = Stroke::new(1.0, p.accent);
    w.active.fg_stroke = Stroke::new(1.0, p.text);
    w.active.corner_radius = r;
    w.active.expansion = 0.0;

    w.open.bg_fill = p.field_hover;
    // Also behind a window's title.
    w.open.weak_bg_fill = mix(p.chrome, p.text, 0.04);
    w.open.bg_stroke = Stroke::new(1.0, button_stroke);
    w.open.fg_stroke = Stroke::new(1.0, p.text);
    w.open.corner_radius = r;
    if d.tabs == Tabs::Glass {
        // Buttons and fields are panes too, not solid blocks.
        let light = Color32::WHITE;
        let (rest, over) = if p.dark { (0.08, 0.14) } else { (0.7, 0.95) };
        v.text_edit_bg_color = Some(light.gamma_multiply(rest * 0.7));
        let w = &mut v.widgets;
        for (w, t) in [
            (&mut w.inactive, rest),
            (&mut w.hovered, over),
            (&mut w.active, rest * 0.7),
            (&mut w.open, rest * 0.5),
        ] {
            w.weak_bg_fill = light.gamma_multiply(t);
            w.bg_stroke = Stroke::new(1.0, p.text.gamma_multiply(0.13));
        }
        w.active.bg_stroke.color = p.accent;
        w.noninteractive.bg_stroke.color = p.text.gamma_multiply(0.13);
    }
    v
}

/// Apply theme, sizes and spacing for both light and dark mode.
pub fn apply(ctx: &egui::Context, s: &Settings) {
    set_look(s);
    let d = super::design::set(&s.design);
    super::view::set_row_height((s.density.row_height() + d.row_more).max(22.0));
    super::view::set_drag_anywhere(s.drag_whole_row);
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

/// The faint edge of a field or card.
pub fn card_edge(p: &Pal) -> Color32 {
    p.field_stroke
}

/// A text field's box, Windows 11 style: a light outline, a slightly
/// darker bottom edge, and an accent underline while focused (it fades).
pub fn paint_field(ui: &Ui, rect: egui::Rect, hovered: bool, focused: bool, id: egui::Id) {
    let p = pal(ui);
    let r = super::design::now().field_corner(rect.height());
    // A soft translucent pill on the backdrop (works over Mica too), a
    // little brighter on hover, solid while typing.
    // Solid, so text reads clearly on the glass; a touch brighter on hover.
    let d = super::design::now();
    let fill = d.field_fill(&p, hovered && !focused);
    ui.painter().rect_filled(rect, r, fill);
    if !focused {
        ui.painter()
            .rect_stroke(rect, r, d.field_line(&p), egui::StrokeKind::Inside);
    }
    let t = super::fx::fade(ui.ctx(), id.with("focusline"), focused, 0.15);
    if t > 0.0 {
        let w = rect.width() * (0.4 + 0.6 * t);
        let line = egui::Rect::from_center_size(
            egui::pos2(rect.center().x, rect.bottom() - 1.0),
            egui::vec2(w - 4.0 - 2.0 * f32::from(r.nw), 2.0),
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
