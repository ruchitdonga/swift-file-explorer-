//! View menu (sort, group, hidden files, extensions) and the Settings
//! window, including the opt-in default-file-manager toggle.

use super::{App, ToastKind};
use crate::model::{GroupBy, SortKey};
use crate::settings::{Theme, ViewMode};
use egui::Ui;

#[derive(Default)]
pub struct SettingsUi {
    pub open: bool,
    /// Registry state as last read (Windows).
    pub fm_enabled: Option<bool>,
    pub fm_busy: bool,
}

impl App {
    /// Popup content for the toolbar's sort/group button.
    pub(super) fn view_menu(&mut self, ui: &mut Ui) {
        ui.set_min_width(200.0);
        let (sort, group) = {
            let p = self.pane();
            (p.sort, p.group)
        };
        ui.label(egui::RichText::new("Sort by").small().weak());
        for (k, label) in [
            (SortKey::Name, "Name"),
            (SortKey::Modified, "Date modified"),
            (SortKey::Type, "Type"),
            (SortKey::Size, "Size"),
            (SortKey::Created, "Date created"),
        ] {
            if ui.radio(sort.key == k, label).clicked() {
                self.actions.push(super::Action::SortBy(k));
            }
        }
        ui.separator();
        let mut asc = sort.ascending;
        if ui.radio_value(&mut asc, true, "Ascending").clicked()
            | ui.radio_value(&mut asc, false, "Descending").clicked()
            && asc != sort.ascending
        {
            let out = self.out.clone();
            let p = self.pane_mut();
            p.sort.ascending = asc;
            p.resort(&out);
            self.remember_view();
        }
        ui.separator();
        ui.label(egui::RichText::new("Group by").small().weak());
        for g in GroupBy::ALL {
            if ui.radio(group == g, g.label()).clicked() && group != g {
                let p = self.pane_mut();
                p.group = g;
                p.collapsed.clear();
                p.rows_dirty = true;
                self.remember_view();
            }
        }
        ui.separator();
        if ui
            .checkbox(&mut self.settings.show_hidden, "Hidden items")
            .changed()
        {
            self.settings_dirty = true;
            for t in &mut self.tabs {
                for p in &mut t.panes {
                    p.rows_dirty = true;
                }
            }
        }
        if ui
            .checkbox(&mut self.settings.show_extensions, "File name extensions")
            .changed()
        {
            self.settings_dirty = true;
        }
    }

