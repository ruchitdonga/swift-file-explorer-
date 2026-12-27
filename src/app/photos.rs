//! The Photos view: pictures in rows of one height, each as wide as its
//! own shape asks for, filling the width. Everything that isn't a picture
//! is a square card in the same rows.
//!
//! The shapes come from the files' headers, read on a worker in the order
//! shown; until one is known its picture counts as 4:3.

use super::pane::{Location, Pane};
use super::view::{self, ViewCtx};
use super::{Action, App, Msg, design, fx, icons, theme};
use crate::model::{Entry, Row, flags};
use eframe::egui::{
    self, Color32, CornerRadius, FontId, Rect, Sense, Stroke, StrokeKind, Ui, pos2, vec2,
};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::Instant;

const GAP: f32 = 6.0;
/// The shape of a picture nobody has looked at yet.
const GUESS: f32 = 4.0 / 3.0;
/// Remembered shapes; more than this starts over.
const MAX_KNOWN: usize = 50_000;

/// Entry, its file and date, and width ÷ height.
pub type Shape = (u32, PathBuf, i64, f32);

#[derive(Default)]
pub struct PanePhotos {
    known: HashMap<PathBuf, (i64, f32)>,
    /// By entry; 0 = not known yet.
    shape: Vec<f32>,
    /// The listing `shape` belongs to.
    of: Option<(Instant, usize, usize)>,
    job: crate::jobs::JobSlot,
    /// Line and middle of every row on screen or off, for the arrow keys.
    spots: Vec<(u32, f32)>,
}

pub fn is_video(ext: &str) -> bool {
    matches!(
        ext.to_ascii_lowercase().as_str(),
        "mp4" | "mkv" | "mov" | "avi" | "wmv" | "webm" | "m4v" | "mpg" | "mpeg"
    )
}

/// Shown as a picture (true) or as a card?
fn pictured(e: &Entry) -> bool {
    e.flags & (flags::DIR | flags::CLOUD | flags::ERR) == 0
        && (crate::thumbs::can_thumb(e.ext())
            || crate::thumbs::can_shell_thumb(e.ext()) && !is_document(e.ext()))
}

fn is_document(ext: &str) -> bool {
    matches!(
        ext.to_ascii_lowercase().as_str(),
        "pdf"
            | "docx"
            | "xlsx"
            | "pptx"
            | "doc"
            | "xls"
            | "ppt"
            | "epub"
            | "mp3"
            | "flac"
            | "m4a"
            | "wma"
    )
}

/// Width ÷ height as it is seen (turned by its EXIF note). Worker only.
fn read_shape(path: &Path) -> Option<f32> {
    let (w, h) = image::image_dimensions(crate::fs::paths::long_path(path)).ok()?;
    if w == 0 || h == 0 {
        return None;
    }
    let r = w as f32 / h as f32;
    Some(if crate::fs::image_ops::swaps_dims(path) {
        1.0 / r
    } else {
        r
    })
}

impl App {
    /// Find out the shapes of new pictures.
    pub(super) fn photos_tick(&mut self) {
        let mut on = false;
        for p in &mut self.tabs[self.active].panes {
            if p.view != crate::settings::ViewMode::Photos {
                if p.photos.of.is_some() {
                    p.photos = PanePhotos::default();
                }
                continue;
            }
            on = true;
            // While it is being sorted there are no rows to go by yet.
            let of = Some((p.load_started, p.list.entries.len(), p.rows.len()));
            if p.photos.of == of || (p.rows.is_empty() && !p.list.entries.is_empty()) {
                continue;
            }
            p.photos.of = of;
            let disk = !matches!(p.loc, Location::Archive { .. });
            let mut shape = vec![0.0; p.list.entries.len()];
            let mut todo: Vec<(u32, PathBuf, i64)> = Vec::new();
            for r in &p.rows {
                let Row::Item(i) = r else { continue };
                let e = &p.list.entries[*i as usize];
                if !disk || !pictured(e) || !crate::thumbs::can_thumb(e.ext()) {
                    continue;
                }
                let Some(path) = p.list.path_of(*i) else {
                    continue;
                };
                match p.photos.known.get(&path) {
                    Some((t, s)) if *t == e.mtime => shape[*i as usize] = *s,
                    _ => todo.push((*i, path, e.mtime)),
                }
            }
            p.photos.shape = shape;
            let (generation, cancel) = p.photos.job.start();
            if todo.is_empty() {
                continue;
            }
            let (pane, out) = (p.id, self.out.clone());
            let _ = std::thread::Builder::new()
                .name("shapes".into())
                .spawn(move || {
                    for part in todo.chunks(256) {
                        let mut found: Vec<Shape> = Vec::with_capacity(part.len());
                        for (i, path, t) in part {
                            if cancel.is_cancelled() {
                                return;
                            }
                            found.push((*i, path.clone(), *t, read_shape(path).unwrap_or(GUESS)));
                        }
                        out.send(Msg::Shapes {
                            pane,
                            generation,
                            found,
                        });
                    }
                });
        }
        // Bigger pictures: enough room for two screens of them.
        let px = self.ctx.input(|i| i.viewport_rect().area()) * self.ctx.pixels_per_point().powi(2);
        self.thumbs
            .set_room(if on { px as usize * 4 * 2 } else { 0 });
    }

