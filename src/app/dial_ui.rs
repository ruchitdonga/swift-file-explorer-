//! The dial (ported from Shiftdial): while dragging files in Swift, press
//! Shift (or F8) for formats, Ctrl+Shift (or F9) for tools. Drop on a wedge
//! and the dial turns into a progress gauge. The same actions are in the
//! right-click menu (Convert to / Tools).

use super::design::{self, Tabs};
use super::ops_ui::{After, JMode};
use super::theme::{self, Pal, mix};
use super::{App, ToastKind};
use crate::convert::{self, Job, Params};
use eframe::egui::{self, Color32, Pos2, RichText, Stroke, Ui, pos2, vec2};
use std::path::PathBuf;
use std::time::Instant;

const R_IN: f32 = 52.0;
const R_OUT: f32 = 165.0;
const R_MAX: f32 = 230.0;
/// Around the ring, for its shadow.
const ROOM: f32 = 48.0;

/// Outer radius: grows with the number of tiles so labels have room.
pub fn ring_radius(n: usize) -> f32 {
    (20.0 * n as f32 - 10.0).round().clamp(R_OUT, R_MAX)
}

/// Wedge under offset (dx, dy) from the centre (clockwise from the top).
pub fn wedge_at(dx: f32, dy: f32, n: usize, r_out: f32) -> Option<usize> {
    let d = dx.hypot(dy);
    if n == 0 || !(R_IN..=r_out).contains(&d) {
        return None;
    }
    let span = 360.0 / n as f32;
    let from_top = (90.0 - (-dy).atan2(dx).to_degrees()).rem_euclid(360.0);
    Some((((from_top + span / 2.0).rem_euclid(360.0)) / span) as usize % n)
}

/// One line of a tile's text: text, size, bold, and its offset below the
/// label's anchor.
#[derive(Clone, Debug, PartialEq)]
struct Line {
    text: String,
    size: f32,
    bold: bool,
    dy: f32,
}

/// Does a `w` x `h` box centred at (x, y) from the dial's centre lie inside
/// the tile around angle `mid`, clear of its edges?
fn box_fits(
    (x, y): (f32, f32),
    (w, h): (f32, f32),
    mid: f32,
    half: f32,
    (r0, r1): (f32, f32),
) -> bool {
    const SIDE: f32 = 9.0;
    // Nearest point of the box to the hub.
    let near = ((x.abs() - w / 2.0).max(0.0)).hypot((y.abs() - h / 2.0).max(0.0));
    if near < r0 + 4.0 {
        return false;
    }
    [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)]
        .iter()
        .all(|(sx, sy)| {
            let (px, py) = (x + sx * w / 2.0, y + sy * h / 2.0);
            let d = px.hypot(py);
            let deg = px.atan2(-py).to_degrees();
            let off = (deg - mid + 180.0).rem_euclid(360.0) - 180.0;
            let left = half - off.abs();
            // Distance to the nearer straight edge of the tile.
            let clear = if left >= 90.0 {
                d
            } else {
                d * left.to_radians().sin()
            };
            d <= r1 - SIDE && clear >= SIDE
        })
}

/// Lay out a tile's text so it stays inside the tile: label and hint, then
/// the label alone, wrapped, then smaller. Returns the anchor radius and
/// the lines. `width` measures a text at a size (bold or not).
fn fit_text(
    label: &str,
    hint: &str,
    mid: f32,
    half: f32,
    (r0, r1): (f32, f32),
    width: &dyn Fn(&str, f32, bool) -> f32,
) -> (f32, Vec<Line>) {
    let line = |text: &str, size: f32, bold: bool, dy: f32| Line {
        text: text.to_string(),
        size,
        bold,
        dy,
    };
    let mut tries: Vec<Vec<Line>> = Vec::new();
    if !hint.is_empty() {
        tries.push(vec![
            line(label, 13.5, true, -8.0),
            line(hint, 11.0, false, 8.0),
        ]);
    }
    for size in [13.5, 12.0, 11.0, 10.0, 9.0] {
        tries.push(vec![line(label, size, true, 0.0)]);
        if let Some((a, b)) = label.split_once(' ') {
            tries.push(vec![
                line(a, size, true, -size * 0.6),
                line(b, size, true, size * 0.6),
            ]);
        }
    }
    let ideal = r0 + (r1 - r0) * 0.56;
    for t in &tries {
        // The usual radius first, then further out or in.
        for k in 0..=24 {
            let step = (k + 1) / 2;
            let r = ideal + step as f32 * 2.0 * if k % 2 == 1 { 1.0 } else { -1.0 };
            let at = polar(pos2(0.0, 0.0), r, mid);
            if t.iter().all(|l| {
                let w = width(&l.text, l.size, l.bold);
                box_fits((at.x, at.y + l.dy), (w, l.size), mid, half, (r0, r1))
            }) {
                return (r, t.clone());
            }
        }
    }
    (ideal, tries.pop().unwrap_or_default())
}

/// The hub's text size when the usual one is too wide.
const HUB_SMALL: f32 = 11.5;

/// Point at radius `r`, `deg` clockwise from the top.
fn polar(c: Pos2, r: f32, deg: f32) -> Pos2 {
    let a = (deg - 90.0).to_radians();
    pos2(c.x + r * a.cos(), c.y + r * a.sin())
}

#[derive(Default)]
pub struct DialState {
    pub open: Option<Dial>,
    /// Jobs shown as small cards (finished on the dial or sent away).
    pub cards: Vec<Job>,
    pub tool_win: Option<ToolWin>,
}

pub struct Dial {
    center: Pos2,
    tools: bool,
    paths: Vec<PathBuf>,
    items: Vec<&'static str>,
    hover: Option<usize>,
    opened: Instant,
    /// Opened by a key press but not by a drag (e.g. the menu): click picks.
    picking: bool,
    job: Option<Job>,
}

pub struct ToolWin {
    paths: Vec<PathBuf>,
    item: &'static str,
    params: Params,
    /// Video/audio length, for trim fields.
    duration: Option<f64>,
}

