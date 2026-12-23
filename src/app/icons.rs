//! Vector icons painted with egui shapes (no image assets, no disk access).
//! On Windows real shell icons replace these where available.

use super::vector::El;
use crate::model::Kind;
use crate::platform::DriveKind;
use eframe::egui::{
    self, Color32, CornerRadius, Painter, Pos2, Rect, Stroke, StrokeKind, pos2, vec2,
};

pub fn kind_color(kind: Kind) -> Color32 {
    match kind {
        Kind::Folder => Color32::from_rgb(0xF2, 0xC0, 0x4C),
        Kind::Image => Color32::from_rgb(0x3D, 0xA8, 0x6B),
        Kind::Video => Color32::from_rgb(0xD9, 0x4F, 0x70),
        Kind::Audio => Color32::from_rgb(0xA0, 0x6C, 0xD5),
        Kind::Document => Color32::from_rgb(0x3B, 0x82, 0xF6),
        Kind::Code => Color32::from_rgb(0x14, 0xB8, 0xA6),
        Kind::Archive => Color32::from_rgb(0xE0, 0x8A, 0x2E),
        Kind::Executable => Color32::from_rgb(0x64, 0x74, 0x8B),
        Kind::Other => Color32::from_rgb(0x94, 0xA3, 0xB8),
    }
}

/// Square icon rect of size `s` centred in `r`.
pub fn icon_rect(r: Rect, s: f32) -> Rect {
    Rect::from_center_size(r.center(), vec2(s, s))
}

pub fn folder(p: &Painter, r: Rect, open: bool) {
    let c = kind_color(Kind::Folder);
    let back = c.gamma_multiply(0.80);
    let w = r.width();
    let h = r.height();
    let top = r.top() + h * 0.18;
    let tab = Rect::from_min_max(
        pos2(r.left() + w * 0.04, top),
        pos2(r.left() + w * 0.45, top + h * 0.16),
    );
    let rr = CornerRadius::same((w * 0.08).clamp(1.0, 4.0) as u8);
    p.rect_filled(tab, rr, back);
    let body = Rect::from_min_max(
        pos2(r.left() + w * 0.04, top + h * 0.10),
        pos2(r.right() - w * 0.04, r.bottom() - h * 0.12),
    );
    p.rect_filled(body, rr, back);
    let front_top = if open { top + h * 0.30 } else { top + h * 0.22 };
    let front = Rect::from_min_max(pos2(body.left(), front_top), body.max);
    p.rect_filled(front, rr, c);
}

pub fn file(p: &Painter, r: Rect, kind: Kind, ext: &str) {
    let w = r.width();
    let h = r.height();
    let page = Rect::from_min_max(
        pos2(r.left() + w * 0.16, r.top() + h * 0.06),
        pos2(r.right() - w * 0.16, r.bottom() - h * 0.06),
    );
    let fold = page.width() * 0.32;
    let paper = Color32::from_rgb(0xF5, 0xF7, 0xFA);
    let edge = Color32::from_rgb(0x9A, 0xA4, 0xB2);
    let pts = vec![
        page.left_top(),
        pos2(page.right() - fold, page.top()),
        pos2(page.right(), page.top() + fold),
        page.right_bottom(),
        page.left_bottom(),
    ];
    p.add(egui::Shape::convex_polygon(
        pts,
        paper,
        Stroke::new(1.0, edge),
    ));
    p.add(egui::Shape::convex_polygon(
        vec![
            pos2(page.right() - fold, page.top()),
            pos2(page.right() - fold, page.top() + fold),
            pos2(page.right(), page.top() + fold),
        ],
        Color32::from_rgb(0xD5, 0xDB, 0xE3),
        Stroke::new(1.0, edge),
    ));
    let c = kind_color(kind);
    if w >= 28.0 && !ext.is_empty() {
        // Large icons: a coloured label with the extension.
        let band = Rect::from_min_max(
            pos2(page.left() - w * 0.06, page.center().y),
            pos2(page.right() - w * 0.10, page.center().y + h * 0.22),
        );
        p.rect_filled(band, CornerRadius::same(2), c);
        let txt: String = ext.chars().take(4).collect::<String>().to_uppercase();
        p.text(
            band.center(),
            egui::Align2::CENTER_CENTER,
            txt,
            egui::FontId::proportional((h * 0.17).clamp(7.0, 22.0)),
            Color32::WHITE,
        );
    } else {
        let band = Rect::from_min_max(
            pos2(page.left() + 2.0, page.bottom() - h * 0.30),
            pos2(page.right() - 2.0, page.bottom() - 2.0),
        );
        p.rect_filled(band, CornerRadius::same(1), c);
    }
}

