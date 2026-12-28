//! Command palette (Ctrl+K): type to run a command, open a place or
//! switch tabs. Everything is matched with a small fuzzy scorer.

use super::icons::Glyph;
use super::ops_ui::Cmd;
use super::pane::Location;
use super::{Action, App, theme};
use crate::settings::{Theme, ViewMode};
use eframe::egui::{self, Key, Modifiers, Rect, Ui, vec2};
use std::path::PathBuf;

#[derive(Default)]
pub struct Palette {
    pub open: bool,
    text: String,
    sel: usize,
    focus: bool,
}

#[derive(Clone)]
enum Do {
    Cmd(Cmd),
    Go(Location),
    View(ViewMode),
    Preview,
    Dual,
    Hidden,
    Extensions,
    Animations,
    Theme(Theme),
    /// A built-in colour theme, by its place in the list.
    Colors(usize),
    Design(usize),
    Tab(usize),
    NewTab,
    ReopenTab,
    Settings,
    CheckUpdates,
    Workspace(usize),
    SwapPanes,
    SameFolder,
    SyncNav,
    DualLayout,
    CleanMemory,
    QuickSearch,
}

#[derive(Clone)]
struct Entry {
    label: String,
    detail: String,
    glyph: Glyph,
    run: Do,
}

/// Fuzzy score: every query character in order, rewarding word starts and
/// runs. `None` = no match.
pub fn score(query: &str, text: &str) -> Option<i32> {
    if query.is_empty() {
        return Some(0);
    }
    let t: Vec<char> = text.to_lowercase().chars().collect();
    let mut s = 0;
    let mut ti = 0;
    let mut prev: Option<usize> = None;
    for qc in query.to_lowercase().chars().filter(|c| !c.is_whitespace()) {
        let mut found = None;
        while ti < t.len() {
            if t[ti] == qc {
                found = Some(ti);
                break;
            }
            ti += 1;
        }
        let i = found?;
        s += 1;
        if i == 0 || !t[i - 1].is_alphanumeric() {
            s += 8; // word start
        }
        if prev == Some(i.wrapping_sub(1)) {
            s += 5; // consecutive
        }
        prev = Some(i);
        ti = i + 1;
    }
    // Shorter labels rank higher for the same match.
    Some(s * 10 - t.len() as i32)
}

impl App {
    /// The window Alt+Space opens (see quick.rs).
    pub(super) fn open_quick_search(&mut self) {
        let r = std::env::current_exe().and_then(|exe| {
            let mut c = std::process::Command::new(exe);
            crate::platform::spawn_detached(c.arg(crate::quick::ARG))
        });
        if let Err(e) = r {
            self.toast(
                super::ToastKind::Error,
                format!("Quick search didn't open: {e}"),
            );
        }
    }

    pub(super) fn open_palette(&mut self) {
        self.palette.open = true;
        self.palette.text.clear();
        self.palette.sel = 0;
        self.palette.focus = true;
    }