impl App {
    /// Called by the drag code every frame of a drag. True when the dial
    /// took this frame (the normal drop must not run).
    pub(super) fn dial_drag(
        &mut self,
        ctx: &egui::Context,
        pos: Option<Pos2>,
        released: bool,
    ) -> bool {
        let Some(paths) = self.ops.drag.as_ref().map(|d| d.paths.clone()) else {
            return false;
        };
        let (shift, ctrl, f8, f9, esc) = ctx.input(|i| {
            (
                i.modifiers.shift,
                i.modifiers.command,
                i.key_pressed(egui::Key::F8),
                i.key_pressed(egui::Key::F9),
                i.key_pressed(egui::Key::Escape),
            )
        });
        let busy = self.dial.open.as_ref().is_some_and(|d| d.job.is_some());
        if esc && self.dial.open.is_some() && !busy {
            // The drag ends too: with Shift still down the dial would be
            // back in the next frame.
            self.dial.open = None;
            self.ops.drag = None;
            return true;
        }
        // Open (or switch formats <-> tools) on the keys.
        let want = if f9 || (self.settings.dial_shift && shift && ctrl) {
            Some(true)
        } else if f8 || (self.settings.dial_shift && shift) {
            Some(false)
        } else {
            None
        };
        if let (Some(tools), Some(p)) = (want, pos)
            && !busy
        {
            let same = self.dial.open.as_ref().is_some_and(|d| d.tools == tools);
            if !same {
                let items = convert::dial_items(&paths, tools, &self.settings.dial_usage);
                if items.is_empty() {
                    return false;
                }
                let center = self.dial.open.as_ref().map_or(p, |d| d.center);
                self.dial.open = Some(Dial {
                    center: clamp_center(ctx, center, ring_radius(items.len())),
                    tools,
                    paths: paths.clone(),
                    items,
                    hover: None,
                    opened: Instant::now(),
                    picking: false,
                    job: None,
                });
            }
        }
        let Some(d) = self.dial.open.as_mut().filter(|d| d.job.is_none()) else {
            return false;
        };
        let r_out = ring_radius(d.items.len());
        let (hover, inside) = match pos {
            Some(p) => {
                let v = p - d.center;
                (
                    wedge_at(v.x, v.y, d.items.len(), r_out),
                    v.length() <= r_out + 8.0,
                )
            }
            None => (None, false),
        };
        d.hover = hover;
        if released {
            if let Some(i) = hover {
                let item = d.items[i];
                let paths = d.paths.clone();
                self.ops.drag = None;
                self.dial_choose(ctx, paths, item);
                return true;
            }
            // Let go outside the ring: a normal drop (and the dial goes).
            self.dial.open = None;
            if inside {
                self.ops.drag = None;
                return true;
            }
            return false;
        }
        ctx.request_repaint();
        inside
    }

    /// A wedge was chosen: run it (the dial shows progress).
    fn dial_choose(&mut self, ctx: &egui::Context, paths: Vec<PathBuf>, item: &'static str) {
        *self
            .settings
            .dial_usage
            .entry(item.to_string())
            .or_default() += 1;
        self.settings_dirty = true;
        if let Some(job) = self.start_item(ctx, paths, item) {
            if let Some(d) = self.dial.open.as_mut() {
                d.job = Some(job);
                d.hover = None;
            }
        } else {
            self.dial.open = None;
        }
    }

    /// Run a dial item. File operations go to Swift's own queue; tools that
    /// need settings open their window. Returns the conversion job, if any.
    pub(super) fn start_item(
        &mut self,
        ctx: &egui::Context,
        paths: Vec<PathBuf>,
        item: &'static str,
    ) -> Option<Job> {
        if convert::is_file_op(item) {
            self.file_op(paths, item);
            return None;
        }
        // Unlock asks for the password first (Shiftdial asks on its card).
        if convert::tool(item).is_some_and(|t| t.window) || item == "pdf:unlock" {
            let duration = if item.starts_with("video:") || item.starts_with("audio:") {
                paths
                    .first()
                    .and_then(|p| convert::ffmpeg::probe(p).ok())
                    .and_then(|p| p.duration)
            } else {
                None
            };
            self.dial.tool_win = Some(ToolWin {
                params: default_params(item, duration),
                paths,
                item,
                duration,
            });
            return None;
        }
        Some(self.run_job(ctx, paths, item, Params::new()))
    }

    fn run_job(
        &mut self,
        ctx: &egui::Context,
        paths: Vec<PathBuf>,
        item: &str,
        params: Params,
    ) -> Job {
        let c = ctx.clone();
        Job::start(paths, item, params, move || c.request_repaint())
    }

    /// Archives and rename: Swift's existing operations (progress, undo).
    fn file_op(&mut self, paths: Vec<PathBuf>, item: &str) {
        let n = paths.len();
        let what = if n == 1 {
            super::ops_ui::file_name(&paths[0])
        } else {
            format!("{n} items")
        };
        match item {
            "zip" | "folder:zip" => self.spawn_op(
                format!("Compressing {what}"),
                JMode::Record,
                After::Select,
                move |p, c, _| crate::fs::archive::compress(&paths, p, c),
            ),
            "7z" | "folder:7z" => self.spawn_op(
                format!("Compressing {what}"),
                JMode::Record,
                After::Select,
                move |p, c, _| {
                    crate::fs::archive::compress_as(
                        &paths,
                        crate::fs::archive::Format::SevenZ,
                        p,
                        c,
                    )
                },
            ),
            "archive:extract" => {
                for a in paths {
                    let title = format!("Extracting {}", super::ops_ui::file_name(&a));
                    self.spawn_op(title, JMode::Record, After::Select, move |p, c, _| {
                        extract_any(&a, p, c)
                    });
                }
            }
            "any:rename" => self.run_cmd(&self.ctx.clone(), super::ops_ui::Cmd::Rename),
            _ => {}
        }
    }

