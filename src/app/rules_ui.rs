//! Folder rules: the window to set them up and look at what they would do,
//! and the part that runs the ones switched to "by itself".

use super::ops_ui::{After, JMode};
use super::settings_ui::{card, switch};
use super::{App, Msg, ToastKind, theme};
use crate::fs::ops::OsTrash;
use crate::fs::paths::same_path;
use crate::fs::rules::{self, Act, Rule, Step, What};
use crate::fs::search::KindFilter;
use eframe::egui::{self, RichText, Ui};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// New files wait this long, unchanged, before a rule takes them.
const SETTLE: Duration = Duration::from_secs(5);
/// "Older than 30 days" comes true without any change in the folder.
const LOOK_AGAIN: Duration = Duration::from_secs(3600);

type Plan = Result<Vec<Step>, String>;

#[derive(Default)]
pub struct RulesUi {
    pub open: bool,
    /// What would happen (None = not looked yet).
    preview: Option<Plan>,
    looking: bool,
    /// Grows with every change, so an old preview is never shown.
    version: u64,
    auto: Auto,
}

/// Rules that run by themselves.
#[derive(Default)]
struct Auto {
    /// Folders that have them.
    folders: Vec<PathBuf>,
    due: Option<Instant>,
    looking: bool,
    /// Size and date of files seen, and since when they have been so.
    seen: HashMap<PathBuf, (u64, i64, Instant)>,
    /// Handled once: put there by a rule, or put back with Undo.
    done: HashMap<PathBuf, (u64, i64)>,
    failed: bool,
}

fn runs_alone(r: &Rule) -> bool {
    // A pattern would change the name again at every look.
    r.auto && !r.off && r.act != Act::Rename && r.problem().is_none()
}

impl App {
    pub(super) fn open_rules(&mut self) {
        self.rules.open = true;
        self.rules.preview = None;
    }

    /// Folders to watch for rules that run by themselves.
    pub(super) fn rule_folders(&self) -> &[PathBuf] {
        &self.rules.auto.folders
    }

    /// Files a rule must not touch now.
    fn busy_files(&self) -> HashSet<PathBuf> {
        let m = self.dl.mgr.as_ref();
        m.map(|m| m.busy_files().into_iter().collect())
            .unwrap_or_default()
    }

    /// Look at the folders on a worker and send what the rules would do.
    fn plan_rules(&self, rules: Vec<Rule>, version: Option<u64>) -> bool {
        let mut folders: Vec<(PathBuf, bool)> = Vec::new();
        for r in &rules {
            if !folders.iter().any(|(f, _)| *f == r.folder) {
                let loc = super::pane::Location::Folder(r.folder.clone());
                folders.push((r.folder.clone(), self.is_cloud_location(&loc)));
            }
        }
        let skip = self.busy_files();
        let out = self.out.clone();
        let fail = out.clone();
        std::thread::Builder::new()
            .name("rules".into())
            .spawn(move || {
                let look = || {
                    let mut all = Vec::new();
                    for (f, cloud) in &folders {
                        all.extend(rules::plan(f, &rules, &skip, *cloud)?);
                    }
                    Ok(all)
                };
                let plan = crate::jobs::guard(look, move || {
                    fail.send(Msg::Rules(version, Err("Something went wrong".into())));
                });
                out.send(Msg::Rules(version, plan));
            })
            .is_ok()
    }

    /// `version`: of the window's rules; `None` for the ones by themselves.
    pub(super) fn on_rules(&mut self, version: Option<u64>, plan: Plan) {
        match version {
            Some(v) => {
                if v == self.rules.version {
                    self.rules.looking = false;
                    self.rules.preview = Some(plan);
                }
            }
            None => {
                self.rules.auto.looking = false;
                // Set up differently since then?
                if !self.rules.open {
                    self.auto_rules(plan);
                }
            }
        }
    }

