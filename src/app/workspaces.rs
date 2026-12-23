//! Workspaces: named sets of tabs you can save and switch between.
//! Pinned tabs stay put; only the other tabs are swapped.

use super::pane::Location;
use super::{App, ToastKind};
use crate::settings::Workspace;
use eframe::egui::{self, Ui};
use std::path::PathBuf;

impl App {
    /// Save the current (unpinned) tabs under `name`, replacing a
    /// workspace with the same name.
    pub(super) fn save_workspace(&mut self, name: &str) {
        let name = name.trim();
        if name.is_empty() {
            return;
        }
        let unpinned: Vec<usize> = (0..self.tabs.len())
            .filter(|&i| !self.tabs[i].pinned)
            .collect();
        // Only folder tabs are kept; `active` counts those.
        let folders: Vec<(usize, PathBuf)> = unpinned
            .iter()
            .filter_map(|&i| Some((i, self.tabs[i].pane().path()?.to_path_buf())))
            .collect();
        let active = folders
            .iter()
            .position(|(i, _)| *i == self.active)
            .unwrap_or(0);
        let tabs: Vec<PathBuf> = folders.into_iter().map(|(_, p)| p).collect();
        if tabs.is_empty() {
            self.toast(ToastKind::Info, "Open some folder tabs first");
            return;
        }
        let ws = Workspace {
            name: name.to_string(),
            tabs,
            active,
        };
        match self
            .settings
            .workspaces
            .iter_mut()
            .find(|w| w.name.eq_ignore_ascii_case(name))
        {
            Some(w) => *w = ws,
            None => self.settings.workspaces.push(ws),
        }
        self.settings_dirty = true;
        self.toast(ToastKind::Info, format!("Saved workspace \"{name}\""));
    }

    /// Replace the unpinned tabs with the workspace's tabs.
    pub(super) fn open_workspace(&mut self, i: usize) {
        let Some(ws) = self.settings.workspaces.get(i).cloned() else {
            return;
        };
        let tabs = std::mem::take(&mut self.tabs);
        for mut t in tabs {
            if t.pinned {
                self.tabs.push(t);
            } else {
                for p in &mut t.panes {
                    p.release();
                }
            }
        }
        let first = self.tabs.len();
        for p in &ws.tabs {
            self.open_tab(Location::Folder(p.clone()), false);
        }
        if self.tabs.is_empty() {
            self.open_tab(Location::Home, false);
        }
        self.active = (first + ws.active).min(self.tabs.len() - 1);
        self.pathbar.editing = false;
    }

    /// The tab bar's workspace menu.
    pub(super) fn workspace_menu(&mut self, ui: &mut Ui) {
        ui.set_min_width(240.0);
        ui.set_max_width(240.0);
        ui.label(egui::RichText::new("WORKSPACES").small().strong());
        let mut open = None;
        let mut delete = None;
        for (i, w) in self.settings.workspaces.iter().enumerate() {
            ui.horizontal(|ui| {
                let n = w.tabs.len();
                let label = format!("{}  ·  {n} tab{}", w.name, if n == 1 { "" } else { "s" });
                let r = ui.add(
                    egui::Button::new(label)
                        .frame(false)
                        .min_size(egui::vec2(170.0, 26.0)),
                );
                if r.clicked() {
                    open = Some(i);
                }
                if ui
                    .small_button("Delete")
                    .on_hover_text("Delete workspace")
                    .clicked()
                {
                    delete = Some(i);
                }
            });
        }
        if self.settings.workspaces.is_empty() {
            ui.label(
                egui::RichText::new("Save your open tabs to switch back to them later.").small(),
            );
        }
        ui.separator();
        ui.horizontal(|ui| {
            let r = ui.add(
                egui::TextEdit::singleline(&mut self.ws_name)
                    .hint_text("Name, e.g. Work")
                    .desired_width(150.0),
            );
            let enter = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            if (ui.button("Save tabs").clicked() || enter) && !self.ws_name.trim().is_empty() {
                let n = std::mem::take(&mut self.ws_name);
                self.save_workspace(&n);
                ui.close();
            }
        });
        if let Some(i) = open {
            self.open_workspace(i);
            ui.close();
        }
        if let Some(i) = delete {
            self.settings.workspaces.remove(i);
            self.settings_dirty = true;
        }
    }
}