    pub(super) fn on_shapes(&mut self, pane: u64, generation: u64, found: Vec<Shape>) {
        let Some(p) = self
            .pane_by_id(pane)
            .filter(|p| p.photos.job.is_current(generation))
        else {
            return;
        };
        if p.photos.known.len() > MAX_KNOWN {
            p.photos.known.clear();
        }
        for (i, path, t, s) in found {
            if let Some(slot) = p.photos.shape.get_mut(i as usize) {
                *slot = s;
            }
            p.photos.known.insert(path, (t, s));
        }
    }
}

/// The row above or below `cur` in the Photos view, nearest its middle.
pub fn up_down(pane: &Pane, cur: usize, down: bool) -> Option<usize> {
    let s = &pane.photos.spots;
    let &(line, x) = s.get(cur)?;
    let wanted = |l: u32| if down { l > line } else { l < line };
    let mut best: Option<(u32, f32, usize)> = None;
    let mut look = |k: usize| -> bool {
        let (l, mx) = s[k];
        if !wanted(l) || !matches!(pane.rows.get(k), Some(Row::Item(_))) {
            return true;
        }
        if best.is_some_and(|b| b.0 != l) {
            return false; // that is the line after it
        }
        let d = (mx - x).abs();
        if best.is_none_or(|b| d < b.1) {
            best = Some((l, d, k));
        }
        true
    };
    if down {
        let _ = (cur + 1..s.len()).all(&mut look);
    } else {
        let _ = (0..cur).rev().all(&mut look);
    }
    best.map(|b| b.2)
}

struct Line {
    start: usize,
    end: usize,
    top: f32,
    h: f32,
}

struct Layout {
    lines: Vec<Line>,
    /// Left edge and width by row.
    x: Vec<(f32, f32)>,
    total: f32,
}

/// Break `rows` into lines about `want` high that fill `width`.
fn lay_out(
    rows: &[Row],
    shape: impl Fn(u32) -> f32,
    width: f32,
    want: f32,
    header_h: f32,
) -> Layout {
    let mut out = Layout {
        lines: Vec::new(),
        x: vec![(0.0, 0.0); rows.len()],
        total: 0.0,
    };
    let mut r = 0;
    while r < rows.len() {
        let start = r;
        if let Row::Header(_) = rows[r] {
            r += 1;
            out.x[start] = (0.0, width);
            out.lines.push(Line {
                start,
                end: r,
                top: out.total,
                h: header_h,
            });
            out.total += header_h;
            continue;
        }
        let mut sum = 0.0;
        let mut full = false;
        while let Some(Row::Item(i)) = rows.get(r) {
            // Very wide and very tall ones are cropped to something usable.
            let s = shape(*i).clamp(0.45, 3.5);
            out.x[r] = (0.0, s);
            sum += s;
            r += 1;
            if sum * want + GAP * (r - start - 1) as f32 >= width {
                full = true;
                break;
            }
        }
        let room = (width - GAP * (r - start - 1) as f32).max(20.0);
        // The last line of a group keeps its size instead of being blown up.
        let h = if full {
            room / sum
        } else {
            want.min(room / sum)
        };
        let mut x = 0.0;
        for slot in &mut out.x[start..r] {
            let w = slot.1 * h;
            *slot = (x, w);
            x += w + GAP;
        }
        out.lines.push(Line {
            start,
            end: r,
            top: out.total,
            h: h + GAP,
        });
        out.total += h + GAP;
    }
    out
}

