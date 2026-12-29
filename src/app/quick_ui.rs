//! The quick search window: a box to type in and the answers under it.
//! It closes when something opens, on Esc and when another window is
//! clicked.
//!
//! The window itself is see-through and never changes size; the card is
//! drawn in it, with room around it for its shadow and glow. It starts as a
//! slim bar and grows with the answers.

use super::design::{self, Tabs};
use super::icons::{self, Glyph};
use super::{fx, theme, view};
use crate::jobs::Cancel;
use crate::quick::{self, Found, Names, Target};
use crossbeam_channel::{Receiver, Sender, unbounded};
use eframe::egui::{self, Key, Modifiers, Rect, Sense, Ui, pos2, vec2};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, RwLock};
use std::time::{Duration, Instant};

/// Room around the card for the shadow and glow.
const MARGIN: f32 = 44.0;
const CARD_W: f32 = 660.0;
const BOX_H: f32 = 66.0;
const FOOT_H: f32 = 36.0;
const ROW_H: f32 = 50.0;
const LABEL_H: f32 = 26.0;
/// Rows in view at once.
const ROWS: usize = 7;
const SIZE: [f32; 2] = [
    CARD_W + 2.0 * MARGIN,
    BOX_H + LABEL_H + ROWS as f32 * ROW_H + 12.0 + FOOT_H + 2.0 * MARGIN + 16.0,
];
/// The card's corners, in each design.
fn corner() -> f32 {
    match design::now().tabs {
        Tabs::Button => 20.0,
        Tabs::Joined => 8.0,
        Tabs::Glass => 18.0,
        Tabs::Capsule => 30.0,
        Tabs::Line => 3.0,
    }
}

const CLOSE_SECS: f32 = 0.13;

/// Moves towards a goal with a little swing, whatever the frame rate.
#[derive(Clone, Copy)]
struct Spring {
    x: f32,
    v: f32,
}

impl Spring {
    fn at(x: f32) -> Self {
        Spring { x, v: 0.0 }
    }

    /// True while it still moves.
    fn step(&mut self, goal: f32, stiff: f32, damp: f32, dt: f32) -> bool {
        let mut left = dt.clamp(0.0, 0.05);
        while left > 0.0 {
            let h = left.min(0.004);
            self.v += (stiff * (goal - self.x) - damp * self.v) * h;
            self.x += self.v * h;
            left -= h;
        }
        if (goal - self.x).abs() < 0.002 && self.v.abs() < 0.02 {
            *self = Spring::at(goal);
            return false;
        }
        true
    }
}

type Px = (Vec<u8>, [usize; 2]);

struct Answer {
    text: String,
    found: Vec<Found>,
    /// Names looked through, and whether that is all of them.
    names: usize,
    done: bool,
    /// The apps and settings are known.
    ready: bool,
}

struct Quick {
    text: String,
    sel: usize,
    /// Bring the chosen row into view, and how far down the list is.
    follow: bool,
    y: f32,
    /// Enter was pressed before the answer to the text was there.
    enter: Option<bool>,
    answer: Answer,
    ask: Sender<String>,
    answers: Receiver<Answer>,
    icons: HashMap<String, Option<egui::TextureHandle>>,
    icon_ask: Sender<(String, Found)>,
    icon_rx: Receiver<(String, Option<Px>)>,
    cancel: Cancel,
    had_focus: bool,
    opened: Instant,
    error: Option<String>,
    /// Card height, its width (1 = whole) and the chosen row, in motion.
    height: Spring,
    width: Spring,
    at: Spring,
    /// When each answer appeared, so only new ones slide in.
    born: HashMap<String, Instant>,
    /// Enter with nothing to open: a short shake.
    shake: Option<Instant>,
    closing: Option<Instant>,
    /// Something is being opened: how that went.
    opening: Option<Receiver<Result<(), String>>>,
    /// Out of sight until it is open: where the window was.
    away: Option<egui::Pos2>,
    #[cfg(windows)]
    shape: crate::platform::windows::quick::Shape,
}

pub fn run() {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Swift quick search")
            .with_app_id("swift-quick")
            .with_inner_size(SIZE)
            .with_resizable(false)
            .with_decorations(false)
            .with_always_on_top()
            .with_transparent(true)
            .with_has_shadow(false)
            .with_taskbar(false),
        centered: true,
        multisampling: 0,
        depth_buffer: 0,
        stencil_buffer: 0,
        ..Default::default()
    };
    let r = eframe::run_native(
        "Swift quick search",
        options,
        Box::new(|cc| {
            theme::install_fonts(&cc.egui_ctx);
            let mut s = crate::settings::Settings::load();
            s.ui_scale = 1.0;
            theme::apply(&cc.egui_ctx, &s);
            fx::set_enabled(&cc.egui_ctx, s.animations);
            Ok(Box::new(Quick::new(&cc.egui_ctx)))
        }),
    );
    if let Err(e) = r {
        eprintln!("swift: {e}");
    }
}

