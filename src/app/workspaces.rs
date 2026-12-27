//! Workspaces: named sets of tabs ("Work", "Photos"). One is open at a
//! time and follows what you do in it: open, close or browse tabs, switch
//! to another one, come back, and they are as you left them. "Default" is
//! always there. Pinned tabs show in all of them.
//!
//! They live in `workspaces.toml` beside the settings. Several Swift windows
//! may be open, so a change re-reads the file and replaces only the
//! workspace this window shows.

use super::pane::Location;
use super::{App, Tab, ToastKind, design, theme};
use eframe::egui::{self, Rect, Sense, Ui, pos2, vec2};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

const DEFAULT: &str = "Default";
const LONGEST: usize = 40;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SpaceTab {
    /// Places, as written by `to_key`. Two for a dual pane.
    panes: Vec<String>,
    focus: usize,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Space {
    pub name: String,
    active: usize,
    pub tabs: Vec<SpaceTab>,
}

/// The file.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Book {
    /// The one to start with ("" = Default).
    current: String,
    default: Space,
    spaces: Vec<Space>,
}

#[derive(Default)]
pub struct Spaces {
    pub list: Vec<Space>,
    /// The open one's name ("" = Default).
    pub current: String,
    default: Space,
    /// This window goes on where the last one stopped; a window opened for
    /// one folder must not replace the Default tabs.
    main: bool,
    field: String,
    renaming: Option<(String, String)>,
    deleting: Option<String>,
}

fn same(a: &str, b: &str) -> bool {
    a.to_lowercase() == b.to_lowercase()
}

/// How a place is written down. Lists that take long to make (duplicates,
/// disk usage) come back as their folder.
fn to_key(l: &Location) -> Option<String> {
    let path = |p: &PathBuf| p.to_str().map(str::to_string);
    Some(match l {
        Location::Folder(p) | Location::DiskUsage(p) | Location::Duplicates(p, _) => path(p)?,
        Location::Home => "swift:home".into(),
        Location::ThisPc => "swift:thispc".into(),
        Location::Network => "swift:network".into(),
        Location::Memory => "swift:memory".into(),
        Location::Downloads => "swift:downloads".into(),
        Location::Gallery => "swift:gallery".into(),
        Location::RecycleBin => "swift:recyclebin".into(),
        Location::Tagged(t) => format!("swift:tag:{t}"),
        Location::Archive { file, inner } => format!("swift:archive:{}\n{inner}", path(file)?),
    })
}

fn from_key(k: &str) -> Location {
    let Some(name) = k.strip_prefix("swift:") else {
        return Location::Folder(PathBuf::from(k));
    };
    if let Some((file, inner)) = name
        .strip_prefix("archive:")
        .and_then(|a| a.split_once('\n'))
    {
        return Location::Archive {
            file: PathBuf::from(file),
            inner: inner.to_string(),
        };
    }
    if let Some(t) = name.strip_prefix("tag:").and_then(|t| t.parse().ok()) {
        return Location::Tagged(t);
    }
    match name {
        "thispc" => Location::ThisPc,
        "network" => Location::Network,
        "memory" => Location::Memory,
        "downloads" => Location::Downloads,
        "gallery" => Location::Gallery,
        "recyclebin" => Location::RecycleBin,
        _ => Location::Home,
    }
}

fn file() -> Option<PathBuf> {
    crate::settings::config_dir().map(|d| d.join("workspaces.toml"))
}

fn read(path: &std::path::Path) -> std::io::Result<Option<Book>> {
    let text = match std::fs::read_to_string(path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e),
    };
    match toml::from_str(&text) {
        Ok(b) => Ok(Some(b)),
        Err(_) => {
            // Damaged (edited by hand?): keep it aside and start again.
            std::fs::rename(path, path.with_extension("damaged.toml"))?;
            Ok(None)
        }
    }
}

/// Changes are numbered, so a late background save never undoes a newer one.
static NEXT: AtomicU64 = AtomicU64::new(1);
static DONE: Mutex<u64> = Mutex::new(0);

/// Change the file; returns how it is now.
fn change(number: u64, first: &[Space], edit: impl FnOnce(&mut Book)) -> std::io::Result<Book> {
    let mut done = DONE.lock().unwrap_or_else(|e| e.into_inner());
    let Some(path) = file() else {
        return Ok(Book::default());
    };
    let before = read(&path)?;
    let mut book = before.clone().unwrap_or_else(|| Book {
        spaces: first.to_vec(),
        ..Default::default()
    });
    if number < *done {
        return Ok(book);
    }
    *done = number;
    edit(&mut book);
    if before.as_ref() != Some(&book) {
        let text = toml::to_string(&book).map_err(std::io::Error::other)?;
        if let Some(d) = path.parent() {
            std::fs::create_dir_all(d)?;
        }
        let tmp = path.with_extension("toml.tmp");
        std::fs::write(&tmp, text)?;
        std::fs::rename(&tmp, &path)?;
    }
    Ok(book)
}