    /// Draw the open dial and the job cards; finish jobs. Every frame.
    pub(super) fn dial_ui(&mut self, ctx: &egui::Context) {
        self.dial_cards(ctx);
        self.tool_window(ctx);
        // Without a drag nothing would ever close it.
        let lost = |d: &Dial| d.job.is_none() && !d.picking;
        if self.ops.drag.is_none() && self.dial.open.as_ref().is_some_and(lost) {
            self.dial.open = None;
        }
        let Some(d) = self.dial.open.as_ref() else {
            return;
        };
        // A job on the dial finished: report it and close.
        if let Some(job) = d.job.as_ref()
            && job.finished()
        {
            if let Some(d) = self.dial.open.take()
                && let Some(job) = d.job
            {
                self.job_done(job);
            }
            return;
        }
        let pal = theme::pal_ctx(ctx);
        let d = self.dial.open.as_ref().expect("checked above");
        let n = d.items.len();
        let r_out = ring_radius(n);
        let t = (d.opened.elapsed().as_secs_f32() / 0.2).min(1.0);
        let grow = if self.settings.animations {
            0.85 + 0.15 * t
        } else {
            1.0
        };
        let fade = if self.settings.animations { t } else { 1.0 };
        let (c, rin, rout) = (d.center, R_IN * grow, r_out * grow);
        let mut click: Option<usize> = None;
        let mut send_away = false;
        egui::Area::new(egui::Id::unique("dial"))
            .order(egui::Order::Tooltip)
            .fixed_pos(c - egui::Vec2::splat(rout + ROOM))
            .constrain(false)
            .interactable(d.picking || d.job.is_some())
            .show(ctx, |ui| {
                let (rect, resp) = ui.allocate_exact_size(
                    egui::Vec2::splat(2.0 * (rout + ROOM)),
                    egui::Sense::click(),
                );
                let p = ui.painter_at(rect);
                let shade = |col: Color32| col.gamma_multiply(fade);
                let look = Look::of(design::now(), &pal);
                let resting = d.job.is_none();
                look.disc(&p, c, rout, fade, resting, &pal);
                if let Some(job) = d.job.as_ref() {
                    // Progress: a ring that fills up.
                    let f = job.ctx.fraction();
                    let (g0, g1) = (rout - 34.0, rout - 18.0);
                    annulus(&p, c, g0, g1, 0.0, 360.0, shade(look.rest));
                    if f > 0.0 {
                        annulus(&p, c, g0, g1, 0.0, 360.0 * f, shade(pal.accent));
                        if look.round > 2.0 {
                            for a in [0.0, 360.0 * f] {
                                let at = polar(c, (g0 + g1) / 2.0, a);
                                p.circle_filled(at, (g1 - g0) / 2.0, shade(pal.accent));
                            }
                        }
                    }
                    crisp_text(
                        &p,
                        c - vec2(0.0, 6.0),
                        format!("{:.0}%", f * 100.0),
                        theme::semibold(34.0),
                        shade(pal.text),
                    );
                    crisp_text(
                        &p,
                        c + vec2(0.0, 24.0),
                        "Click to hide".into(),
                        egui::FontId::proportional(11.5),
                        shade(pal.text2),
                    );
                    let stage = job.ctx.stage();
                    look.note(ctx, c + vec2(0.0, rout + 22.0), &stage, fade, &pal);
                    if resp.clicked() {
                        send_away = true;
                    }
                    ctx.request_repaint_after(std::time::Duration::from_millis(100));
                    return;
                }
                let span = 360.0 / n as f32;
                let hover = if d.picking {
                    resp.hover_pos().and_then(|h| {
                        let v = h - c;
                        wedge_at(v.x, v.y, n, rout)
                    })
                } else {
                    d.hover
                };
                let anim = self.settings.animations;
                let age = d.opened.elapsed().as_secs_f32();
                let hover_col = hover.map(|_| pal.accent);
                // Text is laid out for the resting tile, so it never moves.
                let measure = |t: &str, size: f32, bold: bool| {
                    let font = if bold {
                        theme::semibold(size)
                    } else {
                        egui::FontId::proportional(size)
                    };
                    p.layout_no_wrap(t.to_string(), font, pal.text).size().x
                };
                let label_pos = |i: usize, item: &str, hint: &str| {
                    let mid = i as f32 * span;
                    let band = (R_IN + 6.0, r_out - 6.0);
                    let (r, lines) = fit_text(
                        &convert::label_for(item),
                        hint,
                        mid,
                        span / 2.0,
                        band,
                        &measure,
                    );
                    (r, mid, lines)
                };
                let mut labels = Vec::new();
                for (i, item) in d.items.iter().enumerate() {
                    let mid = i as f32 * span;
                    let on = hover == Some(i);
                    let f = super::fx::fade(ctx, super::fx::id(("dial-wedge", i)), on, 0.12);
                    // Tiles fan out one after another as the dial opens.
                    let appear = if anim {
                        super::fx::ease_out(((age - i as f32 * 0.018) / 0.18).clamp(0.0, 1.0))
                    } else {
                        1.0
                    };
                    if appear <= 0.0 {
                        continue;
                    }
                    let (a0, a1) = (mid - span / 2.0, mid + span / 2.0);
                    let r0 = rin + look.hub_gap;
                    let r1 = r0 + (rout - look.edge - r0) * (0.6 + 0.4 * appear) + look.grow * f;
                    let alpha = fade * appear;
                    let a = |c: Color32| c.gamma_multiply(alpha);
                    // The hovered tile in the accent colour glows (fine
                    // layers that fade out, so there's no hard band).
                    if look.glow && f > 0.0 {
                        for k in 1..=6 {
                            let w = k as f32 * 1.6;
                            let col = a(pal.accent.gamma_multiply(0.07 * f));
                            annulus(&p, c, r1 - 1.0, r1 + w, a0 + 3.0, a1 - 3.0, col);
                        }
                    }
                    let fill = a(look.rest.lerp_to_gamma(look.over, f));
                    let line = a(look.line.lerp_to_gamma(look.line_over, f));
                    if n == 1 {
                        annulus(&p, c, r0, r1, 0.0, 360.0, fill);
                    } else {
                        p.add(tile(
                            c,
                            (r0, r1),
                            (a0, a1),
                            look.gap,
                            look.round,
                            fill,
                            line,
                        ));
                    }
                    if look.mark && f > 0.0 {
                        // An accent line along the rim, like the open tab's.
                        let half = (span / 2.0 - 3.0) * f;
                        let col = a(pal.accent);
                        annulus(&p, c, r1 - 3.0, r1, mid - half, mid + half, col);
                    }
                    let hint = if d.tools { "" } else { convert::hint_for(item) };
                    labels.push((label_pos(i, item, hint), f, alpha));
                }
                for ((r, mid, lines), f, alpha) in labels {
                    let at = polar(c, r, mid);
                    for l in lines {
                        let (font, col) = if l.bold {
                            (theme::semibold(l.size), pal.text)
                        } else {
                            (egui::FontId::proportional(l.size), pal.text2)
                        };
                        let col = mix(col, look.text_over.unwrap_or(col), f);
                        crisp_text(
                            &p,
                            at + vec2(0.0, l.dy),
                            l.text,
                            font,
                            col.gamma_multiply(alpha),
                        );
                    }
                }
                // Hub: the dragged file's icon, and what letting go will do.
                p.circle_filled(c, rin, shade(look.hub));
                p.circle_stroke(
                    c,
                    rin,
                    Stroke::new(
                        if hover_col.is_some() { 2.0 } else { 1.0 },
                        shade(hover_col.unwrap_or(look.hub_line)),
                    ),
                );
                let kind = convert::kind_of_all(&d.paths);
                let ext = d
                    .paths
                    .first()
                    .and_then(|p| p.extension())
                    .map(|e| e.to_string_lossy().to_ascii_lowercase())
                    .unwrap_or_default();
                let ir = egui::Rect::from_center_size(c - vec2(0.0, 15.0), vec2(22.0, 22.0));
                let icon_kind = if d.paths.first().is_some_and(|p| p.is_dir()) {
                    crate::model::Kind::Folder
                } else {
                    crate::model::kind_of_ext(&ext)
                };
                super::icons::entry(&p, ir, icon_kind, &ext);
                if d.paths.len() > 1 {
                    // A count badge on the icon.
                    let b = ir.right_top() + vec2(2.0, 2.0);
                    p.circle_filled(b, 7.5, shade(pal.accent));
                    p.text(
                        b,
                        egui::Align2::CENTER_CENTER,
                        d.paths.len().min(99).to_string(),
                        theme::semibold(9.5),
                        shade(pal.on_accent),
                    );
                }
                let (top, main) = match hover {
                    Some(i) if d.tools => ("Run".to_string(), convert::label_for(d.items[i])),
                    Some(i) => ("Convert to".to_string(), convert::label_for(d.items[i])),
                    None => (
                        if d.tools { "TOOLS" } else { kind_label(kind) }.to_string(),
                        if d.paths.len() == 1 {
                            if d.paths[0].is_dir() {
                                "1 folder"
                            } else {
                                "1 file"
                            }
                            .to_string()
                        } else {
                            format!("{} items", d.paths.len())
                        },
                    ),
                };
                crisp_text(
                    &p,
                    c + vec2(0.0, 6.0),
                    top,
                    egui::FontId::proportional(11.0),
                    shade(pal.text2),
                );
                let main_font = if hover.is_some() {
                    theme::semibold(13.0)
                } else {
                    egui::FontId::proportional(12.0)
                };
                let width =
                    |f: &egui::FontId| p.layout_no_wrap(main.clone(), f.clone(), pal.text).size().x;
                // A wide font: a little smaller rather than cut.
                let mut main_font = main_font;
                if width(&main_font) > rin * 1.7 {
                    main_font.size = HUB_SMALL;
                }
                let main_w = width(&main_font);
                crisp_text(
                    &p,
                    c + vec2(0.0, 21.0),
                    if main_w > rin * 1.7 {
                        main.chars().take(11).collect::<String>() + "…"
                    } else {
                        main
                    },
                    main_font,
                    shade(hover_col.unwrap_or(pal.text2)),
                );
                if anim && age < 0.6 {
                    ctx.request_repaint();
                }
                // How to use it, under the ring.
                let help = match (d.picking, d.tools) {
                    (true, _) => "Click a wedge  ·  Esc to cancel",
                    (false, false) => "Let go on a format  ·  Ctrl+Shift for tools  ·  Esc",
                    (false, true) => "Let go on a tool  ·  Shift for formats  ·  Esc",
                };
                look.note(ctx, c + vec2(0.0, rout + 22.0), help, fade, &pal);
                if d.picking && resp.clicked() {
                    click = hover;
                }
            });
        if d.picking
            && !ctx.input(|i| i.pointer.any_down())
            && ctx.input(|i| i.key_pressed(egui::Key::Escape))
        {
            self.dial.open = None;
            return;
        }
        if let Some(i) = click {
            let (paths, item) = (d.paths.clone(), d.items[i]);
            self.dial_choose(ctx, paths, item);
        } else if send_away
            && let Some(d) = self.dial.open.take()
            && let Some(job) = d.job
        {
            self.dial.cards.push(job);
        }
        if fade < 1.0 {
            ctx.request_repaint();
        }
    }

