//! "This PC" and "Network" pages, like File Explorer's.
//!
//! This PC: your folders, then every drive and device (disks, USB drives,
//! SD cards, phones) with how full it is. Network: network drives, then the
//! computers and devices on the network (Windows network discovery) or the
//! shares the desktop mounted (Linux, gvfs). A computer opens as its list of
//! shares (`\\NAME`).

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use eframe::egui::{self, Color32, CornerRadius, FontId, Rect, RichText, Sense, Ui, pos2, vec2};

use super::pane::Location;
use super::{Action, App, ToastKind, icons, theme, view};
use crate::platform::{DriveInfo, DriveKind};

/// (shown name, target) for each network computer, device or share.
type NetItems = Vec<(String, PathBuf)>;

/// What the Network page found, filled on a worker.
#[derive(Default)]
pub struct NetState {
    found: Arc<Mutex<Option<NetItems>>>,
    items: Option<NetItems>,
    loading: bool,
    address: String,
}

impl NetState {
    fn refresh(&mut self, ctx: &egui::Context) {
        if self.loading {
            return;
        }
        self.loading = true;
        let (found, ctx) = (self.found.clone(), ctx.clone());
        let spawned = std::thread::Builder::new()
            .name("network".into())
            .spawn(move || {
                let v = network_items();
                if let Ok(mut f) = found.lock() {
                    *f = Some(v);
                }
                ctx.request_repaint();
            });
        if spawned.is_err() {
            self.loading = false;
        }
    }

    fn poll(&mut self) {
        if let Some(v) = self.found.lock().ok().and_then(|mut f| f.take()) {
            self.items = Some(v);
            self.loading = false;
        }
    }
}

fn network_items() -> Vec<(String, PathBuf)> {
    #[cfg(windows)]
    {
        crate::platform::windows::devices::network()
    }
    #[cfg(target_os = "linux")]
    {
        crate::platform::linux::gvfs_network()
    }
    #[cfg(not(any(windows, target_os = "linux")))]
    {
        Vec::new()
    }
}

fn header(ui: &mut Ui, pal: &theme::Pal, title: &str) {
    ui.label(
        RichText::new(title)
            .font(theme::semibold(24.0))
            .color(pal.text),
    );
    ui.add_space(14.0);
}

fn section(ui: &mut Ui, pal: &theme::Pal, title: &str) {
    ui.add_space(6.0);
    ui.label(
        RichText::new(title.to_uppercase())
            .font(theme::semibold(10.5))
            .color(pal.text3),
    );
    ui.add_space(8.0);
}

/// A card; returns its rect and response.
fn card(ui: &mut Ui, pal: &theme::Pal, size: egui::Vec2) -> (Rect, egui::Response) {
    let (r, resp) = ui.allocate_exact_size(size, Sense::click());
    let hovered = resp.hovered();
    ui.painter().rect(
        r,
        CornerRadius::same(theme::CARD_RADIUS),
        if hovered { pal.field_hover } else { pal.field },
        egui::Stroke::new(
            1.0,
            if hovered {
                pal.field_stroke
            } else {
                pal.card_stroke
            },
        ),
        egui::StrokeKind::Inside,
    );
    (r, resp)
}

fn two_lines(ui: &Ui, pal: &theme::Pal, r: Rect, x: f32, top: &str, bottom: &str) {
    view::paint_text(
        ui.painter(),
        Rect::from_min_max(
            pos2(x, r.top() + 12.0),
            pos2(r.right() - 10.0, r.center().y + 2.0),
        ),
        top,
        theme::semibold(14.0),
        pal.text,
        false,
    );
    view::paint_text(
        ui.painter(),
        Rect::from_min_max(
            pos2(x, r.center().y + 2.0),
            pos2(r.right() - 10.0, r.bottom() - 10.0),
        ),
        bottom,
        FontId::proportional(12.0),
        pal.text3,
        false,
    );
}