/// What this window has to write down.
pub struct Snapshot {
    number: u64,
    space: Space,
    main: bool,
    list: Vec<Space>,
}

impl Snapshot {
    fn put(&self, b: &mut Book) {
        if self.space.name.is_empty() {
            if self.main {
                b.default = self.space.clone();
            }
        } else if let Some(s) = b.spaces.iter_mut().find(|s| s.name == self.space.name) {
            *s = self.space.clone();
        }
        if self.main {
            b.current = self.space.name.clone();
        }
    }

    pub fn save(self) -> std::io::Result<()> {
        change(self.number, &self.list, |b| self.put(b)).map(|_| ())
    }
}

impl Spaces {
    /// At the start. `old`: workspaces kept in the settings (before 0.15).
    pub fn load(old: &[crate::settings::Workspace], main: bool) -> Self {
        let book = file()
            .and_then(|p| read(&p).ok().flatten())
            .unwrap_or_else(|| Book {
                spaces: old
                    .iter()
                    .map(|w| Space {
                        name: w.name.clone(),
                        active: w.active,
                        tabs: w
                            .tabs
                            .iter()
                            .filter_map(|p| to_key(&Location::Folder(p.clone())))
                            .map(|k| SpaceTab {
                                panes: vec![k],
                                focus: 0,
                            })
                            .collect(),
                    })
                    .collect(),
                ..Default::default()
            });
        let known = book.spaces.iter().any(|s| s.name == book.current);
        Spaces {
            current: if main && known {
                book.current
            } else {
                String::new()
            },
            list: book.spaces,
            default: if main { book.default } else { Space::default() },
            main,
            ..Default::default()
        }
    }

    /// The tabs to start with, if there are any.
    pub fn first(&self) -> Option<Space> {
        let s = self.get(&self.current)?;
        (self.main && !s.tabs.is_empty()).then(|| s.clone())
    }

    fn get(&self, name: &str) -> Option<&Space> {
        if name.is_empty() {
            return Some(&self.default);
        }
        self.list.iter().find(|s| s.name == name)
    }

    /// The name for the button, if it isn't Default.
    pub fn title(&self) -> Option<&str> {
        (!self.current.is_empty()).then_some(self.current.as_str())
    }
}

impl App {
    /// The open workspace as it is now.
    pub(super) fn space_snapshot(&mut self) -> Snapshot {
        let mut space = Space {
            name: self.ws.current.clone(),
            ..Default::default()
        };
        for (i, t) in self.tabs.iter().enumerate().filter(|(_, t)| !t.pinned) {
            let panes: Vec<String> = t.panes.iter().filter_map(|p| to_key(&p.loc)).collect();
            if panes.is_empty() {
                continue;
            }
            if i == self.active {
                space.active = space.tabs.len();
            }
            space.tabs.push(SpaceTab {
                focus: t.focus.min(panes.len() - 1),
                panes,
            });
        }
        if space.name.is_empty() {
            self.ws.default = space.clone();
        } else if let Some(s) = self.ws.list.iter_mut().find(|s| s.name == space.name) {
            *s = space.clone();
        }
        Snapshot {
            number: NEXT.fetch_add(1, Ordering::Relaxed),
            space,
            main: self.ws.main,
            list: self.ws.list.clone(),
        }
    }

    /// Write this window's workspace and `edit` the others. False (and a
    /// message) if that failed.
    fn spaces_change(&mut self, edit: impl FnOnce(&mut Book)) -> bool {
        let shot = self.space_snapshot();
        let done = change(shot.number, &shot.list, |b| {
            shot.put(b);
            edit(b);
        });
        match done {
            Ok(b) => {
                self.ws.list = b.spaces;
                true
            }
            Err(e) => {
                self.toast(
                    ToastKind::Error,
                    format!("Could not save the workspaces: {e}"),
                );
                false
            }
        }
    }

