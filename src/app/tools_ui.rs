//! Small tool windows: Checksums and "What's using this?".

use super::{App, ToastKind};
use crate::hash;
use crate::locks::{self, Locker};
use eframe::egui::{self, RichText};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

pub struct ChecksumWin {
    job: hash::Job,
    pasted: String,
}

type LockResult = Arc<Mutex<Option<Result<Vec<Locker>, String>>>>;

pub struct LocksWin {
    paths: Vec<PathBuf>,
    result: LockResult,
    confirm: bool,
}

fn spawn_find(paths: Vec<PathBuf>, ctx: egui::Context) -> LockResult {
    let r: LockResult = Arc::default();
    let r2 = r.clone();
    let _ = std::thread::Builder::new()
        .name("locks".into())
        .spawn(move || {
            let out = locks::find(&paths);
            if let Ok(mut g) = r2.lock() {
                *g = Some(out);
            }
            ctx.request_repaint();
        });
    r
}

fn title_of(paths: &[PathBuf]) -> String {
    match paths {
        [one] => one
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| one.display().to_string()),
        many => format!("{} items", many.len()),
    }
}

impl App {
    pub(super) fn open_checksums(&mut self, path: PathBuf) {
        self.checksum = Some(ChecksumWin {
            job: hash::Job::start(path, self.ctx.clone()),
            pasted: String::new(),
        });
    }

    pub(super) fn open_locks(&mut self, paths: Vec<PathBuf>) {
        if paths.is_empty() {
            return;
        }
        let result = spawn_find(paths.clone(), self.ctx.clone());
        self.locks = Some(LocksWin {
            paths,
            result,
            confirm: false,
        });
    }

    pub(super) fn tool_windows(&mut self, ctx: &egui::Context) {
        self.checksum_window(ctx);
        self.locks_window(ctx);
    }

    fn checksum_window(&mut self, ctx: &egui::Context) {
        let Some(w) = &mut self.checksum else { return };
        let mut open = true;
        let mut copied: Option<String> = None;
        egui::Window::new(format!(
            "Checksums · {}",
            title_of(std::slice::from_ref(&w.job.path))
        ))
        .id(egui::Id::unique("checksums"))
        .open(&mut open)
        .collapsible(false)
        .resizable(false)
        .default_width(600.0)
        .pivot(egui::Align2::CENTER_CENTER)
        .default_pos(ctx.content_rect().center())
        .show(ctx, |ui| {
            let pal = super::theme::pal(ui);
            let result = w.job.result.lock().ok().and_then(|g| g.clone());
            match &result {
                None => {
                    let done = w.job.done.load(std::sync::atomic::Ordering::Relaxed);
                    let f = if w.job.size > 0 {
                        done as f32 / w.job.size as f32
                    } else {
                        0.0
                    };
                    ui.label(format!(
                        "Reading {} of {}…",
                        crate::util::fmt_size(done),
                        crate::util::fmt_size(w.job.size)
                    ));
                    ui.add(egui::ProgressBar::new(f).show_percentage());
                    ctx.request_repaint_after(std::time::Duration::from_millis(100));
                }
                Some(Err(e)) => {
                    ui.colored_label(pal.danger, e);
                }
                Some(Ok(s)) => {
                    let hit = hash::matches(s, &w.pasted);
                    for (name, v) in [
                        ("SHA-256", &s.sha256),
                        ("MD5", &s.md5),
                        ("BLAKE3", &s.blake3),
                    ] {
                        let mut t = RichText::new(name).strong();
                        if hit == Some(name) {
                            t = t.color(egui::Color32::from_rgb(0x22, 0xC5, 0x5E));
                        }
                        ui.label(t);
                        ui.horizontal(|ui| {
                            ui.add(
                                egui::Label::new(RichText::new(v.as_str()).monospace().size(11.5))
                                    .extend(),
                            );
                            if ui.small_button("Copy").clicked() {
                                copied = Some(v.clone());
                            }
                        });
                        ui.add_space(4.0);
                    }
                }
            }
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                ui.label("Compare with:");
                ui.add(
                    egui::TextEdit::singleline(&mut w.pasted)
                        .hint_text("paste a checksum from the download page")
                        .desired_width(330.0)
                        .font(egui::TextStyle::Monospace),
                );
            });
            if let Some(Ok(s)) = &result
                && !w.pasted.trim().is_empty()
            {
                match hash::matches(s, &w.pasted) {
                    Some(n) => ui.colored_label(
                        egui::Color32::from_rgb(0x22, 0xC5, 0x5E),
                        format!("✔ Matches the {n} checksum. The file is intact."),
                    ),
                    None => ui.colored_label(
                        pal.danger,
                        "✘ No match. The file differs from the one the checksum was made for.",
                    ),
                };
            }
        });
        if let Some(c) = copied {
            ctx.copy_text(c);
            self.toast(ToastKind::Info, "Checksum copied");
        }
        if !open {
            self.checksum = None;
        }
    }

    fn locks_window(&mut self, ctx: &egui::Context) {
        let Some(w) = &mut self.locks else { return };
        let mut open = true;
        let mut refresh = false;
        let mut close_them = false;
        egui::Window::new(format!("Programs using {}", title_of(&w.paths)))
            .id(egui::Id::unique("locks"))
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .default_width(420.0)
            .pivot(egui::Align2::CENTER_CENTER)
            .default_pos(ctx.content_rect().center())
            .show(ctx, |ui| {
                let pal = super::theme::pal(ui);
                let result = w.result.lock().ok().and_then(|g| g.clone());
                match &result {
                    None => {
                        ui.horizontal(|ui| {
                            ui.spinner();
                            ui.label("Looking…");
                        });
                    }
                    Some(Err(e)) => {
                        ui.colored_label(pal.danger, e);
                    }
                    Some(Ok(list)) if list.is_empty() => {
                        ui.label("No program has this open. If it still can't be changed, it may be read-only or need administrator rights.");
                    }
                    Some(Ok(list)) => {
                        for l in list {
                            ui.horizontal(|ui| {
                                ui.label(RichText::new(&l.name).strong());
                                ui.label(RichText::new(format!("PID {}", l.pid)).color(pal.text3));
                            });
                        }
                        ui.add_space(6.0);
                        if w.confirm {
                            ui.label("Swift will ask these programs to close, the same as clicking their close button. Unsaved work may prompt you to save.");
                            ui.horizontal(|ui| {
                                if ui.button("Close them").clicked() {
                                    close_them = true;
                                }
                                if ui.button("Cancel").clicked() {
                                    w.confirm = false;
                                }
                            });
                        } else if ui.button(format!("Close {}…", if list.len() == 1 { "this program" } else { "these programs" })).clicked() {
                            w.confirm = true;
                        }
                    }
                }
                ui.add_space(4.0);
                if result.is_some() && ui.button("Check again").clicked() {
                    refresh = true;
                }
            });
        if close_them {
            let paths = w.paths.clone();
            match locks::close(&paths) {
                Ok(()) => self.toast(ToastKind::Info, "Asked the programs to close"),
                Err(e) => self.toast(ToastKind::Error, e),
            }
            refresh = true;
        }
        if let Some(w) = &mut self.locks
            && refresh
        {
            w.confirm = false;
            w.result = spawn_find(w.paths.clone(), ctx.clone());
        }
        if !open {
            self.locks = None;
        }
    }
}