impl Quick {
    fn new(ctx: &egui::Context) -> Self {
        let cancel = Cancel::new();
        let names = Arc::new(RwLock::new(Names::default()));
        {
            let (names, cancel) = (names.clone(), cancel.clone());
            spawn("names", move || {
                quick::scan(quick::roots(), &names, &cancel)
            });
        }
        let (fixed_tx, fixed_rx) = unbounded();
        spawn("apps", move || {
            crate::platform::com_init();
            let _ = fixed_tx.send(quick::apps_and_settings());
        });
        let (ask, asked) = unbounded::<String>();
        let (tx, answers) = unbounded();
        {
            let ctx = ctx.clone();
            spawn("answers", move || {
                answer(&asked, &fixed_rx, &names, &tx, &ctx);
            });
        }
        let _ = ask.send(String::new());
        let (icon_ask, icon_asked) = unbounded::<(String, Found)>();
        let (icon_tx, icon_rx) = unbounded();
        {
            let ctx = ctx.clone();
            spawn("icons", move || {
                crate::platform::com_init();
                for (key, f) in icon_asked {
                    if icon_tx.send((key, icon_of(&f))).is_err() {
                        return;
                    }
                    ctx.request_repaint();
                }
            });
        }
        Quick {
            text: String::new(),
            sel: 0,
            follow: false,
            y: 0.0,
            enter: None,
            answer: Answer {
                text: String::new(),
                found: Vec::new(),
                names: 0,
                done: false,
                ready: false,
            },
            ask,
            answers,
            icons: HashMap::new(),
            icon_ask,
            icon_rx,
            cancel,
            had_focus: false,
            opened: Instant::now(),
            error: None,
            height: Spring::at(BOX_H),
            width: Spring::at(0.94),
            at: Spring::at(0.0),
            born: HashMap::new(),
            shake: None,
            closing: None,
            opening: None,
            away: None,
            #[cfg(windows)]
            shape: Default::default(),
        }
    }

    fn pump(&mut self, ctx: &egui::Context) {
        while let Ok(a) = self.answers.try_recv() {
            // New names came in: stay on the row that was chosen.
            let old = self.answer.found.get(self.sel).map(|f| f.target.clone());
            if a.text == self.answer.text
                && self.sel > 0
                && let Some(i) = a.found.iter().position(|f| Some(&f.target) == old.as_ref())
            {
                self.sel = i;
            } else {
                self.sel = 0;
            }
            let now = Instant::now();
            let mut born = HashMap::new();
            for (i, f) in a.found.iter().enumerate() {
                let id = f.target.id();
                let since = self
                    .born
                    .remove(&id)
                    .unwrap_or_else(|| now + Duration::from_millis(18 * i.min(ROWS) as u64));
                born.insert(id, since);
            }
            self.born = born;
            self.answer = a;
        }
        while let Ok((key, px)) = self.icon_rx.try_recv() {
            let tex = px.map(|(rgba, size)| {
                ctx.load_texture(
                    format!("quick:{key}"),
                    egui::ColorImage::from_rgba_unmultiplied(size, &rgba),
                    crate::thumbs::SMOOTH,
                )
            });
            self.icons.insert(key, tex);
        }
    }

    fn open(&mut self, i: usize, reveal: bool, ctx: &egui::Context) {
        let Some(f) = self.answer.found.get(i) else {
            return;
        };
        if self.opening.is_some() {
            return;
        }
        // On a worker: Windows comes back only once the app is running, and
        // that can take seconds.
        let (tx, rx) = unbounded();
        let (target, ctx2) = (f.target.clone(), ctx.clone());
        self.opening = Some(rx);
        spawn("open", move || {
            crate::platform::com_init();
            let r = quick::open(&target, reveal);
            if r.is_ok() {
                quick::remember(&target.id());
            }
            let ok = r.is_ok();
            let _ = tx.send(r);
            ctx2.request_repaint();
            if ok {
                // Normally the window has closed long before. In case it
                // isn't drawn any more, it must not stay behind unseen.
                std::thread::sleep(Duration::from_secs(3));
                std::process::exit(0);
            }
        });
        self.close(ctx);
    }

