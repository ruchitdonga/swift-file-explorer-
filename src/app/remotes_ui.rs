//! Other cloud drives through rclone (OneDrive, Dropbox, Box, SFTP, S3...):
//! every remote in rclone's config can be mounted like Google Drive. These
//! mounts count as cloud volumes, so search never reads their files.

use super::{App, Msg, ToastKind};
use crate::gdrive::{self, Status};
use crate::settings::GDriveSettings;
use eframe::egui::{self, RichText, Ui};
use std::collections::HashMap;
use std::path::PathBuf;

/// A folder on a mounted cloud drive, as rclone sees it.
pub(super) struct UploadRoute {
    pub exe: PathBuf,
    /// `remote:folder/sub`
    pub remote_dir: String,
    mounts: Vec<PathBuf>,
    /// The mount's manager, to make it notice the new files.
    mount: Option<crossbeam_channel::Sender<gdrive::Cmd>>,
}

/// Upper case, to compare Windows paths ("z:" is "Z:").
fn norm(p: &std::path::Path) -> PathBuf {
    PathBuf::from(p.to_string_lossy().to_uppercase())
}

impl Remotes {
    /// Ask every mount to stop (doesn't wait).
    pub fn quit_all(&self) {
        for h in self.handles.values() {
            h.send(gdrive::Cmd::Quit);
        }
    }
}

impl UploadRoute {
    /// After uploading: the mounted drive still shows its old listing of
    /// the folder until told to look again. Waits (a few seconds at most).
    pub fn refresh_mount(&self) {
        let Some(tx) = &self.mount else { return };
        let dir = self.remote_dir.split_once(':').map_or("", |(_, d)| d);
        let (done, wait) = crossbeam_channel::bounded(1);
        if tx.send(gdrive::Cmd::Forget(dir.into(), done)).is_ok() {
            let _ = wait.recv_timeout(std::time::Duration::from_secs(8));
        }
    }

    /// Only files that aren't on a cloud drive themselves.
    pub fn takes(&self, sources: &[PathBuf]) -> bool {
        !sources.is_empty()
            && !sources
                .iter()
                .any(|s| self.mounts.iter().any(|m| norm(s).starts_with(norm(m))))
    }
}

/// Account name -> (total, free) bytes, `None` when unknown.
type AboutMap = std::sync::Arc<std::sync::Mutex<HashMap<String, Option<(u64, u64)>>>>;

#[derive(Default)]
pub struct Remotes {
    handles: HashMap<String, gdrive::Handle>,
    status: HashMap<String, Status>,
    connecting: bool,
    /// Set by the sign-in's Cancel button.
    cancel: Option<std::sync::Arc<std::sync::atomic::AtomicBool>>,
    /// "Sign out" clicked for this remote: waiting for the confirmation.
    confirm_remove: Option<String>,
    /// Optional name for the next account ("work", "personal"…).
    new_name: String,
    /// "Google Drive…" clicked without an own client ID: offer one first.
    google_ask: bool,
    /// Set by the worker when a Google sign-in was rate-limited or given up.
    google_limited: std::sync::Arc<std::sync::atomic::AtomicBool>,
    /// Each account's storage from `rclone about` (read only): (total,
    /// free), `None` when the provider doesn't say. Missing = not asked yet.
    about: AboutMap,
    /// Drive letter each account got (Windows), kept for the session so
    /// it never drifts to another letter while mounted.
    letters: HashMap<String, char>,
    /// Control port each account got, kept for the session: the list order
    /// changes when accounts are added or signed out.
    ports: HashMap<String, u16>,
    /// rclone's latest mount error per account.
    detail: HashMap<String, String>,
    /// "Test account" results per account (None while running).
    tests: std::sync::Arc<std::sync::Mutex<HashMap<String, Option<String>>>>,
}

/// Providers offered for one-click connect (rclone backend type). Each
/// Connect adds another account, so several of the same kind are fine.
const PROVIDERS: [(&str, &str); 5] = [
    ("Google Drive", "drive"),
    ("OneDrive", "onedrive"),
    ("Dropbox", "dropbox"),
    ("Box", "box"),
    ("pCloud", "pcloud"),
];

/// A remote name from what the user typed: letters, digits, - and _.
pub fn clean_name(s: &str) -> String {
    s.trim()
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '-'
            }
        })
        .collect::<String>()
        .trim_matches('-')
        .to_string()
}

