//! View menu (sort, group, hidden files, extensions) and the Settings
//! window, including the opt-in default-file-manager toggle.

use super::{App, ToastKind};
use crate::model::{GroupBy, SortKey};
use crate::settings::{Theme, ViewMode};
use egui::{RichText, Ui};

#[derive(Default)]
pub struct SettingsUi {
    pub open: bool,
    /// Registry state as last read (Windows).
    pub fm_enabled: Option<bool>,
    pub fm_busy: bool,
    /// Shortcut being recorded: waits for the next key press.
    pub recording: Option<super::shortcuts::Act>,
    pub shortcut_note: Option<String>,
    /// Cached registry state for the Windows extras (None = read again).
    #[cfg(windows)]
    pub menu_entry: Option<bool>,
    #[cfg(windows)]
    pub win_e: Option<bool>,
    #[cfg(windows)]
    pub extras_error: Option<String>,
    #[cfg(windows)]
    pub desktop_shortcut: bool,
    /// Browser uploads: installed state (None = check again) and the last
    /// result line.
    pub picker_installed: Option<bool>,
    pub picker_note: Option<String>,
}

impl App {
    /// Popup content for the toolbar's sort/group button.
    /// The View button: layouts and icon sizes, compact view, and what to
    /// show, like Explorer's View menu.
    pub(super) fn layout_menu(&mut self, ui: &mut Ui) {
        ui.set_min_width(230.0);
        // Layout, like Explorer's View menu.
        let view = self.pane().view;
        ui.label(egui::RichText::new("Layout").small().weak());
        for size in crate::settings::IconSize::ALL {
            let on = view == ViewMode::Grid && self.settings.icon_size == size;
            if ui.radio(on, size.label()).clicked() && !on {
                self.settings.icon_size = size;
                self.settings_dirty = true;
                super::apply_style(ui.ctx(), &self.settings);
                self.thumbs.clear_queue();
                self.set_view(ViewMode::Grid);
                self.remember_view();
                ui.close();
            }
        }
        if ui.radio(view == ViewMode::List, "List").clicked() {
            self.set_view(ViewMode::List);
            ui.close();
        }
        if ui.radio(view == ViewMode::Details, "Details").clicked() {
            self.set_view(ViewMode::Details);
            ui.close();
        }
        if ui.radio(view == ViewMode::Tiles, "Tiles").clicked() {
            self.set_view(ViewMode::Tiles);
            ui.close();
        }
        if ui.radio(view == ViewMode::Content, "Content").clicked() {
            self.set_view(ViewMode::Content);
            ui.close();
        }
        let mut compact = self.settings.density == crate::settings::Density::Compact;
        if ui.checkbox(&mut compact, "Compact view").changed() {
            self.settings.density = if compact {
                crate::settings::Density::Compact
            } else {
                crate::settings::Density::Comfortable
            };
            self.settings_dirty = true;
            super::apply_style(ui.ctx(), &self.settings);
        }
        ui.separator();
        ui.label(egui::RichText::new("Show").small().weak());
        if ui
            .checkbox(&mut self.settings.show_sidebar, "Navigation pane")
            .changed()
        {
            self.settings_dirty = true;
        }
        let mut details = self.settings.preview_open;
        if ui.checkbox(&mut details, "Details pane").changed() {
            self.toggle_preview();
        }
        if ui
            .checkbox(&mut self.settings.check_boxes, "Item check boxes")
            .changed()
        {
            self.settings_dirty = true;
            super::apply_style(ui.ctx(), &self.settings);
        }
        if ui
            .checkbox(&mut self.settings.show_extensions, "File name extensions")
            .changed()
        {
            self.settings_dirty = true;
        }
        let mut rows_changed = false;
        if ui
            .checkbox(&mut self.settings.show_hidden, "Hidden items")
            .changed()
        {
            rows_changed = true;
        }
        if cfg!(windows)
            && ui
                .checkbox(&mut self.settings.show_system, "Protected operating system files")
                .on_hover_text("Files Windows marks hidden and system (desktop.ini, pagefile.sys…). Changing or deleting them can make Windows misbehave.")
                .changed()
        {
            rows_changed = true;
            if self.settings.show_system {
                self.toast(
                    ToastKind::Info,
                    "Showing protected operating system files. Be careful: changing or deleting them can make Windows misbehave.",
                );
            }
        }
        if rows_changed {
            self.settings_dirty = true;
            for t in &mut self.tabs {
                for p in &mut t.panes {
                    p.rows_dirty = true;
                }
            }
        }
        ui.separator();
        if ui
            .checkbox(&mut self.settings.per_folder_view, "Remember view per folder")
            .on_hover_text("Off: one layout, sort and grouping for every folder (change it once, it applies everywhere).\nOn: each folder keeps its own, like Explorer.")
            .changed()
        {
            self.settings_dirty = true;
            if !self.settings.per_folder_view {
                self.remember_view();
            }
        }
        ui.separator();
        let dual = self.tab().panes.len() > 1;
        if ui.checkbox(&mut dual.clone(), "Dual pane  (F3)").clicked() {
            self.toggle_dual();
        }
    }