    fn palette_entries(&self) -> Vec<Entry> {
        let e = |label: &str, detail: &str, glyph: Glyph, run: Do| Entry {
            label: label.into(),
            detail: detail.into(),
            glyph,
            run,
        };
        let mut v = vec![
            e(
                "New folder",
                "Ctrl+Shift+N",
                Glyph::NewFolder,
                Do::Cmd(Cmd::NewFolder),
            ),
            e("New text document", "", Glyph::Plus, Do::Cmd(Cmd::NewFile)),
            e("Paste", "Ctrl+V", Glyph::Paste, Do::Cmd(Cmd::Paste)),
            e(
                "Copy path",
                "Ctrl+Shift+C",
                Glyph::Copy,
                Do::Cmd(Cmd::CopyPath),
            ),
            e("Rename", "F2", Glyph::Rename, Do::Cmd(Cmd::Rename)),
            e(
                "Delete to Recycle Bin",
                "Del",
                Glyph::Delete,
                Do::Cmd(Cmd::Trash),
            ),
            e("Undo", "Ctrl+Z", Glyph::Back, Do::Cmd(Cmd::Undo)),
            e("Redo", "Ctrl+Y", Glyph::Forward, Do::Cmd(Cmd::Redo)),
            e("Select all", "Ctrl+A", Glyph::Grid, Do::Cmd(Cmd::SelectAll)),
            e("Refresh", "F5", Glyph::Refresh, Do::Cmd(Cmd::Refresh)),
            e("Compress to ZIP", "", Glyph::Group, Do::Cmd(Cmd::Compress)),
            e("Extract all", "", Glyph::Group, Do::Cmd(Cmd::Extract)),
            e(
                "Open terminal here",
                "",
                Glyph::Details,
                Do::Cmd(Cmd::Terminal),
            ),
            e(
                "Properties",
                "Alt+Enter",
                Glyph::Settings,
                Do::Cmd(Cmd::Properties),
            ),
            e("Pin to Quick access", "", Glyph::Plus, Do::Cmd(Cmd::Pin)),
            e("Checksums", "", Glyph::Details, Do::Cmd(Cmd::Checksums)),
            e("Compress to 7z", "", Glyph::Group, Do::Cmd(Cmd::Compress7z)),
            e(
                "What's using this?",
                "",
                Glyph::Settings,
                Do::Cmd(Cmd::WhoLocks),
            ),
            e("Add to shelf", "", Glyph::Plus, Do::Cmd(Cmd::AddToShelf)),
            e(
                "Create shortcut",
                "",
                Glyph::Forward,
                Do::Cmd(Cmd::CreateShortcut),
            ),
            e(
                "Synchronize folders (dual pane)",
                "",
                Glyph::Dual,
                Do::Cmd(Cmd::SyncFolders),
            ),
            e(
                "View: Tiles",
                "Ctrl+Shift+7",
                Glyph::Grid,
                Do::View(ViewMode::Tiles),
            ),
            e(
                "View: Photos",
                "Ctrl+Shift+9",
                Glyph::Grid,
                Do::View(ViewMode::Photos),
            ),
            e(
                "View: Columns",
                "Ctrl+Shift+0",
                Glyph::Dual,
                Do::View(ViewMode::Columns),
            ),
            e(
                "View: Content",
                "Ctrl+Shift+8",
                Glyph::Details,
                Do::View(ViewMode::Content),
            ),
            e(
                "View: Details",
                "Ctrl+Shift+6",
                Glyph::Details,
                Do::View(ViewMode::Details),
            ),
            e(
                "View: List",
                "Ctrl+Shift+5",
                Glyph::List,
                Do::View(ViewMode::List),
            ),
            e(
                "View: Thumbnails",
                "Ctrl+Shift+2",
                Glyph::Grid,
                Do::View(ViewMode::Grid),
            ),
            e("Toggle inspector", "Alt+P", Glyph::Preview, Do::Preview),
            e("Toggle dual pane", "F3", Glyph::Dual, Do::Dual),
            e("Toggle hidden files", "", Glyph::Preview, Do::Hidden),
            e(
                "Toggle file name extensions",
                "",
                Glyph::Rename,
                Do::Extensions,
            ),
            e("Toggle animations", "", Glyph::Refresh, Do::Animations),
            e("Theme: Dark", "", Glyph::Settings, Do::Theme(Theme::Dark)),
            e("Theme: Light", "", Glyph::Settings, Do::Theme(Theme::Light)),
            e(
                "Theme: System",
                "",
                Glyph::Settings,
                Do::Theme(Theme::System),
            ),
            e("New tab", "Ctrl+T", Glyph::Plus, Do::NewTab),
            e(
                "Reopen closed tab",
                "Ctrl+Shift+T",
                Glyph::Back,
                Do::ReopenTab,
            ),
            e(
                "Duplicate",
                "Ctrl+D copy",
                Glyph::Copy,
                Do::Cmd(Cmd::Duplicate),
            ),
            e(
                "Compare folders (dual pane)",
                "",
                Glyph::Dual,
                Do::Cmd(Cmd::Compare),
            ),
            e(
                "Disk usage map of this folder",
                "",
                Glyph::Grid,
                Do::Cmd(Cmd::DiskUsage),
            ),
            e(
                "Send to another PC…",
                "over Wi-Fi, like AirDrop",
                Glyph::Forward,
                Do::Cmd(Cmd::SendNearby),
            ),
            e(
                "Find duplicate files",
                "",
                Glyph::Copy,
                Do::Cmd(Cmd::FindDuplicates),
            ),
            e(
                "Folder rules…",
                "sort files",
                Glyph::Group,
                Do::Cmd(Cmd::FolderRules),
            ),
            e("Batch rename…", "F2", Glyph::Rename, Do::Cmd(Cmd::Rename)),
            e("Settings", "", Glyph::Settings, Do::Settings),
            e("Check for updates", "", Glyph::Refresh, Do::CheckUpdates),
            e("Swap panes", "Ctrl+U", Glyph::Dual, Do::SwapPanes),
            e(
                "Same folder in the other pane",
                "dual pane",
                Glyph::Dual,
                Do::SameFolder,
            ),
            e(
                "Synchronous browsing on/off",
                "dual pane",
                Glyph::Dual,
                Do::SyncNav,
            ),
            e(
                "Dual pane: side by side / stacked",
                "layout",
                Glyph::Dual,
                Do::DualLayout,
            ),
            e("Go to Home", "", Glyph::Up, Do::Go(Location::Home)),
            e("Go to This PC", "", Glyph::Up, Do::Go(Location::ThisPc)),
            e("Go to Network", "", Glyph::Up, Do::Go(Location::Network)),
            e("Go to Memory", "", Glyph::Up, Do::Go(Location::Memory)),
            e(
                "Download manager",
                "links files",
                Glyph::Up,
                Do::Go(Location::Downloads),
            ),
            e("Clean memory now", "RAM", Glyph::Refresh, Do::CleanMemory),
            e(
                "Quick search",
                "apps, files, settings",
                Glyph::Search,
                Do::QuickSearch,
            ),
            e("Go to Gallery", "", Glyph::Grid, Do::Go(Location::Gallery)),
            e(
                "Go to Recycle Bin",
                "",
                Glyph::Delete,
                Do::Go(Location::RecycleBin),
            ),
        ];
        for (i, d) in super::design::DESIGNS.iter().enumerate() {
            let name = format!("Design: {}", d.name);
            v.push(e(
                &name,
                "theme look layout",
                Glyph::Settings,
                Do::Design(i),
            ));
        }
        for (i, b) in super::themes::BUILTIN.iter().enumerate() {
            let name = format!("Colours: {}", b.name);
            v.push(e(&name, "theme colors", Glyph::Settings, Do::Colors(i)));
        }
        for (i, t) in self.tabs.iter().enumerate() {
            v.push(e(
                &format!("Tab: {}", t.pane().loc.title()),
                &format!("tab {}", i + 1),
                Glyph::Dual,
                Do::Tab(i),
            ));
        }
        for (i, name) in std::iter::once("Default")
            .chain(self.ws.list.iter().map(|w| w.name.as_str()))
            .enumerate()
        {
            let open = if i == 0 {
                self.ws.current.is_empty()
            } else {
                self.ws.current == name
            };
            if !open {
                v.push(e(
                    &format!("Workspace: {name}"),
                    "Switch to its tabs",
                    Glyph::Grid,
                    Do::Workspace(i),
                ));
            }
        }
        let mut places: Vec<(String, PathBuf)> = Vec::new();
        for p in &self.settings.pinned {
            places.push((Location::Folder(p.clone()).title(), p.clone()));
        }
        for (n, p) in self.user.list() {
            places.push((n.to_string(), p));
        }
        for d in &self.drives {
            places.push((d.label.clone(), d.root.clone()));
        }
        for p in self.settings.recent_folders.iter().take(30) {
            places.push((Location::Folder(p.clone()).title(), p.clone()));
        }
        let mut seen = std::collections::HashSet::new();
        for (name, p) in places {
            if seen.insert(p.clone()) {
                v.push(e(
                    &name,
                    &crate::fs::paths::display(&p),
                    Glyph::NewFolder,
                    Do::Go(Location::Folder(p)),
                ));
            }
        }
        v
    }