pub fn entry(p: &Painter, r: Rect, kind: Kind, ext: &str) {
    match kind {
        Kind::Folder => folder(p, r, false),
        Kind::Archive => archive(p, r, ext),
        _ => file(p, r, kind, ext),
    }
}

/// An archive: an amber package with a zipper down the middle.
pub fn archive(p: &Painter, r: Rect, ext: &str) {
    let w = r.width();
    let h = r.height();
    let body = Rect::from_min_max(
        pos2(r.left() + w * 0.14, r.top() + h * 0.08),
        pos2(r.right() - w * 0.14, r.bottom() - h * 0.06),
    );
    let fill = Color32::from_rgb(0xE3, 0xA5, 0x3B);
    let dark = Color32::from_rgb(0x8A, 0x5A, 0x14);
    let lid = Color32::from_rgb(0xC9, 0x8A, 0x26);
    let rad = CornerRadius::same(if w >= 28.0 { 3 } else { 1 });
    p.rect(
        body,
        rad,
        fill,
        Stroke::new(1.0, dark),
        egui::StrokeKind::Inside,
    );
    // Lid band.
    let lid_h = body.height() * 0.16;
    p.rect_filled(
        Rect::from_min_max(
            body.min + vec2(1.0, 1.0),
            pos2(body.right() - 1.0, body.top() + lid_h),
        ),
        CornerRadius::ZERO,
        lid,
    );
    // Zipper teeth, alternating either side of the centre line.
    let cx = body.center().x;
    let tooth_w = (w * 0.09).max(2.0);
    let tooth_h = (h * 0.045).max(1.0);
    let zip_end = body.top() + body.height() * if w >= 28.0 { 0.52 } else { 0.62 };
    let mut y = body.top() + 1.0;
    let mut left = true;
    while y + tooth_h <= zip_end {
        let x0 = if left { cx - tooth_w } else { cx };
        p.rect_filled(
            Rect::from_min_size(pos2(x0, y), vec2(tooth_w, tooth_h)),
            CornerRadius::ZERO,
            dark,
        );
        y += tooth_h * 1.6;
        left = !left;
    }
    // Pull tab.
    let tab = Rect::from_center_size(
        pos2(cx, zip_end + h * 0.06),
        vec2((w * 0.16).max(3.0), (h * 0.12).max(3.0)),
    );
    p.rect(
        tab,
        CornerRadius::same(1),
        Color32::from_rgb(0xF5, 0xF0, 0xE6),
        Stroke::new(1.0, dark),
        egui::StrokeKind::Inside,
    );
    if w >= 28.0 && !ext.is_empty() {
        let txt: String = ext.chars().take(4).collect::<String>().to_uppercase();
        p.text(
            pos2(cx, body.bottom() - body.height() * 0.14),
            egui::Align2::CENTER_CENTER,
            txt,
            egui::FontId::proportional((h * 0.15).clamp(7.0, 20.0)),
            Color32::from_rgb(0x4A, 0x2E, 0x06),
        );
    }
}