    /// Add a workspace's tabs after the pinned ones and show the right one.
    pub(super) fn add_space_tabs(&mut self, s: &Space) {
        let first = self.tabs.len();
        for t in &s.tabs {
            let mut places = t.panes.iter().map(|k| from_key(k));
            let Some(loc) = places.next() else { continue };
            self.open_tab(loc, false);
            for loc in places.take(1) {
                let p = self.new_pane(loc);
                if let Some(t) = self.tabs.last_mut() {
                    t.panes.push(p);
                }
            }
            if let Some(n) = self.tabs.last_mut() {
                n.focus = t.focus.min(n.panes.len() - 1);
            }
        }
        if self.tabs.len() == first {
            self.open_tab(Location::Home, false);
        }
        self.active = (first + s.active).min(self.tabs.len() - 1);
        self.pathbar.editing = false;
    }

    /// Put the workspace's tabs in place of the ones open now.
    fn show_space(&mut self, name: &str) {
        let Some(space) = self.ws.get(name).cloned() else {
            return;
        };
        let tabs: Vec<Tab> = std::mem::take(&mut self.tabs);
        for mut t in tabs {
            if t.pinned {
                self.tabs.push(t);
            } else {
                // Kept in the workspace, so not a "closed tab".
                t.panes.iter_mut().for_each(super::pane::Pane::release);
            }
        }
        self.ws.current = name.to_string();
        self.add_space_tabs(&space);
        self.settings_dirty = true;
    }

    /// Keep the open tabs in their workspace and go to `name` ("" = Default).
    pub(super) fn open_workspace(&mut self, name: &str) {
        if name == self.ws.current {
            return;
        }
        let main = self.ws.main;
        if !self.spaces_change(|b| {
            if main {
                b.current = name.to_string();
            }
        }) {
            return;
        }
        if self.ws.get(name).is_none() {
            self.toast(ToastKind::Info, format!("\"{name}\" was deleted"));
            return;
        }
        self.show_space(name);
    }

    /// Make a workspace and go there: with a copy of the open tabs, or empty.
    fn new_workspace(&mut self, name: &str, with_tabs: bool) -> bool {
        let name: String = name.trim().chars().take(LONGEST).collect();
        if name.is_empty() {
            return false;
        }
        if self.space_name_taken(&name, None) {
            return false;
        }
        let mut new = Space::default();
        if with_tabs {
            new = self.space_snapshot().space;
        }
        new.name = name.clone();
        let main = self.ws.main;
        if !self.spaces_change(|b| {
            b.spaces.push(new);
            if main {
                b.current = name.clone();
            }
        }) {
            return false;
        }
        if with_tabs {
            // The same tabs: nothing has to load again.
            self.ws.current = name;
        } else {
            self.show_space(&name);
        }
        true
    }

    fn space_name_taken(&mut self, name: &str, except: Option<&str>) -> bool {
        let taken = same(name, DEFAULT)
            || self
                .ws
                .list
                .iter()
                .any(|s| same(&s.name, name) && Some(s.name.as_str()) != except);
        if taken {
            self.toast(
                ToastKind::Info,
                format!("There already is a workspace called \"{name}\""),
            );
        }
        taken
    }

    fn rename_workspace(&mut self, old: &str, new: &str) {
        let new: String = new.trim().chars().take(LONGEST).collect();
        if new.is_empty() || new == old || self.space_name_taken(&new, Some(old)) {
            return;
        }
        let done = self.spaces_change(|b| {
            if let Some(s) = b.spaces.iter_mut().find(|s| s.name == old) {
                s.name = new.clone();
            }
            if b.current == old {
                b.current = new.clone();
            }
        });
        if done && self.ws.current == old {
            self.ws.current = new;
        }
    }

    /// Forget a workspace (never the folders in it).
    fn delete_workspace(&mut self, name: &str) {
        if self.ws.current == name {
            self.open_workspace("");
            if !self.ws.current.is_empty() {
                return;
            }
        }
        if self.spaces_change(|b| b.spaces.retain(|s| s.name != name)) {
            self.toast(
                ToastKind::Info,
                format!("Deleted workspace \"{name}\". Your folders are untouched."),
            );
        }
    }