    fn palette_run(&mut self, d: Do) {
        match d {
            Do::Cmd(
                Cmd::Copy
                | Cmd::Cut
                | Cmd::CopyPath
                | Cmd::Duplicate
                | Cmd::Rename
                | Cmd::Trash
                | Cmd::Compress
                | Cmd::Compress7z
                | Cmd::Extract
                | Cmd::Checksums
                | Cmd::WhoLocks
                | Cmd::AddToShelf
                | Cmd::SendNearby
                | Cmd::CreateShortcut,
            ) if self.pane().selected().is_empty() => {
                self.toast(super::ToastKind::Info, "Select something first");
            }
            Do::Cmd(c) => self.actions.push(Action::Cmd(c)),
            Do::Go(l) => self.actions.push(Action::Navigate(l)),
            Do::View(v) => self.set_view(v),
            Do::Preview => self.toggle_preview(),
            Do::Dual => self.toggle_dual(),
            Do::Hidden => {
                self.settings.show_hidden = !self.settings.show_hidden;
                self.show_hidden_changed();
            }
            Do::Extensions => {
                self.settings.show_extensions = !self.settings.show_extensions;
                self.settings_dirty = true;
            }
            Do::Animations => {
                self.settings.animations = !self.settings.animations;
                self.settings_dirty = true;
            }
            Do::Design(i) => {
                self.settings.design = super::design::DESIGNS[i].id.to_string();
                self.settings_dirty = true;
                super::apply_style(&self.ctx, &self.settings);
            }
            Do::Colors(i) => {
                let b = &super::themes::BUILTIN[i];
                let dark = theme::pal_ctx(&self.ctx).dark;
                let id = b.id.to_string();
                super::themes_ui::choose(&mut self.settings, id, &b.look(), dark);
                self.settings_dirty = true;
                super::apply_style(&self.ctx, &self.settings);
            }
            Do::Theme(t) => {
                self.settings.theme = t;
                self.settings_dirty = true;
                super::apply_style(&self.ctx, &self.settings);
            }
            Do::Tab(i) => {
                if i < self.tabs.len() {
                    self.active = i;
                }
            }
            Do::NewTab => self.new_tab_here(),
            Do::ReopenTab => self.reopen_tab(),
            Do::Settings => self.settings_ui.open = true,
            Do::CheckUpdates => self.check_for_updates(true),
            Do::CleanMemory => self.clean_memory(),
            Do::QuickSearch => self.open_quick_search(),
            Do::Workspace(i) => {
                // 0 is Default.
                let name = match i.checked_sub(1) {
                    Some(i) => self.ws.list.get(i).map(|w| w.name.clone()),
                    None => Some(String::new()),
                };
                if let Some(name) = name {
                    self.open_workspace(&name);
                }
            }
            Do::SwapPanes => self.swap_panes(),
            Do::SameFolder => self.same_folder_other(),
            Do::SyncNav => {
                self.settings.sync_nav = !self.settings.sync_nav;
                self.settings_dirty = true;
            }
            Do::DualLayout => {
                self.settings.dual_stacked = !self.settings.dual_stacked;
                self.settings_dirty = true;
            }
        }
    }

