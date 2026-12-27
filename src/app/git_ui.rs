//! Git status in the file list: a letter beside changed and new files, and
//! the branch in the status bar. The work is in `crate::git`, on a worker.

use super::pane::Pane;
use super::{App, Msg, theme, view};
use crate::git::{self, State};
use crate::platform::DriveKind;
use eframe::egui::{self, Color32, Rect, pos2, vec2};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// A folder that keeps changing is looked at this often at most.
const EVERY: Duration = Duration::from_millis(1500);

/// A pane's Git status and what it was read for.
#[derive(Default)]
pub struct PaneGit {
    pub info: Option<Arc<git::Info>>,
    job: crate::jobs::JobSlot,
    busy: bool,
    done: Option<Instant>,
    /// Folder, its listing, and how often the window had been returned to.
    key: Option<(PathBuf, Instant, u64)>,
}

impl PaneGit {
    pub fn stop(&mut self) {
        *self = Self::default();
    }

    pub fn state(&self, name: &str) -> Option<State> {
        self.info.as_ref()?.items.get(name).copied()
    }
}

impl App {
    /// Not on a network or cloud drive, where looking at many files is slow
    /// (or downloads them).
    pub(super) fn is_local(&self, p: &Path) -> bool {
        !self.drives.iter().any(|d| {
            matches!(d.kind, DriveKind::Network | DriveKind::Cloud)
                && d.root.as_os_str().len() > 1
                && crate::fs::paths::is_within(p, &d.root)
        })
    }

    /// Read the status of the folders on show when they changed, or when
    /// the user comes back to Swift (from an editor or a terminal).
    pub(super) fn git_tick(&mut self, ctx: &egui::Context) {
        let focused = ctx.input(|i| i.viewport().focused.unwrap_or(true));
        if focused && !self.git_focus.0 {
            self.git_focus.1 += 1;
        }
        self.git_focus.0 = focused;
        let returns = self.git_focus.1;
        let on = self.settings.git_status && self.opts.pick.is_none() && !self.opts.bench_startup;
        for k in 0..self.tab().panes.len() {
            let p = &self.tab().panes[k];
            let dir = p.path().map(Path::to_path_buf).filter(|d| {
                on && p.search.is_none() && !p.cloud_volume && p.error.is_none() && self.is_local(d)
            });
            let a = self.active;
            let p = &mut self.tabs[a].panes[k];
            let Some(dir) = dir else {
                if p.git.key.is_some() {
                    p.git.stop();
                }
                continue;
            };
            if p.git.key.as_ref().is_some_and(|k| k.0 != dir) {
                p.git.stop();
            }
            let key = (dir, p.load_started, returns);
            if p.loading || p.git.busy || p.git.key.as_ref() == Some(&key) {
                continue;
            }
            if let Some(d) = p.git.done
                && d.elapsed() < EVERY
            {
                ctx.request_repaint_after(EVERY - d.elapsed());
                continue;
            }
            let dir = key.0.clone();
            p.git.key = Some(key);
            let (generation, cancel) = p.git.job.start();
            let (pane, out) = (p.id, self.out.clone());
            p.git.busy = std::thread::Builder::new()
                .name("git".into())
                .spawn(move || {
                    let info = git::status(&dir, &cancel).map(Arc::new);
                    out.send(Msg::Git {
                        pane,
                        generation,
                        info,
                    });
                })
                .is_ok();
        }
    }

    pub(super) fn on_git(&mut self, pane: u64, generation: u64, info: Option<Arc<git::Info>>) {
        if let Some(p) = self.pane_by_id(pane)
            && p.git.job.is_current(generation)
        {
            p.git.job.finish(generation);
            p.git.busy = false;
            p.git.done = Some(Instant::now());
            p.git.info = info;
        }
    }

    /// "main · 3 changed · 2 new" in the status bar.
    pub(super) fn git_status_label(&self, ui: &mut egui::Ui) {
        let Some(g) = &self.pane().git.info else {
            return;
        };
        let mut s = g.branch.clone();
        for (n, what) in [(g.changed, "changed"), (g.new, "new")] {
            if n > 0 {
                s.push_str(&format!("  ·  {} {what}", crate::util::fmt_count(n)));
            }
        }
        if g.partial {
            s.push_str("  (too many files to look at all)");
        }
        let r = ui.add(egui::Label::new(s).truncate());
        r.on_hover_text("Git: the branch, and files here that differ from the last commit or add");
    }
}

fn look(s: State, dark: bool) -> (&'static str, Color32) {
    match (s, dark) {
        (State::New, true) => ("U", Color32::from_rgb(0x73, 0xC9, 0x91)),
        (State::New, false) => ("U", Color32::from_rgb(0x1E, 0x7E, 0x40)),
        (State::Changed, true) => ("M", Color32::from_rgb(0xE2, 0xB8, 0x6B)),
        (State::Changed, false) => ("M", Color32::from_rgb(0x9A, 0x62, 0x00)),
        (State::Conflict, true) => ("!", Color32::from_rgb(0xF4, 0x71, 0x74)),
        (State::Conflict, false) => ("!", Color32::from_rgb(0xC0, 0x2B, 0x2B)),
    }
}

/// The mark for entry `i` at the right end of `r`; how wide it is.
/// Files get a letter, folders with something in them a dot.
pub fn mark(p: &egui::Painter, r: Rect, pane: &Pane, i: u32, pal: &theme::Pal) -> f32 {
    let Some(e) = pane.list.entries.get(i as usize) else {
        return 0.0;
    };
    let Some(s) = pane.git.state(&e.name) else {
        return 0.0;
    };
    let (letter, c) = look(s, pal.dark);
    let at = Rect::from_center_size(pos2(r.right() - 10.0, r.center().y), vec2(16.0, 16.0));
    if e.is_dir() {
        p.circle_filled(at.center(), 3.0, c);
    } else {
        view::paint_text(
            p,
            at.translate(vec2(3.0, 0.0)),
            letter,
            theme::semibold(12.0),
            c,
            false,
        );
    }
    20.0
}

/// On a picture or big icon: the letter on a small plate in its corner.
pub fn badge(p: &egui::Painter, icon: Rect, pane: &Pane, i: u32, pal: &theme::Pal) {
    let Some(s) = pane
        .list
        .entries
        .get(i as usize)
        .and_then(|e| pane.git.state(&e.name))
    else {
        return;
    };
    let (letter, c) = look(s, pal.dark);
    let at = icon.right_top() + vec2(-9.0, 9.0);
    p.circle(at, 8.5, pal.content, egui::Stroke::new(1.0, c));
    p.text(
        at,
        egui::Align2::CENTER_CENTER,
        letter,
        theme::semibold(11.0),
        c,
    );
}
