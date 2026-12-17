//! A tiny SVG path painter for the toolbar icons: icons are written as
//! path data on a 24×24 grid with 2-unit strokes (the common line-icon
//! style), flattened to polylines at the size they're drawn, and stroked
//! with round caps. Sharp at every display scaling, no image files.

use eframe::egui::{Color32, Painter, Pos2, Rect, Shape, Stroke, pos2, vec2};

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
    let side = r.width().min(r.height());
    let k = side / 24.0;
    let o = r.center() - vec2(side, side) * 0.5;
    let at = |x: f32, y: f32| pos2(o.x + x * k, o.y + y * k);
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

fn round_rect(x: f32, y: f32, w: f32, h: f32, r: f32, n: usize) -> Vec<(f32, f32)> {
    let r = r.min(w / 2.0).min(h / 2.0);
    let mut pts = Vec::new();
    let corners = [
        (x + w - r, y + r, -90.0f32),
        (x + w - r, y + h - r, 0.0),
        (x + r, y + h - r, 90.0),
        (x + r, y + r, 180.0),
    ];
    for (cx, cy, a0) in corners {
        for i in 0..=n.max(1) {
            let a = (a0 + 90.0 * i as f32 / n.max(1) as f32).to_radians();
            pts.push((cx + r * a.cos(), cy + r * a.sin()));
        }
    }
    pts
}

