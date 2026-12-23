//! Google Drive section of Settings, the sidebar status dot, and the glue
//! between the UI and the `gdrive` manager thread. Every action here starts
//! from a click (or the "Mount at startup" option the user ticked).

use super::{App, Msg, ToastKind};
use crate::gdrive::{self, Detect, Dot, Status};
use egui::{Color32, RichText, Ui};

#[derive(Default)]
pub struct GDriveUi {
    pub status: Option<Status>,
    pub detect: Option<Detect>,
    pub detecting: bool,
    pub connecting: bool,
    pub handle: Option<gdrive::Handle>,
    /// Account storage (total, free) from `rclone about`.
    pub quota: Option<(u64, u64)>,
    quota_at: Option<std::time::Instant>,
    quota_busy: bool,
    /// Own Google OAuth client for "Connect" (not saved; rclone keeps it).
    pub client_id: String,
    pub client_secret: String,
    /// Set by the sign-in's Cancel button (stops rclone).
    cancel: Option<std::sync::Arc<std::sync::atomic::AtomicBool>>,
    /// "Sign out" was clicked once: waiting for the confirmation.
    confirm_signout: bool,
    signing_out: bool,
    /// A sign-in failed or was cancelled: show the own-client steps open.
    pub show_own_client: bool,
}

pub fn dot_color(d: Dot) -> Color32 {
    match d {
        Dot::Green => Color32::from_rgb(0x22, 0xC5, 0x5E),
        Dot::Amber => Color32::from_rgb(0xF5, 0x9E, 0x0B),
        Dot::Red => Color32::from_rgb(0xEF, 0x44, 0x44),
        Dot::Grey => Color32::from_gray(0x80),
    }
}

impl App {
    /// Current status, derived from detection when the manager hasn't
    /// reported anything yet.
    pub(super) fn gdrive_status(&self) -> Status {
        if let Some(s) = &self.gdrive.status
            && !matches!(s, Status::Unmounted)
        {
            return s.clone();
        }
        match &self.gdrive.detect {
            Some(d) if d.desktop_drive.is_some() => {
                Status::DesktopApp(d.desktop_drive.clone().unwrap_or_default())
            }
            Some(d) if d.remote_ok && d.signed_in == Some(false) => {
                Status::Error("Google sign-in didn't finish".into())
            }
            Some(d) if d.remote_ok => Status::Unmounted,
            _ if self.settings.gdrive.configured => Status::Unmounted,
            _ => Status::NotSetUp,
        }
    }

    /// Ask Google for the account's storage (`rclone about`, read-only)
    /// every 10 minutes while rclone is set up. Google Drive's drive letter
    /// reports the local cache disk instead, so this is the only real size.
    pub(super) fn gdrive_quota_tick(&mut self) {
        if !self.settings.gdrive.configured
            || self.gdrive.quota_busy
            || self
                .gdrive
                .quota_at
                .is_some_and(|t| t.elapsed() < std::time::Duration::from_secs(600))
        {
            return;
        }
        self.gdrive.quota_at = Some(std::time::Instant::now());
        self.gdrive.quota_busy = true;
        let (out, remote) = (self.out.clone(), self.settings.gdrive.remote.clone());
        let _ = std::thread::Builder::new()
            .name("gdrive-quota".into())
            .spawn(move || {
                let mut q = (0, 0);
                if let Some(exe) = crate::platform::which("rclone", &gdrive::rclone_dirs()) {
                    use gdrive::Runner;
                    let r = gdrive::RcloneRunner { exe };
                    let args = gdrive::about_args(&remote);
                    if let Ok(o) = r.run(&args, &[], false, std::time::Duration::from_secs(30))
                        && o.ok
                        && let Some(v) = gdrive::parse_about(&o.stdout)
                    {
                        q = v;
                    }
                }
                out.send(Msg::GDrive(gdrive::Event::Quota {
                    total: q.0,
                    free: q.1,
                }));
            });
    }