    fn auto_rules(&mut self, plan: Plan) {
        let a = &mut self.rules.auto;
        let now = Instant::now();
        let steps = match plan {
            Ok(s) => {
                a.failed = false;
                s
            }
            Err(e) => {
                // Say it once; a drive that isn't there stays quiet.
                if !std::mem::replace(&mut a.failed, true) {
                    self.toast(ToastKind::Error, format!("Folder rules: {e}"));
                }
                self.rules.auto.due = Some(now + LOOK_AGAIN);
                return;
            }
        };
        let mut ready = Vec::new();
        let mut seen = HashMap::new();
        for s in steps {
            let id = (s.size, s.mtime);
            if a.done.get(&s.from) == Some(&id) {
                continue;
            }
            let since = match a.seen.get(&s.from) {
                Some((size, t, since)) if (*size, *t) == id => *since,
                _ => now,
            };
            if now.duration_since(since) >= SETTLE {
                ready.push(s);
            } else {
                seen.insert(s.from.clone(), (id.0, id.1, since));
            }
        }
        // Still coming, or just seen: look again when they may have settled.
        a.due = Some(
            now + if seen.is_empty() {
                LOOK_AGAIN
            } else {
                SETTLE + Duration::from_millis(200)
            },
        );
        a.seen = seen;
        for s in &ready {
            a.done.insert(s.from.clone(), (s.size, s.mtime));
            if let What::Move(dir, name) = &s.what {
                a.done.insert(dir.join(name), (s.size, s.mtime));
            }
        }
        if !ready.is_empty() {
            let n = crate::util::count_of(ready.len(), "file");
            self.toast(
                ToastKind::Info,
                format!("Folder rules: {n} sorted. Ctrl+Z undoes it."),
            );
            self.run_rules(ready);
        }
    }

    fn run_rules(&mut self, steps: Vec<Step>) {
        let (bin, rest): (Vec<Step>, Vec<Step>) =
            steps.into_iter().partition(|s| s.what == What::Bin);
        if !bin.is_empty() {
            self.spawn_op(
                "Folder rules: Recycle Bin".into(),
                JMode::Record,
                After::Nothing,
                move |_, _, _| rules::bin(&bin, &OsTrash),
            );
        }
        if !rest.is_empty() {
            self.spawn_op(
                "Folder rules".into(),
                JMode::Record,
                After::Nothing,
                move |p, c, _| rules::run(&rest, p, c, &OsTrash),
            );
        }
    }

    /// Something changed in these folders.
    pub(super) fn rules_changed(&mut self, dirs: &[PathBuf]) {
        let a = &mut self.rules.auto;
        if a.folders
            .iter()
            .any(|f| dirs.iter().any(|d| same_path(d, f)))
        {
            let soon = Instant::now() + Duration::from_secs(1);
            a.due = Some(a.due.map_or(soon, |d| d.min(soon)));
        }
    }

    pub(super) fn rules_tick(&mut self) {
        // While they are being changed, a half typed folder must not count.
        if self.rules.open || self.opts.pick.is_some() {
            self.rules.auto.folders.clear();
            return;
        }
        if !self.settings.rules.iter().any(runs_alone) {
            self.rules.auto = Auto::default();
            return;
        }
        let mine: Vec<Rule> = self
            .settings
            .rules
            .iter()
            .filter(|r| runs_alone(r))
            .cloned()
            .collect();
        let mut folders: Vec<PathBuf> = Vec::new();
        for r in &mine {
            if !folders.contains(&r.folder) {
                folders.push(r.folder.clone());
            }
        }
        let a = &mut self.rules.auto;
        let now = Instant::now();
        if a.folders != folders {
            a.folders = folders;
            a.due = Some(now + Duration::from_secs(1));
        }
        let Some(due) = a.due else { return };
        if a.looking {
            return;
        }
        if now < due {
            self.ctx.request_repaint_after(due - now);
            return;
        }
        a.due = None;
        a.looking = true;
        if !self.plan_rules(mine, None) {
            self.rules.auto.looking = false;
        }
    }

