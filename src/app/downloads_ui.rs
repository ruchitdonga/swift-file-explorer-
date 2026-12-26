//! The download manager's page and settings.

use super::settings_ui::{Page, card, row, rule, segmented, switch_row};
use super::{App, Msg, ToastKind, icons, pane::Location, theme};
use crate::downloads::{Item, Manager, State};
use crate::util::fmt_size;
use eframe::egui::{self, Color32, CornerRadius, Rect, RichText, Sense, Ui, vec2};
use std::collections::HashMap;
use std::path::PathBuf;
use std::time::{Duration, Instant};

#[derive(Default)]
pub struct DlState {
    mgr: Option<Manager>,
    /// Why there is no manager, and when we last tried.
    why: String,
    tried: Option<Instant>,
    /// What's typed in the link box.
    link: String,
    items: Vec<Item>,
    speeds: HashMap<u64, Speed>,
    /// Choosing files of a torrent: which one, and what's ticked.
    files: Option<(u64, Vec<bool>)>,
}

struct Speed {
    at: Instant,
    got: u64,
    now: f64,
}

impl DlState {
    pub fn close(&mut self) {
        if let Some(m) = self.mgr.take() {
            m.close();
        }
        self.items.clear();
        self.speeds.clear();
    }

    /// For the taskbar: bytes done and total of what's downloading.
    pub fn progress(&self) -> (u64, u64) {
        self.items
            .iter()
            .filter(|i| i.state == State::Active)
            .filter_map(|i| i.total.map(|t| (i.got(), t)))
            .fold((0, 0), |a, b| (a.0 + b.0, a.1 + b.1))
    }

    /// Take the current state, and measure speeds about twice a second.
    fn read(&mut self) {
        let Some(m) = &self.mgr else { return };
        self.items = m.items();
        let items = &self.items;
        self.speeds.retain(|id, _| {
            items
                .iter()
                .any(|i| i.id == *id && i.state == State::Active)
        });
        for i in items.iter().filter(|i| i.state == State::Active) {
            let got = i.got();
            let s = self.speeds.entry(i.id).or_insert(Speed {
                at: Instant::now(),
                got,
                now: 0.0,
            });
            let t = s.at.elapsed().as_secs_f64();
            if t >= 0.5 {
                let v = got.saturating_sub(s.got) as f64 / t;
                s.now = if s.now == 0.0 {
                    v
                } else {
                    s.now * 0.7 + v * 0.3
                };
                (s.at, s.got) = (Instant::now(), got);
            }
        }
    }
}

enum Do {
    Pause(u64),
    Resume(u64),
    Remove(u64),
    Open(PathBuf),
    Show(PathBuf),
    Files(u64),
    StopSharing(u64),
}

impl App {
    fn downloads_dir(&self) -> PathBuf {
        self.settings
            .downloads_dir
            .clone()
            .filter(|d| d.is_absolute())
            .or_else(|| crate::platform::user_folders().downloads)
            .unwrap_or_else(std::env::temp_dir)
    }

    /// Every frame: start or stop the manager to match the settings, and
    /// keep the numbers fresh while something is downloading.
    pub(super) fn downloads_tick(&mut self, ctx: &egui::Context) {
        if !self.settings.downloads || self.opts.pick.is_some() || self.opts.bench_startup {
            if self.dl.mgr.is_some() {
                self.dl.close();
            }
            self.dl.tried = None;
            return;
        }
        self.downloads_open();
        self.dl.read();
        if let Some(m) = &self.dl.mgr {
            m.tick();
            let sharing = |i: &Item| i.torrent.as_ref().is_some_and(|t| t.sharing);
            if m.active() > 0 || self.dl.items.iter().any(sharing) {
                ctx.request_repaint_after(Duration::from_millis(500));
            }
        }
    }