    /// The tab bar's workspace menu.
    pub(super) fn workspace_menu(&mut self, ui: &mut Ui) {
        const W: f32 = 290.0;
        ui.set_min_width(W);
        ui.set_max_width(W);
        let pal = theme::pal(ui);
        ui.spacing_mut().item_spacing.y = 2.0;
        ui.horizontal(|ui| {
            ui.add_space(8.0);
            ui.vertical(|ui| {
                ui.add_space(4.0);
                let head = egui::RichText::new("Workspaces").font(theme::semibold(14.0));
                ui.label(head.color(pal.text));
                ui.label(
                    egui::RichText::new("Each keeps its own tabs, as you leave them.")
                        .small()
                        .color(pal.text3),
                );
                ui.add_space(4.0);
            });
        });
        let mut act = None;
        let open_now = self.tabs.iter().filter(|t| !t.pinned).count();
        let rows: Vec<(String, usize)> =
            std::iter::once((String::new(), self.ws.default.tabs.len()))
                .chain(self.ws.list.iter().map(|s| (s.name.clone(), s.tabs.len())))
                .collect();
        egui::ScrollArea::vertical()
            .max_height(320.0)
            .auto_shrink([false, true])
            .show(ui, |ui| {
                for (name, tabs) in rows {
                    let on = name == self.ws.current;
                    let tabs = if on { open_now } else { tabs };
                    if self.ws.renaming.as_ref().is_some_and(|(n, _)| *n == name) {
                        self.rename_row(ui, &mut act);
                    } else if self.ws.deleting.as_deref() == Some(name.as_str()) {
                        ui.horizontal(|ui| {
                            ui.set_height(34.0);
                            ui.add_space(8.0);
                            let stop = ui
                                .with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        let keep = ui.button("Keep").clicked();
                                        let text = egui::RichText::new("Delete").color(pal.danger);
                                        if ui.button(text).clicked() {
                                            act = Some(Act::Delete(name.clone()));
                                        }
                                        let q = egui::Label::new(format!("Delete \"{name}\"?"));
                                        ui.with_layout(
                                            egui::Layout::left_to_right(egui::Align::Center),
                                            |ui| ui.add(q.truncate()),
                                        );
                                        keep
                                    },
                                )
                                .inner;
                            if stop {
                                self.ws.deleting = None;
                            }
                        });
                    } else if let Some(a) = space_row(ui, &pal, &name, tabs, on) {
                        act = Some(a);
                    }
                }
            });
        ui.add_space(4.0);
        ui.separator();
        ui.add_space(4.0);
        let field = ui.add(
            egui::TextEdit::singleline(&mut self.ws.field)
                .hint_text("New workspace, e.g. Work")
                .char_limit(LONGEST)
                .margin(egui::Margin::symmetric(8, 7))
                .desired_width(f32::INFINITY),
        );
        let enter = field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
        ui.add_space(4.0);
        let ready = !self.ws.field.trim().is_empty();
        ui.horizontal(|ui| {
            let size = vec2((W - 8.0) / 2.0, 30.0);
            let b = |t: &str| egui::Button::new(t.to_string()).min_size(size);
            let copy = ui
                .add_enabled(ready, b("With these tabs"))
                .on_hover_text("Starts with a copy of the tabs you have open")
                .clicked();
            let empty = ui
                .add_enabled(ready, b("Start empty"))
                .on_hover_text("Your open tabs stay where they are; the new one starts at Home")
                .clicked();
            if ready && (copy || empty || enter) {
                act = Some(Act::New(!empty));
            }
        });
        match act {
            None => {}
            Some(Act::Open(n)) => {
                self.open_workspace(&n);
                ui.close();
            }
            Some(Act::New(with_tabs)) => {
                let name = self.ws.field.clone();
                if self.new_workspace(&name, with_tabs) {
                    self.ws.field.clear();
                    ui.close();
                }
            }
            Some(Act::AskRename(n)) => self.ws.renaming = Some((n.clone(), n)),
            Some(Act::Rename) => {
                if let Some((old, new)) = self.ws.renaming.take() {
                    self.rename_workspace(&old, &new);
                }
            }
            Some(Act::AskDelete(n)) => self.ws.deleting = Some(n),
            Some(Act::Delete(n)) => {
                self.ws.deleting = None;
                self.delete_workspace(&n);
            }
        }
    }

    fn rename_row(&mut self, ui: &mut Ui, act: &mut Option<Act>) {
        let Some((_, text)) = &mut self.ws.renaming else {
            return;
        };
        let id = egui::Id::unique("workspace-rename");
        let new = ui.ctx().read_response(id).is_none();
        let r = ui.add(
            egui::TextEdit::singleline(text)
                .id(id)
                .char_limit(LONGEST)
                .margin(egui::Margin::symmetric(8, 7))
                .desired_width(f32::INFINITY),
        );
        if new {
            r.request_focus();
        } else if r.lost_focus() {
            if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                self.ws.renaming = None;
            } else {
                *act = Some(Act::Rename);
            }
        }
    }

    /// The menu was closed: nothing half done stays.
    pub(super) fn workspace_menu_closed(&mut self) {
        self.ws.renaming = None;
        self.ws.deleting = None;
    }
}

enum Act {
    Open(String),
    New(bool),
    AskRename(String),
    Rename,
    AskDelete(String),
    Delete(String),
}

