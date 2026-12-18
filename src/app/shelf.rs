//! The shelf: a holding area in the sidebar. Collect files and folders
//! from anywhere (right-click › Add to shelf, or drag onto it), then copy
//! or move them all into the current folder at once.

use super::ops_ui::DropMode;
use super::{App, ToastKind};
use eframe::egui::{self, RichText, Ui};
use std::path::PathBuf;

impl App {
    /// Add paths (skipping ones already there). Returns how many were added.
    pub(super) fn shelf_add(&mut self, paths: Vec<PathBuf>) -> usize {
        let before = self.shelf.len();
        for p in paths {
            if !self.shelf.contains(&p) {
                self.shelf.push(p);
            }
        }
        self.shelf.len() - before
    }

    /// Sidebar section listing what's on the shelf. Its drop box floats at
    /// the bottom of the sidebar while dragging (see `drag_drop_strip`).
    pub(super) fn shelf_ui(&mut self, ui: &mut Ui) {
        if self.shelf.is_empty() {
            return;
        }
        let pal = super::theme::pal(ui);
        ui.add_space(12.0);
        ui.horizontal(|ui| {
            ui.add_space(14.0);
            ui.label(
                RichText::new(format!("SHELF  ·  {}", self.shelf.len()))
                    .font(super::theme::semibold(10.5))
                    .color(pal.text3),
            );
        });
        let mut remove = None;
        for (i, p) in self.shelf.iter().enumerate().take(12) {
            ui.horizontal(|ui| {
                ui.add_space(14.0);
                let name = p
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| p.display().to_string());
                if ui
                    .small_button("×")
                    .on_hover_text("Take off the shelf")
                    .clicked()
                {
                    remove = Some(i);
                }
                ui.add(egui::Label::new(RichText::new(name).size(12.5)).truncate())
                    .on_hover_text(crate::fs::paths::display(p));
            });
        }
        if self.shelf.len() > 12 {
            ui.horizontal(|ui| {
                ui.add_space(14.0);
                ui.label(RichText::new(format!("…and {} more", self.shelf.len() - 12)).small());
            });
        }
        if let Some(i) = remove {
            self.shelf.remove(i);
        }
        let mut action: Option<DropMode> = None;
        if !self.shelf.is_empty() {
            ui.horizontal(|ui| {
                ui.add_space(10.0);
                ui.spacing_mut().item_spacing.x = 4.0;
                let here = self.target_dir().is_some();
                if ui
                    .add_enabled(here, egui::Button::new("Copy").small())
                    .on_hover_text("Copy everything on the shelf into the current folder")
                    .clicked()
                {
                    action = Some(DropMode::Copy);
                }
                if ui
                    .add_enabled(here, egui::Button::new("Move").small())
                    .on_hover_text("Move everything on the shelf into the current folder")
                    .clicked()
                {
                    action = Some(DropMode::Move);
                }
                if ui
                    .add(egui::Button::new("Clear").small())
                    .on_hover_text("Empty the shelf (files stay where they are)")
                    .clicked()
                {
                    self.shelf.clear();
                }
            });
        }
        if let Some(mode) = action
            && let Some(dest) = self.target_dir()
        {
            let paths = std::mem::take(&mut self.shelf);
            let n = paths.len();
            self.transfer(paths, dest, mode);
            let verb = if mode == DropMode::Move {
                "Moving"
            } else {
                "Copying"
            };
            self.toast(ToastKind::Info, format!("{verb} {n} from the shelf"));
        }
    }
}