    pub(super) fn view_menu(&mut self, ui: &mut Ui) {
        ui.set_min_width(220.0);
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
                self.about_ui(ui);
                ui.separator();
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
                        ui.label("Accent colour");
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 6.0;
                            let text = super::theme::pal(ui).text;
                            for (i, (name, c)) in super::theme::ACCENTS.iter().enumerate() {
                                let on = s.accent.map_or(i == 0, |a| a == *c);
                                let (r, resp) = ui.allocate_exact_size(egui::vec2(22.0, 22.0), egui::Sense::click());
                                let col = egui::Color32::from_rgb(c[0], c[1], c[2]);
                                ui.painter().circle_filled(r.center(), if resp.hovered() { 9.0 } else { 8.0 }, col);
                                if on {
                                    ui.painter().circle_stroke(r.center(), 10.5, egui::Stroke::new(1.5, text));
                                }
                                if resp.on_hover_text(*name).clicked() && !on {
                                    s.accent = if i == 0 { None } else { Some(*c) };
                                    dirty = true;
                                }
                            }
                        });
                        ui.end_row();
                        ui.label("Row density");
                        ui.horizontal(|ui| {
                            use crate::settings::Density;
                            for (d, l) in [(Density::Compact, "Compact"), (Density::Comfortable, "Comfortable"), (Density::Roomy, "Roomy")] {
                                dirty |= ui.radio_value(&mut s.density, d, l).changed();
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
                            for (v, l) in [(ViewMode::Details, "Details"), (ViewMode::List, "List"), (ViewMode::Grid, "Icons"), (ViewMode::Tiles, "Tiles"), (ViewMode::Content, "Content")] {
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
                                .checkbox(&mut s.single_click, "Single-click to open an item")
                                .changed();
                            dirty |= ui
                                .checkbox(&mut s.drag_anywhere, "Drag files from anywhere on the row")
                                .on_hover_text("Off: drag only by the name; the rest of the row starts an area select (like Explorer). Area select always works from empty space.")
                                .changed();
                            dirty |= ui
                                .checkbox(&mut s.commander_keys, "Commander keys (F3 view, F4 edit, F5 copy, F6 move, F7 folder, F8 delete, Tab)")
                                .on_hover_text("Double Commander / Total Commander keys for dual pane. Refresh moves to Ctrl+R and dual pane to Ctrl+F3.")
                                .changed();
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
                egui::CollapsingHeader::new(RichText::new("Dual pane").strong())
                    .id_salt("dual-settings")
                    .show(ui, |ui| self.dual_menu(ui));
                ui.separator();
                if self.shortcuts_ui(ui) {
                    self.settings_dirty = true;
                }
                ui.separator();
                self.updates_ui(ui);
                ui.separator();
                self.portable_ui(ui);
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
                    #[cfg(windows)]
                    if windows_extras_ui(ui, &mut self.settings_ui, &mut self.settings.dialog_jump)
                    {
                        self.settings_dirty = true;
                    }
                    #[cfg(windows)]
                    self.install_ui(ui);
                } else {
                    ui.weak("On Linux, set Swift as the handler for inode/directory with: xdg-mime default swift.desktop inode/directory");
                }
                ui.separator();
                self.browser_uploads_ui(ui);
                ui.separator();
                self.gdrive_settings(ui);
                self.remotes_settings(ui);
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

    /// "Keyboard shortcuts" section. Returns true when a binding changed.
    fn shortcuts_ui(&mut self, ui: &mut Ui) -> bool {
        use super::shortcuts::{ALL, Binding, binding, conflict};
        let mut changed = false;
        // Capture the key for the row being recorded.
        if let Some(a) = self.settings_ui.recording {
            let pressed = ui.ctx().input(|i| {
                i.events.iter().find_map(|e| match e {
                    egui::Event::Key {
                        key,
                        pressed: true,
                        modifiers,
                        ..
                    } => Some((*key, *modifiers)),
                    _ => None,
                })
            });
            if let Some((key, m)) = pressed {
                if key == egui::Key::Escape && !m.any() {
                    self.settings_ui.recording = None;
                } else {
                    let b = Binding::from_event(key, m);
                    if !b.usable() {
                        self.settings_ui.shortcut_note = Some(format!(
                            "{} can't be used alone. Add Ctrl or Alt.",
                            b.text()
                        ));
                    } else if let Some(other) = conflict(&self.settings.shortcuts, b, a) {
                        self.settings_ui.shortcut_note = Some(format!(
                            "{} is already used by {}.",
                            b.text(),
                            other.label()
                        ));
                    } else {
                        let map = &mut self.settings.shortcuts;
                        if b == a.default_binding() {
                            map.remove(a.id());
                        } else {
                            map.insert(a.id().into(), b.text());
                        }
                        self.settings_ui.recording = None;
                        self.settings_ui.shortcut_note = None;
                        changed = true;
                    }
                }
                ui.ctx().input_mut(|i| i.events.clear());
            }
        }
        egui::CollapsingHeader::new(RichText::new("Keyboard shortcuts").strong())
            .id_salt("shortcuts")
            .show(ui, |ui| {
                ui.label(
                    RichText::new(
                        "Click a key to change it, then press the new combination. Esc cancels.",
                    )
                    .color(super::theme::pal(ui).text3),
                );
                if let Some(n) = &self.settings_ui.shortcut_note {
                    ui.colored_label(super::theme::pal(ui).danger, n);
                }
                egui::Grid::new("shortcut-grid")
                    .num_columns(3)
                    .spacing(egui::vec2(12.0, 4.0))
                    .show(ui, |ui| {
                        for a in ALL {
                            ui.label(a.label());
                            let recording = self.settings_ui.recording == Some(a);
                            let text = if recording {
                                "Press keys…".to_string()
                            } else {
                                binding(&self.settings.shortcuts, a)
                                    .map_or("None".into(), |b| b.text())
                            };
                            let mut rt = RichText::new(text).monospace();
                            if recording {
                                rt = rt.color(super::theme::pal(ui).on_accent);
                            }
                            let btn = egui::Button::new(rt)
                                .min_size(egui::vec2(150.0, 24.0))
                                .selected(recording);
                            if ui.add(btn).clicked() {
                                self.settings_ui.recording = if recording { None } else { Some(a) };
                                self.settings_ui.shortcut_note = None;
                            }
                            ui.horizontal(|ui| {
                                let custom = self.settings.shortcuts.contains_key(a.id());
                                if ui.add_enabled(custom, egui::Button::new("Reset")).clicked() {
                                    self.settings.shortcuts.remove(a.id());
                                    changed = true;
                                }
                                let bound = binding(&self.settings.shortcuts, a).is_some();
                                if ui.add_enabled(bound, egui::Button::new("Clear")).clicked() {
                                    self.settings.shortcuts.insert(a.id().into(), String::new());
                                    changed = true;
                                }
                            });
                            ui.end_row();
                        }
                    });
                if !self.settings.shortcuts.is_empty() && ui.button("Reset all shortcuts").clicked()
                {
                    self.settings.shortcuts.clear();
                    changed = true;
                }
            });
        changed
    }

    /// Settings location and portable mode.
    fn portable_ui(&mut self, ui: &mut Ui) {
        let pal = super::theme::pal(ui);
        ui.strong("Portable mode");
        let dir = crate::settings::config_dir();
        if crate::settings::portable_dir().is_some() {
            ui.label("On: settings, tags and pinned folders are kept next to swift.exe, so the whole folder can move to another PC or a USB stick. Delete portable.txt to turn it off.");
        } else {
            ui.label("Keep settings next to swift.exe instead of in your user profile, so the folder can move to another PC or a USB stick.");
            if ui.button("Turn on portable mode").clicked() {
                match turn_on_portable() {
                    Ok(()) => self.toast(
                        ToastKind::Info,
                        "Portable mode is on. Restart Swift to use it.",
                    ),
                    Err(e) => self.toast(
                        ToastKind::Error,
                        format!("Could not turn on portable mode: {e}"),
                    ),
                }
            }
        }
        if let Some(d) = dir {
            ui.label(
                RichText::new(format!("Settings folder: {}", d.display()))
                    .small()
                    .color(pal.text3),
            );
        }
    }

    /// Top of Settings: version and a visible "Check for updates".
    fn about_ui(&mut self, ui: &mut Ui) {
        use crate::update::State;
        let pal = super::theme::pal(ui);
        ui.horizontal(|ui| {
            let (r, _) = ui.allocate_exact_size(egui::vec2(36.0, 36.0), egui::Sense::hover());
            let tex = ui
                .ctx()
                .data_mut(|d| d.get_temp::<egui::TextureHandle>(egui::Id::unique("app-icon")));
            let tex = tex.unwrap_or_else(|| {
                let img = egui::ColorImage::from_rgba_unmultiplied(
                    [64, 64],
                    &crate::icon_art::icon_rgba(64),
                );
                let t = ui
                    .ctx()
                    .load_texture("app-icon", img, egui::TextureOptions::LINEAR);
                ui.ctx()
                    .data_mut(|d| d.insert_temp(egui::Id::unique("app-icon"), t.clone()));
                t
            });
            ui.painter().image(
                tex.id(),
                r,
                egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
                egui::Color32::WHITE,
            );
            ui.vertical(|ui| {
                ui.label(
                    RichText::new(format!("Swift {}", env!("CARGO_PKG_VERSION")))
                        .strong()
                        .size(15.0),
                );
                let status = match &self.update {
                    State::Idle => "".to_string(),
                    State::Checking => "Checking for updates…".into(),
                    State::UpToDate => "You have the latest version.".into(),
                    State::Available(c) => format!(
                        "{} is available.",
                        c.first().cloned().unwrap_or_else(|| "An update".into())
                    ),
                    State::Working(s) => s.clone(),
                    State::Ready(_) => "Update installed. Restart to use it.".into(),
                    State::Failed(e) | State::Unavailable(e) => e.clone(),
                };
                if !status.is_empty() {
                    let c = if matches!(self.update, State::Failed(_)) {
                        pal.danger
                    } else {
                        pal.text2
                    };
                    ui.label(RichText::new(status).small().color(c));
                }
            });
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                match self.update.clone() {
                    State::Available(_) if ui.button("Update now").clicked() => self.run_update(),
                    State::Ready(exe) if ui.button("Restart to update").clicked() => {
                        self.restart_into(&exe)
                    }
                    _ => {}
                }
                if ui
                    .add_enabled(!self.update.busy(), egui::Button::new("Check for updates"))
                    .clicked()
                {
                    self.check_for_updates(true);
                }
            });
        });
    }

    /// "Updates" section.
    fn updates_ui(&mut self, ui: &mut Ui) {
        use crate::update::State;
        ui.strong("Updates");
        if ui
            .checkbox(&mut self.settings.check_updates, "Check for updates when Swift starts")
            .on_hover_text("Asks GitHub (or your git clone) whether a newer version exists. Nothing is downloaded or installed until you click Update.")
            .changed()
        {
            self.settings_dirty = true;
        }
        let pal = super::theme::pal(ui);
        let status = match &self.update {
            State::Idle => String::new(),
            State::Checking => "Checking…".into(),
            State::UpToDate => "Swift is up to date.".into(),
            State::Available(c) => format!("{} ready to install.", crate::update::changes(c.len())),
            State::Working(s) => s.clone(),
            State::Ready(_) => "The new version is built. Restart Swift to use it.".into(),
            State::Failed(e) | State::Unavailable(e) => e.clone(),
        };
        ui.horizontal_wrapped(|ui| {
            if ui
                .add_enabled(!self.update.busy(), egui::Button::new("Check now"))
                .clicked()
            {
                self.check_for_updates(true);
            }
            match self.update.clone() {
                State::Available(_) if ui.button("Update now").clicked() => self.run_update(),
                State::Ready(exe) if ui.button("Restart Swift").clicked() => {
                    self.restart_into(&exe)
                }
                _ => {}
            }
        });
        if !status.is_empty() {
            let c = if matches!(self.update, State::Failed(_)) {
                pal.danger
            } else {
                pal.text2
            };
            ui.label(RichText::new(status).color(c));
        }
        ui.label(
            RichText::new(format!(
                "Updates come from: {}",
                crate::update::source_label()
            ))
            .small()
            .color(pal.text3),
        );
    }
}