    pub(super) fn palette_ui(&mut self, ctx: &egui::Context) {
        if !self.palette.open {
            return;
        }
        let mut entries: Vec<(i32, Entry)> = self
            .palette_entries()
            .into_iter()
            .filter_map(|e| {
                score(&self.palette.text, &e.label)
                    .or_else(|| score(&self.palette.text, &e.detail).map(|s| s - 40))
                    .map(|s| (s, e))
            })
            .collect();
        if !self.palette.text.is_empty() {
            entries.sort_by_key(|e| std::cmp::Reverse(e.0));
        }
        entries.truncate(12);
        let n = entries.len();
        let (up, down, enter, esc) = ctx.input_mut(|i| {
            (
                i.consume_key(Modifiers::NONE, Key::ArrowUp),
                i.consume_key(Modifiers::NONE, Key::ArrowDown),
                i.consume_key(Modifiers::NONE, Key::Enter),
                i.consume_key(Modifiers::NONE, Key::Escape),
            )
        });
        if up {
            self.palette.sel = self.palette.sel.saturating_sub(1);
        }
        if down && n > 0 {
            self.palette.sel = (self.palette.sel + 1).min(n - 1);
        }
        self.palette.sel = self.palette.sel.min(n.saturating_sub(1));
        let mut run: Option<Do> = None;
        if enter && let Some((_, e)) = entries.get(self.palette.sel) {
            run = Some(e.run.clone());
        }
        let pal = theme::pal_ctx(ctx);
        let screen = ctx.content_rect();
        let w = 560.0_f32.min(screen.width() - 40.0);
        let appear = super::fx::fade(ctx, super::fx::id("palette"), true, 0.15);
        let resp = egui::Area::new(egui::Id::unique("palette"))
            .order(egui::Order::Foreground)
            .fixed_pos(egui::pos2(
                screen.center().x - w / 2.0,
                screen.top() + 90.0 - (1.0 - appear) * 12.0,
            ))
            .show(ctx, |ui| {
                ui.multiply_opacity(appear);
                egui::Frame::popup(ui.style())
                    .inner_margin(egui::Margin::same(8))
                    .show(ui, |ui| {
                        ui.set_width(w);
                        let te = egui::TextEdit::singleline(&mut self.palette.text)
                            .hint_text("Type a command, folder or tab…")
                            .font(egui::FontId::proportional(16.0))
                            .frame(
                                egui::Frame::new()
                                    .fill(ui.visuals().text_edit_bg_color())
                                    .stroke(egui::Stroke::new(1.0, pal.accent))
                                    .corner_radius(theme::radius())
                                    .inner_margin(egui::Margin::symmetric(10, 9)),
                            )
                            .desired_width(f32::INFINITY);
                        let r = ui.add(te);
                        if std::mem::take(&mut self.palette.focus) {
                            r.request_focus();
                        }
                        if r.changed() {
                            self.palette.sel = 0;
                        }
                        ui.add_space(6.0);
                        if n == 0 {
                            ui.label(egui::RichText::new("No matches").color(pal.text3));
                        }
                        for (i, (_, e)) in entries.iter().enumerate() {
                            if palette_row(ui, &pal, e, i == self.palette.sel) {
                                run = Some(e.run.clone());
                            }
                        }
                    });
            });
        let away = resp.response.clicked_elsewhere();
        if run.is_some() || esc || away {
            self.palette.open = false;
            ctx.data_mut(|d| d.remove::<f32>(super::fx::id("palette")));
        }
        if let Some(d) = run {
            self.palette_run(d);
        }
    }
}