/// A control port after `first` (the main Google Drive's) that no other
/// account has and nothing listens on, trying the account's own place first.
fn free_port(first: u16, idx: usize, taken: &[u16]) -> u16 {
    let nth = |i: usize| first.wrapping_add(1 + i as u16);
    (idx..idx + 200)
        .map(nth)
        .find(|p| {
            *p > 1023
                && !taken.contains(p)
                && std::net::TcpListener::bind(("127.0.0.1", *p)).is_ok()
        })
        .unwrap_or_else(|| nth(idx))
}

#[test]
fn accounts_never_share_a_port() {
    let busy = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let p = busy.local_addr().unwrap().port();
    assert_ne!(free_port(p.wrapping_sub(1), 0, &[]), p);
    let a = free_port(41000, 1, &[]);
    assert_ne!(free_port(41000, 1, &[a]), a);
}

/// The first free name: `base`, then base2, base3…
pub fn free_name(base: &str, taken: &[String]) -> String {
    (1..)
        .map(|i| {
            if i == 1 {
                base.to_string()
            } else {
                format!("{base}{i}")
            }
        })
        .find(|n| !taken.iter().any(|t| t.eq_ignore_ascii_case(n)))
        .unwrap_or_else(|| base.to_string())
}

impl App {
    /// Mount settings for another remote: next free drive letter (Windows)
    /// or ~/CloudDrives/<name>, its own rc port, Google's cache size.
    fn remote_settings(&mut self, name: &str, idx: usize) -> GDriveSettings {
        let letter = match self.remotes.letters.get(name) {
            Some(l) => *l,
            None => {
                // Free letters right now (Windows' own list, not the
                // sidebar's, which may not be filled in yet at startup),
                // skipping the main Google Drive's and other accounts'.
                #[cfg(windows)]
                let mut used = crate::platform::windows::used_letters();
                #[cfg(not(windows))]
                let mut used: Vec<char> = Vec::new();
                used.extend(
                    self.drives
                        .iter()
                        .filter_map(|d| d.root.to_string_lossy().chars().next())
                        .map(|c| c.to_ascii_uppercase()),
                );
                used.extend(self.remotes.letters.values().copied());
                used.extend(self.settings.gdrive.letter.to_uppercase().chars().next());
                let l = ('H'..='Z').rev().find(|c| !used.contains(c)).unwrap_or('X');
                self.remotes.letters.insert(name.to_string(), l);
                l
            }
        };
        let first = self.settings.gdrive.rc_port;
        let taken: Vec<u16> = self.remotes.ports.values().copied().collect();
        let port = *self
            .remotes
            .ports
            .entry(name.to_string())
            .or_insert_with(|| free_port(first, idx, &taken));
        GDriveSettings {
            remote: name.to_string(),
            letter: letter.to_string(),
            mount_point: format!("~/CloudDrives/{name}"),
            cache_max: self.settings.gdrive.cache_max.clone(),
            mount_at_startup: false,
            configured: true,
            rc_port: port,
            volname: name.to_string(),
        }
    }

    /// Every rclone remote except the main Google Drive, in rclone's order
    /// (the index picks each one's own control port).
    pub(super) fn other_remotes(&self, d: &gdrive::Detect) -> Vec<String> {
        d.remotes
            .iter()
            .filter(|r| **r != self.settings.gdrive.remote)
            .cloned()
            .collect()
    }

    /// "90.2 TB used of 100 TB" for an account, asking rclone once (on a
    /// worker, read only) the first time it's shown.
    fn account_storage(&mut self, name: &str) -> Option<String> {
        let known = self.remotes.about.lock().ok()?.get(name).copied();
        match known {
            Some(Some((total, free))) => Some(format!(
                "{} used of {}  ·  {} free",
                crate::util::fmt_size(total.saturating_sub(free)),
                crate::util::fmt_size(total),
                crate::util::fmt_size(free)
            )),
            Some(None) => None,
            None => {
                let exe = self.gdrive.detect.as_ref()?.rclone.clone()?;
                if let Ok(mut m) = self.remotes.about.lock() {
                    m.insert(name.to_string(), None);
                }
                let (about, name, ctx) = (
                    self.remotes.about.clone(),
                    name.to_string(),
                    self.ctx.clone(),
                );
                let _ = std::thread::Builder::new()
                    .name("about".into())
                    .spawn(move || {
                        use gdrive::Runner;
                        let r = gdrive::RcloneRunner { exe };
                        let args: Vec<String> =
                            vec!["about".into(), format!("{name}:"), "--json".into()];
                        let v = r
                            .run(&args, &[], false, std::time::Duration::from_secs(30))
                            .ok()
                            .filter(|o| o.ok)
                            .and_then(|o| gdrive::parse_about(&o.stdout));
                        if let Ok(mut m) = about.lock() {
                            m.insert(name, v);
                        }
                        ctx.request_repaint();
                    });
                None
            }
        }
    }