pub fn drive(p: &Painter, r: Rect, kind: DriveKind, google: bool) {
    let w = r.width();
    let h = r.height();
    if google {
        // Simple tri-colour Drive logo.
        let a = pos2(r.left() + w * 0.5, r.top() + h * 0.12);
        let b = pos2(r.left() + w * 0.06, r.top() + h * 0.80);
        let c = pos2(r.right() - w * 0.06, r.top() + h * 0.80);
        let s = Stroke::new((w * 0.16).max(2.0), Color32::from_rgb(0x1E, 0xA3, 0x62));
        p.line_segment([a, b], s);
        p.line_segment(
            [b, c],
            Stroke::new(s.width, Color32::from_rgb(0x44, 0x85, 0xF4)),
        );
        p.line_segment(
            [c, a],
            Stroke::new(s.width, Color32::from_rgb(0xFF, 0xBA, 0x00)),
        );
        return;
    }
    if kind == DriveKind::Phone {
        // A phone: rounded body, screen, home dot.
        let body = Rect::from_center_size(r.center(), vec2(w * 0.56, h * 0.92));
        p.rect_filled(
            body,
            CornerRadius::same(3),
            Color32::from_rgb(0x8B, 0x95, 0xA5),
        );
        let screen = Rect::from_min_max(
            pos2(body.left() + w * 0.07, body.top() + h * 0.1),
            pos2(body.right() - w * 0.07, body.bottom() - h * 0.18),
        );
        p.rect_filled(
            screen,
            CornerRadius::same(1),
            Color32::from_rgb(0x3B, 0x82, 0xF6),
        );
        p.circle_filled(
            pos2(body.center().x, body.bottom() - h * 0.09),
            (w * 0.05).max(1.0),
            Color32::from_rgb(0xE5, 0xE7, 0xEB),
        );
        return;
    }
    let body = Rect::from_min_max(
        pos2(r.left() + w * 0.06, r.top() + h * 0.30),
        pos2(r.right() - w * 0.06, r.bottom() - h * 0.22),
    );
    let (fill, accent) = match kind {
        DriveKind::Network => (
            Color32::from_rgb(0x7C, 0x8B, 0x9E),
            Color32::from_rgb(0x22, 0xC5, 0x5E),
        ),
        DriveKind::Removable => (
            Color32::from_rgb(0x8B, 0x95, 0xA5),
            Color32::from_rgb(0xF5, 0x9E, 0x0B),
        ),
        DriveKind::Optical => (
            Color32::from_rgb(0xA0, 0xA8, 0xB5),
            Color32::from_rgb(0x3B, 0x82, 0xF6),
        ),
        DriveKind::Cloud => (Color32::from_rgb(0x60, 0xA5, 0xFA), Color32::WHITE),
        _ => (
            Color32::from_rgb(0x9C, 0xA3, 0xAF),
            Color32::from_rgb(0x22, 0xC5, 0x5E),
        ),
    };
    if kind == DriveKind::Cloud {
        cloud(p, r.shrink(w * 0.05), fill);
        return;
    }
    p.rect_filled(body, CornerRadius::same(2), fill);
    p.circle_filled(
        pos2(body.right() - w * 0.16, body.center().y),
        (w * 0.06).max(1.5),
        accent,
    );
    if kind == DriveKind::Network {
        p.line_segment(
            [
                pos2(body.center().x, body.bottom()),
                pos2(body.center().x, r.bottom()),
            ],
            Stroke::new(1.5, fill),
        );
        p.line_segment(
            [
                pos2(body.left(), r.bottom() - 1.0),
                pos2(body.right(), r.bottom() - 1.0),
            ],
            Stroke::new(1.5, fill),
        );
    }
}