    /// What was opened is there, or couldn't be: then the window comes back
    /// and says why.
    fn opened(&mut self, ctx: &egui::Context) {
        use crossbeam_channel::TryRecvError;
        let Some(rx) = &self.opening else { return };
        let r = match rx.try_recv() {
            Ok(r) => r,
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => Err("It could not be opened".into()),
        };
        self.opening = None;
        if let Err(e) = r {
            self.error = Some(e);
            self.closing = None;
            self.had_focus = false;
            if let Some(p) = self.away.take() {
                ctx.send_viewport_cmd(egui::ViewportCommand::OuterPosition(p));
            }
        }
        ctx.request_repaint();
    }

    /// Fade out, then go.
    fn close(&mut self, ctx: &egui::Context) {
        self.closing.get_or_insert_with(Instant::now);
        ctx.request_repaint();
    }

    /// The icon of a result, painted until its own has been read.
    fn icon(&mut self, p: &egui::Painter, r: Rect, f: &Found, color: egui::Color32) {
        let key = match &f.target {
            Target::Setting(_) if f.icon.is_none() => {
                icons::glyph(p, r.shrink(4.0), Glyph::Settings, color);
                return;
            }
            Target::File(_, crate::model::Kind::Folder) => {
                icons::entry(p, r, crate::model::Kind::Folder, "");
                return;
            }
            Target::File(path, kind) => {
                let ext = crate::model::ext_of(&f.name).to_ascii_lowercase();
                if !cfg!(windows) || !matches!(ext.as_str(), "exe" | "lnk" | "ico" | "url") {
                    icons::entry(p, r, *kind, &ext);
                    return;
                }
                path.display().to_string()
            }
            _ => f.target.id(),
        };
        match self.icons.get(&key) {
            Some(Some(t)) => {
                let uv = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
                p.image(t.id(), r, uv, egui::Color32::WHITE);
                return;
            }
            Some(None) => {}
            None => {
                self.icons.insert(key.clone(), None);
                let _ = self.icon_ask.send((key, f.clone()));
            }
        }
        icons::glyph(p, r.shrink(4.0), Glyph::Grid, color);
    }

    /// The list. `area` is its place once the card has its full height;
    /// `ui` cuts off what the card doesn't show yet.
    fn rows(&mut self, ui: &mut Ui, area: Rect) {
        let pal = theme::pal(ui);
        let ctx = ui.ctx().clone();
        let found = std::mem::take(&mut self.answer.found);
        let mut clicked = None;
        let moved = ui.input(|i| i.pointer.delta() != egui::Vec2::ZERO);
        let words: Vec<String> = self
            .answer
            .text
            .to_lowercase()
            .split_whitespace()
            .map(str::to_string)
            .collect();
        let clip = ui.clip_rect();
        let mut list = ui.new_child(egui::UiBuilder::new().max_rect(area));
        list.set_clip_rect(clip.intersect(area));
        list.spacing_mut().item_spacing.y = 0.0;
        let mut sa = egui::ScrollArea::vertical().auto_shrink([false, false]);
        if std::mem::take(&mut self.follow) {
            let top = self.sel as f32 * ROW_H;
            let y = self.y.clamp(top + ROW_H - area.height().max(ROW_H), top);
            sa = sa.vertical_scroll_offset(y.max(0.0));
        }
        let at = self.at.x;
        let out = sa.show_rows(&mut list, ROW_H, found.len(), |ui, range| {
            // The highlight glides from row to row, under the text.
            let top = ui.cursor().top() + (at - range.start as f32) * ROW_H;
            let bar = Rect::from_min_size(
                pos2(area.left() + 6.0, top + 1.0),
                vec2(area.width() - 12.0, ROW_H - 2.0),
            );
            let p = ui.painter().clone();
            let d = design::now();
            let solid = d.select == design::Select::Solid;
            if d.tabs == Tabs::Button {
                p.rect(
                    bar,
                    12.0,
                    pal.accent
                        .gamma_multiply(if pal.dark { 0.17 } else { 0.13 }),
                    (1.0, pal.accent.gamma_multiply(0.30)),
                    egui::StrokeKind::Inside,
                );
                p.rect_filled(
                    Rect::from_center_size(pos2(bar.left() + 5.0, bar.center().y), vec2(3.0, 20.0)),
                    1.5,
                    pal.accent,
                );
            } else {
                design::menu_pick(&p, bar, &pal, true);
            }
            for (i, f) in found.iter().enumerate().take(range.end).skip(range.start) {
                let (r, resp) =
                    ui.allocate_exact_size(vec2(ui.available_width(), ROW_H), Sense::click());
                if resp.hovered() && moved {
                    self.sel = i;
                }
                if resp.clicked() {
                    clicked = Some(i);
                }
                // 1 = the highlight is on this row.
                let on = (1.0 - (at - i as f32).abs()).clamp(0.0, 1.0);
                let since = self.born.get(&f.target.id());
                let age = since.map_or(1.0, |t| t.elapsed().as_secs_f32());
                let come = fx::progress(&ctx, age, 0.0, 0.2);
                let mut p = ui.painter().clone();
                p.multiply_opacity(come);
                let row = r
                    .shrink2(vec2(6.0, 1.0))
                    .translate(vec2(0.0, (1.0 - come) * 10.0));
                let ic = Rect::from_center_size(
                    pos2(row.left() + 32.0, row.center().y),
                    egui::Vec2::splat(28.0 + 4.0 * on),
                );
                // On a filled row everything is in the colour for the accent.
                let mut pal = pal;
                let icon = if solid {
                    pal.text = theme::mix(pal.text, pal.on_accent, on);
                    pal.text2 = theme::mix(pal.text2, pal.on_accent, on);
                    pal.accent = theme::mix(pal.accent, pal.on_accent, on);
                    pal.text2
                } else {
                    theme::mix(pal.text2, pal.accent, on)
                };
                self.icon(&p, ic, f, icon);
                let left = row.left() + 60.0;
                let right = row.right() - 12.0 - 74.0 * on;
                let mid = row.center().y + 1.0;
                let name = Rect::from_min_max(pos2(left, row.top() + 5.0), pos2(right, mid));
                paint_name(&p, name, &f.name, &words, &pal);
                view::paint_text(
                    &p,
                    Rect::from_min_max(pos2(left, mid), pos2(right, row.bottom() - 5.0)),
                    &f.detail,
                    egui::FontId::proportional(12.0),
                    pal.text2,
                    false,
                );
                if on > 0.01 {
                    p.multiply_opacity(on);
                    if solid {
                        pal.field = egui::Color32::TRANSPARENT;
                        pal.field_stroke = pal.on_accent.gamma_multiply(0.5);
                    }
                    key(&p, pos2(row.right() - 14.0, row.center().y), "Enter", &pal);
                }
            }
        });
        self.y = out.state.clamped_offset().y;
        self.answer.found = found;
        if let Some(i) = clicked {
            let reveal = ui.input(|i| i.modifiers.command);
            self.open(i, reveal, &ctx);
        }
    }
}