    /// "Test account": a read-only listing of the account's top folders.
    fn remote_test(&mut self, name: &str) {
        let Some(exe) = self.gdrive.detect.as_ref().and_then(|d| d.rclone.clone()) else {
            return;
        };
        if let Ok(mut t) = self.remotes.tests.lock() {
            t.insert(name.to_string(), None);
        }
        let (tests, name, ctx) = (
            self.remotes.tests.clone(),
            name.to_string(),
            self.ctx.clone(),
        );
        let _ = std::thread::Builder::new()
            .name("remote-test".into())
            .spawn(move || {
                use gdrive::Runner;
                let r = gdrive::RcloneRunner { exe };
                let args: Vec<String> = vec![
                    "lsd".into(),
                    format!("{name}:"),
                    "--max-depth".into(),
                    "1".into(),
                ];
                let msg = match r.run(&args, &[], false, std::time::Duration::from_secs(45)) {
                    Ok(o) if o.ok => {
                        let n = o.stdout.lines().filter(|l| !l.trim().is_empty()).count();
                        format!(
                            "The account works ({} at the top). If it still won't \
                             mount, it's the mount: try it in a terminal.",
                            crate::util::count_of(n, "folder")
                        )
                    }
                    Ok(o) => format!(
                        "The account doesn't answer: {}",
                        o.stderr.lines().last().unwrap_or("unknown error")
                    ),
                    Err(e) => format!("The account doesn't answer: {e}"),
                };
                if let Ok(mut t) = tests.lock() {
                    t.insert(name, Some(msg));
                }
                ctx.request_repaint();
            });
    }

    /// Runs the mount in a visible terminal with rclone's messages shown
    /// (after unmounting Swift's own), so the real error can be read.
    fn remote_try_in_terminal(&mut self, name: &str, idx: usize) {
        let Some(exe) = self.gdrive.detect.as_ref().and_then(|d| d.rclone.clone()) else {
            return;
        };
        self.remote_unmount(name);
        let s = self.remote_settings(name, idx);
        let target = gdrive::mount_target(&s);
        let mut cmd = format!(
            "\"{}\" mount {name}: \"{}\" --vfs-cache-mode full -v",
            exe.display(),
            target.display()
        );
        if cfg!(windows) {
            cmd.push_str(" --network-mode");
            // Give Swift's own mount time to let go of the drive letter.
            cmd = format!("timeout /t 4 >nul & {cmd}");
        }
        match gdrive::run_in_terminal(&cmd) {
            Ok(()) => self.toast(
                ToastKind::Info,
                "rclone is mounting in the new window. Read its messages; close the window to stop it.",
            ),
            Err(_) => {
                self.ctx.copy_text(cmd);
                self.toast(
                    ToastKind::Info,
                    "Mount command copied: paste it in a terminal to see rclone's messages",
                );
            }
        }
    }

    /// Swift's mounted rclone drives: (mount path, remote name).
    pub(super) fn rclone_mounts(&self) -> Vec<(PathBuf, String)> {
        let mut v = Vec::new();
        if let Some(gdrive::Status::Mounted(p)) = &self.gdrive.status {
            v.push((p.clone(), self.settings.gdrive.remote.clone()));
        }
        for (name, st) in &self.remotes.status {
            if let gdrive::Status::Mounted(p) = st {
                v.push((p.clone(), name.clone()));
            }
        }
        v
    }