fn palette_row(ui: &mut Ui, pal: &theme::Pal, e: &Entry, selected: bool) -> bool {
    let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 34.0), egui::Sense::click());
    let p = ui.painter();
    let mut fg = pal.text;
    if selected || resp.hovered() {
        fg = super::design::menu_pick(p, r, pal, selected);
    }
    let solid = fg != pal.text;
    super::icons::glyph(
        p,
        Rect::from_min_size(
            egui::pos2(r.left() + 10.0, r.center().y - 8.0),
            vec2(16.0, 16.0),
        ),
        e.glyph,
        if solid {
            fg
        } else if selected {
            pal.accent
        } else {
            pal.text2
        },
    );
    let dw = p
        .layout_no_wrap(e.detail.clone(), theme::mono(11.0), pal.text3)
        .size()
        .x
        .min(r.width() * 0.45);
    super::view::paint_text(
        p,
        Rect::from_min_max(
            egui::pos2(r.left() + 36.0, r.top()),
            egui::pos2(r.right() - dw - 20.0, r.bottom()),
        ),
        &e.label,
        egui::FontId::proportional(14.0),
        fg,
        false,
    );
    super::view::paint_text(
        p,
        Rect::from_min_max(
            egui::pos2(r.right() - dw - 10.0, r.top()),
            egui::pos2(r.right() - 10.0, r.bottom()),
        ),
        &e.detail,
        theme::mono(11.0),
        if solid { fg } else { pal.text3 },
        true,
    );
    resp.clicked()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fuzzy_scores() {
        assert!(score("nf", "New folder").is_some());
        assert!(score("xyz", "New folder").is_none());
        assert!(score("dl", "Downloads") > score("dl", "Gallery folder of lands"));
        assert!(score("new", "New tab") > score("new", "View: renewed"));
    }
}