/// A result's name, with the letters that were typed in the accent colour.
fn paint_name(p: &egui::Painter, r: Rect, name: &str, words: &[String], pal: &theme::Pal) {
    use egui::text::{LayoutJob, TextFormat, TextWrapping};
    let low = name.to_lowercase();
    let mut hit = vec![false; name.len()];
    // Some letters change their length in lower case: then no colours.
    if low.len() == name.len() {
        for w in words {
            if let Some(i) = low.find(w.as_str()) {
                hit[i..i + w.len()].fill(true);
            }
        }
    }
    let mut job = LayoutJob {
        wrap: TextWrapping::truncate_at_width(r.width().max(0.0)),
        ..Default::default()
    };
    let strong = theme::mix(pal.text, pal.accent, 0.75);
    let mut from = 0;
    for (i, _) in name.char_indices().skip(1).chain([(name.len(), ' ')]) {
        if i == name.len() || hit[i] != hit[from] {
            if let Some(part) = name.get(from..i) {
                let color = if hit.get(from) == Some(&true) {
                    strong
                } else {
                    pal.text
                };
                job.append(part, 0.0, TextFormat::simple(theme::semibold(14.5), color));
            }
            from = i;
        }
    }
    let g = p.layout_job(job);
    p.galley(pos2(r.left(), r.center().y - g.size().y / 2.0), g, pal.text);
}

fn ui_line(pal: &theme::Pal) -> egui::Stroke {
    egui::Stroke::new(1.0, pal.text.gamma_multiply(0.09))
}

/// A small key, ending at `right`. Returns its left edge.
fn key(p: &egui::Painter, right: egui::Pos2, text: &str, pal: &theme::Pal) -> f32 {
    let g = p.layout_no_wrap(text.into(), theme::semibold(11.0), pal.text2);
    let size = g.size() + vec2(14.0, 6.0);
    let r = Rect::from_min_size(pos2(right.x - size.x, right.y - size.y / 2.0), size);
    p.rect(
        r,
        f32::from(design::now().radius.min(9)),
        if design::now().tabs == Tabs::Glass {
            design::now().field_fill(pal, false)
        } else {
            pal.field
        },
        (1.0, pal.field_stroke),
        egui::StrokeKind::Inside,
    );
    p.galley(r.center() - g.size() / 2.0, g, pal.text2);
    r.left()
}