    /// Bottom-right cards for jobs that left the dial.
    fn dial_cards(&mut self, ctx: &egui::Context) {
        let mut done = Vec::new();
        for (i, job) in self.dial.cards.iter().enumerate() {
            if job.finished() {
                done.push(i);
            }
        }
        for i in done.into_iter().rev() {
            let job = self.dial.cards.remove(i);
            self.job_done(job);
        }
        if self.dial.cards.is_empty() {
            return;
        }
        let pal = theme::pal_ctx(ctx);
        let screen = ctx.content_rect();
        let mut cancel = None;
        let r = egui::Area::new(egui::Id::unique("dial-cards"))
            .order(egui::Order::Foreground)
            .anchor(
                egui::Align2::RIGHT_BOTTOM,
                vec2(-16.0, super::corner_y(ctx)),
            )
            .show(ctx, |ui| {
                ui.set_max_width((screen.width() * 0.4).min(340.0));
                for (i, job) in self.dial.cards.iter().enumerate() {
                    egui::Frame::popup(ui.style()).show(ui, |ui| {
                        ui.set_width(300.0);
                        ui.horizontal(|ui| {
                            ui.label(RichText::new(job.ctx.stage()).color(pal.text));
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    if ui.small_button("Cancel").clicked() {
                                        cancel = Some(i);
                                    }
                                },
                            );
                        });
                        ui.add(egui::ProgressBar::new(job.ctx.fraction()).desired_height(6.0));
                    });
                    ui.add_space(6.0);
                }
            });
        super::corner_take(ctx, r.response.rect.height());
        if let Some(i) = cancel {
            self.dial.cards[i].cancel();
        }
        ctx.request_repaint_after(std::time::Duration::from_millis(150));
    }

    /// Is a conversion still running (on the dial or on a card)?
    pub(super) fn converting(&self) -> bool {
        self.dial.cards.iter().any(|j| !j.finished())
            || self
                .dial
                .open
                .as_ref()
                .and_then(|d| d.job.as_ref())
                .is_some_and(|j| !j.finished())
    }

    /// Report a finished job: toast, select the results, copy text.
    fn job_done(&mut self, job: Job) {
        let Some(result) = job.take() else { return };
        if let Some(text) = job.ctx.clipboard.lock().ok().and_then(|mut c| c.take()) {
            self.clip().set_text(text);
        }
        if let Some(msg) = job.ctx.message.lock().ok().and_then(|mut m| m.take()) {
            self.toast(ToastKind::Info, msg);
        }
        match result {
            Ok(outputs) if outputs.is_empty() => {}
            Ok(outputs) => {
                let dirs: Vec<PathBuf> = outputs
                    .iter()
                    .filter_map(|o| o.parent().map(PathBuf::from))
                    .collect();
                self.refresh_dirs(&dirs, false);
                let here = self.pane().path().map(PathBuf::from);
                let names: Vec<_> = outputs
                    .iter()
                    .filter(|o| o.parent().map(PathBuf::from) == here)
                    .filter_map(|o| {
                        o.file_name()
                            .map(|n| n.to_string_lossy().into_owned().into())
                    })
                    .collect();
                if !names.is_empty() {
                    self.pane_mut().pending_select = names;
                }
                let msg = if outputs.len() == 1 {
                    format!("Saved {}", super::ops_ui::file_name(&outputs[0]))
                } else {
                    format!("Saved {} files", outputs.len())
                };
                let msg = if job.item == "file:hash" {
                    format!("{msg} · SHA-256 copied")
                } else {
                    msg
                };
                self.toast(ToastKind::Info, msg);
            }
            Err(convert::Error::Cancelled) => self.toast(ToastKind::Info, "Cancelled"),
            Err(e) => self.toast(ToastKind::Error, e.to_string()),
        }
    }

    /// Settings for tools that need them (resize, trim, ...).
    fn tool_window(&mut self, ctx: &egui::Context) {
        let Some(w) = self.dial.tool_win.as_mut() else {
            return;
        };
        let mut open = true;
        let mut go = false;
        let title = format!("{} · {}", convert::label_for(w.item), files_label(&w.paths));
        egui::Window::new(title)
            .id(egui::Id::unique("convert-tool"))
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .pivot(egui::Align2::CENTER_CENTER)
            .default_pos(ctx.content_rect().center())
            .show(ctx, |ui| {
                ui.set_min_width(320.0);
                tool_fields(ui, w);
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    if ui.button(RichText::new("  Run  ").strong()).clicked()
                        || ui.input(|i| i.key_pressed(egui::Key::Enter))
                    {
                        go = true;
                    }
                });
            });
        if go && let Some(w) = self.dial.tool_win.take() {
            let job = self.run_job(ctx, w.paths, w.item, w.params);
            self.dial.cards.push(job);
        } else if !open {
            self.dial.tool_win = None;
        }
    }
}