    pub(super) fn rules_window(&mut self, ctx: &egui::Context) {
        if !self.rules.open {
            return;
        }
        let here = self
            .pane()
            .path()
            .map(Path::to_path_buf)
            .or_else(|| crate::platform::downloads_folder().map(Path::to_path_buf))
            .unwrap_or_default();
        let screen = ctx.content_rect();
        let mut open = true;
        let mut changed = false;
        let (mut look, mut go) = (false, false);
        let mut remove = None;
        egui::Window::new("Folder rules")
            .id(egui::Id::unique("rules"))
            .open(&mut open)
            .collapsible(false)
            .resizable(true)
            .default_size([
                (screen.width() - 60.0).clamp(420.0, 680.0),
                (screen.height() - 120.0).clamp(240.0, 560.0),
            ])
            .pivot(egui::Align2::CENTER_CENTER)
            .default_pos(screen.center())
            .show(ctx, |ui| {
                let pal = theme::pal(ui);
                ui.label(
                    RichText::new(
                        "Sort files into folders, rename them or clear out old ones. Nothing \
                         is replaced or deleted for good, and Ctrl+Z undoes it.",
                    )
                    .color(pal.text2),
                );
                ui.add_space(8.0);
                let h = (ui.available_height() - 48.0).max(120.0);
                egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .max_height(h)
                    .show(ui, |ui| match &self.rules.preview {
                        Some(p) => preview(ui, p),
                        None => {
                            for (i, r) in self.settings.rules.iter_mut().enumerate() {
                                card(ui, None, |ui| {
                                    ui.push_id(("rule", i), |ui| {
                                        changed |= edit(ui, r, &here, &mut || remove = Some(i));
                                    });
                                });
                                ui.add_space(8.0);
                            }
                            if ui.button("Add a rule").clicked() {
                                self.settings.rules.push(Rule {
                                    folder: here.clone(),
                                    ..Default::default()
                                });
                                changed = true;
                            }
                        }
                    });
                ui.add_space(8.0);
                ui.horizontal(|ui| match &self.rules.preview {
                    Some(p) => {
                        let n = p.as_ref().map_or(0, Vec::len);
                        let text = format!("Do it for {}", crate::util::count_of(n, "file"));
                        go = ui.add_enabled(n > 0, egui::Button::new(text)).clicked();
                        if ui.button("Back").clicked() {
                            self.rules.preview = None;
                        }
                    }
                    None => {
                        let any = self
                            .settings
                            .rules
                            .iter()
                            .any(|r| !r.off && r.problem().is_none());
                        look = ui
                            .add_enabled(
                                any && !self.rules.looking,
                                egui::Button::new("See what they would do"),
                            )
                            .clicked();
                        if self.rules.looking {
                            ui.spinner();
                        }
                    }
                });
            });
        if let Some(i) = remove {
            self.settings.rules.remove(i);
            changed = true;
        }
        if changed {
            self.settings_dirty = true;
            self.rules.version += 1;
            self.rules.looking = false;
        }
        if look {
            self.rules.looking =
                self.plan_rules(self.settings.rules.clone(), Some(self.rules.version));
        }
        if go && let Some(Ok(steps)) = self.rules.preview.take() {
            // Undo must not make a rule take them again.
            for s in &steps {
                let id = (s.size, s.mtime);
                self.rules.auto.done.insert(s.from.clone(), id);
            }
            self.run_rules(steps);
            open = false;
        }
        if !open {
            self.rules.open = false;
        }
    }
}

/// "20 MB" typed into a number field.
fn number(s: &str) -> Option<f64> {
    let end = s.find(|c: char| !c.is_ascii_digit()).unwrap_or(s.len());
    s[..end].parse().ok().or(Some(0.0))
}

fn field<'a>(s: &'a mut String, hint: &str, w: f32) -> egui::TextEdit<'a> {
    egui::TextEdit::singleline(s)
        .hint_text(hint.to_string())
        .desired_width(w)
}