/// Points around a rounded rectangle, about evenly spaced, from its top.
fn outline(r: Rect, corner: f32) -> Vec<egui::Pos2> {
    let c = corner.min(r.width() / 2.0).min(r.height() / 2.0);
    let mut v = Vec::with_capacity(260);
    let line = |v: &mut Vec<egui::Pos2>, a: egui::Pos2, b: egui::Pos2| {
        let n = ((b - a).length() / 9.0).ceil().max(1.0) as usize;
        v.extend((0..n).map(|i| a + (b - a) * (i as f32 / n as f32)));
    };
    let arc = |v: &mut Vec<egui::Pos2>, m: egui::Pos2, quarter: f32| {
        v.extend((0..14).map(|i| {
            let a = (quarter + i as f32 / 14.0) * std::f32::consts::FRAC_PI_2;
            m + c * vec2(a.sin(), -a.cos())
        }));
    };
    let i = r.shrink(c);
    line(&mut v, pos2(i.left(), r.top()), pos2(i.right(), r.top()));
    arc(&mut v, i.right_top(), 0.0);
    line(
        &mut v,
        pos2(r.right(), i.top()),
        pos2(r.right(), i.bottom()),
    );
    arc(&mut v, i.right_bottom(), 1.0);
    line(
        &mut v,
        pos2(i.right(), r.bottom()),
        pos2(i.left(), r.bottom()),
    );
    arc(&mut v, i.left_bottom(), 2.0);
    line(&mut v, pos2(r.left(), i.bottom()), pos2(r.left(), i.top()));
    arc(&mut v, i.left_top(), 3.0);
    v
}

/// The card: shadow, glow, a fill that is a touch lighter at the top, and
/// its edge. `run` is where a light runs along the edge (0..1) and how
/// bright it is.
fn card(p: &egui::Painter, r: Rect, pal: &theme::Pal, glow: f32, run: (f32, f32)) {
    let shadow = |dy: i8, blur: u8, color| {
        egui::Shadow {
            offset: [0, dy],
            blur,
            spread: 0,
            color,
        }
        .as_shape(r, corner())
    };
    let dark = if pal.dark { 130 } else { 60 };
    p.add(shadow(10, 34, egui::Color32::from_black_alpha(dark)));
    p.add(shadow(0, 40, pal.accent.gamma_multiply(glow)));
    let pts = outline(r, corner());
    let d = design::now();
    let own = d.tabs == Tabs::Button;
    let base = if own { pal.content } else { d.float_fill(pal) };
    let tint = if d.flat() { 0.0 } else { 0.07 };
    let shade = |y: f32| {
        let t = ((y - r.top()) / 90.0).clamp(0.0, 1.0);
        theme::mix(theme::mix(base, pal.accent, tint), base, t)
    };
    // In bands, because the shade changes only near the top.
    let n = pts.len() as u32;
    let mut m = egui::Mesh::default();
    let mid = pos2(r.center().x, (r.top() + 90.0).min(r.center().y));
    m.colored_vertex(mid, shade(mid.y));
    for q in &pts {
        m.colored_vertex(*q, shade(q.y));
    }
    for i in 0..n {
        m.add_triangle(0, 1 + i, 1 + (i + 1) % n);
    }
    if d.tabs == Tabs::Glass {
        p.add(design::lit(r, corner(), pal, base, 1.0));
    } else {
        p.add(m);
    }
    let line = if own {
        theme::mix(pal.content, pal.text, 0.16)
    } else {
        d.float_line(pal).color
    };
    p.add(egui::Shape::closed_line(
        pts.clone(),
        egui::Stroke::new(1.2, line),
    ));
    let (head, bright) = run;
    let spark = theme::mix(pal.accent, egui::Color32::WHITE, 0.25);
    if bright < 0.01 {
        return;
    }
    // One strip, faded across and along, so that it has no seams.
    let n = pts.len();
    let tail = (n as f32 * 0.38) as usize;
    let first = (head * n as f32) as usize + n;
    let part = (head * n as f32).fract();
    let mut m = egui::Mesh::default();
    for k in 0..=tail {
        let i = first - k;
        let (a, b) = (pts[(i + n - 1) % n], pts[(i + 1) % n]);
        let out = (b - a).normalized().rot90();
        // Bright at the head, softly rounded off in front, a long tail.
        let behind = (k as f32 + part) / tail as f32;
        let a = (1.0 - behind).max(0.0).powi(2) * (behind / 0.12).min(1.0) * bright;
        let at = pts[i % n];
        for (d, c) in [
            (-5.0, egui::Color32::TRANSPARENT),
            (-1.3, pal.accent.gamma_multiply(a * 0.45)),
            (0.0, spark.gamma_multiply(a.sqrt())),
            (1.3, pal.accent.gamma_multiply(a * 0.45)),
            (5.0, egui::Color32::TRANSPARENT),
        ] {
            m.colored_vertex(at + out * d, c);
        }
        if k > 0 {
            let v = 5 * k as u32;
            for q in 0..4 {
                m.add_triangle(v + q, v + q + 1, v + q - 5);
                m.add_triangle(v + q + 1, v + q - 5, v + q - 4);
            }
        }
    }
    p.add(m);
}