    /// When `dest` is inside one of Swift's rclone drives: how to upload
    /// there directly.
    pub(super) fn upload_route(&self, dest: &std::path::Path) -> Option<UploadRoute> {
        let exe = self.gdrive.detect.as_ref()?.rclone.clone()?;
        let mounts = self.rclone_mounts();
        let (remote_dir, remote) = mounts.iter().find_map(|(m, remote)| {
            // Drive letters compare case-insensitively ("z:" is "Z:"):
            // rebuild the path on the mount's own spelling.
            if !norm(dest).starts_with(norm(m)) {
                return None;
            }
            let (ms, ds) = (m.to_string_lossy(), dest.to_string_lossy());
            let rest = ds.get(ms.len()..)?;
            let fixed = PathBuf::from(format!("{ms}{rest}"));
            Some((gdrive::remote_path(m, remote, &fixed)?, remote.clone()))
        })?;
        let handle = if remote == self.settings.gdrive.remote {
            self.gdrive.handle.as_ref()
        } else {
            self.remotes.handles.get(&remote)
        };
        Some(UploadRoute {
            exe,
            remote_dir,
            mount: handle.map(gdrive::Handle::sender),
            mounts: mounts.into_iter().map(|(m, _)| m).collect(),
        })
    }

    pub(super) fn remote_mount(&mut self, name: &str, idx: usize) {
        let Some(exe) = self.gdrive.detect.as_ref().and_then(|d| d.rclone.clone()) else {
            self.toast(ToastKind::Error, "rclone was not found");
            return;
        };
        let s = self.remote_settings(name, idx);
        if !cfg!(windows) {
            let _ = std::fs::create_dir_all(gdrive::mount_target(&s));
        }
        let out = self.out.clone();
        let tag = name.to_string();
        let h = self
            .remotes
            .handles
            .entry(name.to_string())
            .or_insert_with(|| {
                gdrive::spawn_manager(Box::new(gdrive::RcloneRunner { exe }), move |e| {
                    out.send(Msg::Remote(tag.clone(), e))
                })
            });
        h.send(gdrive::Cmd::Mount(s));
    }

    fn remote_unmount(&mut self, name: &str) {
        if let Some(h) = self.remotes.handles.get(name) {
            h.send(gdrive::Cmd::Unmount);
        }
    }

    pub(super) fn on_remote_event(&mut self, name: String, e: gdrive::Event) {
        match e {
            gdrive::Event::Status(s) => {
                // Storage it couldn't tell before: ask again.
                if matches!(s, Status::Mounted(_))
                    && let Ok(mut m) = self.remotes.about.lock()
                    && m.get(&name) == Some(&None)
                {
                    m.remove(&name);
                }
                self.remotes.status.insert(name, s);
            }
            gdrive::Event::Toast { error, text } => self.toast(
                if error {
                    ToastKind::Error
                } else {
                    ToastKind::Info
                },
                text,
            ),
            gdrive::Event::Quota { .. } => {}
            gdrive::Event::Detail(d) => {
                self.remotes.detail.insert(name, d);
            }
        }
    }