fn kind_label(kind: &str) -> &'static str {
    match kind {
        "image" => "IMAGES",
        "video" => "VIDEO",
        "audio" => "AUDIO",
        "subtitle" => "SUBTITLES",
        "archive" => "ARCHIVES",
        "folder" => "FOLDERS",
        "pdf" => "PDF",
        _ => "FILES",
    }
}

fn files_label(paths: &[PathBuf]) -> String {
    if paths.len() == 1 {
        super::ops_ui::file_name(&paths[0])
    } else {
        format!("{} files", paths.len())
    }
}

/// Keep the whole ring on screen.
fn clamp_center(ctx: &egui::Context, c: Pos2, r: f32) -> Pos2 {
    let s = ctx.content_rect();
    let m = r + 10.0;
    pos2(
        c.x.clamp(s.left() + m, (s.right() - m).max(s.left() + m)),
        c.y.clamp(s.top() + m, (s.bottom() - m).max(s.top() + m)),
    )
}

/// How the dial is built in each design.
struct Look {
    /// The tiles lie on a disc (else each floats by itself).
    has_disc: bool,
    disc: Color32,
    disc_line: Stroke,
    /// Between two tiles; and between the tiles, the hub and the rim.
    gap: f32,
    hub_gap: f32,
    edge: f32,
    round: f32,
    /// How far a tile comes out under the pointer.
    grow: f32,
    glow: bool,
    mark: bool,
    /// Tiles at rest and under the pointer.
    rest: Color32,
    over: Color32,
    line: Color32,
    line_over: Color32,
    /// Text on a filled tile (`None`: it stays as it is).
    text_over: Option<Color32>,
    hub: Color32,
    hub_line: Color32,
}

impl Look {
    fn of(d: &design::Design, pal: &Pal) -> Look {
        let base = d.float_fill(pal);
        let clear = Color32::TRANSPARENT;
        let own = Look {
            has_disc: true,
            disc: base,
            disc_line: Stroke::new(1.0, mix(pal.card_stroke, pal.accent, 0.25)),
            gap: 4.0,
            hub_gap: 6.0,
            edge: 6.0,
            round: 7.0,
            grow: 6.0,
            glow: true,
            mark: false,
            rest: mix(base, pal.text, if pal.dark { 0.06 } else { 0.045 }),
            over: pal.accent,
            line: clear,
            line_over: clear,
            text_over: Some(pal.on_accent),
            hub: pal.content,
            hub_line: pal.card_stroke,
        };
        match d.tabs {
            Tabs::Button => own,
            // Quiet and flat, the accent only along the rim.
            Tabs::Joined => Look {
                disc_line: d.float_line(pal),
                gap: 3.0,
                hub_gap: 5.0,
                edge: 5.0,
                round: 4.0,
                grow: 0.0,
                glow: false,
                mark: true,
                over: mix(base, pal.accent, 0.24),
                text_over: None,
                hub: base,
                ..own
            },
            // Panes on a lit disc.
            Tabs::Glass => {
                let light = |t: f32| Color32::WHITE.gamma_multiply(t);
                let (rest, over) = if pal.dark { (0.07, 0.2) } else { (0.5, 0.95) };
                Look {
                    disc_line: d.float_line(pal),
                    gap: 6.0,
                    round: 10.0,
                    grow: 4.0,
                    glow: false,
                    rest: light(rest),
                    over: light(over),
                    line: pal.text.gamma_multiply(0.13),
                    line_over: pal.accent.gamma_multiply(0.9),
                    text_over: None,
                    hub: light(rest),
                    hub_line: pal.text.gamma_multiply(0.18),
                    ..own
                }
            }
            // No disc: every tile is a soft shape of its own.
            Tabs::Capsule => {
                let rest = if pal.dark {
                    mix(base, pal.accent, 0.1)
                } else {
                    mix(pal.content, pal.accent, 0.08)
                };
                Look {
                    has_disc: false,
                    gap: 9.0,
                    hub_gap: 9.0,
                    edge: 0.0,
                    round: 22.0,
                    grow: 9.0,
                    glow: false,
                    rest,
                    hub: base,
                    hub_line: Color32::TRANSPARENT,
                    ..own
                }
            }
            // Hard edges and hairlines.
            Tabs::Line => {
                let rest = mix(base, pal.text, 0.03);
                Look {
                    disc: mix(base, pal.text, 0.17),
                    disc_line: d.float_line(pal),
                    gap: 2.2,
                    hub_gap: 0.0,
                    edge: 1.0,
                    round: 0.0,
                    grow: 0.0,
                    glow: false,
                    mark: true,
                    rest,
                    over: mix(base, pal.accent, 0.24),
                    text_over: None,
                    hub: base,
                    hub_line: mix(base, pal.text, 0.17),
                    ..own
                }
            }
        }
    }

    /// The shadow and what the tiles (or the progress) lie on.
    fn disc(&self, p: &egui::Painter, c: Pos2, r: f32, fade: f32, tiles: bool, pal: &Pal) {
        let d = design::now();
        let mut shadow = d.float_shadow(pal.dark, true);
        shadow.color = shadow.color.gamma_multiply(fade);
        let area = egui::Rect::from_center_size(c, egui::Vec2::splat(2.0 * r));
        p.add(shadow.as_shape(area, egui::CornerRadius::same(255)));
        if !self.has_disc && tiles {
            return;
        }
        if d.tabs == Tabs::Glass {
            p.add(design::lit(area, r, pal, self.disc, fade));
        } else {
            let col = if tiles { self.disc } else { d.float_fill(pal) };
            p.circle_filled(c, r, col.gamma_multiply(fade));
        }
        let line = Stroke::new(
            self.disc_line.width,
            self.disc_line.color.gamma_multiply(fade),
        );
        p.circle_stroke(c, r - 0.5, line);
    }