impl Drop for Quick {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}

fn spawn(name: &str, f: impl FnOnce() + Send + 'static) {
    let _ = std::thread::Builder::new().name(name.into()).spawn(f);
}

/// Answers what was typed last, and again as more names come in.
fn answer(
    asked: &Receiver<String>,
    fixed_rx: &Receiver<Vec<Found>>,
    names: &RwLock<Names>,
    out: &Sender<Answer>,
    ctx: &egui::Context,
) {
    let recent = quick::load_recent();
    let mut fixed: Vec<Found> = Vec::new();
    let mut text = String::new();
    let mut seen = (0, false);
    let mut ready = false;
    loop {
        let mut new = false;
        match asked.recv_timeout(Duration::from_millis(200)) {
            Ok(t) => {
                text = asked.try_iter().last().unwrap_or(t);
                new = true;
            }
            Err(crossbeam_channel::RecvTimeoutError::Timeout) => {}
            Err(_) => return,
        }
        if let Ok(v) = fixed_rx.try_recv() {
            fixed = v;
            ready = true;
            new = true;
        }
        let Ok(n) = names.read() else { return };
        let now = (n.len(), n.done);
        if !new && now == seen {
            continue;
        }
        seen = now;
        let a = Answer {
            found: quick::find(&text, &fixed, &n, &recent),
            text: text.clone(),
            names: now.0,
            done: now.1,
            ready,
        };
        drop(n);
        if out.send(a).is_err() {
            return;
        }
        ctx.request_repaint();
    }
}

fn icon_of(f: &Found) -> Option<Px> {
    if let Some(p) = &f.icon {
        let img = image::open(p).ok()?.thumbnail(64, 64).to_rgba8();
        let size = [img.width() as usize, img.height() as usize];
        return Some((img.into_raw(), size));
    }
    #[cfg(windows)]
    {
        let path = match &f.target {
            Target::App(s) => PathBuf::from(s),
            Target::File(p, _) => p.clone(),
            Target::Setting(_) => return None,
        };
        crate::platform::windows::shell::shell_image(&path, 64)
    }
    #[cfg(not(windows))]
    {
        let _: Option<PathBuf> = None;
        None
    }
}

impl Quick {
    fn input(&mut self, ctx: &egui::Context) {
        let n = self.answer.found.len();
        let (up, down, enter, reveal, esc) = ctx.input_mut(|i| {
            (
                i.consume_key(Modifiers::NONE, Key::ArrowUp),
                i.consume_key(Modifiers::NONE, Key::ArrowDown)
                    || i.consume_key(Modifiers::NONE, Key::Tab),
                i.consume_key(Modifiers::NONE, Key::Enter),
                i.consume_key(Modifiers::COMMAND, Key::Enter),
                i.consume_key(Modifiers::NONE, Key::Escape),
            )
        });
        if esc {
            self.close(ctx);
        }
        if up {
            self.sel = self.sel.saturating_sub(1);
            self.follow = true;
        }
        if down && n > 0 {
            self.sel = (self.sel + 1).min(n - 1);
            self.follow = true;
        }
        if enter || reveal {
            self.enter = Some(reveal);
        }
        // Typed fast: the list may still be the one for "ca" when Enter
        // follows "calc".
        let a = &self.answer;
        if a.text == self.text
            && a.ready
            && (n > 0 || a.done)
            && let Some(reveal) = self.enter.take()
        {
            if n == 0 {
                self.shake = Some(Instant::now());
            } else {
                self.open(self.sel, reveal, ctx);
            }
        }
    }

