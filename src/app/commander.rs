//! Double Commander style tools for dual pane: the function-key bar
//! (F3 View … F8 Delete), copy/move to the other pane, and two-way folder
//! sync. With Settings › Commander keys, F3–F8 and Tab work from the
//! keyboard too (Explorer's F3/F5 meanings move to Ctrl+F3 / Ctrl+R).

use super::compare::Diff;
use super::ops_ui::{Cmd, DropMode};
use super::{App, ToastKind};
use eframe::egui::{self, CornerRadius, Key, Modifiers, Rect, RichText, Ui, vec2};
use std::path::PathBuf;

/// Height of the function-key bar under the panes.
pub const BAR_H: f32 = 34.0;

const KEYS: [(&str, &str, &str); 6] = [
    ("F3", "View", "Quick Look the selection"),
    ("F4", "Edit", "Open the selected file in an editor"),
    ("F5", "Copy", "Copy the selection to the other pane"),
    ("F6", "Move", "Move the selection to the other pane"),
    ("F7", "New folder", "Create a folder here"),
    ("F8", "Delete", "Move the selection to the Recycle Bin"),
];

impl App {
    /// Folder shown in the other pane of a dual-pane tab.
    fn other_dir(&self) -> Option<PathBuf> {
        let t = self.tab();
        let me = t.pane().id;
        t.panes
            .iter()
            .find(|p| p.id != me)
            .and_then(|p| p.path().map(PathBuf::from))
    }

    /// F5 / F6: copy or move the selection into the other pane's folder.
    pub(super) fn send_to_other_pane(&mut self, mv: bool) {
        if self.tab().panes.len() < 2 {
            self.toast(ToastKind::Info, "Open dual pane to copy between panes");
            return;
        }
        let sel = self.pane().selected_paths();
        if sel.is_empty() {
            self.toast(ToastKind::Info, "Select something first");
            return;
        }
        let Some(dest) = self.other_dir() else {
            self.toast(ToastKind::Info, "The other pane isn't showing a folder");
            return;
        };
        self.transfer(sel, dest, if mv { DropMode::Move } else { DropMode::Copy });
    }

    /// F4: open the selected file for editing. Windows: Notepad for text,
    /// the "edit" action otherwise; Linux: the default app.
    pub(super) fn edit_selection(&mut self) {
        let Some(path) = self
            .pane()
            .selected_paths()
            .into_iter()
            .find(|p| p.is_file())
        else {
            return;
        };
        let text = crate::model::is_text_ext(crate::model::ext_of(&path.to_string_lossy()));
        let res: std::io::Result<()> = if cfg!(windows) && text {
            std::process::Command::new("notepad.exe")
                .arg(&path)
                .spawn()
                .map(|_| ())
        } else {
            opener::open(&path).map_err(std::io::Error::other)
        };
        if let Err(e) = res {
            self.toast(ToastKind::Error, format!("Could not open an editor: {e}"));
        }
    }

    /// Sync both ways: copy files only on one side, or newer on one side,
    /// to the other. Replacing an older copy asks first (Replace sends the
    /// old file to the Recycle Bin).
    pub(super) fn sync_folders(&mut self) {
        let Some(c) = &self.compare else {
            self.toast(ToastKind::Info, "Click Compare first");
            return;
        };
        let t = self.tab();
        if t.panes.len() < 2 {
            return;
        }
        let newer = |id: u64| -> std::collections::HashSet<String> {
            c.marks
                .iter()
                .filter(|((pid, _), d)| *pid == id && **d == Diff::Newer)
                .map(|((_, n), _)| n.to_lowercase())
                .collect()
        };
        let both_newer: std::collections::HashSet<String> = newer(t.panes[0].id)
            .intersection(&newer(t.panes[1].id))
            .cloned()
            .collect();
        let clash = both_newer.len();
        let mut jobs: Vec<(Vec<PathBuf>, PathBuf)> = Vec::new();
        for (i, p) in t.panes.iter().enumerate().take(2) {
            let other = &t.panes[1 - i];
            let (Some(src), Some(dest)) = (p.path(), other.path()) else {
                return;
            };
            let paths: Vec<PathBuf> = c
                .marks
                .iter()
                .filter(|((pid, n), d)| {
                    *pid == p.id
                        && match d {
                            Diff::OnlyHere => true,
                            // Same time but different contents: neither side
                            // is newer, so leave both alone.
                            Diff::Newer => !both_newer.contains(&n.to_lowercase()),
                            Diff::Older => false,
                        }
                })
                .map(|((_, n), _)| src.join(&**n))
                .collect();
            if !paths.is_empty() {
                jobs.push((paths, dest.to_path_buf()));
            }
        }
        if clash > 0 {
            self.toast(
                ToastKind::Info,
                format!(
                    "{clash} changed on both sides with the same date: left alone. Compare them yourself (right-click › Compare contents)."
                ),
            );
        }
        if jobs.is_empty() {
            if clash == 0 {
                self.toast(ToastKind::Info, "The folders are already in sync");
            }
            return;
        }
        for (paths, dest) in jobs {
            self.transfer(paths, dest, DropMode::Copy);
        }
    }