/// One workspace: its name and number of tabs, and on hover the buttons to
/// rename and delete it.
fn space_row(ui: &mut Ui, pal: &theme::Pal, name: &str, tabs: usize, on: bool) -> Option<Act> {
    use super::icons::{Glyph, glyph};
    let d = design::now();
    let title = if name.is_empty() { DEFAULT } else { name };
    let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 34.0), Sense::click());
    resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, on, title));
    let over = resp.contains_pointer();
    let p = ui.painter().clone();
    if on {
        p.add(design::side_pill(r, d.corner(), d, pal));
    } else if over {
        p.rect_filled(r, d.corner(), pal.hover);
    }
    let icon = Rect::from_center_size(pos2(r.left() + 17.0, r.center().y), vec2(14.0, 14.0));
    glyph(
        &p,
        icon,
        Glyph::Grid,
        if on { pal.accent } else { pal.text3 },
    );
    let mut act = None;
    let mut end = r.right() - 10.0;
    if over && !name.is_empty() {
        for (k, (g, tip)) in [(Glyph::Delete, "Delete"), (Glyph::Rename, "Rename")]
            .into_iter()
            .enumerate()
        {
            let at = pos2(r.right() - 17.0 - 28.0 * k as f32, r.center().y);
            let b = Rect::from_center_size(at, vec2(26.0, 26.0));
            let c = ui
                .interact(b, resp.id.with(k), Sense::click())
                .on_hover_text(tip);
            if c.contains_pointer() {
                p.rect_filled(b, d.corner(), pal.pressed);
            }
            let color = if c.contains_pointer() {
                pal.text
            } else {
                pal.text2
            };
            glyph(&p, Rect::from_center_size(at, vec2(14.0, 14.0)), g, color);
            if c.clicked() {
                act = Some(if k == 0 {
                    Act::AskDelete(name.to_string())
                } else {
                    Act::AskRename(name.to_string())
                });
            }
            end = b.left() - 4.0;
        }
    } else {
        let n = format!("{tabs} tab{}", if tabs == 1 { "" } else { "s" });
        let font = egui::FontId::proportional(12.0);
        end = p
            .text(
                pos2(end, r.center().y),
                egui::Align2::RIGHT_CENTER,
                n,
                font,
                pal.text3,
            )
            .left()
            - 8.0;
    }
    let area = Rect::from_min_max(pos2(r.left() + 34.0, r.top()), pos2(end, r.bottom()));
    let font = if on {
        theme::semibold(13.5)
    } else {
        egui::FontId::proportional(13.5)
    };
    super::view::paint_text(&p, area, title, font, pal.text, false);
    act.or_else(|| resp.clicked().then(|| Act::Open(name.to_string())))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn places_survive_the_file() {
        for l in [
            Location::Folder("/tmp/x ü 😀".into()),
            Location::Home,
            Location::ThisPc,
            Location::Network,
            Location::Memory,
            Location::Downloads,
            Location::Gallery,
            Location::RecycleBin,
            Location::Tagged(3),
            Location::Archive {
                file: "/a/b: c.zip".into(),
                inner: "in/side".into(),
            },
        ] {
            let k = to_key(&l).unwrap();
            assert!(from_key(&k) == l, "{k}");
        }
    }

    #[test]
    fn a_window_changes_only_its_own_workspace() {
        let tab = |p: &str| SpaceTab {
            panes: vec![p.into()],
            focus: 0,
        };
        let space = |name: &str, p: &str| Space {
            name: name.into(),
            active: 0,
            tabs: vec![tab(p)],
        };
        let mut b = Book {
            current: "Work".into(),
            default: space("", "/d"),
            spaces: vec![space("Work", "/w"), space("Play", "/p")],
        };
        let before = b.clone();
        let mut shot = Snapshot {
            number: 1,
            space: space("Play", "/new"),
            main: false,
            list: Vec::new(),
        };
        shot.put(&mut b);
        assert_eq!(b.spaces[1], space("Play", "/new"));
        assert_eq!((&b.current, &b.default, &b.spaces[0]), {
            (&before.current, &before.default, &before.spaces[0])
        });
        // Opened for one folder: the Default tabs stay.
        shot.space = space("", "/one");
        shot.put(&mut b);
        assert_eq!(b.default, before.default);
        // Deleted in another window: it doesn't come back.
        shot.space = space("Gone", "/x");
        shot.put(&mut b);
        assert_eq!(b.spaces.len(), 2);
        let text = toml::to_string(&b).unwrap();
        assert_eq!(toml::from_str::<Book>(&text).unwrap(), b);
    }
}
