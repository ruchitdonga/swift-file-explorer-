//! Other cloud drives through rclone (OneDrive, Dropbox, Box, SFTP, S3...):
//! every remote in rclone's config can be mounted like Google Drive. These
//! mounts count as cloud volumes, so search never reads their files.

use super::{App, Msg, ToastKind};
use crate::gdrive::{self, Status};
use crate::settings::GDriveSettings;
use eframe::egui::{self, RichText, Ui};
use std::collections::HashMap;

#[derive(Default)]
pub struct Remotes {
    handles: HashMap<String, gdrive::Handle>,
    status: HashMap<String, Status>,
    connecting: bool,
}

/// Providers offered for one-click connect (rclone backend type).
const PROVIDERS: [(&str, &str); 3] = [
    ("OneDrive", "onedrive"),
    ("Dropbox", "dropbox"),
    ("Box", "box"),
];

impl App {
    /// Mount settings for another remote: next free drive letter (Windows)
    /// or ~/CloudDrives/<name>, its own rc port, Google's cache size.
    fn remote_settings(&self, name: &str, idx: usize) -> GDriveSettings {
        let used: Vec<char> = self
            .drives
            .iter()
            .filter_map(|d| d.root.to_string_lossy().chars().next())
            .map(|c| c.to_ascii_uppercase())
            .collect();
        let letter = ('H'..='Z')
            .rev()
            .find(|c| {
                !used.contains(c) && !self.settings.gdrive.letter.to_uppercase().starts_with(*c)
            })
            .unwrap_or('X');
        GDriveSettings {
            remote: name.to_string(),
            letter: letter.to_string(),
            mount_point: format!("~/CloudDrives/{name}"),
            cache_max: self.settings.gdrive.cache_max.clone(),
            mount_at_startup: false,
            configured: true,
            rc_port: self.settings.gdrive.rc_port.wrapping_add(1 + idx as u16),
            volname: name.to_string(),
        }
    }

    fn remote_mount(&mut self, name: &str, idx: usize) {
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
                self.remotes.status.insert(name, s);
            }
            gdrive::Event::Toast { error, text } => self.toast(
                if error {
                    ToastKind::Error
                } else {
                    ToastKind::Info
                },
                format!("{name}: {text}"),
            ),
            gdrive::Event::Quota { .. } => {}
        }
    }

    /// `rclone config create <name> <type>`: rclone opens the provider's
    /// sign-in page; the token stays in rclone's config, never in Swift.
    fn remote_connect(&mut self, label: &str, kind: &str) {
        let Some(exe) = self.gdrive.detect.as_ref().and_then(|d| d.rclone.clone()) else {
            return;
        };
        let existing = self
            .gdrive
            .detect
            .as_ref()
            .map(|d| d.remotes.clone())
            .unwrap_or_default();
        let name = (1..)
            .map(|i| {
                if i == 1 {
                    kind.to_string()
                } else {
                    format!("{kind}{i}")
                }
            })
            .find(|n| !existing.contains(n))
            .unwrap_or_else(|| kind.to_string());
        self.remotes.connecting = true;
        let (out, label) = (self.out.clone(), label.to_string());
        let kind = kind.to_string();
        let _ = std::thread::Builder::new()
            .name("remote-connect".into())
            .spawn(move || {
                use gdrive::Runner;
                let r = gdrive::RcloneRunner { exe };
                let args: Vec<String> = vec!["config".into(), "create".into(), name.clone(), kind];
                let res = r
                    .run(&args, &[], true, std::time::Duration::from_secs(600))
                    .and_then(|o| {
                        if o.ok {
                            Ok(())
                        } else {
                            Err(o.stderr.lines().last().unwrap_or("failed").to_string())
                        }
                    });
                let text = match res {
                    Ok(()) => format!("{label} connected as \"{name}\". Click Mount to use it."),
                    Err(e) => format!("Connecting {label} failed: {e}"),
                };
                out.send(Msg::Toast(ToastKind::Info, text));
                out.send(Msg::RemoteConnected);
            });
    }

    pub(super) fn on_remote_connected(&mut self) {
        self.remotes.connecting = false;
        self.gdrive_detect(false);
    }

    /// Settings section, under Google Drive.
    pub(super) fn remotes_settings(&mut self, ui: &mut Ui) {
        let Some(d) = self.gdrive.detect.clone() else {
            return;
        };
        if d.rclone.is_none() {
            return;
        }
        ui.add_space(10.0);
        ui.strong("Other cloud drives (rclone)");
        ui.label(
            RichText::new(
                "OneDrive, Dropbox, Box, SFTP servers, S3… anything set up in rclone can be mounted here. \
                 Search never downloads their files.",
            )
            .small(),
        );
        let others: Vec<String> = d
            .remotes
            .iter()
            .filter(|r| **r != self.settings.gdrive.remote)
            .cloned()
            .collect();
        let mut mount = None;
        let mut unmount = None;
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
            });
        }
        if others.is_empty() {
            ui.label(RichText::new("No other remotes yet.").small());
        }
        ui.horizontal_wrapped(|ui| {
            if self.remotes.connecting {
                ui.spinner();
                ui.label("Finish signing in in your browser…");
            } else {
                ui.label("Connect:");
                for (label, kind) in PROVIDERS {
                    if ui.button(format!("{label}…")).clicked() {
                        self.remote_connect(label, kind);
                    }
                }
            }
        });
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
    }
}