    fn downloads_open(&mut self) {
        let again = self
            .dl
            .tried
            .is_none_or(|t| t.elapsed() > Duration::from_secs(3));
        if self.dl.mgr.is_some() || !again {
            return;
        }
        self.dl.tried = Some(Instant::now());
        let Some(dir) = crate::settings::config_dir() else {
            self.dl.why = "Swift has no settings folder".into();
            return;
        };
        let out = self.out.clone();
        match Manager::open(&dir, move |i| {
            out.send(Msg::Download(i));
        }) {
            Ok(Some(m)) => {
                self.dl.mgr = Some(m);
                self.dl.why.clear();
                self.downloads_configure();
            }
            Ok(None) => {
                self.dl.why = "Another Swift window is looking after your downloads.".into();
            }
            Err(e) => self.dl.why = e,
        }
    }

    fn downloads_configure(&self) {
        let s = &self.settings;
        if let Some(m) = &self.dl.mgr {
            m.configure(
                s.downloads_connections,
                s.downloads_at_once,
                s.downloads_limit_kb,
            );
            m.configure_torrents(s.downloads_limit_kb, s.torrents_upload_kb, s.torrents_share);
        }
    }

    pub(super) fn on_download_ended(&mut self, i: Option<Box<Item>>) {
        match i.map(|i| *i) {
            Some(i) if i.state == State::Done => {
                self.toast(ToastKind::Info, format!("Downloaded {}", i.name));
            }
            Some(Item {
                name,
                state: State::Failed(e),
                ..
            }) => self.toast(ToastKind::Error, format!("{name}: {e}")),
            _ => {}
        }
    }

    pub(super) fn add_download(&mut self, url: &str) -> Result<(), String> {
        if !self.settings.downloads {
            return Err("The download manager is off".into());
        }
        self.downloads_open();
        let dir = self.downloads_dir();
        let m = self.dl.mgr.as_ref().ok_or_else(|| self.dl.why.clone())?;
        m.add(url, &dir)?;
        m.tick();
        Ok(())
    }

    /// Queue every link in `text`.
    fn add_links(&mut self, text: &str) -> bool {
        let mut some = false;
        for w in text.split_whitespace().take(200) {
            if let Err(e) = self.add_download(w) {
                self.toast(ToastKind::Error, e);
                break;
            }
            some = true;
        }
        some
    }

    /// Ctrl+V on the page.
    pub(super) fn paste_links(&mut self) {
        match self.clip().get_text() {
            Some(t) if !t.trim().is_empty() => {
                self.add_links(&t);
            }
            _ => self.toast(ToastKind::Info, "Copy a link first"),
        }
    }