/// Create portable.txt beside the executable and copy the current settings
/// into SwiftData so nothing is lost.
fn turn_on_portable() -> std::io::Result<()> {
    let exe = std::env::current_exe()?;
    let dir = exe
        .parent()
        .ok_or_else(|| std::io::Error::other("no folder"))?;
    let data = dir.join("SwiftData");
    std::fs::create_dir_all(&data)?;
    if let Some(cur) = crate::settings::config_dir() {
        for name in ["settings.toml", "tags.toml"] {
            let from = cur.join(name);
            if from.is_file() && !data.join(name).exists() {
                std::fs::copy(&from, data.join(name))?;
            }
        }
    }
    std::fs::write(
        dir.join("portable.txt"),
        "Swift keeps its settings in the SwiftData folder next to this file.\nDelete this file to use your user profile again.\n",
    )
}

/// "Open in Swift" menu entry, Win+E and file-dialog jump (Windows; the
/// registry is written only when a box is clicked). True when
/// `dialog_jump` changed.
#[cfg(windows)]
fn windows_extras_ui(ui: &mut Ui, st: &mut SettingsUi, dialog_jump: &mut bool) -> bool {
    use crate::platform::windows::default_fm as fm;
    let menu = *st.menu_entry.get_or_insert_with(fm::menu_entry_enabled);
    let wine = *st.win_e.get_or_insert_with(fm::win_e_enabled);
    let set = |on: bool, f: fn(&std::path::Path, bool) -> std::io::Result<()>| -> Option<String> {
        match std::env::current_exe() {
            Ok(exe) => f(&exe, on).err().map(|e| e.to_string()),
            Err(e) => Some(e.to_string()),
        }
    };
    ui.add_space(6.0);
    let mut m = menu;
    if ui
        .checkbox(
            &mut m,
            "Add \"Open in Swift\" to Explorer's right-click menu",
        )
        .on_hover_text(fm::MENU_KEYS.join("\n"))
        .changed()
    {
        st.extras_error = set(m, fm::set_menu_entry);
        st.menu_entry = None;
    }
    let mut w = wine;
    if ui
        .checkbox(&mut w, "Win+E opens Swift")
        .on_hover_text(format!(
            "Turn off to give Win+E back to Explorer.\n{}",
            fm::WIN_E_KEYS.join("\n")
        ))
        .changed()
    {
        st.extras_error = set(w, fm::set_win_e);
        st.win_e = None;
    }
    if wine {
        ui.indent("win-e", |ui| {
            if crate::platform::windows::hotkey::win_e_active() {
                ui.weak("Active: Swift's background helper answers Win+E.");
            } else {
                ui.weak(
                    "Explorer keeps Win+E until it restarts. Sign out and back in, or \
                     restart Explorer now (this closes open Explorer windows).",
                );
                if ui.button("Restart Explorer").clicked() {
                    std::thread::spawn(fm::restart_explorer);
                }
            }
        });
    }
    let jump = ui
        .checkbox(
            dialog_jump,
            "Ctrl+G in Open/Save dialogs jumps to Swift's folder",
        )
        .on_hover_text(
            "In a standard Windows file dialog (for example a browser's upload \
             picker), Ctrl+G goes to the folder open in Swift and types the \
             names of the files selected there; you press Open. Works while \
             Swift is running. No registry changes, nothing is injected into \
             other programs, and Ctrl+G is taken only while such a dialog is \
             in front.",
        )
        .changed();
    if let Some(e) = &st.extras_error {
        ui.colored_label(super::theme::pal(ui).danger, e);
    }
    jump
}

