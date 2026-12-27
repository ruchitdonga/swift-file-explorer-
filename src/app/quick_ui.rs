//! The quick search window: a box to type in and the answers under it.
//! It closes when something opens, on Esc and when another window is
//! clicked.

use super::icons::{self, Glyph};
use super::{design, theme, view};
use crate::jobs::Cancel;
use crate::quick::{self, Found, Names, Target};
use crossbeam_channel::{Receiver, Sender, unbounded};
use eframe::egui::{self, Key, Modifiers, Rect, Sense, Ui, pos2, vec2};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, RwLock};
use std::time::{Duration, Instant};

const SIZE: [f32; 2] = [660.0, 486.0];
const BOX_H: f32 = 60.0;
const FOOT_H: f32 = 30.0;
const ROW_H: f32 = 46.0;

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
    #[cfg_attr(not(windows), allow(dead_code))]
    rounded: bool,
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
            rounded: false,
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
        match quick::open(&f.target, reveal) {
            Ok(()) => {
                quick::remember(&f.target.id());
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
            Err(e) => self.error = Some(e),
        }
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

    fn rows(&mut self, ui: &mut Ui, area: Rect) {
        let pal = theme::pal(ui);
        let ctx = ui.ctx().clone();
        let found = std::mem::take(&mut self.answer.found);
        let mut clicked = None;
        let moved = ui.input(|i| i.pointer.delta() != egui::Vec2::ZERO);
        let mut list = ui.new_child(egui::UiBuilder::new().max_rect(area));
        list.spacing_mut().item_spacing.y = 0.0;
        let mut sa = egui::ScrollArea::vertical().auto_shrink([false, false]);
        if std::mem::take(&mut self.follow) {
            let top = self.sel as f32 * ROW_H;
            let y = self.y.clamp(top + ROW_H - area.height().max(ROW_H), top);
            sa = sa.vertical_scroll_offset(y.max(0.0));
        }
        let out = sa.show_rows(&mut list, ROW_H, found.len(), |ui, range| {
            for (i, f) in found.iter().enumerate().take(range.end).skip(range.start) {
                let (r, resp) =
                    ui.allocate_exact_size(vec2(ui.available_width(), ROW_H), Sense::click());
                if resp.hovered() && moved {
                    self.sel = i;
                }
                if resp.clicked() {
                    clicked = Some(i);
                }
                let on = i == self.sel;
                let p = ui.painter().clone();
                let row = r.shrink2(vec2(8.0, 1.0));
                if on {
                    p.rect_filled(row, theme::radius(), pal.selected);
                }
                let ic = Rect::from_center_size(
                    pos2(row.left() + 26.0, row.center().y),
                    vec2(28.0, 28.0),
                );
                self.icon(&p, ic, f, pal.text2);
                let left = row.left() + 54.0;
                let is_file = matches!(f.target, Target::File(..));
                let hint = if on { 110.0 } else { 12.0 };
                let right = row.right() - hint;
                let (top, bottom) = (row.top() + 4.0, row.bottom() - 4.0);
                let mid = row.center().y + 1.0;
                view::paint_text(
                    &p,
                    Rect::from_min_max(pos2(left, top), pos2(right, mid)),
                    &f.name,
                    theme::semibold(14.0),
                    pal.text,
                    false,
                );
                view::paint_text(
                    &p,
                    Rect::from_min_max(pos2(left, mid), pos2(right, bottom)),
                    &f.detail,
                    egui::FontId::proportional(12.0),
                    pal.text2,
                    false,
                );
                if on {
                    view::paint_text(
                        &p,
                        Rect::from_min_max(
                            pos2(row.right() - 100.0, row.top()),
                            pos2(row.right() - 12.0, row.bottom()),
                        ),
                        if is_file {
                            "Enter opens"
                        } else {
                            "Enter starts"
                        },
                        egui::FontId::proportional(12.0),
                        pal.text2,
                        true,
                    );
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

impl eframe::App for Quick {
    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.pump(&ctx);
        #[cfg(windows)]
        if !self.rounded {
            let h = crate::platform::windows::shell::main_window();
            if h != 0 {
                crate::platform::windows::titlebar::round_corners(h);
                self.rounded = true;
            }
        }
        // Clicked somewhere else: done.
        let focused = ctx.input(|i| i.viewport().focused.unwrap_or(i.focused));
        if focused {
            self.had_focus = true;
        } else if self.had_focus && self.opened.elapsed() > Duration::from_millis(600) {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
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
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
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
            self.open(self.sel, reveal, &ctx);
        }

        let pal = theme::pal(ui);
        let full = ctx.content_rect();
        let p = ui.painter().clone();
        p.rect_filled(full, 0.0, pal.content);
        let _ = design::now();
        let head = Rect::from_min_size(full.min, vec2(full.width(), BOX_H));
        icons::glyph(
            &p,
            Rect::from_center_size(pos2(head.left() + 30.0, head.center().y), vec2(20.0, 20.0)),
            Glyph::Search,
            pal.text2,
        );
        let field = Rect::from_min_max(
            pos2(head.left() + 52.0, head.center().y - 12.0),
            pos2(head.right() - 16.0, head.bottom() - 12.0),
        );
        let mut top = ui.new_child(egui::UiBuilder::new().max_rect(field));
        let te = top.add(
            egui::TextEdit::singleline(&mut self.text)
                .hint_text("Search apps, files and settings")
                .font(egui::FontId::proportional(19.0))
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
        p.hline(full.x_range(), head.bottom(), (1.0, pal.divider));
        let foot = Rect::from_min_max(pos2(full.left(), full.bottom() - FOOT_H), full.max);
        let area = Rect::from_min_max(
            pos2(full.left(), head.bottom() + 6.0),
            pos2(full.right(), foot.top() - 4.0),
        );
        if n > 0 {
            self.rows(ui, area);
        } else {
            let msg = if self.text.trim().is_empty() {
                "Type the name of an app, a file or a setting"
            } else if self.answer.done && self.answer.text == self.text {
                "Nothing found"
            } else {
                "Searching…"
            };
            p.text(
                area.center(),
                egui::Align2::CENTER_CENTER,
                msg,
                egui::FontId::proportional(14.0),
                pal.text2,
            );
        }
        p.hline(full.x_range(), foot.top(), (1.0, pal.divider));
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
        let inner = foot.shrink2(vec2(16.0, 0.0));
        view::paint_text(&p, inner, &left, small.clone(), color, false);
        if self.error.is_none() {
            view::paint_text(
                &p,
                inner,
                "Ctrl+Enter shows it in Swift   ·   Esc closes",
                small,
                pal.text2,
                true,
            );
        }
    }
}
