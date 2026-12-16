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

/// Side-by-side text comparison of two files.
pub struct DiffWin {
    names: (String, String),
    a: Vec<String>,
    b: Vec<String>,
    rows: Vec<crate::diff::Row>,
    changes: usize,
    error: Option<String>,
    /// Row to scroll to on the next frame (one shot).
    jump: Option<usize>,
    /// Last change jumped to, for "Next change".
    at: usize,
}

/// Read a text file for comparing (≤ 2 MB, no NUL bytes).
fn read_text(p: &std::path::Path) -> Result<Vec<String>, String> {
    let md = std::fs::metadata(p).map_err(|e| e.to_string())?;
    if md.len() > 2 * 1024 * 1024 {
        return Err(format!("{} is larger than 2 MB", p.display()));
    }
    let bytes = std::fs::read(p).map_err(|e| e.to_string())?;
    if bytes.contains(&0) {
        return Err(format!("{} is not a text file", p.display()));
    }
    Ok(String::from_utf8_lossy(&bytes)
        .lines()
        .map(str::to_owned)
        .collect())
}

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
        self.diff_window(ctx);
    }

    pub(super) fn open_diff(&mut self, a: PathBuf, b: PathBuf) {
        let name = |p: &PathBuf| {
            p.file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default()
        };
        let names = (name(&a), name(&b));
        let mut w = DiffWin {
            names,
            a: Vec::new(),
            b: Vec::new(),
            rows: Vec::new(),
            changes: 0,
            error: None,
            jump: None,
            at: 0,
        };
        match (read_text(&a), read_text(&b)) {
            (Ok(x), Ok(y)) => {
                match crate::diff::diff(&x, &y, 4000) {
                    Some(ops) => {
                        w.rows = crate::diff::side_by_side(&ops);
                        // A "change" = a run of changed rows.
                        w.changes = w
                            .rows
                            .iter()
                            .zip(std::iter::once(false).chain(w.rows.iter().map(|r| r.changed)))
                            .filter(|(r, prev)| r.changed && !prev)
                            .count();
                    }
                    None => {
                        w.error =
                            Some("The files are too different to compare line by line.".into())
                    }
                }
                w.a = x;
                w.b = y;
            }
            (Err(e), _) | (_, Err(e)) => w.error = Some(e),
        }
        self.diff = Some(w);
    }

    fn diff_window(&mut self, ctx: &egui::Context) {
        let Some(w) = &mut self.diff else { return };
        let mut open = true;
        let screen = ctx.content_rect();
        egui::Window::new(format!("Compare · {}  ↔  {}", w.names.0, w.names.1))
            .id(egui::Id::unique("diff"))
            .open(&mut open)
            .collapsible(false)
            .default_size([screen.width() * 0.85, screen.height() * 0.8])
            .pivot(egui::Align2::CENTER_CENTER)
            .default_pos(screen.center())
            .show(ctx, |ui| {
                let pal = super::theme::pal(ui);
                if let Some(e) = &w.error {
                    ui.colored_label(pal.danger, e);
                    return;
                }
                ui.horizontal(|ui| {
                    ui.label(if w.changes == 0 {
                        "The files are identical.".to_string()
                    } else {
                        format!(
                            "{} change{}",
                            w.changes,
                            if w.changes == 1 { "" } else { "s" }
                        )
                    });
                    if w.changes > 0 {
                        let starts: Vec<usize> = (0..w.rows.len())
                            .filter(|&i| w.rows[i].changed && (i == 0 || !w.rows[i - 1].changed))
                            .collect();
                        if ui.button("Next change").clicked() {
                            let next = starts
                                .iter()
                                .copied()
                                .find(|&s| s > w.at)
                                .or(starts.first().copied());
                            if let Some(n) = next {
                                w.at = n;
                                w.jump = Some(n);
                            }
                        }
                    }
                });
                ui.separator();
                let mono = egui::FontId::monospace(12.0);
                let row_h = ui.text_style_height(&egui::TextStyle::Monospace).max(16.0);
                let del = pal.danger.gamma_multiply(0.18);
                let add = egui::Color32::from_rgb(0x22, 0xC5, 0x5E).gamma_multiply(0.18);
                let mut area = egui::ScrollArea::both().auto_shrink([false, false]);
                if let Some(j) = w.jump.take() {
                    area = area.vertical_scroll_offset((j as f32 * row_h - 60.0).max(0.0));
                }
                let (a, b, rows) = (&w.a, &w.b, &w.rows);
                area.show_rows(ui, row_h, rows.len(), |ui, range| {
                    let width = ui.available_width();
                    let half = (width - 12.0) / 2.0;
                    for r in &rows[range] {
                        let (rect, _) =
                            ui.allocate_exact_size(egui::vec2(width, row_h), egui::Sense::hover());
                        let lr = egui::Rect::from_min_size(rect.min, egui::vec2(half, row_h));
                        let rr = egui::Rect::from_min_size(
                            rect.min + egui::vec2(half + 12.0, 0.0),
                            egui::vec2(half, row_h),
                        );
                        let p = ui.painter();
                        for (side, idx, lines, bg) in [(lr, r.left, a, del), (rr, r.right, b, add)]
                        {
                            if r.changed && idx.is_some() {
                                p.rect_filled(side, 0.0, bg);
                            } else if r.changed {
                                p.rect_filled(side, 0.0, pal.hover);
                            }
                            if let Some(i) = idx {
                                p.text(
                                    side.left_center() + egui::vec2(4.0, 0.0),
                                    egui::Align2::LEFT_CENTER,
                                    format!("{:>5}", i + 1),
                                    mono.clone(),
                                    pal.text3,
                                );
                                let text = lines.get(i).map(String::as_str).unwrap_or("");
                                let shown: String = text.chars().take(400).collect();
                                p.with_clip_rect(side).text(
                                    side.left_center() + egui::vec2(52.0, 0.0),
                                    egui::Align2::LEFT_CENTER,
                                    shown.replace('\t', "    "),
                                    mono.clone(),
                                    pal.text,
                                );
                            }
                        }
                    }
                });
            });
        if !open {
            self.diff = None;
        }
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