    /// A short text under the ring.
    fn note(&self, ctx: &egui::Context, at: Pos2, text: &str, fade: f32, pal: &Pal) {
        let d = design::now();
        let p = ctx.layer_painter(egui::LayerId::new(
            egui::Order::Tooltip,
            egui::Id::unique("dial-note"),
        ));
        let font = egui::FontId::proportional(11.5);
        let g = p.layout_no_wrap(text.to_string(), font, pal.text2.gamma_multiply(fade));
        let pill = egui::Rect::from_center_size(at, g.size() + vec2(22.0, 10.0));
        let round = if d.flat() { d.radius } else { 255 };
        let line = d.float_line(pal);
        p.rect(
            pill,
            egui::CornerRadius::same(round),
            d.float_fill(pal).gamma_multiply(fade),
            Stroke::new(line.width, line.color.gamma_multiply(fade)),
            egui::StrokeKind::Inside,
        );
        p.galley(pill.center() - g.size() / 2.0, g, pal.text2);
    }
}

/// A tile of the ring between two radii and two angles, `gap` away from its
/// neighbours at every radius, with rounded corners.
fn tile(
    c: Pos2,
    (r0, r1): (f32, f32),
    (a0, a1): (f32, f32),
    gap: f32,
    round: f32,
    fill: Color32,
    line: Color32,
) -> egui::Shape {
    let half = (a1 - a0).to_radians() / 2.0;
    let mid = (a0 + a1) / 2.0;
    if fill.a() == 0 || r1 <= r0 || half <= 0.0 {
        return egui::Shape::Noop;
    }
    // A narrow tile has less room for round corners at its inner end.
    let fits = |r: f32| ((half * r - gap / 2.0) * 0.85).clamp(0.0, (r1 - r0) / 2.0);
    let (near, far) = (round.min(fits(r0)), round.min(fits(r1)));
    // Rows from the hub outwards: a radius, and how far its ends draw back.
    const BENDS: usize = 8;
    let mut rows: Vec<(f32, f32)> = Vec::with_capacity(2 * BENDS + 2);
    let quarter = |k: usize| std::f32::consts::FRAC_PI_2 * k as f32 / BENDS as f32;
    for k in 0..=BENDS {
        let a = quarter(k);
        rows.push((r0 + near * (1.0 - a.cos()), near * (1.0 - a.sin())));
    }
    for k in (0..=BENDS).rev() {
        let a = quarter(k);
        rows.push((r1 - far * (1.0 - a.cos()), far * (1.0 - a.sin())));
    }
    let cols = ((a1 - a0) / 2.5).ceil().max(4.0) as usize;
    let at = |(r, back): (f32, f32), t: f32| {
        let off = (gap / 2.0 / r).clamp(-1.0, 1.0).asin() + back / r;
        polar(c, r, mid + (t * (half - off).max(0.0)).to_degrees())
    };
    let mut m = egui::Mesh::default();
    for row in &rows {
        for k in 0..=cols {
            m.colored_vertex(at(*row, k as f32 / cols as f32 * 2.0 - 1.0), fill);
        }
    }
    let w = cols as u32 + 1;
    for row in 0..rows.len() as u32 - 1 {
        for k in 0..cols as u32 {
            let i = row * w + k;
            m.add_triangle(i, i + 1, i + w);
            m.add_triangle(i + 1, i + w + 1, i + w);
        }
    }
    // Its outline: smooths the mesh's edge, or is the bright rim of glass.
    let mut pts: Vec<Pos2> = Vec::with_capacity(2 * (cols + rows.len()));
    let side = |t: f32| rows.iter().map(move |r| (*r, t));
    pts.extend((0..=cols).map(|k| at(rows[0], k as f32 / cols as f32 * 2.0 - 1.0)));
    pts.extend(side(1.0).skip(1).map(|(r, t)| at(r, t)));
    let last = rows[rows.len() - 1];
    pts.extend(
        (0..cols)
            .rev()
            .map(|k| at(last, k as f32 / cols as f32 * 2.0 - 1.0)),
    );
    pts.extend(side(-1.0).rev().skip(1).map(|(r, t)| at(r, t)));
    pts.dedup_by(|a, b| a.distance(*b) < 0.05);
    let rim = if line.a() > 0 { line } else { fill };
    let edge = egui::Shape::closed_line(pts, Stroke::new(1.0, rim));
    egui::Shape::Vec(vec![egui::Shape::mesh(m), edge])
}

/// Text centred on `pos`, its corner snapped to whole screen pixels (with
/// display scaling) so the glyphs stay sharp instead of falling between
/// pixels.
fn crisp_text(p: &egui::Painter, pos: Pos2, text: String, font: egui::FontId, col: Color32) {
    let g = p.layout_no_wrap(text, font, col);
    let ppp = p.pixels_per_point();
    let min = pos - g.size() / 2.0;
    let snapped = pos2((min.x * ppp).round() / ppp, (min.y * ppp).round() / ppp);
    p.galley(snapped, g, col);
}

/// A ring segment from radius `r0` to `r1`, angles `a0`..`a1` (degrees,
/// clockwise from the top). Drawn as one thick arc stroke so egui smooths
/// (anti-aliases) its edges; a raw triangle mesh would come out jagged.
fn annulus(p: &egui::Painter, c: Pos2, r0: f32, r1: f32, a0: f32, a1: f32, col: Color32) {
    if col.a() == 0 || r1 <= r0 {
        return;
    }
    let mid = (r0 + r1) / 2.0;
    let full = (a1 - a0).abs() >= 359.9;
    let steps = (((a1 - a0).abs() / 2.0).ceil() as usize).max(2);
    let pts: Vec<Pos2> = (0..=steps)
        .map(|k| polar(c, mid, a0 + (a1 - a0) * k as f32 / steps as f32))
        .collect();
    let stroke = Stroke::new(r1 - r0, col);
    if full {
        p.add(egui::Shape::closed_line(pts, stroke));
    } else {
        p.add(egui::Shape::line(pts, stroke));
    }
}