    /// The function-key bar under the panes (dual pane).
    pub(super) fn fkey_bar(&mut self, ui: &mut Ui, rect: Rect) {
        let pal = super::theme::pal(ui);
        ui.painter().rect_filled(
            rect,
            CornerRadius::same(super::theme::card_radius()),
            pal.chrome,
        );
        let mut child = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(rect.shrink2(vec2(6.0, 4.0)))
                .layout(egui::Layout::left_to_right(egui::Align::Center)),
        );
        let ui = &mut child;
        let w = (ui.available_width() - 5.0 * 4.0) / KEYS.len() as f32;
        ui.spacing_mut().item_spacing.x = 4.0;
        let ctx = ui.ctx().clone();
        for (k, label, tip) in KEYS {
            // The keys themselves only work with Commander keys on (otherwise
            // F5 refreshes), so only then are they named.
            let text = if self.settings.commander_keys {
                format!("{k}  {label}")
            } else {
                label.to_string()
            };
            let text = RichText::new(text).size(12.5);
            let b = egui::Button::new(text).truncate();
            let h = ui.max_rect().height();
            if ui.add_sized(vec2(w, h), b).on_hover_text(tip).clicked() {
                match k {
                    "F3" => self.open_quicklook(),
                    "F4" => self.edit_selection(),
                    "F5" => self.send_to_other_pane(false),
                    "F6" => self.send_to_other_pane(true),
                    "F7" => self.run_cmd(&ctx, Cmd::NewFolder),
                    _ => self.run_cmd(&ctx, Cmd::Trash),
                }
            }
        }
    }

    /// Commander keys (when enabled in Settings). True if handled.
    pub(super) fn commander_key(&mut self, ctx: &egui::Context, key: Key, m: Modifiers) -> bool {
        if !self.settings.commander_keys {
            return false;
        }
        let plain = !m.any();
        match key {
            Key::R if m.command && !m.shift => self.refresh(),
            Key::F3 if m.command => self.toggle_dual(),
            Key::F3 if plain => self.open_quicklook(),
            Key::F4 if plain => self.edit_selection(),
            Key::F5 if plain => self.send_to_other_pane(false),
            Key::F6 if plain => self.send_to_other_pane(true),
            Key::F7 if plain => self.run_cmd(ctx, Cmd::NewFolder),
            Key::F8 if plain => self.run_cmd(ctx, Cmd::Trash),
            Key::Tab if plain && self.tab().panes.len() > 1 => {
                let a = self.active;
                let n = self.tabs[a].panes.len();
                self.tabs[a].focus = (self.tabs[a].focus + 1) % n;
            }
            _ => return false,
        }
        true
    }
}

impl App {
    /// Two files to compare: two selected here, or one selected in each
    /// pane of a dual-pane tab.
    pub(super) fn compare_pair(&self) -> Option<(PathBuf, PathBuf)> {
        let here: Vec<PathBuf> = self
            .pane()
            .selected_paths()
            .into_iter()
            .filter(|p| !p.is_dir())
            .collect();
        if here.len() == 2 {
            // Older file on the left: red = removed, green = added.
            let mtime = |p: &PathBuf| std::fs::metadata(p).and_then(|m| m.modified()).ok();
            let (a, b) = (here[0].clone(), here[1].clone());
            return Some(if mtime(&b) < mtime(&a) {
                (b, a)
            } else {
                (a, b)
            });
        }
        let t = self.tab();
        if here.len() == 1 && t.panes.len() > 1 {
            let me = t.pane().id;
            let other: Vec<PathBuf> = t
                .panes
                .iter()
                .find(|p| p.id != me)?
                .selected_paths()
                .into_iter()
                .filter(|p| !p.is_dir())
                .collect();
            if other.len() == 1 {
                let focus_left = t.focus == 0;
                return Some(if focus_left {
                    (here[0].clone(), other[0].clone())
                } else {
                    (other[0].clone(), here[0].clone())
                });
            }
        }
        None
    }
}
