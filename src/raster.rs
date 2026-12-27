//! Paths and a tiny software painter for Swift's icons: SVG path data,
//! filled or stroked with soft gradients and smooth edges, into RGBA pixels.
//! No dependencies: build.rs uses this file too, for the .exe's icon.

/// How a layer covers its path.
#[derive(Clone, Copy, Debug)]
pub enum Ink {
    Fill,
    /// A line this wide, with round ends.
    Line(f32),
}

/// One painted path. Colours are 0xRRGGBBAA, from its top to its bottom.
#[derive(Clone, Copy, Debug)]
pub struct Layer {
    pub path: &'static str,
    pub ink: Ink,
    pub top: u32,
    pub bottom: u32,
}

pub const fn fill(path: &'static str, top: u32, bottom: u32) -> Layer {
    Layer {
        path,
        ink: Ink::Fill,
        top,
        bottom,
    }
}

pub const fn line(path: &'static str, width: f32, color: u32) -> Layer {
    Layer {
        path,
        ink: Ink::Line(width),
        top: color,
        bottom: color,
    }
}

/// `size` × `size` pixels (premultiplied RGBA) of `layers`, whose paths are
/// on a `grid` × `grid` square.
pub fn paint(size: usize, grid: f32, layers: &[Layer]) -> Vec<u8> {
    let mut px = vec![[0.0f32; 4]; size * size];
    let k = size as f32 / grid;
    let steps = (size / 4).clamp(6, 24);
    let mut cover = vec![0.0f32; size * size];
    for l in layers {
        cover.fill(0.0);
        let mut subs = flatten(l.path, steps);
        for (pts, closed) in &mut subs {
            for p in pts.iter_mut() {
                *p = (p.0 * k, p.1 * k);
            }
            if *closed && let Some(&first) = pts.first() {
                pts.push(first);
            }
        }
        let all = subs.iter().flat_map(|s| &s.0);
        let (y0, y1) = all.fold((f32::MAX, f32::MIN), |(a, b), p| (a.min(p.1), b.max(p.1)));
        match l.ink {
            Ink::Fill => cover_fill(&mut cover, size, &subs),
            Ink::Line(w) => cover_line(&mut cover, size, &subs, w * k),
        }
        let part = |c: u32, n: u32| ((c >> n) & 0xFF) as f32 / 255.0;
        for (i, c) in cover.iter().enumerate().filter(|(_, c)| **c > 0.0) {
            let y = (i / size) as f32 + 0.5;
            let t = ((y - y0) / (y1 - y0).max(1.0)).clamp(0.0, 1.0);
            let ch = |n| part(l.top, n) + (part(l.bottom, n) - part(l.top, n)) * t;
            let a = ch(0) * c.min(1.0);
            let src = [ch(24) * a, ch(16) * a, ch(8) * a, a];
            for (d, s) in px[i].iter_mut().zip(src) {
                *d = s + *d * (1.0 - a);
            }
        }
    }
    px.iter()
        .flatten()
        .map(|v| (v * 255.0).round() as u8)
        .collect()
}

/// Area inside the shapes (non-zero winding), exact along each scanline.
fn cover_fill(cover: &mut [f32], size: usize, subs: &[Sub]) {
    const ROWS: usize = 5;
    let mut hits: Vec<(f32, i32)> = Vec::new();
    for sub in 0..size * ROWS {
        let y = (sub as f32 + 0.5) / ROWS as f32;
        hits.clear();
        for (pts, _) in subs {
            let n = pts.len();
            for i in 0..n {
                let (a, b) = (pts[i], pts[(i + 1) % n]);
                if (a.1 <= y) != (b.1 <= y) {
                    let x = a.0 + (y - a.1) / (b.1 - a.1) * (b.0 - a.0);
                    hits.push((x, if a.1 <= y { 1 } else { -1 }));
                }
            }
        }
        hits.sort_by(|a, b| a.0.total_cmp(&b.0));
        let row = &mut cover[sub / ROWS * size..][..size];
        let mut wind = 0;
        for w in hits.windows(2) {
            wind += w[0].1;
            if wind == 0 {
                continue;
            }
            let (x0, x1) = (w[0].0.max(0.0), w[1].0.min(size as f32));
            for (x, c) in row.iter_mut().enumerate().skip(x0 as usize) {
                let part = x1.min(x as f32 + 1.0) - x0.max(x as f32);
                if part <= 0.0 {
                    break;
                }
                *c += part / ROWS as f32;
            }
        }
    }
}

/// Pixels near the lines.
fn cover_line(cover: &mut [f32], size: usize, subs: &[Sub], width: f32) {
    let half = width / 2.0;
    let last = size as f32 - 1.0;
    for (pts, _) in subs {
        for i in 0..pts.len() {
            let (a, b) = (pts[i], pts[(i + 1).min(pts.len() - 1)]);
            let lo = |p: f32, q: f32| (p.min(q) - half - 1.0).clamp(0.0, last) as usize;
            let hi = |p: f32, q: f32| (p.max(q) + half + 1.0).clamp(0.0, last) as usize;
            let (dx, dy) = (b.0 - a.0, b.1 - a.1);
            let len2 = (dx * dx + dy * dy).max(1e-9);
            for y in lo(a.1, b.1)..=hi(a.1, b.1) {
                for x in lo(a.0, b.0)..=hi(a.0, b.0) {
                    let (px, py) = (x as f32 + 0.5 - a.0, y as f32 + 0.5 - a.1);
                    let t = ((px * dx + py * dy) / len2).clamp(0.0, 1.0);
                    let d = (px - t * dx).hypot(py - t * dy);
                    let c = &mut cover[y * size + x];
                    *c = c.max((half - d + 0.5).clamp(0.0, 1.0));
                }
            }
        }
    }
}

pub fn round_rect(x: f32, y: f32, w: f32, h: f32, r: f32, n: usize) -> Vec<(f32, f32)> {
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
    fn paints_shapes() {
        // A square over the left half; a line down the right.
        let px = paint(
            16,
            16.0,
            &[
                fill("M0 0h8v16H0z", 0xFF0000FF, 0x0000FFFF),
                line("M12 2v12", 2.0, 0xFFFFFFFF),
            ],
        );
        let at = |x: usize, y: usize| &px[(y * 16 + x) * 4..][..4];
        assert!(at(3, 0)[0] > 230 && at(3, 15)[2] > 230, "gradient");
        assert_eq!(at(7, 8)[3], 255);
        assert_eq!(at(9, 8), [0; 4]);
        assert_eq!(at(12, 8), [255; 4]);
        // Premultiplied: no channel above its alpha.
        assert!(px.chunks(4).all(|p| p[..3].iter().all(|c| *c <= p[3])));
        // Nothing to paint and broken paths are fine.
        assert_eq!(paint(4, 24.0, &[fill("", 0, 0), fill("Mx", 0, 0)]), [0; 64]);
        assert!(paint(0, 24.0, &[fill("M0 0h9v9z", 1, 1)]).is_empty());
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
