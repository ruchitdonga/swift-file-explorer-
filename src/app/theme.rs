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
use std::sync::OnceLock;

/// Semibold family for titles and emphasis (falls back to the regular one).
pub const SEMIBOLD: &str = "semibold";

pub const RADIUS: u8 = 6;
pub const CARD_RADIUS: u8 = 8;

#[derive(Clone, Copy, Debug)]
pub struct Pal {
    pub dark: bool,
    /// Window chrome: tab strip, toolbars, sidebar, status bar.
    pub chrome: Color32,
    /// The rounded content card (file list, preview).
    pub content: Color32,
    pub card_stroke: Color32,
    /// Text fields and the address bar.
    pub field: Color32,
    pub field_hover: Color32,
    pub field_stroke: Color32,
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

static ACCENT: OnceLock<Option<Color32>> = OnceLock::new();

/// The Windows accent colour (read once from the registry, read-only), or
/// `None` to use the default blue.
fn system_accent() -> Option<Color32> {
    *ACCENT.get_or_init(|| {
        #[cfg(windows)]
        {
            use winreg::RegKey;
            use winreg::enums::HKEY_CURRENT_USER;
            // AccentColor is stored as 0xAABBGGRR.
            let k = RegKey::predef(HKEY_CURRENT_USER)
                .open_subkey(r"Software\Microsoft\Windows\DWM")
                .ok()?;
            let v: u32 = k.get_value("AccentColor").ok()?;
            Some(Color32::from_rgb(v as u8, (v >> 8) as u8, (v >> 16) as u8))
        }
        #[cfg(not(windows))]
        {
            None
        }
    })
}

pub fn palette(dark: bool) -> Pal {
    let sys = system_accent();
    if dark {
        // Lighten the system accent for dark backgrounds, like Windows does.
        let accent = sys.map_or(rgb(0x4CC2FF), |a| mix(a, Color32::WHITE, 0.35));
        let content = rgb(0x272727);
        Pal {
            dark,
            chrome: rgb(0x1C1C1C),
            content,
            card_stroke: rgb(0x333333),
            field: rgb(0x2C2C2C),
            field_hover: rgb(0x323232),
            field_stroke: rgb(0x3A3A3A),
            text: rgb(0xF3F3F3),
            text2: rgb(0xC5C5C5),
            text3: rgb(0x8B8B8B),
            accent,
            on_accent: rgb(0x000000),
            hover: white(13),
            pressed: white(8),
            selected: mix(content, accent, 0.24),
            selected_hover: mix(content, accent, 0.32),
            divider: white(18),
            danger: rgb(0xFF99A4),
        }
    } else {
        let accent = sys.map_or(rgb(0x005FB8), |a| mix(a, Color32::BLACK, 0.12));
        let content = rgb(0xFFFFFF);
        Pal {
            dark,
            chrome: rgb(0xF0F3F7),
            content,
            card_stroke: rgb(0xE2E5EA),
            field: rgb(0xFFFFFF),
            field_hover: rgb(0xFAFAFA),
            field_stroke: rgb(0xD9DCE1),
            text: rgb(0x1A1A1A),
            text2: rgb(0x5A5F66),
            text3: rgb(0x8C9097),
            accent,
            on_accent: rgb(0xFFFFFF),
            hover: black(10),
            pressed: black(16),
            selected: mix(content, accent, 0.14),
            selected_hover: mix(content, accent, 0.2),
            divider: black(18),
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
    v.window_fill = if p.dark { rgb(0x2B2B2B) } else { p.content };
    v.window_stroke = Stroke::new(1.0, p.card_stroke);
    v.window_corner_radius = CornerRadius::same(CARD_RADIUS);
    v.window_shadow = Shadow {
        offset: [0, 8],
        blur: 24,
        spread: 0,
        color: black(if p.dark { 110 } else { 40 }),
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
    v.selection.stroke = Stroke::new(1.0, p.accent);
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

    let button = if p.dark { rgb(0x2D2D2D) } else { p.field };
    let button_hover = if p.dark { rgb(0x353535) } else { rgb(0xF6F6F6) };
    let button_stroke = if p.dark { white(16) } else { black(22) };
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
    w.active.weak_bg_fill = if p.dark { rgb(0x292929) } else { rgb(0xF0F0F0) };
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
                    FontId::new(20.0, FontFamily::Name(SEMIBOLD.into())),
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
    ctx.set_fonts(defs);
}

/// Semibold font id.
pub fn semibold(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name(SEMIBOLD.into()))
}

/// A rounded content card (file list, preview) drawn on the chrome.
pub fn card_frame(p: &Pal) -> egui::Frame {
    egui::Frame::new()
        .fill(p.content)
        .stroke(Stroke::new(1.0, p.card_stroke))
        .corner_radius(CornerRadius::same(CARD_RADIUS))
}