    /// Read-only detection on a worker. `auto` mounts afterwards when the
    /// user ticked "Mount at startup".
    pub(super) fn gdrive_detect(&mut self, auto: bool) {
        if self.gdrive.detecting {
            return;
        }
        self.gdrive.detecting = true;
        let (out, s, drives) = (
            self.out.clone(),
            self.settings.gdrive.clone(),
            self.drives.clone(),
        );
        let _ = std::thread::Builder::new()
            .name("gdrive-detect".into())
            .spawn(move || {
                let d = gdrive::detect(&s, &drives, None);
                out.send(Msg::GDriveDetect { d, auto });
            });
    }

    pub(super) fn on_gdrive_detect(&mut self, d: Detect, auto: bool) {
        self.gdrive.detecting = false;
        let configured = d.remote_ok && d.signed_in != Some(false);
        if configured != self.settings.gdrive.configured {
            self.settings.gdrive.configured = configured;
            self.settings_dirty = true;
        }
        let ready = d.ready_to_mount() && d.desktop_drive.is_none();
        let others = self.other_remotes(&d);
        self.gdrive.detect = Some(d);
        if auto && ready && self.settings.gdrive.mount_at_startup {
            self.gdrive_mount();
        }
        if auto {
            // Other accounts ticked "Mount at startup".
            for (i, name) in others.iter().enumerate() {
                if self.settings.cloud_auto_mount.contains(name) {
                    self.remote_mount(name, i);
                }
            }
        }
    }

    fn gdrive_mount(&mut self) {
        let Some(exe) = self.gdrive.detect.as_ref().and_then(|d| d.rclone.clone()) else {
            self.toast(ToastKind::Error, "rclone was not found");
            return;
        };
        if self.gdrive.handle.is_none() {
            let out = self.out.clone();
            self.gdrive.handle = Some(gdrive::spawn_manager(
                Box::new(gdrive::RcloneRunner { exe }),
                move |e| out.send(Msg::GDrive(e)),
            ));
        }
        if let Some(h) = &self.gdrive.handle {
            h.send(gdrive::Cmd::Mount(self.settings.gdrive.clone()));
        }
    }

    fn gdrive_unmount(&mut self) {
        if let Some(h) = &self.gdrive.handle {
            h.send(gdrive::Cmd::Unmount);
        }
    }

    pub(super) fn on_gdrive_event(&mut self, e: gdrive::Event) {
        match e {
            gdrive::Event::Status(s) => self.gdrive.status = Some(s),
            gdrive::Event::Detail(_) => {}
            gdrive::Event::Quota { total, free } => {
                self.gdrive.quota_busy = false;
                if total > 0 {
                    self.gdrive.quota = Some((total, free));
                }
            }
            gdrive::Event::Toast { error, text } => self.toast(
                if error {
                    ToastKind::Error
                } else {
                    ToastKind::Info
                },
                text,
            ),
        }
    }

    /// Run `rclone config create`. rclone opens the browser for Google's
    /// sign-in and keeps the token in its own config; its output (which
    /// echoes the token) is discarded.
    /// `fresh`: remove a remote with a broken sign-in first ("Sign in
    /// again").
    fn gdrive_connect(&mut self, fresh: bool) {
        let Some(exe) = self.gdrive.detect.as_ref().and_then(|d| d.rclone.clone()) else {
            return;
        };
        if !self.sign_in_can_start() {
            return;
        }
        self.gdrive.connecting = true;
        let cancel = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        self.gdrive.cancel = Some(cancel.clone());
        let (out, remote) = (self.out.clone(), self.settings.gdrive.remote.clone());
        let client = (!self.gdrive.client_id.trim().is_empty()
            && !self.gdrive.client_secret.trim().is_empty())
        .then(|| {
            (
                self.gdrive.client_id.clone(),
                self.gdrive.client_secret.clone(),
            )
        });
        let _ = std::thread::Builder::new()
            .name("gdrive-connect".into())
            .spawn(move || {
                use gdrive::Runner;
                let r = gdrive::RcloneRunner { exe };
                let quick = std::time::Duration::from_secs(20);
                if fresh {
                    let _ = r.run(&gdrive::delete_args(&remote), &[], true, quick);
                }
                let res = r
                    .run_cancellable(
                        &gdrive::connect_args(
                            &remote,
                            client.as_ref().map(|(i, s)| (i.as_str(), s.as_str())),
                        ),
                        &[],
                        true,
                        std::time::Duration::from_secs(600),
                        &cancel,
                    )
                    .and_then(|o| {
                        if o.ok {
                            Ok(())
                        } else {
                            // stderr is rclone's log, not the token; keep
                            // just its last line.
                            Err(o.stderr.lines().last().unwrap_or("failed").to_string())
                        }
                    });
                // A failed or cancelled sign-in can leave the remote behind
                // without a token: remove it, so it never shows as connected.
                if res.is_err() {
                    let _ = r.run(&gdrive::delete_args(&remote), &[], true, quick);
                }
                out.send(Msg::GDriveConnected(res));
            });
    }