/// Cloud glyph (online-only badge, cloud drives).
pub fn cloud(p: &Painter, r: Rect, color: Color32) {
    let w = r.width();
    let h = r.height();
    let base = r.top() + h * 0.70;
    p.circle_filled(pos2(r.left() + w * 0.32, base - h * 0.08), w * 0.20, color);
    p.circle_filled(pos2(r.left() + w * 0.55, base - h * 0.22), w * 0.26, color);
    p.circle_filled(pos2(r.left() + w * 0.76, base - h * 0.06), w * 0.17, color);
    p.rect_filled(
        Rect::from_min_max(
            pos2(r.left() + w * 0.14, base - h * 0.10),
            pos2(r.right() - w * 0.08, base + h * 0.10),
        ),
        CornerRadius::same((h * 0.1) as u8),
        color,
    );
}

/// Small badge drawn in the bottom-left corner of an icon.
pub fn cloud_badge(p: &Painter, icon: Rect) {
    let s = (icon.width() * 0.55).clamp(9.0, 22.0);
    let r = Rect::from_min_size(
        pos2(icon.left() - s * 0.15, icon.bottom() - s * 0.75),
        vec2(s, s),
    );
    cloud(p, r, Color32::from_rgb(0x25, 0x63, 0xEB));
}

pub fn pin_badge(p: &Painter, icon: Rect) {
    let s = (icon.width() * 0.40).clamp(7.0, 16.0);
    let c = Pos2::new(icon.left() + s * 0.35, icon.bottom() - s * 0.35);
    p.circle_filled(c, s * 0.5, Color32::from_rgb(0x16, 0xA3, 0x4A));
    p.line_segment(
        [c + vec2(-s * 0.22, 0.0), c + vec2(-s * 0.05, s * 0.18)],
        Stroke::new(1.5, Color32::WHITE),
    );
    p.line_segment(
        [c + vec2(-s * 0.05, s * 0.18), c + vec2(s * 0.25, -s * 0.18)],
        Stroke::new(1.5, Color32::WHITE),
    );
}

pub fn link_badge(p: &Painter, icon: Rect) {
    let s = (icon.width() * 0.40).clamp(7.0, 14.0);
    let r = Rect::from_min_size(pos2(icon.left(), icon.bottom() - s), vec2(s, s));
    p.rect(
        r,
        CornerRadius::same(1),
        Color32::WHITE,
        Stroke::new(1.0, Color32::from_rgb(0x2B, 0x6C, 0xB0)),
        StrokeKind::Inside,
    );
    p.arrow(
        pos2(r.left() + s * 0.25, r.bottom() - s * 0.25),
        vec2(s * 0.5, -s * 0.5),
        Stroke::new(1.2, Color32::from_rgb(0x2B, 0x6C, 0xB0)),
    );
}

/// Toolbar glyphs, painted as strokes so they never depend on font coverage.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Glyph {
    Back,
    Forward,
    Up,
    Refresh,
    Details,
    List,
    Grid,
    Search,
    Close,
    Plus,
    Cut,
    Copy,
    Paste,
    Rename,
    Delete,
    NewFolder,
    ChevronDown,
    ChevronUp,
    ChevronRight,
    Sort,
    Preview,
    Dual,
    Settings,
    Group,
    /// Three dots ("See more").
    More,
}