#[cfg(windows)]
impl App {
    /// "Install Swift" (per user): Start menu, Settings › Apps entry.
    fn install_ui(&mut self, ui: &mut Ui) {
        use crate::platform::windows::install;
        ui.add_space(8.0);
        ui.strong("Install");
        if install::running_installed() {
            ui.label("Swift is installed: Start menu, and Settings › Apps to uninstall.");
            if ui.button("Uninstall…").clicked() {
                install::uninstall_from_cli();
                if !install::is_installed() {
                    self.ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                }
            }
            return;
        }
        ui.label(
            "Copy Swift to your programs folder and add it to the Start menu and Settings › Apps \
             (for your user, no admin needed). Updates then install there.",
        );
        ui.horizontal(|ui| {
            ui.checkbox(
                &mut self.settings_ui.desktop_shortcut,
                "Desktop shortcut too",
            );
            if ui.button("Install Swift").clicked() {
                match install::install(self.settings_ui.desktop_shortcut) {
                    Ok(exe) => {
                        self.toast(ToastKind::Info, "Installed. Starting the installed copy…");
                        self.restart_into(&exe);
                    }
                    Err(e) => self.toast(ToastKind::Error, format!("Install failed: {e}")),
                }
            }
        });
        ui.collapsing("Registry keys this changes", |ui| {
            for k in install::KEYS {
                ui.monospace(k);
            }
        });
    }
}

