//! The duplicate finder's view: sets of identical files and folders with tick boxes,
//! "keep oldest" selection, and delete to the Recycle Bin.

use super::pane::{Location, Pane};
use super::{Action, theme};
use crate::fs::dupes::DupSet;
use eframe::egui::{self, RichText, Ui};
use std::path::PathBuf;

/// Draw the view. Returns paths the user asked to delete.
pub fn show(ui: &mut Ui, pane: &mut Pane, actions: &mut Vec<Action>) -> Option<Vec<PathBuf>> {
    let pal = theme::pal(ui);
    let mut delete = None;
    egui::Frame::new()
        .inner_margin(egui::Margin::symmetric(12, 8))
        .show(ui, |ui| {
            let Some(sets) = pane.dups.clone() else {
                let st = &pane.dup_stats;
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(
                        RichText::new(format!(
                            "Looking for duplicates… {} files scanned, {} compared",
                            st.scanned.load(std::sync::atomic::Ordering::Relaxed),
                            st.hashed.load(std::sync::atomic::Ordering::Relaxed)
                        ))
                        .color(pal.text2),
                    );
                });
                ui.ctx()
                    .request_repaint_after(std::time::Duration::from_millis(200));
                return;
            };
            let wasted: u64 = sets
                .iter()
                .map(|s| s.size * (s.files.len() as u64 - 1))
                .sum();
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new(if sets.is_empty() {
                        "No duplicates found.".to_string()
                    } else {
                        format!(
                            "{} sets of duplicates  ·  {} could be freed",
                            sets.len(),
                            crate::util::fmt_size(wasted)
                        )
                    })
                    .font(theme::semibold(14.0))
                    .color(pal.text),
                );
            });
            if sets.is_empty() {
                return;
            }
            ui.add_space(4.0);
            ui.horizontal_wrapped(|ui| {
                let n = pane.dup_checked.len();
                if ui.button("Select duplicates (keep oldest)").clicked() {
                    pane.dup_checked = sets
                        .iter()
                        .flat_map(|s| s.files.iter().skip(1).map(|(p, _)| p.clone()))
                        .collect();
                }
                if ui.button("Clear").clicked() {
                    pane.dup_checked.clear();
                }
                if ui
                    .add_enabled(n > 0, egui::Button::new(format!("Delete selected ({n})")))
                    .on_hover_text("Moves the ticked items to the Recycle Bin (undo with Ctrl+Z)")
                    .clicked()
                {
                    delete = Some(pane.dup_checked.iter().cloned().collect());
                }
            });
            ui.add_space(8.0);
            egui::ScrollArea::vertical()
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    for (k, set) in sets.iter().enumerate() {
                        set_ui(ui, &pal, k, set, &mut pane.dup_checked, actions);
                        ui.add_space(6.0);
                    }
                });
        });
    delete
}

fn set_ui(
    ui: &mut Ui,
    pal: &theme::Pal,
    k: usize,
    set: &DupSet,
    checked: &mut std::collections::HashSet<PathBuf>,
    actions: &mut Vec<Action>,
) {
    egui::Frame::new()
        .fill(pal.field)
        .corner_radius(8)
        .inner_margin(egui::Margin::symmetric(10, 8))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(
                RichText::new(format!(
                    "{} {}  ·  {} each",
                    set.files.len(),
                    if set.folders {
                        "identical folders"
                    } else {
                        "copies"
                    },
                    crate::util::fmt_size(set.size)
                ))
                .font(theme::semibold(12.5))
                .color(pal.text2),
            );
            for (i, (p, t)) in set.files.iter().enumerate() {
                ui.horizontal(|ui| {
                    let mut on = checked.contains(p);
                    if ui.checkbox(&mut on, "").changed() {
                        if on {
                            checked.insert(p.clone());
                        } else {
                            checked.remove(p);
                        }
                    }
                    let name = p
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_default();
                    let folder = p
                        .parent()
                        .map(crate::fs::paths::display)
                        .unwrap_or_default();
                    if set.folders {
                        let ir = ui
                            .allocate_exact_size(egui::vec2(16.0, 16.0), egui::Sense::hover())
                            .0;
                        super::icons::folder(ui.painter(), ir, false);
                    }
                    let r = ui
                        .add(
                            egui::Label::new(RichText::new(name).color(pal.text))
                                .sense(egui::Sense::click()),
                        )
                        .on_hover_text(if set.folders {
                            "Click to open this folder"
                        } else {
                            "Click to show in its folder"
                        });
                    ui.label(
                        RichText::new(folder)
                            .font(theme::mono(11.5))
                            .color(pal.text3),
                    );
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.label(
                            RichText::new(crate::util::fmt_time(*t))
                                .font(theme::mono(11.5))
                                .color(pal.text3),
                        );
                        if i == 0 {
                            ui.label(RichText::new("oldest").color(pal.accent));
                        }
                    });
                    if r.clicked() {
                        let d = if set.folders {
                            Some(p.as_path())
                        } else {
                            p.parent()
                        };
                        if let Some(d) = d {
                            actions.push(Action::Navigate(Location::Folder(d.to_path_buf())));
                        }
                    }
                    let _ = k;
                });
            }
        });
}