fn default_params(item: &str, duration: Option<f64>) -> Params {
    let mut p = Params::new();
    let mut set = |k: &str, v: String| {
        p.insert(k.to_string(), v);
    };
    match item {
        "image:resize" => {
            set("mode", "percent".into());
            set("value", "50".into());
            set("width", "1920".into());
            set("height", "1080".into());
            set("keep", "true".into());
        }
        "image:compress" => set("quality", "75".into()),
        "image:rotate" => set("op", "right".into()),
        "image:crop" | "video:crop" => set("box", "0.1,0.1,0.9,0.9".into()),
        "video:trim" | "audio:trim" => {
            set("start", "0".into());
            set("end", format!("{:.1}", duration.unwrap_or(10.0)));
        }
        "video:speed" => set("factor", "2".into()),
        "video:scale" => set("height", "720".into()),
        "video:frame" => set("time", format!("{:.1}", duration.map_or(0.0, |d| d / 2.0))),
        "pdf:rotate" => {
            set("angle", "90".into());
            set("pages", String::new());
        }
        "pdf:delete" => set("pages", String::new()),
        "pdf:lock" | "pdf:unlock" => set("password", String::new()),
        "video:compress" => {
            set("mode", "crf".into());
            set("crf", "28".into());
            set("target_mb", "25".into());
        }
        _ => {}
    }
    p
}

fn field(ui: &mut Ui, p: &mut Params, key: &str, label: &str) {
    ui.horizontal(|ui| {
        ui.label(label);
        let v = p.entry(key.to_string()).or_default();
        ui.add(egui::TextEdit::singleline(v).desired_width(90.0));
    });
}

fn choice(ui: &mut Ui, p: &mut Params, key: &str, opts: &[(&str, &str)]) {
    ui.horizontal_wrapped(|ui| {
        for (v, label) in opts {
            let on = p.get(key).is_some_and(|x| x == v);
            if ui.selectable_label(on, *label).clicked() {
                p.insert(key.to_string(), v.to_string());
            }
        }
    });
}

fn tool_fields(ui: &mut Ui, w: &mut ToolWin) {
    let p = &mut w.params;
    if let Some(d) = w.duration {
        ui.weak(format!("Length: {d:.1} s"));
    }
    match w.item {
        "image:resize" => {
            choice(
                ui,
                p,
                "mode",
                &[
                    ("percent", "Percent"),
                    ("max_side", "Longest side"),
                    ("size", "Width × height"),
                ],
            );
            match p.get("mode").map(String::as_str) {
                Some("size") => {
                    field(ui, p, "width", "Width (px)");
                    field(ui, p, "height", "Height (px)");
                    let mut keep = p.get("keep").is_none_or(|v| v != "false");
                    if ui.checkbox(&mut keep, "Keep proportions").changed() {
                        p.insert("keep".into(), keep.to_string());
                    }
                }
                Some("max_side") => field(ui, p, "value", "Longest side (px)"),
                _ => field(ui, p, "value", "Percent"),
            }
        }
        "image:compress" => {
            let mut q: f64 = convert::num(p, "quality", 75.0);
            ui.add(egui::Slider::new(&mut q, 10.0..=95.0).text("JPG quality"));
            p.insert("quality".into(), format!("{q:.0}"));
            ui.weak("PNG stays PNG (best compression); other formats become JPG.");
        }
        "image:rotate" => choice(
            ui,
            p,
            "op",
            &[
                ("right", "Right"),
                ("left", "Left"),
                ("180", "180°"),
                ("flip_h", "Flip ↔"),
                ("flip_v", "Flip ↕"),
            ],
        ),
        "image:crop" | "video:crop" => {
            ui.weak("Fractions of the picture, 0 to 1: left, top, right, bottom.");
            field(ui, p, "box", "Box");
        }
        "video:trim" | "audio:trim" => {
            field(ui, p, "start", "Start (s)");
            field(ui, p, "end", "End (s)");
        }
        "video:speed" => {
            choice(
                ui,
                p,
                "factor",
                &[("0.5", "0.5×"), ("1.5", "1.5×"), ("2", "2×"), ("4", "4×")],
            );
            field(ui, p, "factor", "Speed");
        }
        "video:scale" => choice(
            ui,
            p,
            "height",
            &[
                ("480", "480p"),
                ("720", "720p"),
                ("1080", "1080p"),
                ("1440", "1440p"),
                ("2160", "4K"),
            ],
        ),
        "video:frame" => field(ui, p, "time", "At (s)"),
        "pdf:rotate" => {
            choice(
                ui,
                p,
                "angle",
                &[("90", "Right"), ("270", "Left"), ("180", "180°")],
            );
            field(ui, p, "pages", "Pages (empty = all)");
            ui.weak("e.g. 1-3, 5, 8-");
        }
        "pdf:delete" => {
            field(ui, p, "pages", "Pages to delete");
            ui.weak("e.g. 1-3, 5, 8-");
        }
        "pdf:lock" | "pdf:unlock" => {
            ui.horizontal(|ui| {
                ui.label("Password");
                let v = p.entry("password".into()).or_default();
                ui.add(
                    egui::TextEdit::singleline(v)
                        .password(true)
                        .desired_width(160.0),
                );
            });
            if w.item == "pdf:lock" {
                ui.weak("AES-256. The same password opens and edits it.");
            }
        }
        "video:compress" => {
            choice(
                ui,
                p,
                "mode",
                &[("crf", "By quality"), ("size", "To a size")],
            );
            if p.get("mode").is_some_and(|m| m == "size") {
                choice(
                    ui,
                    p,
                    "target_mb",
                    &[
                        ("8", "8 MB"),
                        ("10", "10 MB"),
                        ("25", "25 MB"),
                        ("50", "50 MB"),
                    ],
                );
                field(ui, p, "target_mb", "Size (MB)");
            } else {
                let mut c: f64 = convert::num(p, "crf", 28.0);
                ui.add(egui::Slider::new(&mut c, 18.0..=40.0).text("18 best · 40 smallest"));
                p.insert("crf".into(), format!("{c:.0}"));
            }
        }
        _ => {}
    }
}