    pub(super) fn downloads_ui(&mut self, ui: &mut Ui) {
        self.torrent_files_ui(&ui.ctx().clone());
        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                egui::Frame::new()
                    .inner_margin(egui::Margin::symmetric(18, 14))
                    .show(ui, |ui| {
                        ui.set_max_width(ui.available_width().min(820.0));
                        self.downloads_body(ui);
                    });
            });
    }

    fn downloads_body(&mut self, ui: &mut Ui) {
        let pal = theme::pal(ui);
        ui.horizontal(|ui| {
            ui.label(
                RichText::new("Download manager")
                    .font(theme::semibold(24.0))
                    .color(pal.text),
            );
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.button("Options").clicked() {
                    self.settings_ui.page = Page::Downloads;
                    self.settings_ui.open = true;
                }
            });
        });
        ui.add_space(12.0);
        if !self.settings.downloads {
            card(ui, None, |ui| {
                ui.label(
                    RichText::new(
                        "Get big files faster over several connections, pause them and go on \
                         later, even after a restart.",
                    )
                    .color(pal.text2),
                );
                ui.add_space(8.0);
                if ui.horizontal(|ui| big_button(ui, "Turn on", true)).inner {
                    self.settings.downloads = true;
                    self.settings_dirty = true;
                }
            });
            return;
        }
        if self.dl.mgr.is_none() {
            card(ui, None, |ui| {
                ui.label(RichText::new(&self.dl.why).color(pal.text2));
            });
            return;
        }
        let mut go = false;
        card(ui, None, |ui| {
            ui.horizontal(|ui| {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let some = !self.dl.link.trim().is_empty();
                    go = big_button(ui, "Download", some);
                    let r = ui.add(
                        egui::TextEdit::singleline(&mut self.dl.link)
                            .id(egui::Id::unique("download-link"))
                            .hint_text("Paste a link or a magnet link")
                            .margin(egui::Margin::symmetric(10, 8))
                            .desired_width(f32::INFINITY),
                    );
                    go |= r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) && some;
                });
            });
            ui.add_space(2.0);
            ui.label(
                RichText::new(format!("Saves to {}", self.downloads_dir().display()))
                    .small()
                    .color(pal.text3),
            );
        });
        if go {
            let t = self.dl.link.clone();
            if self.add_links(&t) {
                self.dl.link.clear();
            }
        }
        if self.dl.items.is_empty() {
            ui.add_space(24.0);
            ui.vertical_centered(|ui| {
                ui.label(
                    RichText::new("Nothing here yet. Copy a link and press Ctrl+V.")
                        .color(pal.text3),
                );
            });
            return;
        }
        let mut act = None;
        let going = |i: &&Item| !matches!(i.state, State::Done);
        // Newest first.
        let (a, b): (Vec<&Item>, Vec<&Item>) = self.dl.items.iter().rev().partition(going);
        for (title, list) in [("Downloading", a), ("Finished", b)] {
            if list.is_empty() {
                continue;
            }
            card(ui, Some(title), |ui| {
                for (n, i) in list.iter().enumerate() {
                    if n > 0 {
                        rule(ui);
                    }
                    let speed = self.dl.speeds.get(&i.id).map_or(0.0, |s| s.now);
                    ui.push_id(i.id, |ui| {
                        if let Some(d) = item_row(ui, i, speed) {
                            act = Some(d);
                        }
                    });
                }
            });
            if title == "Finished"
                && ui
                    .button("Clear finished")
                    .on_hover_text("Only the list. The files stay.")
                    .clicked()
                && let Some(m) = &self.dl.mgr
            {
                for i in &list {
                    m.remove(i.id);
                }
            }
        }
        let Some(m) = &self.dl.mgr else { return };
        match act {
            Some(Do::Pause(id)) => m.pause(id),
            Some(Do::Resume(id)) => m.resume(id),
            Some(Do::Remove(id)) => m.remove(id),
            Some(Do::StopSharing(id)) => m.stop_sharing(id),
            Some(Do::Files(id)) => {
                let t = self.dl.items.iter().find(|i| i.id == id);
                if let Some(t) = t.and_then(|i| i.torrent.as_ref()) {
                    let on = |n| t.only.as_ref().is_none_or(|o| o.contains(&n));
                    self.dl.files = Some((id, (0..t.files.len()).map(on).collect()));
                }
            }
            Some(Do::Open(p)) if p.is_dir() => self.open_tab(Location::Folder(p), true),
            Some(Do::Open(p)) => self.open_file(p),
            Some(Do::Show(p)) => {
                if let (Some(d), Some(n)) = (p.parent(), p.file_name()) {
                    self.open_tab(Location::Folder(d.to_path_buf()), true);
                    self.pane_mut().pending_select = vec![n.to_string_lossy().into()];
                }
            }
            None => {}
        }
    }

    /// Which files of a torrent to get.
    fn torrent_files_ui(&mut self, ctx: &egui::Context) {
        let Some((id, on)) = &mut self.dl.files else {
            return;
        };
        let item = self.dl.items.iter().find(|i| i.id == *id);
        let Some((i, t)) = item
            .filter(|i| i.state != State::Done)
            .and_then(|i| Some((i, i.torrent.as_ref()?)))
        else {
            self.dl.files = None;
            return;
        };
        let (mut close, mut save) = (false, false);
        let m = egui::Modal::new(egui::Id::unique("torrent-files"))
            .frame(egui::Frame::popup(&ctx.global_style()).inner_margin(18.0))
            .show(ctx, |ui| {
                let pal = theme::pal(ui);
                ui.set_width(520.0);
                ui.label(RichText::new("Files to download").font(theme::semibold(18.0)));
                ui.add(egui::Label::new(RichText::new(&i.name).color(pal.text3)).truncate());
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    if ui.button("All").clicked() {
                        on.fill(true);
                    }
                    if ui.button("None").clicked() {
                        on.fill(false);
                    }
                });
                ui.add_space(6.0);
                let h = 26.0;
                egui::ScrollArea::vertical()
                    .max_height(340.0)
                    .auto_shrink([false, true])
                    .show_rows(ui, h, t.files.len(), |ui, range| {
                        for n in range {
                            let (name, size) = &t.files[n];
                            ui.horizontal(|ui| {
                                ui.set_height(h);
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        ui.add_space(12.0);
                                        ui.label(RichText::new(fmt_size(*size)).color(pal.text3));
                                        ui.with_layout(
                                            egui::Layout::left_to_right(egui::Align::Center)
                                                .with_main_justify(false),
                                            |ui| {
                                                if let Some(on) = on.get_mut(n) {
                                                    ui.checkbox(on, "");
                                                    let r = ui.add(
                                                        egui::Label::new(name.as_str())
                                                            .truncate()
                                                            .sense(Sense::click()),
                                                    );
                                                    if r.clicked() {
                                                        *on = !*on;
                                                    }
                                                }
                                            },
                                        );
                                    },
                                );
                            });
                        }
                    });
                ui.add_space(10.0);
                let size: u64 = t
                    .files
                    .iter()
                    .zip(on.iter())
                    .filter(|(_, on)| **on)
                    .map(|(f, _)| f.1)
                    .sum();
                ui.horizontal(|ui| {
                    ui.label(RichText::new(format!("{} chosen", fmt_size(size))).color(pal.text2));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        save = big_button(ui, "Save", on.contains(&true));
                        close = ui.button("Cancel").clicked();
                    });
                });
            });
        if save {
            let only = (0..on.len()).filter(|n| on[*n]).collect();
            if let Some(m) = &self.dl.mgr {
                m.choose_files(*id, only);
            }
        }
        if save || close || m.should_close() {
            self.dl.files = None;
        }
    }

    /// Settings › Downloads.
    pub(super) fn downloads_page(&mut self, ui: &mut Ui) {
        let pal = theme::pal(ui);
        let mut dirty = false;
        let shown = self.downloads_dir();
        let here = self.pane().path().map(std::path::Path::to_path_buf);
        let s = &mut self.settings;
        card(ui, None, |ui| {
            switch_row(
                ui,
                &mut dirty,
                &mut s.downloads,
                "Download manager",
                Some("Adds it to the sidebar. Downloads run while Swift is open."),
            );
        });
        if s.downloads {
            card(ui, Some("Downloading"), |ui| {
                row(ui, "Save to", Some(&shown.display().to_string()), |ui| {
                    if let Some(h) = here.filter(|h| *h != shown)
                        && ui
                            .button("Use the open folder")
                            .on_hover_text(h.display().to_string())
                            .clicked()
                    {
                        s.downloads_dir = Some(h);
                        dirty = true;
                    }
                    if s.downloads_dir.is_some() && ui.button("Reset").clicked() {
                        s.downloads_dir = None;
                        dirty = true;
                    }
                });
                rule(ui);
                row(
                    ui,
                    "Connections per file",
                    Some("More is often faster, but some sites allow only a few"),
                    |ui| {
                        dirty |= segmented(
                            ui,
                            &mut s.downloads_connections,
                            &[(1, "1"), (4, "4"), (8, "8"), (16, "16")],
                        );
                    },
                );
                rule(ui);
                row(ui, "Files at the same time", None, |ui| {
                    dirty |= segmented(
                        ui,
                        &mut s.downloads_at_once,
                        &[(1, "1"), (3, "3"), (5, "5"), (10, "10")],
                    );
                });
                rule(ui);
                row(
                    ui,
                    "Speed limit",
                    Some("For all downloads together. Torrents count separately"),
                    |ui| {
                        dirty |= segmented(
                            ui,
                            &mut s.downloads_limit_kb,
                            &[
                                (0, "Off"),
                                (1024, "1 MB/s"),
                                (5 * 1024, "5 MB/s"),
                                (20 * 1024, "20 MB/s"),
                            ],
                        );
                    },
                );
            });
            card(ui, Some("Torrents"), |ui| {
                row(
                    ui,
                    "Upload limit",
                    Some("While downloading, a torrent also sends parts to others"),
                    |ui| {
                        dirty |= segmented(
                            ui,
                            &mut s.torrents_upload_kb,
                            &[
                                (128, "128 KB/s"),
                                (512, "512 KB/s"),
                                (2048, "2 MB/s"),
                                (0, "No limit"),
                            ],
                        );
                    },
                );
                rule(ui);
                switch_row(
                    ui,
                    &mut dirty,
                    &mut s.torrents_share,
                    "Keep sharing when finished",
                    Some("Off: uploading stops as soon as a torrent is done"),
                );
                ui.add_space(4.0);
                ui.label(
                    RichText::new(
                        "Others in a torrent can see your internet address. Only download what \
                         you're allowed to.",
                    )
                    .small()
                    .color(pal.text3),
                );
            });
            card(ui, Some("Browser"), |ui| {
                switch_row(
                    ui,
                    &mut dirty,
                    &mut s.downloads_from_browser,
                    "Take over downloads from the browser",
                    Some("Files over 1 MB that don't need you to be signed in"),
                );
                ui.add_space(4.0);
                ui.label(
                    RichText::new(
                        "Needs Swift's browser extension. Set it up under Browser uploads. If \
                         you already have it, press \"Set up again\" there and then the reload \
                         button on the extension in your browser. It also adds \"Download with \
                         Swift\" to the right-click menu of links.",
                    )
                    .small()
                    .color(pal.text3),
                );
                if ui.button("Open Browser uploads").clicked() {
                    self.settings_ui.page = Page::Uploads;
                }
            });
        }
        if dirty {
            self.settings_dirty = true;
            self.downloads_configure();
            // The browser's helper reads the settings file.
            self.save_settings(false);
        }
    }
}