/// Split path data into numbers and command letters.
fn tokens(d: &str) -> Vec<Tok> {
    let mut out = Vec::new();
    let b = d.as_bytes();
    let mut i = 0;
    while i < b.len() {
        let c = b[i] as char;
        if c.is_ascii_alphabetic() {
            out.push(Tok::Cmd(c));
            i += 1;
        } else if c == '-' || c == '.' || c.is_ascii_digit() {
            let start = i;
            i += 1;
            let mut dot = c == '.';
            while i < b.len() {
                let ch = b[i] as char;
                if ch.is_ascii_digit() {
                    i += 1;
                } else if ch == '.' && !dot {
                    dot = true;
                    i += 1;
                } else if (ch == 'e' || ch == 'E') && i + 1 < b.len() {
                    i += 1;
                    if b[i] == b'-' || b[i] == b'+' {
                        i += 1;
                    }
                } else {
                    break;
                }
            }
            if let Ok(v) = d[start..i].parse::<f32>() {
                out.push(Tok::Num(v));
            }
        } else {
            i += 1; // spaces, commas
        }
    }
    out
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Tok {
    Cmd(char),
    Num(f32),
}

type Sub = (Vec<(f32, f32)>, bool);

/// Flatten path data into polylines (points, closed?).
pub fn flatten(d: &str, steps: usize) -> Vec<Sub> {
    let toks = tokens(d);
    let mut subs: Vec<Sub> = Vec::new();
    let mut cur: Vec<(f32, f32)> = Vec::new();
    let (mut x, mut y) = (0.0f32, 0.0f32);
    let (mut sx, mut sy) = (0.0f32, 0.0f32);
    // Last control point, for S (smooth cubic).
    let mut last_c: Option<(f32, f32)> = None;
    let mut i = 0;
    let mut cmd = 'M';
    let num = |i: &mut usize| -> Option<f32> {
        match toks.get(*i) {
            Some(Tok::Num(v)) => {
                *i += 1;
                Some(*v)
            }
            _ => None,
        }
    };
    let flush = |cur: &mut Vec<(f32, f32)>, subs: &mut Vec<Sub>, closed: bool| {
        if !cur.is_empty() {
            subs.push((std::mem::take(cur), closed));
        }
    };
    while i < toks.len() {
        if let Tok::Cmd(c) = toks[i] {
            cmd = c;
            i += 1;
            if c == 'Z' || c == 'z' {
                flush(&mut cur, &mut subs, true);
                x = sx;
                y = sy;
                last_c = None;
                continue;
            }
        }
        let rel = cmd.is_ascii_lowercase();
        let (bx, by) = if rel { (x, y) } else { (0.0, 0.0) };
        let start_len = i;
        match cmd.to_ascii_uppercase() {
            'M' => {
                let (Some(a), Some(b)) = (num(&mut i), num(&mut i)) else {
                    break;
                };
                flush(&mut cur, &mut subs, false);
                x = bx + a;
                y = by + b;
                sx = x;
                sy = y;
                cur.push((x, y));
                // Further pairs are line-tos.
                cmd = if rel { 'l' } else { 'L' };
                last_c = None;
            }
            'L' => {
                let (Some(a), Some(b)) = (num(&mut i), num(&mut i)) else {
                    break;
                };
                x = bx + a;
                y = by + b;
                cur.push((x, y));
                last_c = None;
            }
            'H' => {
                let Some(a) = num(&mut i) else { break };
                x = if rel { x + a } else { a };
                cur.push((x, y));
                last_c = None;
            }
            'V' => {
                let Some(a) = num(&mut i) else { break };
                y = if rel { y + a } else { a };
                cur.push((x, y));
                last_c = None;
            }
            'C' | 'S' => {
                let (c1, c2, end);
                if cmd.eq_ignore_ascii_case(&'C') {
                    let v: Vec<f32> = (0..6).filter_map(|_| num(&mut i)).collect();
                    if v.len() < 6 {
                        break;
                    }
                    c1 = (bx + v[0], by + v[1]);
                    c2 = (bx + v[2], by + v[3]);
                    end = (bx + v[4], by + v[5]);
                } else {
                    let v: Vec<f32> = (0..4).filter_map(|_| num(&mut i)).collect();
                    if v.len() < 4 {
                        break;
                    }
                    c1 = last_c.map_or((x, y), |(lx, ly)| (2.0 * x - lx, 2.0 * y - ly));
                    c2 = (bx + v[0], by + v[1]);
                    end = (bx + v[2], by + v[3]);
                }
                if cur.is_empty() {
                    cur.push((x, y));
                }
                for s in 1..=steps {
                    let t = s as f32 / steps as f32;
                    let u = 1.0 - t;
                    let px = u * u * u * x
                        + 3.0 * u * u * t * c1.0
                        + 3.0 * u * t * t * c2.0
                        + t * t * t * end.0;
                    let py = u * u * u * y
                        + 3.0 * u * u * t * c1.1
                        + 3.0 * u * t * t * c2.1
                        + t * t * t * end.1;
                    cur.push((px, py));
                }
                last_c = Some(c2);
                (x, y) = end;
            }
            'Q' => {
                let v: Vec<f32> = (0..4).filter_map(|_| num(&mut i)).collect();
                if v.len() < 4 {
                    break;
                }
                let c = (bx + v[0], by + v[1]);
                let end = (bx + v[2], by + v[3]);
                if cur.is_empty() {
                    cur.push((x, y));
                }
                for s in 1..=steps {
                    let t = s as f32 / steps as f32;
                    let u = 1.0 - t;
                    cur.push((
                        u * u * x + 2.0 * u * t * c.0 + t * t * end.0,
                        u * u * y + 2.0 * u * t * c.1 + t * t * end.1,
                    ));
                }
                (x, y) = end;
                last_c = None;
            }
            'A' => {
                let v: Vec<f32> = (0..7).filter_map(|_| num(&mut i)).collect();
                if v.len() < 7 {
                    break;
                }
                let end = (bx + v[5], by + v[6]);
                if cur.is_empty() {
                    cur.push((x, y));
                }
                arc(
                    &mut cur,
                    (x, y),
                    end,
                    (v[0], v[1]),
                    v[2],
                    v[3] != 0.0,
                    v[4] != 0.0,
                    steps,
                );
                (x, y) = end;
                last_c = None;
            }
            _ => {
                i += 1;
            }
        }
        if i == start_len {
            i += 1; // never loop on bad data
        }
    }
    flush(&mut cur, &mut subs, false);
    subs
}

/// SVG elliptical arc (endpoint form) as points, appended to `out`.
#[allow(clippy::too_many_arguments)]
fn arc(
    out: &mut Vec<(f32, f32)>,
    p0: (f32, f32),
    p1: (f32, f32),
    radii: (f32, f32),
    rot_deg: f32,
    large: bool,
    sweep: bool,
    steps: usize,
) {
    let (mut rx, mut ry) = (radii.0.abs(), radii.1.abs());
    if rx < 1e-6 || ry < 1e-6 {
        out.push(p1);
        return;
    }
    let phi = rot_deg.to_radians();
    let (sin, cos) = phi.sin_cos();
    let dx = (p0.0 - p1.0) / 2.0;
    let dy = (p0.1 - p1.1) / 2.0;
    let x1 = cos * dx + sin * dy;
    let y1 = -sin * dx + cos * dy;
    let lam = (x1 * x1) / (rx * rx) + (y1 * y1) / (ry * ry);
    if lam > 1.0 {
        rx *= lam.sqrt();
        ry *= lam.sqrt();
    }
    let num = rx * rx * ry * ry - rx * rx * y1 * y1 - ry * ry * x1 * x1;
    let den = rx * rx * y1 * y1 + ry * ry * x1 * x1;
    let mut co = if den > 0.0 {
        (num / den).max(0.0).sqrt()
    } else {
        0.0
    };
    if large == sweep {
        co = -co;
    }
    let cxp = co * rx * y1 / ry;
    let cyp = -co * ry * x1 / rx;
    let cx = cos * cxp - sin * cyp + (p0.0 + p1.0) / 2.0;
    let cy = sin * cxp + cos * cyp + (p0.1 + p1.1) / 2.0;
    let angle = |ux: f32, uy: f32, vx: f32, vy: f32| (ux * vy - uy * vx).atan2(ux * vx + uy * vy);
    let t1 = angle(1.0, 0.0, (x1 - cxp) / rx, (y1 - cyp) / ry);
    let mut dt = angle(
        (x1 - cxp) / rx,
        (y1 - cyp) / ry,
        (-x1 - cxp) / rx,
        (-y1 - cyp) / ry,
    );
    use std::f32::consts::TAU;
    if !sweep && dt > 0.0 {
        dt -= TAU;
    } else if sweep && dt < 0.0 {
        dt += TAU;
    }
    let n = ((steps as f32) * (dt.abs() / (TAU / 4.0))).ceil().max(2.0) as usize;
    for s in 1..=n {
        let t = t1 + dt * s as f32 / n as f32;
        let (st, ct) = t.sin_cos();
        out.push((
            cx + rx * ct * cos - ry * st * sin,
            cy + rx * ct * sin + ry * st * cos,
        ));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_compact_numbers() {
        assert_eq!(
            tokens("M1-2.5.5L3e1,4z"),
            vec![
                Tok::Cmd('M'),
                Tok::Num(1.0),
                Tok::Num(-2.5),
                Tok::Num(0.5),
                Tok::Cmd('L'),
                Tok::Num(30.0),
                Tok::Num(4.0),
                Tok::Cmd('z'),
            ]
        );
    }

    #[test]
    fn lines_and_relative_moves() {
        let s = flatten("M3 6h18 m-18 6h18", 8);
        assert_eq!(s.len(), 2);
        assert_eq!(s[0].0, vec![(3.0, 6.0), (21.0, 6.0)]);
        assert_eq!(s[1].0, vec![(3.0, 12.0), (21.0, 12.0)]);
    }

    #[test]
    fn arc_ends_where_it_should() {
        // Half circle from (2,12) to (22,12), radius 10.
        let s = flatten("M2 12a10 10 0 0 1 20 0", 12);
        let last = *s[0].0.last().unwrap();
        assert!((last.0 - 22.0).abs() < 1e-3 && (last.1 - 12.0).abs() < 1e-3);
        // Its middle is at the top (sweep 1 = clockwise on screen).
        let mid = s[0].0[s[0].0.len() / 2];
        assert!(mid.1 < 3.0, "{mid:?}");
        // Closed shapes stay closed; garbage never hangs.
        assert!(flatten("M0 0L1 1Z", 4)[0].1);
        let _ = flatten("Mx 1 L L 2", 4);
    }
}
