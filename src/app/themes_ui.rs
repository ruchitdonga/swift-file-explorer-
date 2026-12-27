//! Settings › Appearance: the theme gallery and the user's own themes.

use super::design::{self, DESIGNS};
use super::pane::Location;
use super::settings_ui::card;
use super::themes::{self, BUILTIN, Look, OWN, Own};
use super::{App, Msg, ToastKind, theme};
use crate::settings::{Settings, Theme};
use eframe::egui::{
    self, Align2, CornerRadius, Rect, RichText, Sense, Stroke, StrokeKind, Ui, pos2, vec2,
};
use std::path::PathBuf;
use std::time::{Duration, Instant};

#[derive(Default)]
pub struct ThemesUi {
    own: Vec<Own>,
    read_at: Option<Instant>,
    reading: bool,
    /// A window for choosing a theme file is open.
    picking: bool,
}

/// Use theme `id`: its own accent, and the only mode it has.
pub fn choose(s: &mut Settings, id: String, look: &Look, dark_now: bool) {
    s.colors = id;
    s.accent = None;
    match look.only() {
        Some(true) if !dark_now => s.theme = Theme::Dark,
        Some(false) if dark_now => s.theme = Theme::Light,
        _ => {}
    }
}

/// The designs as little windows, in the colours in use. True if another
/// one was chosen.
pub fn designs(ui: &mut Ui, s: &mut Settings) -> bool {
    let pal = theme::pal(ui);
    ui.add_space(2.0);
    ui.label("Design");
    let gap = 12.0;
    let w = ui.available_width();
    let n = ((w + gap) / (165.0 + gap)).floor().max(1.0) as usize;
    let size = vec2(((w + gap) / n as f32 - gap).floor(), 142.0);
    let now = design::now().id;
    let mut changed = false;
    for line in DESIGNS.chunks(n) {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = gap;
            for d in line {
                let on = d.id == now;
                let (r, resp) = ui.allocate_exact_size(size, Sense::click());
                resp.widget_info(|| {
                    egui::WidgetInfo::selected(egui::Role::RadioButton, true, on, d.name)
                });
                if ui.is_rect_visible(r) {
                    let p = ui.painter().with_clip_rect(ui.clip_rect().intersect(r));
                    let pic = r.with_max_y(r.bottom() - 24.0);
                    design::preview(&p, pic, d, &pal);
                    outline(&p, pic, on, resp.hovered(), &pal);
                    let foot = Rect::from_min_max(pos2(r.left() + 2.0, pic.bottom()), r.max);
                    let (font, c) = if on {
                        (theme::semibold(13.0), pal.text)
                    } else {
                        (egui::FontId::proportional(13.0), pal.text2)
                    };
                    super::view::paint_text(&p, foot, d.name, font, c, false);
                }
                if resp.on_hover_text(d.about).clicked() && !on {
                    s.design = d.id.to_string();
                    changed = true;
                }
            }
        });
        ui.add_space(4.0);
    }
    changed
}

/// The line around a card's picture.
fn outline(p: &egui::Painter, pic: Rect, on: bool, hovered: bool, pal: &theme::Pal) {
    let line = if on {
        Stroke::new(2.0, pal.accent)
    } else if hovered {
        Stroke::new(1.0, pal.text3)
    } else {
        Stroke::new(1.0, pal.card_stroke)
    };
    p.rect_stroke(pic, CornerRadius::same(8), line, StrokeKind::Inside);
}

/// The built-in themes as little windows. True if another one was chosen.
pub fn gallery(ui: &mut Ui, s: &mut Settings) -> bool {
    ui.add_space(2.0);
    ui.label("Colours");
    let items = BUILTIN
        .iter()
        .map(|b| (b.id.to_string(), b.name, Ok(b.look())))
        .collect();
    cards(ui, s, items)
}

fn cards(ui: &mut Ui, s: &mut Settings, items: Vec<(String, &str, Result<Look, String>)>) -> bool {
    let dark = theme::pal(ui).dark;
    let gap = 10.0;
    let w = ui.available_width();
    let n = ((w + gap) / (140.0 + gap)).floor().max(1.0) as usize;
    let size = vec2(((w + gap) / n as f32 - gap).floor(), 104.0);
    let mut chosen = None;
    for line in items.chunks(n) {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = gap;
            for (id, name, look) in line {
                if theme_card(ui, size, name, look, s.colors == *id, dark)
                    && let Ok(l) = look
                {
                    chosen = Some((id.clone(), *l));
                }
            }
        });
    }
    let Some((id, look)) = chosen.filter(|(id, _)| s.colors != *id) else {
        return false;
    };
    choose(s, id, &look, dark);
    true
}

