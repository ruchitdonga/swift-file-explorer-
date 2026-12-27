//! The download manager's page and settings.

use super::settings_ui::{Page, card, row, rule, segmented, switch_row};
use super::{App, Msg, ToastKind, icons, pane::Location, theme};
use crate::downloads::{Item, Manager, State};
use crate::torrents;
use crate::util::fmt_size;
use eframe::egui::{self, Color32, CornerRadius, Rect, RichText, Sense, Ui, vec2};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

#[derive(Default)]
pub struct DlState {
    pub(super) mgr: Option<Manager>,
    /// Why there is no manager, and when we last tried.
    why: String,
    tried: Option<Instant>,
    /// What's typed in the link box.
    link: String,
    items: Vec<Item>,
    speeds: HashMap<u64, Speed>,
    files: Option<Choose>,
    /// Torrents whose question was put off, or announced already.
    later: HashSet<u64>,
    told: HashSet<u64>,
    /// The torrent whose details are shown.
    info: Option<u64>,
    /// A window for choosing a .torrent file is open.
    picking: bool,
}

/// Choosing the files of a torrent.
struct Choose {
    id: u64,
    on: Vec<bool>,
    find: String,
    /// It hasn't started yet: where to put it.
    to: Option<String>,
}

impl Choose {
    fn new(i: &Item) -> Option<Self> {
        let t = i.torrent.as_ref()?;
        let on = |n| t.only.as_ref().is_none_or(|o| o.contains(&n));
        Some(Self {
            id: i.id,
            on: (0..t.files.len()).map(on).collect(),
            find: String::new(),
            to: i.asks().then(|| i.dir.display().to_string()),
        })
    }
}

