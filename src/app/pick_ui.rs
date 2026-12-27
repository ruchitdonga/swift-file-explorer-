//! Picker mode: the Upload / Open / Save / Cancel bar at the bottom, for the
//! browser extension and for other apps' file dialogs. (The browser side
//! and the protocol live in `crate::picker`; dialogs in
//! `platform::windows::dialogs`.)

use super::App;
use super::ToastKind;
use super::pane::Only;
use crate::picker::{Kind, PickRequest, WINDOWS, ends_like, name_for_type};
use eframe::egui::{self, CornerRadius, Rect, RichText, Ui, vec2};
use std::path::PathBuf;
use std::sync::atomic::Ordering::Relaxed;

const BAR_H: f32 = 44.0;
/// Save: the name has a line of its own.
const SAVE_H: f32 = 82.0;

/// What is typed and chosen in the bar of a file dialog.
#[derive(Default)]
pub struct PickState {
    /// Set up from the request?
    ready: bool,
    name: String,
    type_at: usize,
    /// Show files of every type.
    all: bool,
    /// The file last clicked (its name goes into the box once).
    seen: Option<PathBuf>,
    /// For the "replace" button: the path looked at, and whether it exists.
    exists: Option<(PathBuf, bool, std::time::Instant)>,
    error: Option<String>,
}

fn ask_windows(req: &PickRequest, ctx: &egui::Context) {
    req.answer.store(WINDOWS, Relaxed);
    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
}

impl App {
    pub(super) fn pick_height(&self) -> f32 {
        match &self.opts.pick {
            Some(p) if p.kind == Kind::Save => SAVE_H,
            _ => BAR_H,
        }
    }

    /// Which entries the lists show while picking for another app.
    pub(super) fn pick_only(&mut self) -> Option<Only> {
        let req = self.opts.pick.as_ref().filter(|p| p.for_app)?;
        if !self.pick.ready {
            self.pick.ready = true;
            self.pick.type_at = req.type_at;
            // The dialog may hold a whole path.
            let name = req.name.rsplit(['\\', '/']).next().unwrap_or_default();
            self.pick.name = name.to_string();
            if let Some(t) = req.types.get(req.type_at) {
                let bare = !name.contains('.');
                if bare {
                    self.pick.name = name_for_type(name, "", &t.accept);
                }
            }
        }
        if req.kind == Kind::Folder {
            return Some(Only::Folders);
        }
        let accept = &req.types.get(self.pick.type_at)?.accept;
        (!self.pick.all && !accept.is_empty()).then(|| Only::Files(accept.clone()))
    }

    /// The dialog's file types; Open also offers everything.
    fn pick_types(&mut self, ui: &mut Ui, req: &PickRequest, width: f32) {
        if req.types.is_empty() {
            return;
        }
        let shown = if self.pick.all {
            "Every file"
        } else {
            req.types
                .get(self.pick.type_at)
                .map_or("", |t| t.label.as_str())
        };
        let mut picked = None;
        egui::ComboBox::from_id_salt("pick-type")
            .selected_text(shown)
            .width(width)
            .truncate()
            .show_ui(ui, |ui| {
                for (i, t) in req.types.iter().enumerate() {
                    let on = !self.pick.all && self.pick.type_at == i;
                    if ui.selectable_label(on, &t.label).clicked() {
                        picked = Some(i);
                    }
                }
                let everything = req.types.iter().any(|t| t.accept.is_empty());
                if req.kind == Kind::Open
                    && !everything
                    && ui.selectable_label(self.pick.all, "Every file").clicked()
                {
                    self.pick.all = true;
                }
            });
        if let Some(i) = picked {
            if req.kind == Kind::Save {
                let ends = |i: usize| req.types.get(i).map_or("", |t| t.accept.as_str());
                self.pick.name = name_for_type(&self.pick.name, ends(self.pick.type_at), ends(i));
            }
            self.pick.all = false;
            self.pick.type_at = i;
        }
    }

    /// Where Save would write now, or why it can't.
    fn save_target(&self, req: &PickRequest) -> Result<PathBuf, String> {
        let typed = self.pick.name.trim().trim_matches('"');
        let accept = req
            .types
            .get(self.pick.type_at)
            .map_or("", |t| t.accept.as_str());
        let full = PathBuf::from(typed);
        let (dir, name) = if full.is_absolute() {
            let dir = full.parent().map(|d| d.to_path_buf());
            (dir, name_of(&full))
        } else {
            (self.pane().path().map(|d| d.to_path_buf()), typed.into())
        };
        crate::fs::ops::validate_name(&name)?;
        let dir = dir.ok_or("Open the folder to save in first")?;
        Ok(dir.join(name_for_type(&name, "", accept)))
    }