/// Extract any archive Swift can read into a new folder beside it.
pub(super) fn extract_any(
    archive: &std::path::Path,
    p: &crate::fs::ops::Progress,
    c: &crate::jobs::Cancel,
) -> crate::fs::ops::OpResult {
    let name = archive
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    if crate::fs::archive::is_zip(&name) {
        return crate::fs::archive::extract(archive, p, c);
    }
    let mut res = crate::fs::ops::OpResult::default();
    let items = match crate::fs::archive_view::read_items_until(archive, c) {
        Ok(i) => i,
        Err(e) => {
            res.errors.push(e);
            return res;
        }
    };
    let names: Vec<String> = crate::fs::archive_view::children(&items, "")
        .iter()
        .map(|e| e.name.to_string())
        .collect();
    let folder = archive.parent().unwrap_or(std::path::Path::new("."));
    let (stem, _) = convert::split_ext(&name);
    let dest = crate::fs::paths::unique_path(folder, &stem);
    if let Err(e) = std::fs::create_dir_all(&dest) {
        res.errors.push(e.to_string());
        return res;
    }
    let mut r = crate::fs::archive_view::extract(archive, "", &names, &dest, p, c);
    r.changed.insert(0, dest);
    r
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wedges_clockwise_from_top() {
        let r = ring_radius(4);
        assert_eq!(wedge_at(0.0, -100.0, 4, r), Some(0)); // top
        assert_eq!(wedge_at(100.0, 0.0, 4, r), Some(1)); // right
        assert_eq!(wedge_at(0.0, 100.0, 4, r), Some(2)); // bottom
        assert_eq!(wedge_at(-100.0, 0.0, 4, r), Some(3)); // left
        assert_eq!(wedge_at(0.0, -20.0, 4, r), None, "hub");
        assert_eq!(wedge_at(0.0, -400.0, 4, r), None, "outside");
    }

    /// In every design and for every number of tiles: a tile stays between
    /// its two radii and leaves the gap to its neighbours.
    #[test]
    fn tiles_keep_to_their_place() {
        for (gap, round) in [(4.0, 7.0), (3.0, 4.0), (6.0, 10.0), (9.0, 22.0), (2.2, 0.0)] {
            for n in 2..=24 {
                let (r0, r1) = (R_IN + 6.0, ring_radius(n) - 6.0);
                let half = 180.0 / n as f32;
                let col = Color32::WHITE;
                let s = tile(
                    pos2(0.0, 0.0),
                    (r0, r1),
                    (-half, half),
                    gap,
                    round,
                    col,
                    col,
                );
                let egui::Shape::Vec(v) = s else { panic!() };
                let egui::Shape::Mesh(m) = &v[0] else {
                    panic!()
                };
                assert!(m.is_valid() && !m.vertices.is_empty());
                for q in &m.vertices {
                    let (r, deg) = (q.pos.to_vec2().length(), q.pos.x.atan2(-q.pos.y));
                    assert!(r > r0 - 0.1 && r < r1 + 0.1, "{n}: radius {r}");
                    let clear = r * (half.to_radians() - deg.abs()).min(1.5).sin();
                    assert!(clear > gap / 2.0 - 0.1, "{n}: {clear} from the edge");
                }
            }
        }
    }

    #[test]
    fn ring_grows_with_items() {
        assert_eq!(ring_radius(4), R_OUT);
        assert!(ring_radius(14) > R_OUT);
        assert_eq!(ring_radius(40), R_MAX);
    }

    /// Every label a dial can show, in every tile position it can land in
    /// (most-used items move to the front, so any label can be anywhere),
    /// for every number of tiles, measured with Swift's real fonts.
    #[test]
    fn every_label_fits_every_tile() {
        let ctx = egui::Context::default();
        crate::app::theme::install_fonts(&ctx);
        let dir = crate::fs::paths::test_dir("dial-labels");
        std::fs::create_dir_all(&dir).unwrap();
        let mut selections: Vec<Vec<PathBuf>> = [
            "png", "svg", "mp4", "mp3", "srt", "pdf", "docx", "xlsx", "pptx", "txt", "epub",
            "json", "ttf", "glb", "dxf", "zip", "xyz",
        ]
        .iter()
        .flat_map(|e| {
            let two: Vec<PathBuf> = vec![format!("a.{e}").into(), format!("b.{e}").into()];
            [vec![two[0].clone()], two]
        })
        .collect();
        selections.push(vec!["a.png".into(), "b.mp3".into()]);
        selections.push(vec![dir.clone()]);
        // With another font (a Linux without Inter) labels may be drawn a
        // little smaller, but must still fit.
        let own_font = cfg!(windows)
            || std::path::Path::new("/usr/share/fonts/opentype/inter/Inter-SemiBold.otf").exists();
        let mut checked = 0;
        let mut bad = std::collections::BTreeSet::new();
        for pass in 0..2 {
            // Fonts become usable from the second frame on.
            let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
                if pass == 0 {
                    return;
                }
                let width = |t: &str, size: f32, bold: bool| {
                    let font = if bold {
                        crate::app::theme::semibold(size)
                    } else {
                        egui::FontId::proportional(size)
                    };
                    ui.painter()
                        .layout_no_wrap(t.to_string(), font, Color32::WHITE)
                        .size()
                        .x
                };
                for sel in &selections {
                    for tools in [false, true] {
                        let items = if tools {
                            convert::tools_for(sel)
                        } else {
                            convert::formats_for(sel)
                        };
                        // What the dial can really offer must also keep its
                        // full size and its hint.
                        let kind = convert::kind_of_all(sel);
                        let shown = items.iter().filter(|i| convert::available(kind, i)).count();
                        for n in 1..=items.len() {
                            let band = (R_IN + 6.0, ring_radius(n) - 6.0);
                            let half = 180.0 / n as f32;
                            for (slot, item) in
                                (0..n).flat_map(|s| items.iter().map(move |i| (s, *i)))
                            {
                                let mid = slot as f32 * 2.0 * half;
                                let hint = if tools { "" } else { convert::hint_for(item) };
                                let label = convert::label_for(item);
                                let (r, lines) = fit_text(&label, hint, mid, half, band, &width);
                                let at = polar(pos2(0.0, 0.0), r, mid);
                                let fits = lines.iter().all(|l| {
                                    let w = width(&l.text, l.size, l.bold);
                                    box_fits((at.x, at.y + l.dy), (w, l.size), mid, half, band)
                                });
                                let full = lines.iter().all(|l| !l.bold || l.size == 13.5)
                                    && (hint.is_empty() || lines.iter().any(|l| !l.bold));
                                checked += 1;
                                // The hub names the hovered item in full.
                                let hub = if own_font { 13.0 } else { HUB_SMALL };
                                if convert::available(kind, item)
                                    && width(&label, hub, true) > R_IN * 1.7
                                {
                                    bad.insert(format!("{label} is cut in the hub"));
                                }
                                if !fits || (own_font && !full && n <= shown && convert::available(kind, item)) {
                                    bad.insert(format!(
                                        "{label} / {hint}, {n} tiles, tile {slot}: fits={fits} {lines:?}"
                                    ));
                                }
                            }
                        }
                    }
                }
            });
            out.textures_delta.clear();
        }
        let _ = std::fs::remove_dir_all(&dir);
        println!("{checked} placements checked");
        assert!(checked > 1000);
        assert!(
            bad.is_empty(),
            "{} bad:\n{}",
            bad.len(),
            bad.into_iter().collect::<Vec<_>>().join("\n")
        );
    }
}