fn big_button(ui: &mut Ui, text: &str, on: bool) -> bool {
    let pal = theme::pal(ui);
    let b = egui::Button::new(
        RichText::new(text)
            .font(theme::semibold(14.0))
            .color(pal.on_accent),
    )
    .fill(pal.accent)
    .min_size(vec2(110.0, 34.0));
    ui.add_enabled(on, b).clicked()
}

/// The line under the name.
fn status(i: &Item, speed: f64) -> String {
    let got = fmt_size(i.got());
    let of = match i.total {
        Some(t) => format!("{got} of {}", fmt_size(t)),
        None => got,
    };
    match &i.state {
        State::Waiting => "Waiting".into(),
        State::Paused => format!("Paused  ·  {of}"),
        State::Failed(e) => e.clone(),
        State::Done => match &i.torrent {
            Some(t) if t.sharing => format!(
                "{}  ·  Sharing with {}  ·  {} sent",
                fmt_size(i.got()),
                people(t.peers),
                fmt_size(t.sent)
            ),
            _ => fmt_size(i.got()),
        },
        State::Active if i.torrent.as_ref().is_some_and(|t| t.checking) => {
            "Checking the files…".into()
        }
        State::Active if i.torrent.as_ref().is_some_and(|t| t.files.is_empty()) => {
            "Looking for the torrent…".into()
        }
        State::Active if i.torrent.as_ref().is_some_and(|t| t.peers == 0) => {
            format!("{of}  ·  Looking for others who have it…")
        }
        State::Active if i.got() == 0 => "Connecting…".into(),
        State::Active => {
            let mut s = of;
            if speed >= 1.0 {
                s += &format!("  ·  {}/s", fmt_size(speed as u64));
                if let Some(t) = i.total {
                    let left = t.saturating_sub(i.got()) as f64 / speed;
                    s += &format!("  ·  {} left", super::ops_ui::fmt_eta(left));
                }
            }
            if let Some(t) = &i.torrent {
                return format!("{s}  ·  {}", people(t.peers));
            }
            match i.connections() {
                0 | 1 => s,
                n => format!("{s}  ·  {n} connections"),
            }
        }
    }
}