    pub(super) fn on_gdrive_connected(&mut self, res: Result<(), String>) {
        self.gdrive.connecting = false;
        self.gdrive.cancel = None;
        match res {
            Ok(()) => self.toast(ToastKind::Info, "Google account connected"),
            Err(e) => {
                // Google often limits rclone's shared sign-in app ("limit
                // reached", "Access blocked"): point to the fix.
                self.gdrive.show_own_client = true;
                if e == gdrive::CANCELLED {
                    self.toast(ToastKind::Info, "Sign-in cancelled");
                } else if gdrive::rate_limited(&e) {
                    self.toast(
                        ToastKind::Error,
                        "Google limited rclone's shared sign-in. Use your own free client ID: \
                         steps in Settings › Cloud drives.",
                    );
                } else {
                    self.toast(
                        ToastKind::Error,
                        format!("Google sign-in did not finish: {e}"),
                    );
                }
            }
        }
        // Check again either way (the status follows what rclone has).
        self.gdrive_detect(false);
    }

    /// Sign out: unmount, then remove the remote (and with it rclone's
    /// saved sign-in). Files in Google Drive stay where they are.
    fn gdrive_signout(&mut self) {
        let Some(exe) = self.gdrive.detect.as_ref().and_then(|d| d.rclone.clone()) else {
            return;
        };
        self.gdrive_unmount();
        self.gdrive.signing_out = true;
        self.gdrive.confirm_signout = false;
        let (out, remote) = (self.out.clone(), self.settings.gdrive.remote.clone());
        let _ = std::thread::Builder::new()
            .name("gdrive-signout".into())
            .spawn(move || {
                use gdrive::Runner;
                let r = gdrive::RcloneRunner { exe };
                // Give the unmount a moment to let go of the remote.
                std::thread::sleep(std::time::Duration::from_millis(800));
                let res = r
                    .run(
                        &gdrive::delete_args(&remote),
                        &[],
                        true,
                        std::time::Duration::from_secs(20),
                    )
                    .and_then(|o| {
                        if o.ok {
                            Ok(())
                        } else {
                            Err(o.stderr.lines().last().unwrap_or("failed").to_string())
                        }
                    });
                out.send(Msg::GDriveSignedOut(res));
            });
    }

    pub(super) fn gdrive_connecting(&self) -> bool {
        self.gdrive.connecting
    }

    pub(super) fn on_gdrive_signed_out(&mut self, res: Result<(), String>) {
        self.gdrive.signing_out = false;
        match res {
            Ok(()) => {
                self.gdrive.status = None;
                self.gdrive.quota = None;
                self.settings.gdrive.configured = false;
                self.settings_dirty = true;
                self.toast(ToastKind::Info, "Signed out of Google Drive");
            }
            Err(e) => self.toast(ToastKind::Error, format!("Could not sign out: {e}")),
        }
        self.gdrive_detect(false);
    }