/// The line icons, on a 24×24 grid (see `vector`).
fn glyph_els(g: Glyph) -> &'static [El] {
    use El::*;
    match g {
        Glyph::Back => &[Path("M19 12H5 M12 19l-7-7 7-7")],
        Glyph::Forward => &[Path("M5 12h14 M12 5l7 7-7 7")],
        Glyph::Up => &[Path("M12 19V5 M5 12l7-7 7 7")],
        Glyph::Refresh => &[Path("M21 12a9 9 0 1 1-2.64-6.36 M21 3v6h-6")],
        Glyph::Details => &[Path("M3 6h18 M3 12h18 M3 18h18")],
        Glyph::List => &[
            Path("M9 6h12 M9 12h12 M9 18h12"),
            Dot(4.5, 6.0, 1.4),
            Dot(4.5, 12.0, 1.4),
            Dot(4.5, 18.0, 1.4),
        ],
        Glyph::Grid => &[
            Rect(3.0, 3.0, 7.5, 7.5, 1.8),
            Rect(13.5, 3.0, 7.5, 7.5, 1.8),
            Rect(3.0, 13.5, 7.5, 7.5, 1.8),
            Rect(13.5, 13.5, 7.5, 7.5, 1.8),
        ],
        Glyph::Search => &[Circle(10.5, 10.5, 6.5), Path("M20 20l-4.8-4.8")],
        Glyph::Close => &[Path("M18 6 6 18 M6 6l12 12")],
        Glyph::Plus => &[Path("M5 12h14 M12 5v14")],
        Glyph::Cut => &[
            Circle(6.0, 6.0, 3.0),
            Circle(6.0, 18.0, 3.0),
            Path("M20 4 8.12 15.88 M14.47 14.48 20 20 M8.12 8.12 12 12"),
        ],
        Glyph::Copy => &[
            Rect(8.0, 8.0, 13.0, 13.0, 2.5),
            Path("M4 16c-1.1 0-2-.9-2-2V5c0-1.7 1.3-3 3-3h9c1.1 0 2 .9 2 2"),
        ],
        Glyph::Paste => &[
            Rect(8.0, 2.0, 8.0, 4.0, 1.2),
            Path("M16 4h2a2 2 0 0 1 2 2v14a2 2 0 0 1-2 2H6a2 2 0 0 1-2-2V6a2 2 0 0 1 2-2h2"),
        ],
        Glyph::Rename => &[Path(
            "M12 20h9 M16.5 3.5a2.12 2.12 0 0 1 3 3L7 19l-4 1 1-4Z",
        )],
        Glyph::Delete => &[Path(
            "M3 6h18 M19 6v14a2 2 0 0 1-2 2H7a2 2 0 0 1-2-2V6 \
             M8 6V4a2 2 0 0 1 2-2h4a2 2 0 0 1 2 2v2 M10 11v6 M14 11v6",
        )],
        Glyph::ChevronDown => &[Path("M6 9l6 6 6-6")],
        Glyph::ChevronUp => &[Path("M6 15l6-6 6 6")],
        Glyph::ChevronRight => &[Path("M9 18l6-6-6-6")],
        Glyph::Sort => &[Path("M3 8l4-4 4 4 M7 4v16 M21 16l-4 4-4-4 M17 20V4")],
        Glyph::More => &[
            Dot(5.0, 12.0, 1.7),
            Dot(12.0, 12.0, 1.7),
            Dot(19.0, 12.0, 1.7),
        ],
        Glyph::Group => &[Path("M3 5h6 M3 14h6 M8 9.5h13 M8 18.5h13")],
        Glyph::Preview => &[Rect(3.0, 3.0, 18.0, 18.0, 2.5), Path("M15 3v18")],
        Glyph::Dual => &[Rect(3.0, 3.0, 18.0, 18.0, 2.5), Path("M12 3v18")],
        Glyph::Settings => &[
            Path(
                "M12.22 2h-.44a2 2 0 0 0-2 2v.18a2 2 0 0 1-1 1.73l-.43.25a2 2 0 0 1-2 0l-.15-.08\
                 a2 2 0 0 0-2.73.73l-.22.38a2 2 0 0 0 .73 2.73l.15.1a2 2 0 0 1 1 1.72v.51\
                 a2 2 0 0 1-1 1.74l-.15.09a2 2 0 0 0-.73 2.73l.22.38a2 2 0 0 0 2.73.73l.15-.08\
                 a2 2 0 0 1 2 0l.43.25a2 2 0 0 1 1 1.73V20a2 2 0 0 0 2 2h.44a2 2 0 0 0 2-2v-.18\
                 a2 2 0 0 1 1-1.73l.43-.25a2 2 0 0 1 2 0l.15.08a2 2 0 0 0 2.73-.73l.22-.39\
                 a2 2 0 0 0-.73-2.73l-.15-.08a2 2 0 0 1-1-1.74v-.5a2 2 0 0 1 1-1.74l.15-.09\
                 a2 2 0 0 0 .73-2.73l-.22-.38a2 2 0 0 0-2.73-.73l-.15.08a2 2 0 0 1-2 0l-.43-.25\
                 a2 2 0 0 1-1-1.73V4a2 2 0 0 0-2-2z",
            ),
            Circle(12.0, 12.0, 3.0),
        ],
        Glyph::NewFolder => &[],
    }
}