/// One rule. True when it was changed.
fn edit(ui: &mut Ui, r: &mut Rule, here: &Path, remove: &mut dyn FnMut()) -> bool {
    let pal = theme::pal(ui);
    let before = r.clone();
    let mut folder = r.folder.display().to_string();
    ui.horizontal(|ui| {
        let mut on = !r.off;
        switch(ui, &mut on).on_hover_text("Use this rule");
        r.off = !on;
        ui.label("In");
        let w = (ui.available_width() - 170.0).max(120.0);
        if ui.add(field(&mut folder, "Folder", w)).changed() {
            r.folder = PathBuf::from(folder.trim().trim_matches('"'));
        }
        if !same_path(&r.folder, here) && ui.button("Open folder").clicked() {
            r.folder = here.to_path_buf();
        }
        if ui.button("Remove").clicked() {
            remove();
        }
    });
    ui.horizontal_wrapped(|ui| {
        egui::ComboBox::from_id_salt("kind")
            .selected_text(r.kind.label())
            .width(110.0)
            .show_ui(ui, |ui| {
                for k in KindFilter::ALL {
                    if k != KindFilter::Folder {
                        ui.selectable_value(&mut r.kind, k, k.label());
                    }
                }
            });
        ui.label("ending in");
        ui.add(field(&mut r.exts, "pdf, docx", 90.0));
        ui.label("with");
        ui.add(field(&mut r.name, "words in the name", 160.0));
    });
    ui.horizontal_wrapped(|ui| {
        ui.label("larger than");
        ui.add(
            egui::DragValue::new(&mut r.min_mb)
                .range(0..=1_000_000)
                .custom_formatter(|n, _| {
                    if n == 0.0 {
                        "any size".into()
                    } else {
                        format!("{n} MB")
                    }
                })
                .custom_parser(number),
        );
        ui.label("not changed for");
        ui.add(
            egui::DragValue::new(&mut r.days)
                .range(0..=36_500)
                .custom_formatter(|n, _| {
                    if n == 0.0 {
                        "any time".into()
                    } else {
                        format!("{n} days")
                    }
                })
                .custom_parser(number),
        );
    });
    ui.horizontal(|ui| {
        let name = |a| match a {
            Act::Move => "Move to",
            Act::Rename => "Rename to",
            Act::Bin => "Recycle Bin",
        };
        let old = r.act;
        egui::ComboBox::from_id_salt("act")
            .selected_text(name(r.act))
            .width(110.0)
            .show_ui(ui, |ui| {
                for a in [Act::Move, Act::Rename, Act::Bin] {
                    ui.selectable_value(&mut r.act, a, name(a));
                }
            });
        if old != r.act {
            r.to.clear();
        }
        let w = (ui.available_width() - 130.0).max(120.0);
        match r.act {
            Act::Move => {
                ui.add(field(&mut r.to, "Folder, or a name for one in here", w))
                    .on_hover_text(
                        "A whole path, or a name for a folder inside this one.\n\
                         {type} {ext} {year} {month} are filled in for each file, for \
                         example: Sorted/{year}/{type}",
                    );
                if !same_path(&r.folder, here) && ui.button("Open folder").clicked() {
                    r.to = here.display().to_string();
                }
            }
            Act::Rename => {
                ui.add(field(&mut r.to, "{date} {name}", w)).on_hover_text(
                    "{name} the old name, {n} or {n:3} a number, {date} the day it was \
                     changed. The ending stays.",
                );
            }
            Act::Bin => {}
        }
    });
    if r.act != Act::Rename {
        ui.horizontal(|ui| {
            switch(ui, &mut r.auto);
            ui.label("Do this by itself when files arrive (while Swift is open)");
        });
    }
    if let Some(p) = r.problem() {
        ui.label(RichText::new(p).color(pal.text2).small());
    }
    before != *r
}

fn preview(ui: &mut Ui, plan: &Plan) {
    let pal = theme::pal(ui);
    let steps = match plan {
        Err(e) => {
            ui.colored_label(pal.danger, e);
            return;
        }
        Ok(s) if s.is_empty() => {
            ui.label("Nothing to do: no file fits these rules now.");
            return;
        }
        Ok(s) => s,
    };
    let shown = 500;
    for s in steps.iter().take(shown) {
        let from = s
            .from
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let to = match &s.what {
            What::Bin => "Recycle Bin".to_string(),
            What::Rename(n) => n.clone(),
            What::Move(d, n) => {
                let to = if *n == from { d.clone() } else { d.join(n) };
                // A folder in here: its name is enough.
                let short = s.from.parent().and_then(|p| to.strip_prefix(p).ok());
                short.unwrap_or(&to).display().to_string()
            }
        };
        let (r, resp) =
            ui.allocate_exact_size(egui::vec2(ui.available_width(), 24.0), egui::Sense::hover());
        let p = ui.painter();
        let mid = r.left() + r.width() * 0.45;
        let font = egui::FontId::proportional(13.0);
        let part =
            |a, b| egui::Rect::from_min_max(egui::pos2(a, r.top()), egui::pos2(b, r.bottom()));
        let left = part(r.left() + 4.0, mid - 12.0);
        super::view::paint_text(p, left, &from, font.clone(), pal.text, false);
        super::icons::glyph(
            p,
            egui::Rect::from_center_size(egui::pos2(mid, r.center().y), egui::vec2(12.0, 12.0)),
            super::icons::Glyph::ChevronRight,
            pal.text3,
        );
        let right = part(mid + 12.0, r.right() - 4.0);
        super::view::paint_text(p, right, &to, font, pal.text2, false);
        resp.on_hover_text(format!("{}\n→ {to}", s.from.display()));
    }
    if steps.len() > shown {
        ui.label(format!("…and {} more", steps.len() - shown));
    }
}