    /// The Google Drive section of the Settings window.
    pub(super) fn gdrive_settings(&mut self, ui: &mut Ui) {
        if self.gdrive.detect.is_none() && !self.gdrive.detecting {
            self.gdrive_detect(false);
        }
        let status = self.gdrive_status();
        ui.horizontal(|ui| {
            let (r, _) = ui.allocate_exact_size(egui::vec2(12.0, 12.0), egui::Sense::hover());
            ui.painter()
                .circle_filled(r.center(), 5.0, dot_color(status.dot()));
            ui.label(status.text());
            if ui
                .add_enabled(!self.gdrive.detecting, egui::Button::new("Re-check"))
                .clicked()
            {
                self.gdrive_detect(false);
            }
        });
        let Some(d) = self.gdrive.detect.clone() else {
            ui.weak("Checking…");
            return;
        };

        if let Some(drive) = &d.desktop_drive {
            ui.label(format!(
                "Google Drive for desktop is running at {}. Swift shows it in the sidebar. \
                 Online-only files get a cloud badge, and search never downloads them.",
                drive.display()
            ));
            return;
        }
        if d.desktop_installed {
            ui.weak("Google Drive for desktop is installed but not running. Start it, or use rclone below.");
        }
        ui.label("Swift can mount Google Drive with rclone. You sign in on Google's own page in your browser. Swift never sees your password, and the sign-in token stays in rclone's config.");
        ui.add_space(4.0);

        let mut run_cmd: Option<&'static str> = None;
        let step = |ui: &mut Ui, ok: bool, text: String| {
            ui.horizontal(|ui| {
                ui.label(if ok {
                    RichText::new("✔").color(dot_color(Dot::Green))
                } else {
                    RichText::new("•").color(dot_color(Dot::Amber))
                });
                ui.label(text);
            });
        };
        step(
            ui,
            d.rclone.is_some(),
            match (&d.rclone, &d.rclone_version) {
                (Some(_), Some(v)) => format!("1. {v} found"),
                (Some(p), None) => format!("1. rclone found at {}", p.display()),
                (None, _) => "1. rclone is not installed".into(),
            },
        );
        step(
            ui,
            d.fuse,
            if cfg!(windows) {
                if d.fuse {
                    "2. WinFsp found".into()
                } else {
                    "2. WinFsp is not installed (rclone needs it to show a drive letter)".into()
                }
            } else if d.fuse {
                "2. FUSE found".into()
            } else {
                "2. FUSE is not available (install fuse3)".into()
            },
        );
        let cmds = gdrive::install_commands(&d);
        if !cmds.is_empty() {
            ui.indent("gd-install", |ui| {
                ui.weak("Swift never installs anything by itself. Run these yourself:");
                for (what, cmd) in &cmds {
                    ui.horizontal(|ui| {
                        ui.monospace(*cmd);
                        if ui.small_button("Copy").clicked() {
                            ui.ctx().copy_text(cmd.to_string());
                        }
                        if cfg!(windows)
                            && ui
                                .small_button("Run in a terminal")
                                .on_hover_text(format!(
                                    "Opens a visible terminal running winget to install {what}. You will see every prompt."
                                ))
                                .clicked()
                        {
                            run_cmd = Some(cmd);
                        }
                    });
                }
                if ui.link("rclone.org/downloads").clicked() {
                    let _ = opener::open("https://rclone.org/downloads/");
                }
                ui.weak("Then press Re-check.");
            });
        }

        let broken = d.remote_ok && d.signed_in == Some(false);
        step(
            ui,
            d.remote_ok && !broken,
            match (d.remote_ok, d.signed_in) {
                (false, _) => "3. Connect your Google account".into(),
                (true, Some(false)) => "3. Google sign-in didn't finish".into(),
                (true, Some(true)) => format!(
                    "3. Google account connected (rclone remote \"{}\")",
                    self.settings.gdrive.remote
                ),
                (true, None) => format!(
                    "3. Google account set up (rclone remote \"{}\"); couldn't reach Google to check it",
                    self.settings.gdrive.remote
                ),
            },
        );
        if broken {
            ui.indent("gd-broken", |ui| {
                ui.weak(
                    "rclone has the remote, but Google doesn't accept its sign-in (the browser \
                     step failed or was closed, or the sign-in expired).",
                );
                ui.horizontal(|ui| {
                    if self.gdrive.connecting {
                        ui.spinner();
                        ui.label("Finish signing in on the Google page in your browser…");
                        if ui.button("Cancel").clicked()
                            && let Some(c) = &self.gdrive.cancel
                        {
                            c.store(true, std::sync::atomic::Ordering::Relaxed);
                        }
                    } else {
                        if ui.button("Sign in again…").clicked() {
                            self.gdrive_connect(true);
                        }
                        if ui
                            .add_enabled(!self.gdrive.signing_out, egui::Button::new("Remove"))
                            .on_hover_text("Delete the half-made rclone remote")
                            .clicked()
                        {
                            self.gdrive_signout();
                        }
                    }
                });
            });
        } else if d.remote_ok {
            ui.indent("gd-signout", |ui| {
                if self.gdrive.signing_out {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label("Signing out…");
                    });
                } else if self.gdrive.confirm_signout {
                    ui.label(format!(
                        "Sign out? Swift unmounts the drive and removes rclone's remote \"{}\" \
                         with its saved sign-in on this PC. Your files stay in Google Drive.",
                        self.settings.gdrive.remote
                    ));
                    ui.horizontal(|ui| {
                        if ui.button("Sign out").clicked() {
                            self.gdrive_signout();
                        }
                        if ui.button("Cancel").clicked() {
                            self.gdrive.confirm_signout = false;
                        }
                    });
                } else if ui.button("Sign out…").clicked() {
                    self.gdrive.confirm_signout = true;
                }
            });
        }
        if !d.remote_ok {
            ui.indent("gd-connect", |ui| {
                ui.horizontal(|ui| {
                    ui.label("Remote name");
                    if ui
                        .add(
                            egui::TextEdit::singleline(&mut self.settings.gdrive.remote)
                                .desired_width(100.0),
                        )
                        .changed()
                    {
                        self.settings_dirty = true;
                    }
                });
                if self.gdrive.connecting {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label("Finish signing in on the Google page in your browser…");
                        if ui
                            .button("Cancel")
                            .on_hover_text("Stop waiting for Google and undo the half-made remote")
                            .clicked()
                            && let Some(c) = &self.gdrive.cancel
                        {
                            c.store(true, std::sync::atomic::Ordering::Relaxed);
                        }
                    });
                } else if ui
                    .add_enabled(
                        d.rclone.is_some() && !self.settings.gdrive.remote.trim().is_empty(),
                        egui::Button::new("Connect Google account…"),
                    )
                    .clicked()
                {
                    self.gdrive_connect(false);
                }
                egui::CollapsingHeader::new(
                    "Google says \"limit reached\", \"rate limit\" or \"Access blocked\"?",
                )
                .id_salt("gd-own-client")
                // Opened once after a failed sign-in; then it's the user's.
.open(std::mem::take(&mut self.gdrive.show_own_client).then_some(true))
                .show(ui, |ui| {
                        ui.label(
                            "rclone signs in through one Google app shared by every rclone user in the world, \
                             and Google caps how much it can be used. Your own free client ID (about 5 minutes) \
                             avoids that limit:",
                        );
                        for step in [
                            "1. Open Google Cloud Console and create a project (any name).",
                            "2. APIs & Services › Library: enable \"Google Drive API\".",
                            "3. OAuth consent screen: choose External, fill in the app name and your email, \
                             and add your own Google account under Test users.",
                            "4. Credentials › Create credentials › OAuth client ID › Desktop app.",
                            "5. Copy the Client ID and Client secret into the boxes below, then click Connect.",
                        ] {
                            ui.label(step);
                        }
                        ui.horizontal(|ui| {
                            if ui.button("Open Google Cloud Console").clicked() {
                                let _ = opener::open("https://console.cloud.google.com/apis/credentials");
                            }
                            ui.hyperlink_to(
                                "rclone's guide",
                                "https://rclone.org/drive/#making-your-own-client-id",
                            );
                        });
                        egui::Grid::new("gd-client").num_columns(2).show(ui, |ui| {
                            ui.label("Client ID");
                            ui.add(
                                egui::TextEdit::singleline(&mut self.gdrive.client_id)
                                    .hint_text("….apps.googleusercontent.com")
                                    .desired_width(320.0),
                            );
                            ui.end_row();
                            ui.label("Client secret");
                            ui.add(
                                egui::TextEdit::singleline(&mut self.gdrive.client_secret)
                                    .password(true)
                                    .desired_width(320.0),
                            );
                            ui.end_row();
                        });
                        ui.label(
                            egui::RichText::new(
                                "Swift doesn't save these: rclone stores them in its own config with the sign-in. \
                                 If you connected before, change the name above (e.g. gdrive2) or delete the old \
                                 remote with: rclone config delete gdrive",
                            )
                            .small(),
                        );
                    });
            });
        }

        step(ui, matches!(status, Status::Mounted(_)), "4. Mount".into());
        ui.indent("gd-mount", |ui| {
            let mut changed = false;
            ui.horizontal(|ui| {
                if cfg!(windows) {
                    ui.label("Drive letter");
                    changed |= ui
                        .add(
                            egui::TextEdit::singleline(&mut self.settings.gdrive.letter)
                                .char_limit(1)
                                .desired_width(24.0),
                        )
                        .changed();
                } else {
                    ui.label("Folder");
                    changed |= ui
                        .add(
                            egui::TextEdit::singleline(&mut self.settings.gdrive.mount_point)
                                .desired_width(180.0),
                        )
                        .changed();
                }
                ui.label("Cache limit");
                changed |= ui
                    .add(
                        egui::TextEdit::singleline(&mut self.settings.gdrive.cache_max)
                            .desired_width(48.0),
                    )
                    .changed();
            });
            changed |= ui
                .checkbox(
                    &mut self.settings.gdrive.mount_at_startup,
                    "Mount when Swift starts",
                )
                .changed();
            if changed {
                self.settings_dirty = true;
            }
            let busy = matches!(status, Status::Connecting { .. });
            let up = matches!(status, Status::Mounted(_));
            ui.horizontal(|ui| {
                if up || busy {
                    if ui.button("Unmount").clicked() {
                        self.gdrive_unmount();
                    }
                } else if ui
                    .add_enabled(d.ready_to_mount(), egui::Button::new("Mount"))
                    .clicked()
                {
                    self.gdrive_mount();
                }
                if busy {
                    ui.spinner();
                }
            });
            let target = gdrive::mount_target(&self.settings.gdrive);
            let shown = gdrive::display_command(&gdrive::mount_args(&self.settings.gdrive, &target));
            ui.collapsing("Command Swift runs", |ui| {
                ui.add(egui::Label::new(RichText::new(&shown).monospace().small()).wrap());
                ui.weak("The remote-control login is random for every mount, kept in memory only, and passed through the environment, not the command line.");
            });
        });

        if let Some(cmd) = run_cmd
            && let Err(e) = gdrive::run_in_terminal(cmd)
        {
            self.toast(ToastKind::Error, format!("Could not open a terminal: {e}"));
        }
    }

    /// Sidebar row for a configured rclone Google Drive that isn't mounted
    /// (when mounted it shows up as a normal drive with a dot).
    pub(super) fn gdrive_sidebar_row(&mut self, ui: &mut Ui) {
        if !self.settings.gdrive.configured || self.drives.iter().any(|d| d.google_drive) {
            return;
        }
        let status = self.gdrive_status();
        let (rect, resp) =
            ui.allocate_exact_size(egui::vec2(ui.available_width(), 32.0), egui::Sense::click());
        let p = ui.painter_at(rect);
        if resp.hovered() {
            p.rect_filled(rect, 6.0, super::theme::pal(ui).hover);
        }
        let ir = egui::Rect::from_min_size(
            egui::pos2(rect.left() + 12.0, rect.top() + 8.0),
            egui::vec2(16.0, 16.0),
        );
        super::icons::drive(&p, ir, crate::platform::DriveKind::Cloud, true);
        super::view::paint_text(
            &p,
            egui::Rect::from_min_max(
                egui::pos2(ir.right() + 8.0, rect.top()),
                egui::pos2(rect.right() - 22.0, rect.bottom()),
            ),
            "Google Drive",
            egui::FontId::proportional(13.5),
            ui.visuals().weak_text_color(),
            false,
        );
        p.circle_filled(
            egui::pos2(rect.right() - 12.0, rect.center().y),
            4.0,
            dot_color(status.dot()),
        );
        if resp.on_hover_text(status.text()).clicked() {
            self.settings_ui.open = true;
        }
    }

    /// Dot colour for a Google Drive volume in the drive list.
    pub(super) fn gdrive_drive_dot(&self) -> Color32 {
        match &self.gdrive.status {
            Some(s @ (Status::Connecting { .. } | Status::Error(_))) => dot_color(s.dot()),
            _ => dot_color(Dot::Green),
        }
    }
}