    /// `rclone config create <name> <type>`: rclone opens the provider's
    /// sign-in page; the token stays in rclone's config, never in Swift.
    fn remote_connect(&mut self, label: &str, kind: &str) {
        let Some(exe) = self.gdrive.detect.as_ref().and_then(|d| d.rclone.clone()) else {
            return;
        };
        if !self.sign_in_can_start() {
            return;
        }
        let existing = self
            .gdrive
            .detect
            .as_ref()
            .map(|d| d.remotes.clone())
            .unwrap_or_default();
        let typed = clean_name(&self.remotes.new_name);
        let base = if typed.is_empty() {
            // Google's rclone type is "drive"; call its remotes gdrive2…
            if kind == "drive" {
                "gdrive".to_string()
            } else {
                kind.to_string()
            }
        } else {
            typed
        };
        let mut taken = existing.clone();
        taken.push(self.settings.gdrive.remote.clone());
        let name = free_name(&base, &taken);
        self.remotes.new_name.clear();
        // More Google accounts: full Drive access, and the user's own
        // client ID when they entered one (avoids Google's shared limit).
        let mut extra: Vec<String> = Vec::new();
        if kind == "drive" {
            extra.push("scope=drive".into());
            if !self.gdrive.client_id.trim().is_empty()
                && !self.gdrive.client_secret.trim().is_empty()
            {
                extra.push(format!("client_id={}", self.gdrive.client_id.trim()));
                extra.push(format!(
                    "client_secret={}",
                    self.gdrive.client_secret.trim()
                ));
            }
        }
        self.remotes.connecting = true;
        let cancel = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        self.remotes.cancel = Some(cancel.clone());
        let (out, label) = (self.out.clone(), label.to_string());
        let kind = kind.to_string();
        let shared_google = kind == "drive" && extra.len() == 1;
        let limited = self.remotes.google_limited.clone();
        let _ = std::thread::Builder::new()
            .name("remote-connect".into())
            .spawn(move || {
                use gdrive::Runner;
                let r = gdrive::RcloneRunner { exe };
                // Swift's list may be old (an account added in a terminal):
                // never sign in over an account that exists.
                let there = r
                    .run(
                        &["listremotes".to_string()],
                        &[],
                        false,
                        std::time::Duration::from_secs(20),
                    )
                    .is_ok_and(|o| {
                        o.stdout
                            .lines()
                            .any(|l| l.trim().trim_end_matches(':').eq_ignore_ascii_case(&name))
                    });
                if there {
                    out.send(Msg::Toast(
                        ToastKind::Error,
                        format!("There is already an account called \"{name}\". Try again."),
                    ));
                    out.send(Msg::RemoteConnected);
                    return;
                }
                let mut args: Vec<String> =
                    vec!["config".into(), "create".into(), name.clone(), kind];
                args.extend(extra);
                args.push("--non-interactive".into());
                // rclone asks its setup questions one by one (web sign-in,
                // OneDrive's "which drive"...): answer each with its default.
                // stdout holds only the questions; it is parsed, never logged.
                let mut res: Result<(), String> = Err("rclone did not finish".into());
                for _ in 0..12 {
                    let step = r
                        .run_cancellable(
                            &args,
                            &[],
                            false,
                            std::time::Duration::from_secs(600),
                            &cancel,
                        )
                        .and_then(|o| {
                            if o.ok {
                                gdrive::next_step(&o.stdout)
                            } else {
                                Err(o.stderr.lines().last().unwrap_or("failed").to_string())
                            }
                        });
                    match step {
                        Ok(None) => {
                            res = Ok(());
                            break;
                        }
                        Ok(Some((state, answer))) => {
                            args = gdrive::continue_args(&name, &state, &answer);
                        }
                        Err(e) => {
                            res = Err(e);
                            break;
                        }
                    }
                }
                // Signed in for real? A read-only look at the account.
                if res.is_ok() {
                    let about: Vec<String> =
                        vec!["about".into(), format!("{name}:"), "--json".into()];
                    res = match r.run(&about, &[], true, std::time::Duration::from_secs(60)) {
                        Ok(o) if o.ok => Ok(()),
                        Ok(o) => Err(format!(
                            "signed in, but the account can't be read: {}",
                            o.stderr.lines().last().unwrap_or("unknown error")
                        )),
                        Err(e) => Err(e),
                    };
                }
                if shared_google
                    && res
                        .as_ref()
                        .is_err_and(|e| e == gdrive::CANCELLED || gdrive::rate_limited(e))
                {
                    limited.store(true, std::sync::atomic::Ordering::Relaxed);
                }
                if res.is_err() {
                    // Never leave a half-made remote that looks connected.
                    let _ = r.run(
                        &gdrive::delete_args(&name),
                        &[],
                        true,
                        std::time::Duration::from_secs(20),
                    );
                }
                let (kind, text) = match res {
                    Ok(()) => (
                        ToastKind::Info,
                        format!("{label} connected as \"{name}\". Click Mount to use it."),
                    ),
                    Err(e) if e == gdrive::CANCELLED => {
                        (ToastKind::Info, format!("{label} sign-in cancelled"))
                    }
                    Err(e) if gdrive::rate_limited(&e) => (
                        ToastKind::Error,
                        format!(
                            "{label} limited rclone's shared sign-in. For Google, enter your own \
                             client ID in the Google Drive section first, then connect again."
                        ),
                    ),
                    Err(e) => (ToastKind::Error, format!("Connecting {label} failed: {e}")),
                };
                out.send(Msg::Toast(kind, text));
                out.send(Msg::RemoteConnected);
            });
    }