/// A small picture of Swift in the theme, with its name. True on a click.
fn theme_card(
    ui: &mut Ui,
    size: egui::Vec2,
    name: &str,
    look: &Result<Look, String>,
    on: bool,
    dark: bool,
) -> bool {
    let pal = theme::pal(ui);
    let (r, resp) = ui.allocate_exact_size(size, Sense::click());
    resp.widget_info(|| {
        egui::WidgetInfo::selected(egui::Role::RadioButton, look.is_ok(), on, name)
    });
    if !ui.is_rect_visible(r) {
        return resp.clicked();
    }
    let p = ui.painter().with_clip_rect(ui.clip_rect().intersect(r));
    let pic = Rect::from_min_max(r.min, pos2(r.right(), r.bottom() - 22.0));
    let round = |n| CornerRadius::same(n);
    let only = look.as_ref().ok().and_then(Look::only);
    match look {
        Ok(l) => {
            let t = l.pal(only.unwrap_or(dark));
            p.rect_filled(pic, round(8), t.gap);
            // The open tab, with its accent line.
            let tab = Rect::from_min_size(pic.min + vec2(7.0, 5.0), vec2(34.0, 9.0));
            p.rect_filled(tab, round(3), t.button);
            let line = Rect::from_min_max(pos2(tab.left() + 3.0, tab.bottom() - 1.5), tab.max);
            p.rect_filled(line.with_max_x(tab.right() - 3.0), round(1), t.accent);
            let body = Rect::from_min_max(pic.min + vec2(6.0, 18.0), pic.max - vec2(6.0, 6.0));
            let edge = body.left() + body.width() * 0.3;
            let side = body.with_max_x(edge);
            let list = body.with_min_x(edge + 4.0);
            for (area, fill) in [(side, t.chrome), (list, t.content)] {
                let line = Stroke::new(1.0, t.card_stroke);
                p.rect(area, round(4), fill, line, StrokeKind::Inside);
            }
            let bar = |x: f32, y: f32, w: f32, c| {
                p.rect_filled(Rect::from_min_size(pos2(x, y), vec2(w, 3.5)), round(2), c);
            };
            for (i, w) in [0.62, 0.5, 0.56].into_iter().enumerate() {
                let y = side.top() + 8.0 + i as f32 * 11.0;
                bar(side.left() + 6.0, y, side.width() * w, t.text3);
            }
            for (i, w) in [0.45, 0.6, 0.38, 0.5].into_iter().enumerate() {
                let y = list.top() + 6.5 + i as f32 * 11.0;
                if i == 1 {
                    let row = Rect::from_min_max(
                        pos2(list.left() + 3.0, y - 4.0),
                        pos2(list.right() - 3.0, y + 7.0),
                    );
                    p.rect_filled(row, round(2), t.selected);
                    p.rect_filled(row.with_max_x(row.left() + 2.0), round(1), t.accent);
                }
                let c = if i == 1 { t.text } else { t.text2 };
                bar(list.left() + 9.0, y, list.width() * w, c);
                bar(list.right() - 18.0, y, 11.0, t.text3);
            }
        }
        Err(_) => {
            p.rect_filled(pic, round(8), pal.field);
            let f = egui::FontId::proportional(12.0);
            p.text(
                pic.center(),
                Align2::CENTER_CENTER,
                "Can't be read",
                f,
                pal.text3,
            );
        }
    }
    outline(&p, pic, on, resp.hovered() && look.is_ok(), &pal);
    let foot = Rect::from_min_max(pos2(r.left() + 2.0, pic.bottom()), r.max);
    let (font, c) = if on {
        (theme::semibold(12.5), pal.text)
    } else {
        (egui::FontId::proportional(12.5), pal.text2)
    };
    let mut end = foot.right();
    if let Some(d) = only {
        let t = if d { "Dark" } else { "Light" };
        let f = egui::FontId::proportional(11.0);
        end = p
            .text(foot.right_center(), Align2::RIGHT_CENTER, t, f, pal.text3)
            .left()
            - 6.0;
    }
    super::view::paint_text(&p, foot.with_max_x(end), name, font, c, false);
    let resp = match (look, only) {
        (Err(e), _) => resp.on_hover_text(format!("{name}: {e}")),
        (_, Some(true)) => resp.on_hover_text("Only has a dark mode"),
        (_, Some(false)) => resp.on_hover_text("Only has a light mode"),
        _ => resp,
    };
    resp.clicked()
}