pub fn show(ui: &mut Ui, pane: &mut Pane, cx: &mut ViewCtx, actions: &mut Vec<Action>) {
    let body = ui.available_rect_before_wrap();
    pane.vs.body = body;
    view::background(ui, pane, body, actions);
    let left = 6.0;
    let width = (body.width() - left - 14.0).max(60.0);
    let want = view::photo_h();
    let shapes = std::mem::take(&mut pane.photos.shape);
    let entries = std::sync::Arc::clone(&pane.list.entries);
    let shape = |i: u32| {
        let e = &entries[i as usize];
        match shapes.get(i as usize) {
            Some(s) if *s > 0.0 => *s,
            _ if !pictured(e) => 0.8,
            _ if is_video(e.ext()) => 16.0 / 9.0,
            _ => GUESS,
        }
    };
    let lay = lay_out(&pane.rows, shape, width, want, view::row_h() + 6.0);
    pane.photos.shape = shapes;
    pane.photos.spots.clear();
    for (n, l) in lay.lines.iter().enumerate() {
        for &(x, w) in &lay.x[l.start..l.end] {
            pane.photos.spots.push((n as u32, x + w / 2.0));
        }
    }
    let mut sa = egui::ScrollArea::vertical()
        .id_salt(("photos", pane.id))
        .auto_shrink([false, false]);
    if let Some(row) = pane.scroll_to_row.take()
        && let Some(l) = lay.lines.iter().find(|l| row >= l.start && row < l.end)
    {
        let view_h = pane.vs.view_h.max(1.0);
        if l.top < pane.vs.scroll_y {
            pane.vs.scroll_y = l.top;
        } else if l.top + l.h > pane.vs.scroll_y + view_h {
            pane.vs.scroll_y = (l.top + l.h - view_h).min(l.top);
        }
        sa = sa.vertical_scroll_offset(pane.vs.scroll_y);
    } else if pane.vs.band.is_some() {
        sa = sa.vertical_scroll_offset(pane.vs.scroll_y);
    }
    let ring = view::key_ring(ui, pane);
    let pal = theme::pal(ui);
    let out = sa.show_viewport(ui, |ui, viewport| {
        ui.set_height(lay.total + 40.0);
        ui.set_width(body.width());
        let origin = ui.max_rect().min;
        let first = lay.lines.partition_point(|l| l.top + l.h <= viewport.min.y);
        let mut seen: Option<std::ops::Range<usize>> = None;
        for l in &lay.lines[first..] {
            if l.top > viewport.max.y {
                break;
            }
            seen = Some(seen.map_or(l.start, |s| s.start)..l.end);
            let top = origin.y + l.top;
            if let Row::Header(g) = pane.rows[l.start] {
                view::grid_header(ui, pane, g, pos2(origin.x, top + 4.0), body.width());
                continue;
            }
            for row in l.start..l.end {
                let Row::Item(i) = pane.rows[row] else {
                    continue;
                };
                let (x, w) = lay.x[row];
                let r = Rect::from_min_size(pos2(origin.x + left + x, top), vec2(w, l.h - GAP));
                cell(ui, pane, cx, actions, &pal, row, i, r, body, ring);
            }
        }
        if let Some(s) = seen {
            pane.visible = s;
        }
    });
    pane.vs.scroll_y = out.state.clamped_offset().y;
    pane.vs.view_h = out.inner_rect.height();
    if let Some(r) = view::update_band(ui, pane, &|cr: Rect| {
        let mut v = Vec::new();
        for l in &lay.lines {
            if l.top + l.h < cr.top() || l.top > cr.bottom() {
                continue;
            }
            for row in l.start..l.end {
                let x0 = body.left() + left + lay.x[row].0;
                if x0 + lay.x[row].1 >= cr.left() && x0 <= cr.right() {
                    v.push(row);
                }
            }
        }
        v
    }) {
        view::paint_band(ui, r);
    }
    if pane.rows.is_empty() {
        view::empty_message(ui, pane, body);
    }
}