impl App {
    /// A drive / device card with a capacity bar. True when clicked.
    fn drive_card(&mut self, ui: &mut Ui, pal: &theme::Pal, d: &DriveInfo) -> bool {
        let (r, resp) = card(ui, pal, vec2(272.0, 76.0));
        let ir = Rect::from_min_size(pos2(r.left() + 16.0, r.center().y - 16.0), vec2(32.0, 32.0));
        let pic = (d.kind == DriveKind::Phone)
            .then(|| self.device_icons.get(ui.ctx(), &d.root))
            .flatten();
        if let Some(tex) = pic {
            let sz = tex.resolution_vec2();
            let s = (40.0 / sz.y.max(1.0)).min(32.0 / sz.x.max(1.0));
            ui.painter().image(
                tex.id(),
                Rect::from_center_size(ir.center(), sz * s),
                Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)),
                Color32::WHITE,
            );
        } else {
            icons::drive(ui.painter(), ir, d.kind, d.google_drive);
        }
        let x = r.left() + 62.0;
        view::paint_text(
            ui.painter(),
            Rect::from_min_max(
                pos2(x, r.top() + 10.0),
                pos2(r.right() - 10.0, r.top() + 30.0),
            ),
            &d.label,
            theme::semibold(14.0),
            pal.text,
            false,
        );
        if d.has_capacity && d.total > 0 {
            let bar = Rect::from_min_max(
                pos2(x, r.top() + 36.0),
                pos2(r.right() - 14.0, r.top() + 42.0),
            );
            ui.painter()
                .rect_filled(bar, CornerRadius::same(3), pal.content);
            let col = if d.low_space() {
                Color32::from_rgb(0xDC, 0x26, 0x26)
            } else {
                pal.accent
            };
            ui.painter().rect_filled(
                Rect::from_min_max(
                    bar.min,
                    pos2(bar.left() + bar.width() * d.used_fraction(), bar.bottom()),
                ),
                CornerRadius::same(3),
                col,
            );
            view::paint_text(
                ui.painter(),
                Rect::from_min_max(
                    pos2(x, r.top() + 46.0),
                    pos2(r.right() - 10.0, r.bottom() - 6.0),
                ),
                &format!(
                    "{} free of {}",
                    crate::util::fmt_size(d.free),
                    crate::util::fmt_size(d.total)
                ),
                FontId::proportional(12.0),
                if d.low_space() { col } else { pal.text3 },
                false,
            );
        } else {
            view::paint_text(
                ui.painter(),
                Rect::from_min_max(
                    pos2(x, r.top() + 34.0),
                    pos2(r.right() - 10.0, r.bottom() - 10.0),
                ),
                match d.kind {
                    DriveKind::Phone => "Phone or camera",
                    DriveKind::Network => "Network drive",
                    DriveKind::Cloud => "Cloud drive",
                    DriveKind::Optical => "DVD drive",
                    _ => "Drive",
                },
                FontId::proportional(12.0),
                pal.text3,
                false,
            );
        }
        let tip = if d.shell_only() {
            format!("{}\nOpens in File Explorer", d.label)
        } else {
            crate::fs::paths::display(&d.root).to_string()
        };
        resp.on_hover_text(tip).clicked()
    }

    /// How full the RAM is. True when clicked.
    fn memory_card(&mut self, ui: &mut Ui, pal: &theme::Pal) -> bool {
        let (text, used) = self.memory_summary(ui.ctx());
        let (r, resp) = card(ui, pal, vec2(272.0, 76.0));
        let ir = Rect::from_min_size(pos2(r.left() + 18.0, r.center().y - 14.0), vec2(28.0, 28.0));
        super::vector::draw(ui.painter(), ir, icons::line::MEMORY, pal.accent);
        let x = r.left() + 62.0;
        let line = |top: f32, bottom: f32| {
            Rect::from_min_max(
                pos2(x, r.top() + top),
                pos2(r.right() - 14.0, r.top() + bottom),
            )
        };
        let p = ui.painter();
        view::paint_text(
            p,
            line(10.0, 30.0),
            "Memory (RAM)",
            theme::semibold(14.0),
            pal.text,
            false,
        );
        let bar = line(36.0, 42.0);
        p.rect_filled(bar, CornerRadius::same(3), pal.content);
        p.rect_filled(
            Rect::from_min_size(bar.min, vec2(bar.width() * used, bar.height())),
            CornerRadius::same(3),
            pal.accent,
        );
        view::paint_text(
            p,
            line(46.0, 70.0),
            &text,
            FontId::proportional(12.0),
            pal.text3,
            false,
        );
        resp.on_hover_text("See what uses memory, and clean it")
            .clicked()
    }

    /// Open a drive or device: in Swift, or in Explorer for phones.
    fn open_drive(&mut self, d: &DriveInfo) {
        if d.shell_only() {
            self.open_in_explorer(&d.root);
        } else {
            self.actions
                .push(Action::Navigate(Location::Folder(d.root.clone())));
        }
    }

    fn open_in_explorer(&mut self, target: &Path) {
        #[cfg(windows)]
        if let Err(e) = crate::platform::windows::devices::open(target) {
            self.toast(ToastKind::Error, e);
        }
        #[cfg(not(windows))]
        {
            let _ = target;
            self.toast(ToastKind::Info, "This can only be opened in File Explorer");
        }
    }

    pub(super) fn this_pc_ui(&mut self, ui: &mut Ui) {
        let pal = theme::pal(ui);
        let mut open: Option<DriveInfo> = None;
        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                egui::Frame::new()
                    .inner_margin(egui::Margin::symmetric(18, 14))
                    .show(ui, |ui| {
                        header(ui, &pal, "This PC");
                        section(ui, &pal, "Folders");
                        ui.horizontal_wrapped(|ui| {
                            ui.spacing_mut().item_spacing = vec2(10.0, 10.0);
                            for (name, p) in self.user.list() {
                                let (r, resp) = card(ui, &pal, vec2(176.0, 64.0));
                                icons::folder(
                                    ui.painter(),
                                    Rect::from_min_size(
                                        pos2(r.left() + 14.0, r.center().y - 14.0),
                                        vec2(28.0, 28.0),
                                    ),
                                    false,
                                );
                                two_lines(
                                    ui,
                                    &pal,
                                    r,
                                    r.left() + 54.0,
                                    name,
                                    &crate::fs::paths::display(&p),
                                );
                                if resp.on_hover_text(crate::fs::paths::display(&p)).clicked() {
                                    self.actions.push(Action::Navigate(Location::Folder(p)));
                                }
                            }
                        });
                        ui.add_space(18.0);
                        section(ui, &pal, "Devices and drives");
                        let drives: Vec<DriveInfo> = self
                            .drives
                            .iter()
                            .filter(|d| d.kind != DriveKind::Network)
                            .cloned()
                            .collect();
                        ui.horizontal_wrapped(|ui| {
                            ui.spacing_mut().item_spacing = vec2(10.0, 10.0);
                            for d in &drives {
                                if self.drive_card(ui, &pal, d) {
                                    open = Some(d.clone());
                                }
                            }
                        });
                        let net: Vec<DriveInfo> = self
                            .drives
                            .iter()
                            .filter(|d| d.kind == DriveKind::Network)
                            .cloned()
                            .collect();
                        ui.add_space(18.0);
                        section(ui, &pal, "Memory");
                        if self.memory_card(ui, &pal) {
                            self.actions.push(Action::Navigate(Location::Memory));
                        }
                        if !net.is_empty() {
                            ui.add_space(18.0);
                            section(ui, &pal, "Network locations");
                            ui.horizontal_wrapped(|ui| {
                                ui.spacing_mut().item_spacing = vec2(10.0, 10.0);
                                for d in &net {
                                    if self.drive_card(ui, &pal, d) {
                                        open = Some(d.clone());
                                    }
                                }
                            });
                        }
                    });
            });
        if let Some(d) = open {
            self.open_drive(&d);
        }
    }

    pub(super) fn network_ui(&mut self, ui: &mut Ui) {
        let pal = theme::pal(ui);
        self.net.poll();
        if self.net.items.is_none() && !self.net.loading {
            self.net.refresh(ui.ctx());
        }
        let mut open_drive: Option<DriveInfo> = None;
        let mut go: Option<PathBuf> = None;
        let mut shell_open: Option<PathBuf> = None;
        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                egui::Frame::new()
                    .inner_margin(egui::Margin::symmetric(18, 14))
                    .show(ui, |ui| {
                        header(ui, &pal, "Network");
                        ui.horizontal(|ui| {
                            let hint = if cfg!(windows) {
                                "\\\\server or \\\\server\\share"
                            } else {
                                "/path/to/mounted/share"
                            };
                            let r = ui.add(
                                egui::TextEdit::singleline(&mut self.net.address)
                                    .hint_text(hint)
                                    .desired_width(280.0),
                            );
                            let enter =
                                r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                            if (ui.button("Go").clicked() || enter)
                                && !self.net.address.trim().is_empty()
                            {
                                let a = self.net.address.trim();
                                // "nas" means the computer \\nas.
                                go = Some(if cfg!(windows) && !a.contains(['\\', '/', ':']) {
                                    PathBuf::from(format!("\\\\{a}"))
                                } else {
                                    PathBuf::from(a)
                                });
                            }
                            ui.add_space(8.0);
                            if ui
                                .add_enabled(!self.net.loading, egui::Button::new("Refresh"))
                                .clicked()
                            {
                                self.net.items = None;
                                self.net.refresh(ui.ctx());
                            }
                            if cfg!(windows) && ui.button("Map network drive…").clicked() {
                                self.actions
                                    .push(Action::Cmd(super::ops_ui::Cmd::MapDrive));
                            }
                            if self.net.loading {
                                ui.spinner();
                                ui.label(RichText::new("Looking around…").color(pal.text3));
                            }
                        });
                        ui.add_space(18.0);
                        let net: Vec<DriveInfo> = self
                            .drives
                            .iter()
                            .filter(|d| d.kind == DriveKind::Network)
                            .cloned()
                            .collect();
                        if !net.is_empty() {
                            section(ui, &pal, "Network drives");
                            ui.horizontal_wrapped(|ui| {
                                ui.spacing_mut().item_spacing = vec2(10.0, 10.0);
                                for d in &net {
                                    if self.drive_card(ui, &pal, d) {
                                        open_drive = Some(d.clone());
                                    }
                                }
                            });
                            ui.add_space(18.0);
                        }
                        section(
                            ui,
                            &pal,
                            if cfg!(windows) {
                                "Computers and devices"
                            } else {
                                "Connected shares"
                            },
                        );
                        let items = self.net.items.clone().unwrap_or_default();
                        if items.is_empty() && !self.net.loading {
                            ui.label(
                                RichText::new(if cfg!(windows) {
                                    "Nothing found. If you expect computers here, turn on network discovery in Windows Settings › Network & internet › Advanced network settings › Advanced sharing settings."
                                } else {
                                    "No shares connected. Connect to a server in your desktop's file manager (smb://, sftp://…) and it shows up here."
                                })
                                .color(pal.text3),
                            );
                        }
                        ui.horizontal_wrapped(|ui| {
                            ui.spacing_mut().item_spacing = vec2(10.0, 10.0);
                            for (name, target) in &items {
                                let (r, resp) = card(ui, &pal, vec2(240.0, 64.0));
                                let computer = is_computer(target);
                                let ir = Rect::from_min_size(
                                    pos2(r.left() + 14.0, r.center().y - 13.0),
                                    vec2(26.0, 26.0),
                                );
                                if computer || !cfg!(windows) {
                                    super::vector::draw(
                                        ui.painter(),
                                        ir,
                                        icons::line::PC,
                                        pal.text2,
                                    );
                                } else {
                                    super::vector::draw(
                                        ui.painter(),
                                        ir,
                                        icons::line::NETWORK,
                                        pal.text2,
                                    );
                                }
                                let sub = if computer {
                                    "Computer"
                                } else if cfg!(windows) {
                                    "Device · opens in File Explorer"
                                } else {
                                    "Share"
                                };
                                two_lines(ui, &pal, r, r.left() + 52.0, name, sub);
                                if resp
                                    .on_hover_text(crate::fs::paths::display(target))
                                    .clicked()
                                {
                                    if computer || !cfg!(windows) {
                                        go = Some(target.clone());
                                    } else {
                                        shell_open = Some(target.clone());
                                    }
                                }
                            }
                        });
                    });
            });
        if let Some(d) = open_drive {
            self.open_drive(&d);
        }
        if let Some(p) = go {
            self.actions.push(Action::Navigate(Location::Folder(p)));
        }
        if let Some(p) = shell_open {
            self.open_in_explorer(&p);
        }
    }
}

/// `\\NAME` (a computer), which Swift lists as its shares.
fn is_computer(target: &Path) -> bool {
    let s = target.to_string_lossy();
    s.starts_with("\\\\") && !s.starts_with("\\\\?\\") && !s[2..].contains('\\')
}

#[cfg(test)]
mod tests {
    use super::is_computer;
    use std::path::Path;

    #[test]
    fn computers() {
        assert!(is_computer(Path::new("\\\\NAS")));
        assert!(!is_computer(Path::new("\\\\NAS\\share")));
        assert!(!is_computer(Path::new(
            "::{F02C1A0D-BE21-4350-88B0-7367FC96EF3C}\\x"
        )));
    }
}