impl App {
    /// Read the themes folder again while the page is open, so a file being
    /// edited shows its changes.
    pub(super) fn themes_refresh(&mut self) {
        let every = Duration::from_secs(2);
        self.ctx.request_repaint_after(every);
        let t = &mut self.themes;
        if t.reading || t.read_at.is_some_and(|a| a.elapsed() < every) {
            return;
        }
        let Some(dir) = themes::dir() else { return };
        let out = self.out.clone();
        t.reading = std::thread::Builder::new()
            .name("themes".into())
            .spawn(move || out.send(Msg::Themes(themes::list(&dir))))
            .is_ok();
    }

    pub(super) fn on_themes(&mut self, own: Vec<Own>) {
        let t = &mut self.themes;
        (t.reading, t.read_at) = (false, Some(Instant::now()));
        let mine = self.settings.colors.strip_prefix(OWN);
        let look = |l: &[Own]| {
            let o = l.iter().find(|o| Some(o.name.as_str()) == mine)?;
            o.look.clone().ok()
        };
        // While a file is half edited, the last good colours stay.
        let new = look(&own);
        let changed = new.is_some() && new != look(&t.own);
        t.own = own;
        if changed {
            super::apply_style(&self.ctx, &self.settings);
        }
    }

    /// The user's own themes. True if one was chosen.
    pub(super) fn own_themes_ui(&mut self, ui: &mut Ui) -> bool {
        let mut dirty = false;
        let (mut add, mut make, mut open) = (false, false, false);
        card(ui, Some("Your themes"), |ui| {
            let pal = theme::pal(ui);
            let items: Vec<_> = self
                .themes
                .own
                .iter()
                .map(|o| (format!("{OWN}{}", o.name), o.name.as_str(), o.look.clone()))
                .collect();
            let text = "Add a theme.toml file, or make a copy of the current colours and \
                        change it. Themes for RustyFiles work too.";
            ui.label(RichText::new(text).small().color(pal.text3));
            ui.add_space(4.0);
            if !items.is_empty() {
                dirty = cards(ui, &mut self.settings, items);
            }
            ui.horizontal_wrapped(|ui| {
                let b = egui::Button::new("Add theme file…");
                add = ui.add_enabled(!self.themes.picking, b).clicked();
                make = ui.button("Make my own").clicked();
                open = ui.button("Open themes folder").clicked();
            });
        });
        if add {
            self.themes.picking = self.pick_files("Themes", ".toml", Msg::ThemeFiles);
        }
        if make && let Some(dir) = themes::dir() {
            match themes::make_own(&dir, &themes::look(&self.settings.colors)) {
                Ok((name, file)) => {
                    // The same colours, so only the name changes.
                    self.settings.colors = format!("{OWN}{name}");
                    self.themes.read_at = None;
                    dirty = true;
                    self.edit_theme(file);
                }
                Err(e) => self.toast(ToastKind::Error, format!("Could not make a theme: {e}")),
            }
        }
        if open && let Some(dir) = themes::dir() {
            match std::fs::create_dir_all(&dir) {
                Ok(()) => {
                    self.settings_ui.open = false;
                    self.open_tab(Location::Folder(dir), true);
                }
                Err(e) => self.toast(ToastKind::Error, format!("Could not open it: {e}")),
            }
        }
        dirty
    }

    fn edit_theme(&mut self, file: PathBuf) {
        // Few PCs have a program set for .toml files.
        #[cfg(windows)]
        if std::process::Command::new("notepad.exe")
            .arg(&file)
            .spawn()
            .is_ok()
        {
            return;
        }
        self.open_file(file);
    }

    /// Theme files that were chosen (none: cancelled).
    pub(super) fn add_theme_files(&mut self, files: &[PathBuf]) {
        self.themes.picking = false;
        let Some(dir) = themes::dir() else { return };
        for f in files.iter().take(50) {
            match themes::add(&dir, f) {
                Ok(name) => {
                    let id = format!("{OWN}{name}");
                    let dark = theme::pal_ctx(&self.ctx).dark;
                    let look = themes::look(&id);
                    choose(&mut self.settings, id, &look, dark);
                    self.settings_dirty = true;
                    self.themes.read_at = None;
                }
                Err(e) => {
                    let n = f.file_name().unwrap_or_default().to_string_lossy();
                    self.toast(ToastKind::Error, format!("{n} could not be added: {e}"));
                }
            }
        }
        super::apply_style(&self.ctx, &self.settings);
    }
}