    fn save_bar(&mut self, ui: &mut Ui, req: &PickRequest) {
        let pal = super::theme::pal(ui);
        // A click on a file takes over its name.
        let one = match self.pane().selected_paths().as_slice() {
            [one] => Some(one.clone()),
            _ => None,
        };
        if one != self.pick.seen {
            if let Some(f) = one.as_ref().filter(|f| f.is_file()) {
                self.pick.name = name_of(f);
            }
            self.pick.seen = one;
        }
        let mut save = false;
        ui.horizontal(|ui| {
            ui.set_height(32.0);
            ui.label(RichText::new("File name").color(pal.text2));
            let out = egui::TextEdit::singleline(&mut self.pick.name)
                .id_salt("save-name")
                .desired_width(ui.available_width() - 4.0)
                .margin(egui::Margin::symmetric(10, 6))
                .show(ui);
            let r = &out.response;
            if self.frames < 8 && !r.has_focus() {
                // The name without its ending, ready to be typed over.
                r.request_focus();
                let mut st = out.state.clone();
                let n = crate::model::stem_of(&self.pick.name).chars().count();
                st.cursor.set_char_range(Some(egui::text::CCursorRange::two(
                    egui::text::CCursor::new(0),
                    egui::text::CCursor::new(n),
                )));
                st.store(ui.ctx(), r.id);
            }
            if r.changed() {
                self.pick.error = None;
            }
            save = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
        });
        let target = self.save_target(req);
        let exists = target.as_ref().is_ok_and(|t| match &self.pick.exists {
            Some((p, there, at)) if p == t && at.elapsed().as_millis() < 700 => *there,
            _ => {
                let there = t.exists();
                self.pick.exists = Some((t.clone(), there, std::time::Instant::now()));
                there
            }
        });
        ui.horizontal(|ui| {
            ui.set_height(32.0);
            self.pick_types(ui, req, 220.0);
            let place = self.pane().path().map(name_of).unwrap_or_default();
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let ok = target.is_ok();
                let text = if exists { "Replace…" } else { "Save" };
                let fill = match (ok, exists) {
                    (true, true) => pal.danger,
                    (true, false) => pal.accent,
                    _ => pal.button,
                };
                let color = match (ok, exists) {
                    (true, true) => egui::Color32::WHITE,
                    (true, false) => pal.on_accent,
                    _ => pal.text3,
                };
                let b = egui::Button::new(RichText::new(text).color(color))
                    .fill(fill)
                    .min_size(vec2(110.0, 28.0));
                let b = ui.add_enabled(ok, b);
                let b = if exists {
                    b.on_hover_text(
                        "There is a file of this name. The app asks before it is replaced.",
                    )
                } else {
                    b
                };
                save |= b.clicked();
                self.pick_other_buttons(ui, req);
                let (note, color) = match (&self.pick.error, &target) {
                    (Some(e), _) => (e.clone(), pal.danger),
                    (_, Err(e)) if !self.pick.name.trim().is_empty() => (e.clone(), pal.danger),
                    (_, Ok(_)) if exists => (format!("Already in {place}"), pal.text2),
                    _ => (format!("Saves in {place}"), pal.text2),
                };
                ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    ui.add_space(6.0);
                    ui.add(egui::Label::new(RichText::new(note).color(color)).truncate());
                });
            });
        });
        if save {
            self.save_confirm(req);
        }
    }

    fn save_confirm(&mut self, req: &PickRequest) {
        let typed = PathBuf::from(self.pick.name.trim().trim_matches('"'));
        // A folder was typed: go there.
        let there = match self.pane().path() {
            Some(d) => d.join(&typed),
            None => typed.clone(),
        };
        if !typed.as_os_str().is_empty() && there.is_absolute() && there.is_dir() {
            let folder = std::path::absolute(&there).unwrap_or(there);
            self.pick.name = req.name.clone();
            self.navigate(super::Location::Folder(folder));
            return;
        }
        match self.save_target(req) {
            Ok(t) if t.is_dir() => self.pick.error = Some("There is a folder of this name".into()),
            Ok(t) if !t.parent().is_some_and(|d| d.is_dir()) => {
                self.pick.error = Some("That folder doesn't exist".into())
            }
            Ok(t) => self.pick_done(req, vec![t]),
            Err(e) => self.pick.error = Some(e),
        }
    }

    /// Cancel, and the way back to Windows' own dialog.
    fn pick_other_buttons(&mut self, ui: &mut Ui, req: &PickRequest) {
        if ui
            .add(egui::Button::new("Cancel").min_size(vec2(80.0, 28.0)))
            .clicked()
        {
            ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
        }
        if ui
            .add(
                egui::Button::new(
                    RichText::new("Windows' dialog").color(super::theme::pal(ui).text2),
                )
                .frame(false),
            )
            .on_hover_text("Use the usual Windows dialog this time")
            .clicked()
        {
            ask_windows(req, ui.ctx());
        }
    }

    fn pick_done(&mut self, req: &PickRequest, files: Vec<PathBuf>) {
        req.answer.store(self.pick.type_at, Relaxed);
        if let Ok(mut r) = req.result.lock() {
            *r = Some(files);
        }
        self.ctx.send_viewport_cmd(egui::ViewportCommand::Close);
    }

    /// The folder a folder picker would answer with: the selected one, or
    /// the one that is open.
    fn picked_folder(&self) -> Option<PathBuf> {
        match self.pane().selected_paths().as_slice() {
            [] => self.pane().path().map(|p| p.to_path_buf()),
            [one] if one.is_dir() => Some(one.clone()),
            _ => None,
        }
    }

    /// Ctrl+Enter: "Select folder" (Enter alone opens a folder).
    pub(super) fn pick_keys(&mut self, ctx: &egui::Context) {
        let Some(req) = self.opts.pick.clone() else {
            return;
        };
        if req.kind == Kind::Folder
            && ctx.input_mut(|i| i.consume_key(egui::Modifiers::CTRL, egui::Key::Enter))
            && let Some(f) = self.picked_folder()
        {
            self.pick_done(&req, vec![f]);
        }
    }

    fn folder_bar(&mut self, ui: &mut Ui, req: &PickRequest) {
        let pal = super::theme::pal(ui);
        let folder = self.picked_folder();
        ui.label(RichText::new("Folder").color(pal.text2));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let ok = folder.is_some();
            let b = egui::Button::new(RichText::new("Select folder").color(if ok {
                pal.on_accent
            } else {
                pal.text3
            }))
            .fill(if ok { pal.accent } else { pal.button })
            .min_size(vec2(120.0, 28.0));
            if ui.add_enabled(ok, b).on_hover_text("Ctrl+Enter").clicked()
                && let Some(f) = &folder
            {
                self.pick_done(req, vec![f.clone()]);
            }
            self.pick_other_buttons(ui, req);
            let text = folder.map_or("Pick one folder".into(), |f| f.display().to_string());
            ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                ui.add(egui::Label::new(RichText::new(text).strong()).truncate());
            });
        });
    }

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
        match req.kind {
            Kind::Save => {
                let mut c = ui.new_child(
                    egui::UiBuilder::new()
                        .max_rect(rect.shrink2(vec2(12.0, 6.0)))
                        .layout(egui::Layout::top_down(egui::Align::Min)),
                );
                return self.save_bar(&mut c, &req);
            }
            Kind::Folder => return self.folder_bar(ui, &req),
            Kind::Open => {}
        }
        // Selected files (folders don't upload; double-click opens them).
        let p = self.pane();
        let (mut count, mut total, mut odd) = (0usize, 0u64, None);
        for i in p.selected() {
            if let Some(e) = p.list.entries.get(i as usize)
                && !e.is_dir()
            {
                count += 1;
                total += e.size;
                let accept = req.types.get(self.pick.type_at);
                let fits = match accept {
                    Some(t) => t.accept.is_empty() || ends_like(&t.accept, &e.name),
                    None => crate::picker::accepts(&req.accept, &e.name),
                };
                if odd.is_none() && !fits {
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
            if req.for_app {
                self.pick_other_buttons(ui, &req);
                self.pick_types(ui, &req, 200.0);
            } else if ui
                .add(egui::Button::new("Cancel").min_size(vec2(80.0, 28.0)))
                .clicked()
            {
                ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
            }
            ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                ui.add(
                    egui::Label::new(RichText::new(format!("{verb} {site}")).strong()).truncate(),
                );
                ui.add_space(10.0);
                ui.add(egui::Label::new(RichText::new(summary).color(pal.text2)).truncate());
                if let Some(why) = &problem {
                    ui.add_space(8.0);
                    ui.colored_label(pal.danger, why);
                } else if let Some(name) = odd {
                    ui.add_space(8.0);
                    ui.label(
                        RichText::new(format!("{name} isn't a type {site} asks for"))
                            .color(pal.text3),
                    )
                    .on_hover_text(format!(
                        "It accepts: {}",
                        req.types
                            .get(self.pick.type_at)
                            .map_or(&req.accept, |t| &t.accept)
                    ));
                }
            });
        });
    }

    /// Hand the selection (or the file just double-clicked) to the browser
    /// and close the window.
    pub(super) fn pick_confirm(&mut self, opened: Option<PathBuf>) {
        let Some(req) = self.opts.pick.clone() else {
            return;
        };
        match req.kind {
            Kind::Save => {
                if let Some(o) = opened {
                    self.pick.name = o.to_string_lossy().into_owned();
                }
                return self.save_confirm(&req);
            }
            Kind::Folder => return,
            Kind::Open => {}
        }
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
            self.pick_done(&req, files);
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

/// The last part of a path (`C:\` for a drive).
fn name_of(p: &std::path::Path) -> String {
    p.file_name()
        .unwrap_or(p.as_os_str())
        .to_string_lossy()
        .into_owned()
}
