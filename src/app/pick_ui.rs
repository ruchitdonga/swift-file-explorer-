//! Picker mode: the Upload (or Open) / Cancel bar at the bottom, for the
//! browser extension and for other apps' Open dialogs. (The browser side
//! and the protocol live in `crate::picker`; dialogs in
//! `platform::windows::dialogs`.)

use super::App;
use super::ToastKind;
use eframe::egui::{self, CornerRadius, Rect, RichText, Ui, vec2};

pub const BAR_H: f32 = 44.0;

impl App {
    pub(super) fn pick_bar(&mut self, ui: &mut Ui, rect: Rect) {
        let Some(req) = self.opts.pick.clone() else {
            return;
        };
        let pal = super::theme::pal(ui);
        ui.painter().rect_filled(
            rect,
            CornerRadius::same(super::theme::card_radius()),
            pal.chrome,
        );
        let mut child = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(rect.shrink2(vec2(12.0, 6.0)))
                .layout(egui::Layout::left_to_right(egui::Align::Center)),
        );
        let ui = &mut child;
        // Selected files (folders don't upload; double-click opens them).
        let p = self.pane();
        let (mut count, mut total, mut odd) = (0usize, 0u64, None);
        for i in p.selected() {
            if let Some(e) = p.list.entries.get(i as usize)
                && !e.is_dir()
            {
                count += 1;
                total += e.size;
                if odd.is_none() && !crate::picker::accepts(&req.accept, &e.name) {
                    odd = Some(e.name.to_string());
                }
            }
        }
        let site = match (req.site.is_empty(), req.for_app) {
            (false, _) => req.site.clone(),
            (true, false) => "the page".to_string(),
            (true, true) => "the app".to_string(),
        };
        let verb = if req.for_app { "Open in" } else { "Upload to" };
        ui.label(RichText::new(format!("{verb} {site}")).strong());
        ui.add_space(10.0);
        let problem = if count > 1 && !req.multiple {
            Some(format!("{site} takes one file"))
        } else if req.for_app && count > 1 && !one_folder(&self.pane().selected_paths()) {
            Some("Pick files from one folder".into())
        } else if !req.for_app && total > crate::picker::MAX_TOTAL {
            Some("Over 1 GB: Shift+click the upload button for the usual dialog".into())
        } else {
            None
        };
        let action = if req.for_app { "Open" } else { "Upload" };
        let summary = match count {
            0 => format!("Select files, then {action} (or double-click one)"),
            1 => format!("1 file · {}", crate::util::fmt_size(total)),
            n => format!("{n} files · {}", crate::util::fmt_size(total)),
        };
        ui.label(RichText::new(summary).color(pal.text2));
        if let Some(why) = &problem {
            ui.add_space(8.0);
            ui.colored_label(pal.danger, why);
        } else if let Some(name) = odd {
            ui.add_space(8.0);
            ui.label(
                RichText::new(format!("{name} isn't a type {site} asks for")).color(pal.text3),
            )
            .on_hover_text(format!("It accepts: {}", req.accept));
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let ok = count > 0 && problem.is_none();
            let upload = egui::Button::new(
                RichText::new(match (req.for_app, count > 1) {
                    (true, _) => "Open",
                    (false, true) => "Upload files",
                    (false, false) => "Upload",
                })
                .color(if ok { pal.on_accent } else { pal.text3 }),
            )
            .fill(if ok { pal.accent } else { pal.button })
            .min_size(vec2(110.0, 28.0));
            if ui.add_enabled(ok, upload).clicked() {
                self.pick_confirm(None);
            }
            if ui
                .add(egui::Button::new("Cancel").min_size(vec2(80.0, 28.0)))
                .clicked()
            {
                ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
            }
        });
    }

    /// Hand the selection (or the file just double-clicked) to the browser
    /// and close the window.
    pub(super) fn pick_confirm(&mut self, opened: Option<std::path::PathBuf>) {
        let Some(req) = self.opts.pick.clone() else {
            return;
        };
        let mut files: Vec<_> = self
            .pane()
            .selected_paths()
            .into_iter()
            .filter(|p| p.is_file())
            .collect();
        if let Some(o) = opened
            && !files.contains(&o)
        {
            files = vec![o];
        }
        if files.is_empty() {
            self.toast(ToastKind::Info, "Choose files from a folder on disk");
            return;
        }
        if files.len() > 1 && !req.multiple {
            self.toast(ToastKind::Info, "This page takes one file");
            return;
        }
        if req.for_app {
            // An Open dialog takes names from one folder.
            if !one_folder(&files) {
                self.toast(ToastKind::Info, "Pick files from one folder");
                return;
            }
            if let Ok(mut r) = req.result.lock() {
                *r = Some(files);
            }
            self.ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            return;
        }
        let total: u64 = files
            .iter()
            .filter_map(|f| f.metadata().ok())
            .map(|m| m.len())
            .sum();
        if total > crate::picker::MAX_TOTAL {
            self.toast(
                ToastKind::Info,
                "Over 1 GB: Shift+click the upload button for the usual dialog",
            );
            return;
        }
        if let Ok(mut r) = req.result.lock() {
            *r = Some(files);
        }
        self.ctx.send_viewport_cmd(egui::ViewportCommand::Close);
    }
}

/// All paths in the same folder?
fn one_folder(files: &[std::path::PathBuf]) -> bool {
    let mut dirs = files.iter().map(|f| f.parent());
    match dirs.next() {
        Some(first) => dirs.all(|d| d == first),
        None => true,
    }
}