fn people(n: usize) -> String {
    match n {
        1 => "1 person".into(),
        n => format!("{n} people"),
    }
}

fn item_row(ui: &mut Ui, i: &Item, speed: f64) -> Option<Do> {
    let pal = theme::pal(ui);
    let mut act = None;
    ui.horizontal(|ui| {
        ui.set_min_height(52.0);
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let tip = if i.state == State::Done {
                "Only from the list. The file stays."
            } else if i.torrent.is_some() {
                "Stops it and puts what's there in the Recycle Bin"
            } else {
                "Stops it and deletes the unfinished file"
            };
            if ui.button("Remove").on_hover_text(tip).clicked() {
                act = Some(Do::Remove(i.id));
            }
            if let Some(t) = &i.torrent {
                if t.sharing && ui.button("Stop sharing").clicked() {
                    act = Some(Do::StopSharing(i.id));
                }
                if i.state != State::Done && t.files.len() > 1 && ui.button("Files").clicked() {
                    act = Some(Do::Files(i.id));
                }
            }
            match &i.state {
                State::Done => {
                    if let Some(f) = &i.file {
                        if ui.button("Show in folder").clicked() {
                            act = Some(Do::Show(f.clone()));
                        }
                        if ui.button("Open").clicked() {
                            act = Some(Do::Open(f.clone()));
                        }
                    }
                }
                State::Active | State::Waiting => {
                    let b = ui.button("Pause");
                    let b = if i.can_resume() {
                        b
                    } else {
                        b.on_hover_text("This site can't resume: it would start over")
                    };
                    if b.clicked() {
                        act = Some(Do::Pause(i.id));
                    }
                }
                State::Paused => {
                    if ui.button("Resume").clicked() {
                        act = Some(Do::Resume(i.id));
                    }
                }
                State::Failed(_) => {
                    if ui.button("Try again").clicked() {
                        act = Some(Do::Resume(i.id));
                    }
                }
            }
            let (r, resp) =
                ui.allocate_exact_size(vec2(ui.available_width(), 52.0), Sense::hover());
            resp.on_hover_text(i.url.chars().take(300).collect::<String>());
            let done = i.state == State::Done;
            let bad = matches!(i.state, State::Failed(_));
            let ic =
                Rect::from_center_size(egui::pos2(r.left() + 12.0, r.center().y), vec2(20.0, 20.0));
            let tint = if done { pal.text3 } else { pal.accent };
            super::vector::draw(ui.painter(), ic, icons::line::DOWNLOAD, tint);
            let x = r.left() + 34.0;
            let text = |top: f32, h: f32| {
                Rect::from_min_max(
                    egui::pos2(x, r.top() + top),
                    egui::pos2(r.right() - 12.0, r.top() + top + h),
                )
            };
            let red = Color32::from_rgb(0xDC, 0x26, 0x26);
            let (a, b) = if done { (7.0, 27.0) } else { (3.0, 20.0) };
            super::view::paint_text(
                ui.painter(),
                text(a, 20.0),
                &i.name,
                egui::FontId::proportional(14.0),
                pal.text,
                false,
            );
            super::view::paint_text(
                ui.painter(),
                text(b, 18.0),
                &status(i, speed),
                egui::FontId::proportional(12.0),
                if bad { red } else { pal.text3 },
                false,
            );
            if !done {
                let track = text(42.0, 5.0);
                let f = match i.total {
                    Some(t) if t > 0 => (i.got() as f64 / t as f64) as f32,
                    _ => 0.0,
                };
                let round = CornerRadius::same(2);
                ui.painter().rect_filled(track, round, pal.hover);
                let col = match i.state {
                    State::Active => pal.accent,
                    State::Failed(_) => red,
                    _ => pal.text3,
                };
                let w = track.width() * f.clamp(0.0, 1.0);
                ui.painter().rect_filled(
                    Rect::from_min_size(track.min, vec2(w, track.height())),
                    round,
                    col,
                );
            }
        });
    });
    act
}