struct Speed {
    at: Instant,
    got: u64,
    now: f64,
    sent: u64,
    /// Upload.
    up: f64,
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
        let busy =
            |i: &&Item| i.state == State::Active || i.torrent.as_ref().is_some_and(|t| t.sharing);
        self.speeds
            .retain(|id, _| items.iter().filter(busy).any(|i| i.id == *id));
        for i in items.iter().filter(busy) {
            let got = i.got();
            let sent = i.torrent.as_ref().map_or(0, |t| t.sent);
            let s = self.speeds.entry(i.id).or_insert(Speed {
                at: Instant::now(),
                got,
                now: 0.0,
                sent,
                up: 0.0,
            });
            let t = s.at.elapsed().as_secs_f64();
            if t >= 0.5 {
                let mix = |old: f64, v: f64| if old == 0.0 { v } else { old * 0.7 + v * 0.3 };
                s.now = mix(s.now, got.saturating_sub(s.got) as f64 / t);
                s.up = mix(s.up, sent.saturating_sub(s.sent) as f64 / t);
                (s.at, s.got, s.sent) = (Instant::now(), got, sent);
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
    Info(u64),
    Check(u64),
    CopyLink(u64),
    SaveFile(u64),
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
        // A torrent's details arrived and it waits for a choice.
        let here = self.pane().loc == Location::Downloads;
        let items = &self.dl.items;
        self.dl.told.retain(|id| items.iter().any(|i| i.id == *id));
        self.dl.later.retain(|id| items.iter().any(|i| i.id == *id));
        let new = items
            .iter()
            .find(|i| i.asks() && !self.dl.told.contains(&i.id))
            .map(|i| (i.id, i.name.clone()));
        if let Some((id, name)) = new {
            self.dl.told.insert(id);
            if !here {
                let t = format!("{name} is ready: choose its files in Download manager");
                self.toast(ToastKind::Info, t);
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
            let bytes = |kb: u64| u32::try_from(kb.saturating_mul(1024)).unwrap_or(u32::MAX);
            m.configure_torrents(torrents::Config {
                down: bytes(s.torrents_limit_kb),
                up: bytes(s.torrents_upload_kb),
                share: s.torrents_share,
                ratio: s.torrents_ratio,
                fixed: torrents::Fixed {
                    peers: s.torrents_peers,
                    incoming: s.torrents_incoming,
                    trackers: torrents::tracker_list(&s.torrents_trackers),
                },
            });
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
        m.queue(url, &dir, self.settings.torrents_ask)?;
        m.tick();
        Ok(())
    }

    /// Choose files in a Swift window of its own; `msg` brings them, or none
    /// if it was cancelled. False if the window can't be opened.
    pub(super) fn pick_files(
        &mut self,
        title: &'static str,
        accept: &'static str,
        msg: fn(Vec<PathBuf>) -> Msg,
    ) -> bool {
        let Ok(exe) = std::env::current_exe() else {
            return false;
        };
        let (out, hwnd) = (self.out.clone(), self.hwnd);
        std::thread::Builder::new()
            .name("pick-files".into())
            .spawn(move || {
                let r = std::process::Command::new(exe)
                    .args(["--pick-dialog", "--title", title, "--accept", accept])
                    .args(["--owner", &hwnd.to_string()])
                    .stdin(std::process::Stdio::null())
                    .stderr(std::process::Stdio::null())
                    .output();
                let list = r.map(|o| {
                    String::from_utf8_lossy(&o.stdout)
                        .lines()
                        .filter(|l| !l.trim().is_empty())
                        .map(PathBuf::from)
                        .collect()
                });
                out.send(msg(list.unwrap_or_default()));
            })
            .is_ok()
    }

    /// .torrent files that were chosen, or dropped on the page.
    pub(super) fn add_torrent_files(&mut self, list: &[PathBuf]) {
        self.dl.picking = false;
        let torrent = |p: &&PathBuf| {
            crate::model::ext_of(&p.to_string_lossy()).eq_ignore_ascii_case("torrent")
        };
        if !list.is_empty() && !list.iter().any(|p| torrent(&p)) {
            self.toast(ToastKind::Info, "Only .torrent files can be added here");
        }
        for p in list.iter().filter(torrent).take(200) {
            if let Err(e) = self.add_download(&p.to_string_lossy()) {
                self.toast(ToastKind::Error, e);
                break;
            }
        }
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
        if self.dl.files.is_none() && self.dl.info.is_none() {
            let dl = &self.dl;
            let next = dl
                .items
                .iter()
                .find(|i| i.asks() && !dl.later.contains(&i.id))
                .and_then(Choose::new);
            self.dl.files = next;
        }
        let ctx = ui.ctx().clone();
        self.torrent_files_ui(&ctx);
        self.torrent_info_ui(&ctx);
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
        let (mut go, mut pick) = (false, false);
        card(ui, None, |ui| {
            ui.horizontal(|ui| {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let some = !self.dl.link.trim().is_empty();
                    go = big_button(ui, "Download", some);
                    let b = egui::Button::new("Torrent file…").min_size(vec2(0.0, 34.0));
                    pick = ui
                        .add_enabled(!self.dl.picking, b)
                        .on_hover_text("Open .torrent files. You can also drop them on this page")
                        .clicked();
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
        if pick {
            self.dl.picking = self.pick_files("Download manager", ".torrent", Msg::TorrentFiles);
        }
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
                    RichText::new("Nothing here yet. Copy a link and press Ctrl+V, or drop a .torrent file here.")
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
                    let speed = self
                        .dl
                        .speeds
                        .get(&i.id)
                        .map_or((0.0, 0.0), |s| (s.now, s.up));
                    ui.push_id(i.id, |ui| {
                        if let Some(d) = item_row(ui, i, speed) {
                            act = Some(d);
                        }
                    });
                }
            });
            if title == "Downloading"
                && list.len() > 1
                && let Some(m) = &self.dl.mgr
            {
                ui.horizontal(|ui| {
                    if ui.button("Pause all").clicked() {
                        list.iter().for_each(|i| m.pause(i.id));
                    }
                    if ui.button("Resume all").clicked() {
                        list.iter()
                            .filter(|i| i.state == State::Paused)
                            .for_each(|i| m.resume(i.id));
                    }
                });
            }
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
                self.dl.files = t.and_then(Choose::new);
            }
            Some(Do::Info(id)) => self.dl.info = Some(id),
            Some(Do::Check(id)) => m.check_again(id),
            Some(Do::CopyLink(id)) => {
                let t = self.dl.items.iter().find(|i| i.id == id);
                if let Some(l) = t.and_then(Item::magnet) {
                    ui.ctx().copy_text(l);
                    self.toast(ToastKind::Info, "Magnet link copied");
                }
            }
            Some(Do::SaveFile(id)) => {
                let t = self.dl.items.iter().find(|i| i.id == id);
                let from = t.and_then(|i| {
                    let h = i.torrent.as_ref()?.hash()?;
                    let name = crate::downloads::safe_name(&format!("{}.torrent", i.name))?;
                    Some((m.details_file(h), name))
                });
                if let Some((from, name)) = from {
                    let to = crate::fs::paths::unique_path(&self.downloads_dir(), &name);
                    match std::fs::copy(from, &to) {
                        Ok(_) => self.toast(ToastKind::Info, format!("Saved {}", to.display())),
                        Err(e) => {
                            self.toast(ToastKind::Error, format!("Could not save it: {e}"));
                        }
                    }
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

    /// Which files of a torrent to get, and for a new one where to.
    fn torrent_files_ui(&mut self, ctx: &egui::Context) {
        let Some(c) = &mut self.dl.files else {
            return;
        };
        let id = c.id;
        let item = self.dl.items.iter().find(|i| i.id == id);
        let Some((i, t)) = item
            .filter(|i| i.state != State::Done && i.asks() == c.to.is_some())
            .and_then(|i| Some((i, i.torrent.as_ref()?)))
        else {
            self.dl.files = None;
            return;
        };
        let new = c.to.is_some();
        let (mut close, mut save, mut drop) = (false, false, false);
        let m = egui::Modal::new(egui::Id::unique("torrent-files"))
            .frame(egui::Frame::popup(&ctx.global_style()).inner_margin(18.0))
            .show(ctx, |ui| {
                let pal = theme::pal(ui);
                ui.set_width(560.0);
                let title = if new {
                    "Add torrent"
                } else {
                    "Files to download"
                };
                ui.label(RichText::new(title).font(theme::semibold(18.0)));
                ui.add(egui::Label::new(RichText::new(&i.name).color(pal.text2)).truncate());
                ui.add_space(8.0);
                if let Some(to) = &mut c.to {
                    ui.label(RichText::new("Save to").small().color(pal.text3));
                    ui.add(
                        egui::TextEdit::singleline(to)
                            .margin(egui::Margin::symmetric(8, 6))
                            .desired_width(f32::INFINITY),
                    );
                    ui.add_space(8.0);
                }
                let low = c.find.to_lowercase();
                let shown: Vec<usize> = (0..t.files.len())
                    .filter(|&n| low.is_empty() || t.files[n].0.to_lowercase().contains(&low))
                    .collect();
                if t.files.len() > 1 {
                    ui.horizontal(|ui| {
                        for (text, v) in [("All", true), ("None", false)] {
                            if ui.button(text).clicked() {
                                shown.iter().for_each(|&n| c.on[n] = v);
                            }
                        }
                        ui.add(
                            egui::TextEdit::singleline(&mut c.find)
                                .hint_text("Find a file")
                                .margin(egui::Margin::symmetric(8, 4))
                                .desired_width(200.0),
                        );
                    });
                    ui.add_space(6.0);
                }
                let h = 26.0;
                egui::ScrollArea::vertical()
                    .max_height(300.0)
                    .auto_shrink([false, true])
                    .show_rows(ui, h, shown.len(), |ui, range| {
                        for &n in &shown[range] {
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
                                                let on = &mut c.on[n];
                                                ui.checkbox(on, "");
                                                let r = ui.add(
                                                    egui::Label::new(name.as_str())
                                                        .truncate()
                                                        .sense(Sense::click()),
                                                );
                                                if r.clicked() {
                                                    *on = !*on;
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
                    .zip(&c.on)
                    .filter(|(_, on)| **on)
                    .map(|(f, _)| f.1)
                    .sum();
                let n = c.on.iter().filter(|on| **on).count();
                ui.horizontal(|ui| {
                    let text = format!("{n} of {} files  ·  {}", t.files.len(), fmt_size(size));
                    ui.label(RichText::new(text).color(pal.text2));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let there =
                            c.to.as_ref()
                                .is_none_or(|d| Path::new(d.trim()).is_absolute());
                        let text = if new { "Start" } else { "Save" };
                        save = big_button(ui, text, n > 0 && there);
                        if new {
                            close = ui.button("Later").clicked();
                            drop = ui.button("Don't download").clicked();
                        } else {
                            close = ui.button("Cancel").clicked();
                        }
                    });
                });
            });
        let only: Vec<usize> = (0..c.on.len()).filter(|n| c.on[*n]).collect();
        let to = c.to.as_ref().map(|d| PathBuf::from(d.trim()));
        close |= m.should_close();
        if let Some(m) = &self.dl.mgr {
            match to {
                _ if drop => m.remove(id),
                Some(d) if save => {
                    m.begin(id, &only, &d);
                    m.tick();
                }
                None if save => m.choose_files(id, only),
                _ => {}
            }
        }
        if close {
            self.dl.later.insert(id);
        }
        if save || close || drop {
            self.dl.files = None;
            self.dl.read();
        }
    }

    /// Everything about one torrent.
    fn torrent_info_ui(&mut self, ctx: &egui::Context) {
        let Some(id) = self.dl.info else { return };
        let item = self.dl.items.iter().find(|i| i.id == id);
        let Some((i, t)) = item.and_then(|i| Some((i, i.torrent.as_ref()?))) else {
            self.dl.info = None;
            return;
        };
        let (down, up) = self
            .dl
            .speeds
            .get(&id)
            .map_or((0.0, 0.0), |s| (s.now, s.up));
        let mut close = false;
        let m = egui::Modal::new(egui::Id::unique("torrent-info"))
            .frame(egui::Frame::popup(&ctx.global_style()).inner_margin(18.0))
            .show(ctx, |ui| {
                let pal = theme::pal(ui);
                ui.set_width(560.0);
                ui.add(
                    egui::Label::new(RichText::new(&i.name).font(theme::semibold(18.0))).truncate(),
                );
                ui.add_space(10.0);
                let total = i.total.unwrap_or(0);
                let ratio = if total > 0 {
                    t.sent as f64 / total as f64
                } else {
                    0.0
                };
                let folder = t.folder().unwrap_or(&i.dir).display().to_string();
                let chosen = t.only.as_ref().map_or(t.files.len(), Vec::len);
                let rate = |v: f64| format!("{}/s", fmt_size(v as u64));
                let mut rows = vec![
                    ("Size", fmt_size(total)),
                    ("Files", format!("{chosen} of {}", t.files.len())),
                    (
                        "Downloaded",
                        format!("{}  ·  {}", fmt_size(i.got()), rate(down)),
                    ),
                    ("Uploaded", format!("{}  ·  {}", fmt_size(t.sent), rate(up))),
                    ("Sent back", format!("{ratio:.2} times its size")),
                    (
                        "Connected",
                        format!("{}, {} found", people(t.peers), t.found),
                    ),
                    ("Folder", folder),
                    ("Hash", t.hash().unwrap_or("").to_string()),
                ];
                if !t.trackers.is_empty() {
                    let some: Vec<&str> = t.trackers.iter().take(8).map(String::as_str).collect();
                    let more = match t.trackers.len() - some.len() {
                        0 => String::new(),
                        n => format!("\nand {n} more"),
                    };
                    rows.push(("Trackers", some.join("\n") + &more));
                }
                egui::Grid::new("torrent-info-rows")
                    .num_columns(2)
                    .spacing(vec2(18.0, 7.0))
                    .show(ui, |ui| {
                        for (a, b) in rows {
                            ui.label(RichText::new(a).color(pal.text3));
                            ui.add(egui::Label::new(b).wrap().selectable(true));
                            ui.end_row();
                        }
                    });
                ui.add_space(12.0);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Min), |ui| {
                    close = big_button(ui, "Close", true);
                });
            });
        if close || m.should_close() {
            self.dl.info = None;
        }
    }

    /// Settings › Downloads.
    pub(super) fn downloads_page(&mut self, ui: &mut Ui) {
        let pal = theme::pal(ui);
        // What's typed is applied when the box is left.
        let (mut dirty, mut typed) = (false, false);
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
                    Some("For all downloads together. Torrents have their own"),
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
                switch_row(
                    ui,
                    &mut dirty,
                    &mut s.torrents_ask,
                    "Ask before a torrent starts",
                    Some("Choose which files to get, and where to"),
                );
                rule(ui);
                row(ui, "Download limit", None, |ui| {
                    dirty |= segmented(
                        ui,
                        &mut s.torrents_limit_kb,
                        &[
                            (0, "Off"),
                            (1024, "1 MB/s"),
                            (5 * 1024, "5 MB/s"),
                            (20 * 1024, "20 MB/s"),
                        ],
                    );
                });
                rule(ui);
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
                if s.torrents_share {
                    rule(ui);
                    row(
                        ui,
                        "Stop sharing after",
                        Some("How much was sent, compared with its size"),
                        |ui| {
                            dirty |= segmented(
                                ui,
                                &mut s.torrents_ratio,
                                &[(100, "1×"), (200, "2×"), (500, "5×"), (0, "Never")],
                            );
                        },
                    );
                }
                rule(ui);
                row(
                    ui,
                    "Connections per torrent",
                    Some("Fewer is easier on a slow router"),
                    |ui| {
                        dirty |= segmented(
                            ui,
                            &mut s.torrents_peers,
                            &[(32, "32"), (64, "64"), (128, "128"), (256, "256")],
                        );
                    },
                );
                rule(ui);
                switch_row(
                    ui,
                    &mut dirty,
                    &mut s.torrents_incoming,
                    "Let others connect to you",
                    Some(
                        "Can be faster when few people have it. Windows asks about the \
                         firewall, and Swift asks your router to open a port",
                    ),
                );
                rule(ui);
                ui.label("Extra trackers");
                ui.label(
                    RichText::new("Help to find more people. One address per line")
                        .small()
                        .color(pal.text3),
                );
                ui.add_space(4.0);
                let e = ui.add(
                    egui::TextEdit::multiline(&mut s.torrents_trackers)
                        .hint_text("udp://tracker.example:1337/announce")
                        .desired_rows(2)
                        .desired_width(f32::INFINITY),
                );
                typed = e.changed();
                dirty |= e.lost_focus();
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
        self.settings_dirty |= typed;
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
fn status(i: &Item, (speed, up): (f64, f64)) -> String {
    let up = if up >= 1.0 {
        format!("  ·  sending {}/s", fmt_size(up as u64))
    } else {
        String::new()
    };
    let got = fmt_size(i.got());
    let of = match i.total {
        Some(t) => format!("{got} of {}", fmt_size(t)),
        None => got,
    };
    match &i.state {
        State::Waiting => "Waiting".into(),
        State::Paused if i.asks() => format!(
            "{}  ·  Waiting for you to choose its files",
            i.total.map_or(String::new(), fmt_size)
        ),
        State::Paused => format!("Paused  ·  {of}"),
        State::Failed(e) => e.clone(),
        State::Done => match &i.torrent {
            Some(t) if t.sharing => format!(
                "{}  ·  Sharing with {}  ·  {} sent{up}",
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
                return format!("{s}  ·  {}{up}", people(t.peers));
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

fn item_row(ui: &mut Ui, i: &Item, speed: (f64, f64)) -> Option<Do> {
    let pal = theme::pal(ui);
    let mut act = None;
    ui.horizontal(|ui| {
        ui.set_min_height(52.0);
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let tip = if i.state == State::Done {
                "Only from the list. The file stays."
            } else if i.torrent.is_some() && i.file.is_some() {
                "Stops it. The files stay."
            } else if i.torrent.is_some() {
                "Stops it and puts what's there in the Recycle Bin"
            } else {
                "Stops it and deletes the unfinished file"
            };
            if ui.button("Remove").on_hover_text(tip).clicked() {
                act = Some(Do::Remove(i.id));
            }
            if let Some(t) = i.torrent.as_ref().filter(|t| !t.files.is_empty()) {
                ui.menu_button("More", |ui| {
                    ui.set_min_width(190.0);
                    let mut item = |ui: &mut Ui, text: &str, tip: &str, d: Do| {
                        let b = ui.button(text);
                        let b = if tip.is_empty() {
                            b
                        } else {
                            b.on_hover_text(tip)
                        };
                        if b.clicked() {
                            act = Some(d);
                            ui.close();
                        }
                    };
                    item(ui, "Details", "", Do::Info(i.id));
                    if let Some(p) = t.folder().filter(|_| i.state != State::Done) {
                        item(ui, "Open its folder", "", Do::Open(p.to_path_buf()));
                    }
                    item(ui, "Copy magnet link", "", Do::CopyLink(i.id));
                    item(
                        ui,
                        "Save .torrent file",
                        "In the folder for downloads",
                        Do::SaveFile(i.id),
                    );
                    if t.folder().is_some() {
                        item(
                            ui,
                            "Check files again",
                            "Gets missing or damaged parts again",
                            Do::Check(i.id),
                        );
                    }
                });
            }
            if let Some(t) = &i.torrent {
                if t.sharing && ui.button("Stop sharing").clicked() {
                    act = Some(Do::StopSharing(i.id));
                }
                if i.state != State::Done
                    && !i.asks()
                    && t.files.len() > 1
                    && ui.button("Files").clicked()
                {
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
                State::Paused if i.asks() => {
                    if ui.button("Choose files").clicked() {
                        act = Some(Do::Files(i.id));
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
