//! Vector icons painted with egui shapes (no image assets, no disk access).
//! On Windows real shell icons replace these where available.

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
    ChevronRight,
    Sort,
    Preview,
    Dual,
    Settings,
    Group,
    /// Three dots ("See more").
    More,
}

fn arc(p: &Painter, c: Pos2, r: f32, a0: f32, a1: f32, s: Stroke) {
    let n = 18;
    let pts: Vec<Pos2> = (0..=n)
        .map(|i| {
            let a = a0 + (a1 - a0) * i as f32 / n as f32;
            pos2(c.x + r * a.cos(), c.y + r * a.sin())
        })
        .collect();
    p.add(egui::Shape::line(pts, s));
}

pub fn glyph(p: &Painter, r: Rect, g: Glyph, color: Color32) {
    let s = Stroke::new(1.6, color);
    let c = r.center();
    let h = r.width().min(r.height()) * 0.5;
    let u = h * 0.62;
    use std::f32::consts::PI;
    match g {
        Glyph::Back | Glyph::Forward | Glyph::Up => {
            let (dir, perp) = match g {
                Glyph::Back => (vec2(-1.0, 0.0), vec2(0.0, 1.0)),
                Glyph::Forward => (vec2(1.0, 0.0), vec2(0.0, 1.0)),
                _ => (vec2(0.0, -1.0), vec2(1.0, 0.0)),
            };
            let tip = c + dir * u;
            p.line_segment([c - dir * u, tip], s);
            p.line_segment([tip, tip - dir * u * 0.6 + perp * u * 0.6], s);
            p.line_segment([tip, tip - dir * u * 0.6 - perp * u * 0.6], s);
        }
        Glyph::Refresh => {
            let (a0, a1) = (-PI * 0.35, PI * 1.45);
            arc(p, c, u * 0.85, a0, a1, s);
            let end = pos2(c.x + u * 0.85 * a1.cos(), c.y + u * 0.85 * a1.sin());
            let tangent = vec2(-a1.sin(), a1.cos());
            let normal = vec2(a1.cos(), a1.sin());
            let back = -tangent * u * 0.45;
            p.line_segment([end, end + back + normal * u * 0.35], s);
            p.line_segment([end, end + back - normal * u * 0.35], s);
        }
        Glyph::Details | Glyph::List => {
            for i in -1..=1 {
                let y = c.y + i as f32 * u * 0.6;
                if g == Glyph::Details {
                    p.line_segment([pos2(c.x - u, y), pos2(c.x + u, y)], s);
                } else {
                    p.circle_filled(pos2(c.x - u, y), 1.2, color);
                    p.line_segment([pos2(c.x - u * 0.6, y), pos2(c.x + u, y)], s);
                }
            }
        }
        Glyph::Grid => {
            for (dx, dy) in [(-1.0, -1.0), (1.0, -1.0), (-1.0, 1.0), (1.0, 1.0)] {
                let q = Rect::from_center_size(
                    c + vec2(dx * u * 0.5, dy * u * 0.5),
                    vec2(u * 0.7, u * 0.7),
                );
                p.rect_stroke(q, CornerRadius::same(1), s, StrokeKind::Middle);
            }
        }
        Glyph::Search => {
            p.circle_stroke(c - vec2(u * 0.2, u * 0.2), u * 0.55, s);
            p.line_segment([c + vec2(u * 0.2, u * 0.2), c + vec2(u * 0.8, u * 0.8)], s);
        }
        Glyph::Close => {
            p.line_segment([c - vec2(u, u) * 0.6, c + vec2(u, u) * 0.6], s);
            p.line_segment([c + vec2(-u, u) * 0.6, c + vec2(u, -u) * 0.6], s);
        }
        Glyph::Plus => {
            p.line_segment([c - vec2(u, 0.0), c + vec2(u, 0.0)], s);
            p.line_segment([c - vec2(0.0, u), c + vec2(0.0, u)], s);
        }
        Glyph::Cut => {
            p.circle_stroke(c + vec2(-u * 0.45, u * 0.55), u * 0.3, s);
            p.circle_stroke(c + vec2(u * 0.45, u * 0.55), u * 0.3, s);
            p.line_segment([c + vec2(-u * 0.25, u * 0.3), c + vec2(u * 0.4, -u)], s);
            p.line_segment([c + vec2(u * 0.25, u * 0.3), c + vec2(-u * 0.4, -u)], s);
        }
        Glyph::Copy => {
            p.rect_stroke(
                Rect::from_min_size(c + vec2(-u * 0.8, -u * 0.8), vec2(u * 1.1, u * 1.2)),
                CornerRadius::same(2),
                s,
                StrokeKind::Middle,
            );
            p.rect_stroke(
                Rect::from_min_size(c + vec2(-u * 0.3, -u * 0.35), vec2(u * 1.1, u * 1.2)),
                CornerRadius::same(2),
                s,
                StrokeKind::Middle,
            );
        }
        Glyph::Paste => {
            p.rect_stroke(
                Rect::from_center_size(c + vec2(0.0, u * 0.1), vec2(u * 1.5, u * 1.7)),
                CornerRadius::same(2),
                s,
                StrokeKind::Middle,
            );
            p.rect_filled(
                Rect::from_center_size(c + vec2(0.0, -u * 0.75), vec2(u * 0.7, u * 0.35)),
                CornerRadius::same(1),
                color,
            );
        }
        Glyph::Rename => {
            p.rect_stroke(
                Rect::from_center_size(c, vec2(u * 1.9, u * 1.0)),
                CornerRadius::same(2),
                s,
                StrokeKind::Middle,
            );
            p.line_segment([c + vec2(u * 0.3, -u * 0.8), c + vec2(u * 0.3, u * 0.8)], s);
        }
        Glyph::Delete => {
            p.line_segment([c + vec2(-u, -u * 0.6), c + vec2(u, -u * 0.6)], s);
            p.line_segment(
                [c + vec2(-u * 0.3, -u * 0.9), c + vec2(u * 0.3, -u * 0.9)],
                s,
            );
            let body = vec![
                c + vec2(-u * 0.75, -u * 0.6),
                c + vec2(-u * 0.55, u),
                c + vec2(u * 0.55, u),
                c + vec2(u * 0.75, -u * 0.6),
            ];
            p.add(egui::Shape::line(body, s));
        }
        Glyph::NewFolder => {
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
        }
        Glyph::ChevronDown => {
            let w = u * 0.55;
            p.line_segment([c + vec2(-w, -w * 0.5), c + vec2(0.0, w * 0.5)], s);
            p.line_segment([c + vec2(0.0, w * 0.5), c + vec2(w, -w * 0.5)], s);
        }
        Glyph::ChevronRight => {
            let w = u * 0.5;
            p.line_segment([c + vec2(-w * 0.5, -w), c + vec2(w * 0.5, 0.0)], s);
            p.line_segment([c + vec2(w * 0.5, 0.0), c + vec2(-w * 0.5, w)], s);
        }
        Glyph::Sort => {
            let x0 = c.x - u * 0.45;
            let x1 = c.x + u * 0.45;
            p.line_segment([pos2(x0, c.y - u), pos2(x0, c.y + u)], s);
            p.line_segment([pos2(x0, c.y - u), pos2(x0 - u * 0.35, c.y - u * 0.6)], s);
            p.line_segment([pos2(x0, c.y - u), pos2(x0 + u * 0.35, c.y - u * 0.6)], s);
            p.line_segment([pos2(x1, c.y - u), pos2(x1, c.y + u)], s);
            p.line_segment([pos2(x1, c.y + u), pos2(x1 - u * 0.35, c.y + u * 0.6)], s);
            p.line_segment([pos2(x1, c.y + u), pos2(x1 + u * 0.35, c.y + u * 0.6)], s);
        }
        Glyph::More => {
            for dx in [-0.6, 0.0, 0.6] {
                p.circle_filled(pos2(c.x + dx * h, c.y), h * 0.16, color);
            }
        }
        Glyph::Group => {
            for i in 0..2 {
                let y = c.y - u * 0.6 + i as f32 * u * 1.1;
                p.rect_filled(
                    Rect::from_min_size(pos2(c.x - u, y - 1.0), vec2(u * 0.5, 2.5)),
                    CornerRadius::ZERO,
                    color,
                );
                p.line_segment(
                    [
                        pos2(c.x - u * 0.3, y + u * 0.35),
                        pos2(c.x + u, y + u * 0.35),
                    ],
                    s,
                );
            }
        }
        Glyph::Preview | Glyph::Dual => {
            let q = Rect::from_center_size(c, vec2(u * 2.0, u * 1.6));
            p.rect_stroke(q, CornerRadius::same(2), s, StrokeKind::Middle);
            let x = if g == Glyph::Preview {
                q.right() - u * 0.7
            } else {
                q.center().x
            };
            p.line_segment([pos2(x, q.top()), pos2(x, q.bottom())], s);
        }
        Glyph::Settings => {
            p.circle_stroke(c, u * 0.4, s);
            for i in 0..8 {
                let a = i as f32 * PI / 4.0;
                let d = vec2(a.cos(), a.sin());
                p.line_segment(
                    [c + d * u * 0.62, c + d * u * 0.95],
                    Stroke::new(2.2, color),
                );
            }
            p.circle_stroke(c, u * 0.68, s);
        }
    }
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
    if on {
        ui.painter().rect_filled(rect, r, pal.selected);
    }
    if enabled && resp.is_pointer_button_down_on() {
        ui.painter().rect_filled(rect, r, pal.pressed);
    } else if enabled && resp.hovered() {
        ui.painter().rect_filled(rect, r, pal.hover);
    }
    let color = if !enabled {
        pal.text3.gamma_multiply(0.6)
    } else if on {
        pal.accent
    } else {
        pal.text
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