    /// Where the card is now, and how solid. Moves everything one frame on.
    fn moves(&mut self, ctx: &egui::Context, goal_h: f32) -> (Rect, f32) {
        let dt = ctx.input(|i| i.stable_dt);
        let mut busy = false;
        if fx::enabled(ctx) {
            busy |= self.height.step(goal_h, 420.0, 34.0, dt);
            busy |= self.width.step(1.0, 340.0, 24.0, dt);
            busy |= self.at.step(self.sel as f32, 900.0, 56.0, dt);
        } else {
            self.height = Spring::at(goal_h);
            self.width = Spring::at(1.0);
            self.at = Spring::at(self.sel as f32);
        }
        let mut solid = fx::progress(ctx, self.opened.elapsed().as_secs_f32(), 0.0, 0.16);
        let mut width = self.width.x;
        if let Some(t) = self.closing {
            let gone = if fx::enabled(ctx) {
                (t.elapsed().as_secs_f32() / CLOSE_SECS).min(1.0)
            } else {
                1.0
            };
            solid *= 1.0 - gone;
            width -= 0.04 * gone;
            busy |= gone < 1.0;
            if gone >= 1.0 && self.opening.is_some() {
                // Out of the way, but still the window in front, so that the
                // new app may come to the front.
                if self.away.is_none()
                    && let Some(at) = ctx.input(|i| i.viewport().outer_rect)
                {
                    self.away = Some(at.min);
                    ctx.send_viewport_cmd(egui::ViewportCommand::OuterPosition(pos2(
                        -20_000.0, -20_000.0,
                    )));
                }
                // The worker wakes us; this is only in case that gets lost.
                ctx.request_repaint_after(Duration::from_millis(200));
            } else if gone >= 1.0 {
                busy = true;
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
        }
        let mut dx = 0.0;
        if let Some(t) = self.shake {
            let t = t.elapsed().as_secs_f32();
            if t < 0.35 && fx::enabled(ctx) {
                dx = (t * 45.0).sin() * 9.0 * (1.0 - t / 0.35);
                busy = true;
            } else {
                self.shake = None;
            }
        }
        if busy {
            ctx.request_repaint();
        }
        let full = ctx.content_rect();
        let w = CARD_W * width;
        let card = Rect::from_min_size(
            pos2(
                full.center().x - w / 2.0 + dx,
                full.top() + MARGIN - (1.0 - solid) * 8.0,
            ),
            vec2(w, self.height.x.max(BOX_H * 0.8)),
        );
        (card, solid)
    }
}

impl eframe::App for Quick {
    fn clear_color(&self, _: &egui::Visuals) -> [f32; 4] {
        [0.0; 4]
    }

    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.pump(&ctx);
        self.opened(&ctx);
        // The hotkey again: fade out first.
        if ctx.input(|i| i.viewport().close_requested())
            && (self.opening.is_some()
                || fx::enabled(&ctx)
                    && self
                        .closing
                        .is_none_or(|t| t.elapsed().as_secs_f32() < CLOSE_SECS))
        {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.close(&ctx);
        }
        // Clicked somewhere else: done.
        let focused = ctx.input(|i| i.viewport().focused.unwrap_or(i.focused));
        if focused {
            self.had_focus = true;
        } else if self.had_focus && self.opened.elapsed() > Duration::from_millis(600) {
            self.close(&ctx);
        }
        if self.closing.is_none() {
            self.input(&ctx);
        }

        let pal = theme::pal(ui);
        let n = self.answer.found.len();
        let typed = !self.text.trim().is_empty();
        // What was opened lately gets a heading.
        let label = if n > 0 && self.answer.text.trim().is_empty() {
            LABEL_H
        } else {
            0.0
        };
        let body = if n > 0 {
            label + n.min(ROWS) as f32 * ROW_H + 12.0
        } else if typed {
            84.0
        } else {
            0.0
        };
        let foot_h = if body > 0.0 || self.error.is_some() {
            FOOT_H
        } else {
            0.0
        };
        let (r, solid) = self.moves(&ctx, BOX_H + body + foot_h);
        ui.multiply_opacity(solid);
        #[cfg(windows)]
        self.shape.follow(r, corner(), ctx.pixels_per_point(), &ctx);
        if ctx.input(|i| i.pointer.any_pressed())
            && ctx
                .input(|i| i.pointer.interact_pos())
                .is_some_and(|at| !r.contains(at))
        {
            self.close(&ctx);
        }

        // A light runs around the edge once at the start, and while the
        // answer to what was typed is still coming.
        let age = self.opened.elapsed().as_secs_f32();
        let looking = typed && (self.answer.text != self.text || !self.answer.done);
        let live = fx::enabled(&ctx) && self.closing.is_none();
        let on = fx::fade(&ctx, fx::id("run"), live && (looking || age < 0.9), 0.35);
        if on > 0.0 {
            ctx.request_repaint();
        }
        let first = (1.0 - (age - 0.1) / 0.9).clamp(0.0, 1.0);
        let glow = if pal.dark { 0.16 } else { 0.12 } + 0.28 * first * if live { 1.0 } else { 0.0 };
        let p = ui.painter().clone();
        card(&p, r, &pal, glow, ((age * 0.85).fract(), on));