#[allow(clippy::too_many_arguments)]
fn cell(
    ui: &mut Ui,
    pane: &mut Pane,
    cx: &mut ViewCtx,
    actions: &mut Vec<Action>,
    pal: &theme::Pal,
    row: usize,
    i: u32,
    r: Rect,
    body: Rect,
    ring: f32,
) {
    let resp = ui.interact(
        r,
        ui.scope_id().with(("photo", pane.id, i)),
        Sense::click_and_drag(),
    );
    let entries = std::sync::Arc::clone(&pane.list.entries);
    let e = &entries[i as usize];
    let selected = pane.sel.contains(i);
    let corner = CornerRadius::same(theme::radius().min(8));
    let p = ui.painter_at(r.expand(2.0).intersect(body));
    let picture = pictured(e);
    p.rect_filled(r, corner, if picture { pal.field } else { pal.chrome });
    let name_h = 26.0;
    let icon = if picture {
        r
    } else {
        Rect::from_min_max(r.min, r.max - vec2(0.0, name_h))
    };
    view::set_picture_px(Some(r.width().max(r.height())));
    if !(cx.draw_icon)(&p, icon, pane, i, true) {
        let side = (icon.height() * 0.55).min(icon.width() * 0.6).min(96.0);
        icons::entry(&p, icons::icon_rect(icon, side), e.kind(), e.ext());
    }
    view::set_picture_px(None);
    if e.flags & flags::CLOUD != 0 {
        icons::cloud_badge(&p, icons::icon_rect(icon, icon.height() * 0.6));
    }
    if picture && is_video(e.ext()) {
        // A small "play" mark tells films from photos.
        let c = r.left_bottom() + vec2(18.0, -18.0);
        p.circle_filled(c, 11.0, Color32::from_black_alpha(150));
        p.add(egui::Shape::convex_polygon(
            vec![
                c + vec2(-3.0, -5.0),
                c + vec2(5.5, 0.0),
                c + vec2(-3.0, 5.0),
            ],
            Color32::WHITE,
            Stroke::NONE,
        ));
    }
    super::git_ui::badge(&p, r.shrink(3.0), pane, i, pal);
    if (cx.cut)(pane, i) || e.is_hidden() {
        p.rect_filled(r, corner, pal.content.gamma_multiply(0.5));
    }
    let hov = fx::fade(
        ui.ctx(),
        ui.scope_id().with(("photohov", pane.id, i)),
        resp.hovered(),
        0.14,
    );
    // The name: always on cards, on pictures while pointed at or selected.
    let strip = Rect::from_min_max(pos2(r.left(), r.bottom() - name_h), r.max);
    let show = if !picture || selected { 1.0 } else { hov };
    if cx.renaming == Some(i) {
        actions.push(Action::RenameEditor {
            rect: strip.shrink2(vec2(8.0, 2.0)),
        });
    } else if show > 0.0 {
        let c = if picture {
            p.rect_filled(
                strip,
                CornerRadius {
                    nw: 0,
                    ne: 0,
                    ..corner
                },
                Color32::from_black_alpha((165.0 * show) as u8),
            );
            Color32::WHITE.gamma_multiply(show)
        } else {
            pal.text
        };
        view::paint_text(
            &p,
            strip.shrink2(vec2(8.0, 0.0)),
            view::display_name(e, cx.show_ext),
            FontId::proportional(12.0),
            c,
            false,
        );
    }
    if !picture && hov > 0.0 {
        p.rect_filled(r, corner, pal.hover.gamma_multiply(hov));
    }
    let edge = |w: f32, c: Color32| {
        p.rect_stroke(r, corner, Stroke::new(w, c), StrokeKind::Inside);
    };
    if selected {
        p.rect_filled(r, corner, pal.accent.gamma_multiply(0.18));
        edge(if design::now().flat() { 2.0 } else { 3.0 }, pal.accent);
    } else if cx.focused && pane.cursor == Some(row) && ring > 0.0 {
        edge(1.5, pal.accent.gamma_multiply(ring));
    } else if !picture {
        edge(1.0, pal.card_stroke);
    }
    let mut check = Rect::NOTHING;
    if view::check_boxes() {
        check = Rect::from_min_size(r.min + vec2(8.0, 8.0), vec2(16.0, 16.0));
        if selected || resp.hovered() {
            view::paint_check(ui, &p, check, selected, false);
        }
    }
    view::row_interact(ui, pane, row, &resp, &[r], check, actions);
    if e.is_dir() {
        actions.push(Action::DropZone {
            pane: pane.id,
            rect: r,
            idx: Some(i),
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_fill_the_width_and_keep_shapes() {
        let shapes = [1.5, 0.66, 1.0, 1.78, 1.5, 0.75, 30.0, 1.5];
        let mut rows: Vec<Row> = (0..8).map(Row::Item).collect();
        rows.insert(5, Row::Header(0));
        let l = lay_out(&rows, |i| shapes[i as usize], 700.0, 200.0, 30.0);
        assert_eq!(l.lines.first().map(|l| l.start), Some(0));
        let mut next = 0;
        for (k, line) in l.lines.iter().enumerate() {
            assert_eq!(line.start, next);
            next = line.end;
            if matches!(rows[line.start], Row::Header(_)) {
                assert_eq!((line.end - line.start, line.h), (1, 30.0));
                continue;
            }
            let h = line.h - GAP;
            let (x, w) = l.x[line.end - 1];
            assert!(x + w <= 700.1, "never wider than the window");
            let last = l.lines.get(k + 1).is_none_or(|n| n.h == 30.0);
            assert!(last || (x + w - 700.0).abs() < 0.1, "full lines fill it");
            assert!(h <= 200.1 && h > 60.0, "{h}");
            for (row, &(_, w)) in rows.iter().zip(&l.x).take(line.end).skip(line.start) {
                let Row::Item(i) = row else { unreachable!() };
                assert!((w / h - shapes[*i as usize].min(3.5)).abs() < 0.01);
            }
        }
        assert_eq!(next, rows.len());
    }

    #[test]
    fn shape_from_the_header() {
        let d = crate::fs::paths::test_dir("shape");
        let f = d.join("a.png");
        image::RgbImage::new(40, 20).save(&f).unwrap();
        assert_eq!(read_shape(&f), Some(2.0));
        std::fs::write(d.join("b.png"), b"no").unwrap();
        assert_eq!(read_shape(&d.join("b.png")), None);
        std::fs::remove_dir_all(&d).unwrap();
    }
}
