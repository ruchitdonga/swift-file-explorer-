//! A tiny SVG path painter for the toolbar icons: icons are written as
//! path data on a 24×24 grid with 2-unit strokes (the common line-icon
//! style), flattened to polylines at the size they're drawn, and stroked
//! with round caps. Sharp at every display scaling, no image files.

use crate::raster::{flatten, round_rect};
use eframe::egui::{self, Color32, Painter, Pos2, Rect, Shape, Stroke, pos2, vec2};

/// One drawing element on the 24×24 grid.
#[derive(Clone, Copy, Debug)]
pub enum El {
    /// SVG path data (M L H V C S Q A Z, absolute and relative).
    Path(&'static str),
    /// Stroked circle: cx, cy, r.
    Circle(f32, f32, f32),
    /// Filled dot: cx, cy, r.
    Dot(f32, f32, f32),
    /// Stroked rounded rectangle: x, y, w, h, corner radius.
    Rect(f32, f32, f32, f32, f32),
}

/// Paint `els` into the square `r` (24 grid units across) in `color`.
pub fn draw(p: &Painter, r: Rect, els: &[El], color: Color32) {
    draw_turned(p, r, els, color, 0.0);
}

/// The same, turned clockwise about its middle by `angle` radians.
pub fn draw_turned(p: &Painter, r: Rect, els: &[El], color: Color32, angle: f32) {
    let side = r.width().min(r.height());
    let k = side / 24.0;
    let o = r.center() - vec2(side, side) * 0.5;
    let turn = egui::emath::Rot2::from_angle(angle);
    let at = |x: f32, y: f32| {
        let q = pos2(o.x + x * k, o.y + y * k);
        if angle == 0.0 {
            q
        } else {
            r.center() + turn * (q - r.center())
        }
    };
    // 2 grid units, but never hairline-thin or blobby.
    let w = (2.0 * k).clamp(1.2, 2.4);
    let stroke = Stroke::new(w, color);
    // Points per curve: enough to look round at this size.
    let steps = ((side / 2.0) as usize).clamp(6, 24);
    for el in els {
        match *el {
            El::Circle(cx, cy, rad) => {
                p.circle_stroke(at(cx, cy), rad * k, stroke);
            }
            El::Dot(cx, cy, rad) => {
                p.circle_filled(at(cx, cy), rad * k, color);
            }
            El::Rect(x, y, rw, rh, rr) => {
                let pts = round_rect(x, y, rw, rh, rr, steps / 2);
                let pts = pts.into_iter().map(|(x, y)| at(x, y)).collect();
                p.add(Shape::closed_line(pts, stroke));
            }
            El::Path(d) => {
                for (pts, closed) in flatten(d, steps) {
                    let pts: Vec<Pos2> = pts.into_iter().map(|(x, y)| at(x, y)).collect();
                    stroke_poly(p, pts, closed, stroke);
                }
            }
        }
    }
}

fn stroke_poly(p: &Painter, pts: Vec<Pos2>, closed: bool, s: Stroke) {
    if pts.is_empty() {
        return;
    }
    let cap = |q: Pos2| {
        p.circle_filled(q, s.width * 0.5, s.color);
    };
    if pts.len() == 1 || (pts.len() == 2 && pts[0].distance(pts[1]) < 0.01) {
        cap(pts[0]); // a dot
        return;
    }
    if closed {
        p.add(Shape::closed_line(pts, s));
    } else {
        let (a, b) = (pts[0], pts[pts.len() - 1]);
        // Round joins: a dot on every corner sharper than ~45°.
        for w in pts.windows(3) {
            let (d1, d2) = (w[1] - w[0], w[2] - w[1]);
            if d1.length() > 0.0 && d2.length() > 0.0 && d1.normalized().dot(d2.normalized()) < 0.7
            {
                cap(w[1]);
            }
        }
        p.add(Shape::line(pts, s));
        cap(a);
        cap(b);
    }
}