        let inside = r.shrink(1.0);
        ui.set_clip_rect(inside);
        let p = ui.painter().clone();
        let head = Rect::from_min_size(r.min, vec2(r.width(), BOX_H));
        let lit = fx::fade(&ctx, fx::id("lit"), typed, 0.18);
        icons::glyph(
            &p,
            Rect::from_center_size(
                pos2(head.left() + 34.0, head.center().y),
                egui::Vec2::splat(22.0 + 2.0 * lit),
            ),
            Glyph::Search,
            theme::mix(pal.text2, pal.accent, lit),
        );
        let field = Rect::from_min_max(
            pos2(head.left() + 60.0, head.center().y - 14.0),
            pos2(head.right() - 66.0, head.bottom() - 10.0),
        );
        let mut top = ui.new_child(egui::UiBuilder::new().max_rect(field));
        let te = top.add(
            egui::TextEdit::singleline(&mut self.text)
                .hint_text(egui::RichText::new("Search apps, files and settings").size(21.0))
                .font(egui::FontId::proportional(21.0))
                .frame(egui::Frame::NONE)
                .margin(egui::Margin::ZERO)
                .desired_width(f32::INFINITY),
        );
        te.request_focus();
        if te.changed() {
            self.error = None;
            self.enter = None;
            self.sel = 0;
            self.follow = true;
            let _ = self.ask.send(self.text.clone());
        }
        key(&p, pos2(head.right() - 18.0, head.center().y), "Esc", &pal);
        if foot_h == 0.0 {
            return;
        }

        let foot = Rect::from_min_max(pos2(r.left(), r.bottom() - FOOT_H), r.max);
        // Soft lines that end before the edge.
        let line = |y: f32| p.hline(r.shrink(18.0).x_range(), y, ui_line(&pal));
        line(head.bottom());
        let seen = Rect::from_min_max(
            pos2(r.left(), head.bottom() + 1.0),
            pos2(r.right(), foot.top()),
        );
        if seen.is_positive() {
            let mut body_ui = ui.new_child(egui::UiBuilder::new().max_rect(seen));
            body_ui.set_clip_rect(seen.intersect(inside));
            if n > 0 {
                let top = head.bottom() + 6.0;
                if label > 0.0 {
                    body_ui.painter().text(
                        pos2(r.left() + 22.0, top + LABEL_H / 2.0),
                        egui::Align2::LEFT_CENTER,
                        "Opened lately",
                        theme::semibold(12.0),
                        pal.text2,
                    );
                }
                let area = Rect::from_min_size(
                    pos2(r.left() + 4.0, top + label),
                    vec2(r.width() - 8.0, n.min(ROWS) as f32 * ROW_H),
                );
                self.rows(&mut body_ui, area);
            } else if typed {
                let msg = if self.answer.done && self.answer.text == self.text {
                    "Nothing found"
                } else {
                    "Searching…"
                };
                body_ui.painter().text(
                    pos2(r.center().x, head.bottom() + 42.0),
                    egui::Align2::CENTER_CENTER,
                    msg,
                    egui::FontId::proportional(14.0),
                    pal.text2,
                );
            }
        }
        if foot.top() < head.bottom() {
            return; // still opening
        }
        line(foot.top());
        let (left, color) = match &self.error {
            Some(e) => (format!("Couldn't open it: {e}"), pal.danger),
            None => (
                format!(
                    "{} files and folders{}",
                    crate::util::fmt_count(self.answer.names),
                    if self.answer.done {
                        ""
                    } else {
                        ", still reading…"
                    }
                ),
                pal.text2,
            ),
        };
        let small = egui::FontId::proportional(12.0);
        let inner = foot.shrink2(vec2(20.0, 0.0));
        view::paint_text(&p, inner, &left, small.clone(), color, false);
        if self.error.is_none() && n > 0 {
            let y = foot.center().y;
            let hint = p.text(
                pos2(inner.right(), y),
                egui::Align2::RIGHT_CENTER,
                "show in Swift",
                small,
                pal.text2,
            );
            let x = key(&p, pos2(hint.left() - 8.0, y), "Enter", &pal);
            key(&p, pos2(x - 4.0, y), "Ctrl", &pal);
        }
    }
}

#[test]
fn springs_settle() {
    let mut s = Spring::at(66.0);
    let mut frames = 0;
    while s.step(400.0, 420.0, 34.0, 1.0 / 60.0) {
        frames += 1;
        assert!(frames < 90 && s.x < 420.0, "{} {}", frames, s.x);
    }
    assert_eq!(s.x, 400.0);
    // A long pause between two frames must not throw it off.
    s.step(66.0, 420.0, 34.0, 5.0);
    assert!((66.0..=400.0).contains(&s.x));
}