    /// Another Google account: rclone's shared sign-in app is often
    /// rate-limited by Google ("Error 403: rate_limit_exceeded"), above all
    /// for a second account. Your own client ID avoids that.
    fn google_client_panel(&mut self, ui: &mut Ui) {
        let pal = super::theme::pal(ui);
        egui::Frame::new()
            .fill(pal.field)
            .corner_radius(8)
            .inner_margin(egui::Margin::same(10))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.label(
                    RichText::new("Another Google account")
                        .strong()
                        .color(pal.text),
                );
                ui.label(
                    "Google limits rclone's shared sign-in app (\"rate_limit_exceeded\"), \
                     most often for a second account. With your own free client ID \
                     (about 5 minutes) it works every time:",
                );
                for step in [
                    "1. Google Cloud Console: create a project, then enable \"Google Drive API\".",
                    "2. OAuth consent screen: External; add your Google accounts under Test users.",
                    "3. Credentials › Create credentials › OAuth client ID › Desktop app.",
                    "4. Paste the Client ID and secret here and connect.",
                ] {
                    ui.label(RichText::new(step).color(pal.text2));
                }
                egui::Grid::new("more-gd-client").num_columns(2).show(ui, |ui| {
                    ui.label("Client ID");
                    ui.add(
                        egui::TextEdit::singleline(&mut self.gdrive.client_id)
                            .hint_text("….apps.googleusercontent.com")
                            .desired_width(300.0),
                    );
                    ui.end_row();
                    ui.label("Client secret");
                    ui.add(
                        egui::TextEdit::singleline(&mut self.gdrive.client_secret)
                            .password(true)
                            .desired_width(300.0),
                    );
                    ui.end_row();
                });
                ui.horizontal_wrapped(|ui| {
                    let own = !self.gdrive.client_id.trim().is_empty()
                        && !self.gdrive.client_secret.trim().is_empty();
                    if ui
                        .add_enabled(own, egui::Button::new("Connect with my client ID"))
                        .clicked()
                    {
                        self.remotes.google_ask = false;
                        self.remote_connect("Google Drive", "drive");
                    }
                    if ui.button("Open Google Cloud Console").clicked() {
                        let _ = opener::open("https://console.cloud.google.com/apis/credentials");
                    }
                    if ui
                        .button("Try rclone's shared app")
                        .on_hover_text("May work when Google isn't limiting it right now")
                        .clicked()
                    {
                        self.remotes.google_ask = false;
                        self.remote_connect("Google Drive", "drive");
                    }
                    if ui.button("Close").clicked() {
                        self.remotes.google_ask = false;
                    }
                });
                ui.label(
                    RichText::new(
                        "If Google shows the limit page in your browser, close it and press \
                         Cancel here. Swift doesn't save these: rclone keeps them with the sign-in.",
                    )
                    .small()
                    .color(pal.text3),
                );
            });
    }

    pub(super) fn on_remote_connected(&mut self) {
        if self
            .remotes
            .google_limited
            .swap(false, std::sync::atomic::Ordering::Relaxed)
        {
            // Google blocked (or the user gave up on) the shared sign-in:
            // offer the own client ID right here.
            self.remotes.google_ask = true;
        }
        self.remotes.connecting = false;
        self.remotes.cancel = None;
        self.gdrive_detect(false);
    }

    /// Only one sign-in at a time, and only when rclone's sign-in port is
    /// free (otherwise the browser's answer can't reach the new one).
    pub(super) fn sign_in_can_start(&mut self) -> bool {
        if self.remotes.connecting || self.gdrive_connecting() {
            self.toast(
                ToastKind::Info,
                "Another sign-in is still running: finish it or press Cancel first",
            );
            return false;
        }
        if !gdrive::auth_port_free() {
            self.toast(
                ToastKind::Error,
                format!(
                    "Port {} is busy: another rclone is still waiting for a sign-in. \
                     Close it (or wait a minute), then try again.",
                    gdrive::AUTH_PORT
                ),
            );
            return false;
        }
        true
    }

    /// Sign out of another remote: unmount, then delete it from rclone.
    fn remote_remove(&mut self, name: &str) {
        let Some(exe) = self.gdrive.detect.as_ref().and_then(|d| d.rclone.clone()) else {
            return;
        };
        self.remote_unmount(name);
        let (out, name) = (self.out.clone(), name.to_string());
        let _ = std::thread::Builder::new()
            .name("remote-remove".into())
            .spawn(move || {
                use gdrive::Runner;
                std::thread::sleep(std::time::Duration::from_millis(800));
                let r = gdrive::RcloneRunner { exe };
                let ok = r
                    .run(
                        &gdrive::delete_args(&name),
                        &[],
                        true,
                        std::time::Duration::from_secs(20),
                    )
                    .is_ok_and(|o| o.ok);
                out.send(Msg::Toast(
                    if ok {
                        ToastKind::Info
                    } else {
                        ToastKind::Error
                    },
                    if ok {
                        format!("Signed out of \"{name}\"")
                    } else {
                        format!("Could not sign out of \"{name}\"")
                    },
                ));
                out.send(Msg::RemoteConnected);
            });
    }

    /// Settings section, under Google Drive.
    pub(super) fn remotes_settings(&mut self, ui: &mut Ui) {
        let Some(d) = self.gdrive.detect.clone() else {
            return;
        };
        if d.rclone.is_none() {
            return;
        }
        ui.label(
            RichText::new(
                "Add as many accounts as you like: more Google Drives, OneDrive, Dropbox, Box, pCloud, \
                 and anything else set up in rclone. Each gets its own drive. Search never downloads \
                 their files.",
            )
            .small(),
        );
        let others = self.other_remotes(&d);
        let mut mount = None;
        let mut unmount = None;
        let mut remove = None;
        let mut test_req: Option<String> = None;
        let mut term_req: Option<(String, usize)> = None;
        for (i, name) in others.iter().enumerate() {
            let status = self
                .remotes
                .status
                .get(name)
                .cloned()
                .unwrap_or(Status::Unmounted);
            ui.horizontal(|ui| {
                let (r, _) = ui.allocate_exact_size(egui::vec2(10.0, 10.0), egui::Sense::hover());
                ui.painter().circle_filled(
                    r.center(),
                    4.0,
                    super::gdrive_ui::dot_color(status.dot()),
                );
                ui.label(RichText::new(name).strong());
                let text = match &status {
                    Status::Unmounted | Status::NotSetUp => "Not mounted".to_string(),
                    s => s.text(),
                };
                ui.label(RichText::new(text).small());
                if let Some(t) = self.account_storage(name) {
                    ui.label(RichText::new(t).small().color(super::theme::pal(ui).text3))
                        .on_hover_text(
                            "The account's own storage, as the provider reports it \
                             (for Google: drive.google.com/settings/storage).",
                        );
                }
                let mounted = matches!(status, Status::Mounted(_) | Status::Connecting { .. });
                if mounted {
                    if ui.small_button("Unmount").clicked() {
                        unmount = Some(name.clone());
                    }
                } else if ui
                    .add_enabled(d.fuse, egui::Button::new("Mount").small())
                    .clicked()
                {
                    mount = Some((name.clone(), i));
                }
                let mut auto = self.settings.cloud_auto_mount.contains(name);
                if ui
                    .checkbox(&mut auto, RichText::new("At startup").small())
                    .on_hover_text("Mount this account when Swift starts")
                    .changed()
                {
                    self.settings.cloud_auto_mount.retain(|n| n != name);
                    if auto {
                        self.settings.cloud_auto_mount.push(name.clone());
                    }
                    self.settings_dirty = true;
                }
                if self.remotes.confirm_remove.as_deref() == Some(name.as_str()) {
                    ui.label(RichText::new("Sign out? Your files stay online.").small());
                    if ui.small_button("Sign out").clicked() {
                        remove = Some(name.clone());
                    }
                    if ui.small_button("Cancel").clicked() {
                        self.remotes.confirm_remove = None;
                    }
                } else if ui
                    .small_button("Sign out…")
                    .on_hover_text(
                        "Unmount and remove this remote (and its saved sign-in) from rclone",
                    )
                    .clicked()
                {
                    self.remotes.confirm_remove = Some(name.clone());
                }
            });
            if !matches!(status, Status::Mounted(_)) {
                // Troubleshooting for an account that isn't mounted.
                ui.indent(("rtrouble", name.as_str()), |ui| {
                    let pal = super::theme::pal(ui);
                    if let Some(d) = self.remotes.detail.get(name).filter(|d| !d.is_empty()) {
                        ui.label(
                            RichText::new(format!("rclone says: {d}"))
                                .small()
                                .color(egui::Color32::from_rgb(0xDC, 0x26, 0x26)),
                        );
                    }
                    let result = self
                        .remotes
                        .tests
                        .lock()
                        .ok()
                        .and_then(|t| t.get(name).cloned());
                    ui.horizontal_wrapped(|ui| {
                        let running = matches!(result, Some(None));
                        if ui
                            .add_enabled(!running, egui::Button::new("Test account").small())
                            .on_hover_text(
                                "Lists the top folders of the account (read only), to tell a \
                                 sign-in problem apart from a mount problem",
                            )
                            .clicked()
                        {
                            test_req = Some(name.clone());
                        }
                        let term_label = if cfg!(windows) {
                            "Try in a terminal"
                        } else {
                            "Copy mount command"
                        };
                        if ui
                            .small_button(term_label)
                            .on_hover_text(
                                "Unmounts here, then runs the same mount in a visible window \
                                 with rclone's full messages, so you can see what goes wrong",
                            )
                            .clicked()
                        {
                            term_req = Some((name.clone(), i));
                        }
                        match &result {
                            Some(None) => {
                                ui.spinner();
                            }
                            Some(Some(r)) => {
                                ui.label(RichText::new(r).small().color(pal.text2));
                            }
                            None => {}
                        }
                    });
                });
            }
        }
        if others.is_empty() {
            ui.label(RichText::new("No other remotes yet.").small());
        }
        ui.horizontal_wrapped(|ui| {
            if self.remotes.connecting {
                ui.spinner();
                ui.label("Finish signing in in your browser…");
                if ui.button("Cancel").clicked()
                    && let Some(c) = &self.remotes.cancel
                {
                    c.store(true, std::sync::atomic::Ordering::Relaxed);
                }
            } else {
                ui.label("Add an account:");
                ui.add(
                    egui::TextEdit::singleline(&mut self.remotes.new_name)
                        .hint_text("name (optional)")
                        .desired_width(120.0),
                )
                .on_hover_text(
                    "e.g. work or personal; left empty, Swift picks gdrive2, onedrive2…",
                );
                let busy = self.gdrive_connecting();
                for (label, kind) in PROVIDERS {
                    if ui
                        .add_enabled(!busy, egui::Button::new(format!("{label}…")))
                        .clicked()
                    {
                        let own = !self.gdrive.client_id.trim().is_empty()
                            && !self.gdrive.client_secret.trim().is_empty();
                        if kind == "drive" && !own {
                            self.remotes.google_ask = true;
                        } else {
                            self.remote_connect(label, kind);
                        }
                    }
                }
            }
        });
        if self.remotes.google_ask && !self.remotes.connecting {
            self.google_client_panel(ui);
        }
        ui.label(
            RichText::new(
                "For SFTP, S3 and others, run `rclone config` in a terminal, then Re-check.",
            )
            .small(),
        );
        if let Some((n, i)) = mount {
            self.remote_mount(&n, i);
        }
        if let Some(n) = unmount {
            self.remote_unmount(&n);
        }
        if let Some(n) = test_req {
            self.remote_test(&n);
        }
        if let Some((n, i)) = term_req {
            self.remote_try_in_terminal(&n, i);
        }
        if let Some(n) = remove {
            self.remotes.confirm_remove = None;
            self.settings.cloud_auto_mount.retain(|x| x != &n);
            self.settings_dirty = true;
            // Another account may get this name later.
            self.remotes.detail.remove(&n);
            if let Ok(mut t) = self.remotes.tests.lock() {
                t.remove(&n);
            }
            if let Ok(mut m) = self.remotes.about.lock() {
                m.remove(&n);
            }
            self.remote_remove(&n);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn account_names() {
        assert_eq!(clean_name(" Work Drive! "), "Work-Drive");
        assert_eq!(clean_name("   "), "");
        let taken = vec!["gdrive".to_string(), "gdrive2".to_string()];
        assert_eq!(free_name("gdrive", &taken), "gdrive3");
        assert_eq!(free_name("work", &taken), "work");
        assert_eq!(free_name("GDRIVE", &taken), "GDRIVE3");
    }
}