impl App {
    /// Settings › Browser uploads: set up the "Swift file picker" extension.
    fn browser_uploads_ui(&mut self, ui: &mut Ui) {
        use crate::picker;
        ui.strong("Browser uploads");
        ui.label(
            "Upload buttons in Chrome, Edge and Firefox open Swift instead of the system \
             file dialog. Shift+click an upload button for the usual dialog.",
        );
        let st = &mut self.settings_ui;
        let installed = *st.picker_installed.get_or_insert_with(picker::is_installed);
        ui.horizontal(|ui| {
            let label = if installed {
                "Set up again"
            } else {
                "Set up browser uploads"
            };
            if ui.button(label).clicked() {
                st.picker_note = Some(
                    match std::env::current_exe().and_then(|e| picker::install(&e)) {
                        Ok(_) => {
                            "Done. Now load the extension in your browser (steps below).".into()
                        }
                        Err(e) => format!("Setup failed: {e}"),
                    },
                );
                st.picker_installed = None;
            }
            if installed && ui.button("Remove").clicked() {
                picker::uninstall();
                st.picker_note = Some(
                    "Removed. Also remove \"Swift file picker\" from your browser's extensions."
                        .into(),
                );
                st.picker_installed = None;
            }
        });
        if let Some(n) = &st.picker_note {
            ui.label(n);
        }
        if !installed {
            return;
        }
        let Some(dir) = picker::extension_dir() else {
            return;
        };
        ui.add_space(4.0);
        ui.label("Load the extension once:");
        ui.label(
            "Chrome or Edge: open chrome://extensions (edge://extensions), turn on \
             Developer mode, click Load unpacked and choose this folder:",
        );
        ui.add(egui::Label::new(egui::RichText::new(dir.display().to_string()).monospace()).wrap());
        ui.horizontal(|ui| {
            if ui.small_button("Copy").clicked() {
                ui.ctx().copy_text(dir.display().to_string());
            }
            if ui.small_button("Open").clicked() {
                self.navigate(super::pane::Location::Folder(dir.clone()));
            }
        });
        ui.label(
            "Firefox: open about:debugging › This Firefox › Load Temporary Add-on and \
             choose manifest.json in that folder (Firefox keeps unsigned add-ons only \
             until it restarts).",
        );
        #[cfg(windows)]
        ui.collapsing("Registry keys this adds", |ui| {
            for (k, _) in picker::REG_KEYS {
                ui.monospace(format!("HKCU\\{k}"));
            }
        });
    }
}