pub fn glyph(p: &Painter, r: Rect, g: Glyph, color: Color32) {
    if g == Glyph::NewFolder {
        // Coloured: a folder with a green plus.
        let c = r.center();
        let u = r.width().min(r.height()) * 0.5 * 0.62;
        folder(
            p,
            Rect::from_center_size(c - vec2(u * 0.2, 0.0), vec2(u * 1.8, u * 1.8)),
            false,
        );
        let pc = c + vec2(u * 0.65, u * 0.55);
        p.circle_filled(pc, u * 0.45, Color32::from_rgb(0x16, 0xA3, 0x4A));
        let w = Stroke::new(1.4, Color32::WHITE);
        p.line_segment([pc - vec2(u * 0.25, 0.0), pc + vec2(u * 0.25, 0.0)], w);
        p.line_segment([pc - vec2(0.0, u * 0.25), pc + vec2(0.0, u * 0.25)], w);
        return;
    }
    // The 24-grid icons fill ~75 % of their box; the old glyphs used ~62 %
    // of `r`, so draw them in a box a bit smaller than `r`.
    let side = r.width().min(r.height()) * 0.84;
    super::vector::draw(
        p,
        Rect::from_center_size(r.center(), vec2(side, side)),
        glyph_els(g),
        color,
    );
}

/// Icon button that stays highlighted while `on` (pane toggles).
pub fn toggle_button(ui: &mut egui::Ui, g: Glyph, on: bool, tip: &str) -> egui::Response {
    icon_button(ui, g, true, on, tip)
}

fn icon_button(ui: &mut egui::Ui, g: Glyph, enabled: bool, on: bool, tip: &str) -> egui::Response {
    let pal = super::theme::pal(ui);
    let sense = if enabled {
        egui::Sense::click()
    } else {
        egui::Sense::hover()
    };
    let (rect, resp) = ui.allocate_exact_size(vec2(34.0, 32.0), sense);
    let r = CornerRadius::same(super::theme::RADIUS);
    let ctx = ui.ctx().clone();
    // Fill fades between off, hovered and on; pressing darkens it.
    let on_t = super::fx::fade(&ctx, resp.id.with("on"), on, 0.15);
    let hov_t = super::fx::fade(&ctx, resp.id.with("hov"), enabled && resp.hovered(), 0.12);
    if on_t > 0.0 {
        ui.painter()
            .rect_filled(rect, r, pal.selected.gamma_multiply(on_t));
    }
    if enabled && resp.is_pointer_button_down_on() {
        ui.painter().rect_filled(rect, r, pal.pressed);
    } else if hov_t > 0.0 {
        ui.painter()
            .rect_filled(rect, r, pal.hover.gamma_multiply(hov_t));
    }
    let color = if !enabled {
        pal.text3.gamma_multiply(0.6)
    } else {
        super::theme::mix(pal.text, pal.accent, on_t)
    };
    glyph(
        ui.painter(),
        Rect::from_center_size(rect.center(), vec2(20.0, 20.0)),
        g,
        color,
    );
    resp.on_hover_text(tip)
}