    pub(super) fn settings_window(&mut self, ctx: &egui::Context) {
        if !self.settings_ui.open {
            return;
        }
        // Read (never write) the registry state once, on a worker.
        #[cfg(windows)]
        if self.settings_ui.fm_enabled.is_none() && !self.settings_ui.fm_busy {
            self.settings_ui.fm_enabled = Some(self.settings.default_file_manager);
            let out = self.out.clone();
            let _ = std::thread::Builder::new()
                .name("default-fm".into())
                .spawn(move || {
                    let now = crate::platform::windows::default_fm::is_enabled();
                    out.send(super::Msg::DefaultFm(now));
                });
        }
        let mut open = true;
        let mut fm_click: Option<bool> = None;
        egui::Window::new("Settings")
            .id(egui::Id::unique("settings"))
            .open(&mut open)
            .collapsible(false)
            .default_width(460.0)
            .vscroll(true)
            .default_height((ctx.content_rect().height() - 60.0).min(720.0))
            .max_height(ctx.content_rect().height() - 40.0)
            .pivot(egui::Align2::CENTER_CENTER)
            .default_pos(ctx.content_rect().center())
            .show(ctx, |ui| {
                let s = &mut self.settings;
                let mut dirty = false;
                egui::Grid::new("settings-grid")
                    .num_columns(2)
                    .spacing(egui::vec2(16.0, 8.0))
                    .show(ui, |ui| {
                        ui.label("Theme");
                        ui.horizontal(|ui| {
                            for (t, l) in [(Theme::System, "System"), (Theme::Light, "Light"), (Theme::Dark, "Dark")] {
                                dirty |= ui.radio_value(&mut s.theme, t, l).changed();
                            }
                        });
                        ui.end_row();
                        ui.label("Text size");
                        dirty |= ui
                            .add(egui::Slider::new(&mut s.ui_scale, 0.8..=1.6).step_by(0.05))
                            .drag_stopped();
                        ui.end_row();
                        ui.label("New folders open in");
                        ui.horizontal(|ui| {
                            for (v, l) in [(ViewMode::Details, "Details"), (ViewMode::List, "List"), (ViewMode::Grid, "Grid")] {
                                dirty |= ui.radio_value(&mut s.default_view, v, l).changed();
                            }
                        });
                        ui.end_row();
                        ui.label("Files");
                        ui.vertical(|ui| {
                            dirty |= ui.checkbox(&mut s.show_hidden, "Show hidden items").changed();
                            dirty |= ui.checkbox(&mut s.show_extensions, "Show file name extensions").changed();
                            dirty |= ui.checkbox(&mut s.fuzzy_search, "Fuzzy filename search").changed();
                            dirty |= ui.checkbox(&mut s.animations, "Animations").changed();
                            dirty |= ui
                                .checkbox(&mut s.queue_transfers, "Queue copies and moves (one at a time)")
                                .changed();
                            dirty |= ui
                                .checkbox(&mut s.verify_copies, "Verify copies (compare checksums)")
                                .on_hover_text("Re-reads every copied file and compares its BLAKE3 checksum with the original. Slower, but catches bad drives and cables.")
                                .changed();
                            #[cfg(windows)]
                            {
                                let r = ui
                                    .checkbox(&mut s.instant_search, "Instant whole-drive search")
                                    .on_hover_text("Reads the NTFS file index like the Everything app. Needs Swift to run as administrator and about 50 MB of memory per million files. Without it, Swift scans folders instead.");
                                if r.changed() {
                                    dirty = true;
                                    if !s.instant_search {
                                        crate::platform::windows::mft::clear();
                                    }
                                }
                            }
                        });
                        ui.end_row();
                    });
                if dirty {
                    self.settings_dirty = true;
                    super::apply_style(ui.ctx(), &self.settings);
                }
                ui.separator();
                ui.strong("Default file manager");
                if cfg!(windows) {
                    ui.label(
                        "Open folders and drives in Swift instead of Explorer (for your user only). \
                         Nothing changes until you click the button; turning it off restores the previous setting.",
                    );
                    let enabled = self.settings_ui.fm_enabled.unwrap_or(self.settings.default_file_manager);
                    ui.add_enabled_ui(!self.settings_ui.fm_busy, |ui| {
                        ui.horizontal(|ui| {
                            if enabled {
                                ui.label("Swift is the default.");
                                if ui.button("Stop using Swift as default").clicked() {
                                    fm_click = Some(false);
                                }
                            } else {
                                ui.label("Explorer is the default.");
                                if ui.button("Make Swift the default").clicked() {
                                    fm_click = Some(true);
                                }
                            }
                        });
                    });
                    #[cfg(windows)]
                    ui.collapsing("Registry keys this changes", |ui| {
                        for k in crate::platform::windows::default_fm::KEYS {
                            ui.monospace(k);
                        }
                    });
                } else {
                    ui.weak("On Linux, set Swift as the handler for inode/directory with: xdg-mime default swift.desktop inode/directory");
                }
                ui.separator();
                self.gdrive_settings(ui);
            });
        if !open {
            self.settings_ui.open = false;
        }
        if let Some(on) = fm_click {
            self.set_default_fm(on);
        }
    }

    fn set_default_fm(&mut self, on: bool) {
        #[cfg(windows)]
        {
            use super::Msg;
            self.settings_ui.fm_busy = true;
            let out = self.out.clone();
            let _ = std::thread::Builder::new()
                .name("default-fm".into())
                .spawn(move || {
                    use crate::platform::windows::default_fm;
                    let r = match std::env::current_exe() {
                        Ok(exe) if on => default_fm::enable(&exe),
                        Ok(_) => default_fm::disable(),
                        Err(e) => Err(e),
                    };
                    let now = default_fm::is_enabled();
                    if let Err(e) = r {
                        out.send(Msg::Toast(
                            ToastKind::Error,
                            format!("Could not change the default: {e}"),
                        ));
                    }
                    out.send(Msg::DefaultFm(now));
                });
        }
        #[cfg(not(windows))]
        {
            let _ = on;
            self.toast(ToastKind::Info, "Not available on this platform");
        }
    }

    pub(super) fn on_default_fm(&mut self, now: bool) {
        let was_click = self.settings_ui.fm_busy;
        self.settings_ui.fm_busy = false;
        self.settings_ui.fm_enabled = Some(now);
        self.settings.default_file_manager = now;
        self.settings_dirty = true;
        if !was_click {
            return;
        }
        self.toast(
            ToastKind::Info,
            if now {
                "Folders now open in Swift"
            } else {
                "Folders open in Explorer again"
            },
        );
    }
}