/// A small house (Home).
pub fn home(p: &Painter, r: Rect, c: Color32) {
    let s = Stroke::new(1.5, c);
    let x0 = r.left() + r.width() * 0.18;
    let x1 = r.right() - r.width() * 0.18;
    let ym = r.top() + r.height() * 0.45;
    p.add(egui::Shape::line(
        vec![
            pos2(r.left() + 1.0, ym + 1.0),
            pos2(r.center().x, r.top() + 1.5),
            pos2(r.right() - 1.0, ym + 1.0),
        ],
        s,
    ));
    p.add(egui::Shape::line(
        vec![
            pos2(x0, ym - 1.0),
            pos2(x0, r.bottom() - 1.0),
            pos2(x1, r.bottom() - 1.0),
            pos2(x1, ym - 1.0),
        ],
        s,
    ));
    p.rect_filled(
        Rect::from_min_max(
            pos2(
                r.center().x - r.width() * 0.1,
                r.bottom() - r.height() * 0.38,
            ),
            pos2(r.center().x + r.width() * 0.1, r.bottom() - 1.0),
        ),
        CornerRadius::same(1),
        c,
    );
}

/// Line icons for the sidebar places (same 24-grid style as the toolbar).
pub mod line {
    use super::super::vector::El::{self, *};

    pub const HOME: &[El] = &[Path(
        "M3 10.5 12 3l9 7.5 M5 9v11a1 1 0 0 0 1 1h4v-6h4v6h4a1 1 0 0 0 1-1V9",
    )];
    pub const IMAGE: &[El] = &[
        Rect(3.0, 3.0, 18.0, 18.0, 3.0),
        Circle(9.0, 9.0, 2.0),
        Path("M21 15l-5-5L5 21"),
    ];
    pub const PC: &[El] = &[Rect(3.0, 4.0, 18.0, 12.0, 2.0), Path("M1.5 20h21")];
    pub const MEMORY: &[El] = &[
        Rect(5.0, 5.0, 14.0, 14.0, 2.5),
        Rect(9.5, 9.5, 5.0, 5.0, 1.0),
        Path("M9 5V2 M15 5V2 M9 22v-3 M15 22v-3 M5 9H2 M5 15H2 M22 9h-3 M22 15h-3"),
    ];
    pub const NETWORK: &[El] = &[
        Circle(12.0, 5.0, 2.5),
        Circle(5.0, 19.0, 2.5),
        Circle(19.0, 19.0, 2.5),
        Path("M12 7.5v5 M12 12.5L6.5 17 M12 12.5l5.5 4.5"),
    ];
    pub const DESKTOP: &[El] = &[Rect(2.0, 3.0, 20.0, 14.0, 2.5), Path("M8 21h8 M12 17v4")];
    pub const DOWNLOAD: &[El] = &[Path("M12 3v12 M7 10l5 5 5-5 M5 21h14")];
    pub const DOCUMENT: &[El] = &[Path(
        "M14 2H6a2 2 0 0 0-2 2v16a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V8z M14 2v6h6 M8 13h8 M8 17h5",
    )];
    pub const MUSIC: &[El] = &[
        Path("M9 18V5l12-2v13"),
        Circle(6.0, 18.0, 3.0),
        Circle(18.0, 16.0, 3.0),
    ];
    pub const VIDEO: &[El] = &[Rect(2.0, 4.0, 20.0, 16.0, 3.0), Path("M10 9l5 3-5 3z")];
    pub const FOLDER: &[El] = &[Path(
        "M3 7a2 2 0 0 1 2-2h4l2 2h8a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2z",
    )];
    pub const TRASH: &[El] = &[Path(
        "M3 6h18 M19 6v14a2 2 0 0 1-2 2H7a2 2 0 0 1-2-2V6 M8 6V4a2 2 0 0 1 2-2h4a2 2 0 0 1 2 2v2 M10 11v6 M14 11v6",
    )];
    pub const SEARCH: &[El] = &[Circle(10.5, 10.5, 6.5), Path("M20 20l-4.8-4.8")];
}
