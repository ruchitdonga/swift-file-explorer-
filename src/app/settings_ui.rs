//! View menu (sort, group, hidden files, extensions) and the Settings
//! window, including the opt-in default-file-manager toggle.

use super::theme::{self, Pal};
use super::{App, ToastKind, design};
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
    /// "Open folders from other apps in Swift" (None = read again).
    #[cfg(windows)]
    pub explorer_catch: Option<bool>,
    /// "Use Swift for Open dialogs" (registry state, None = read again).
    #[cfg_attr(not(windows), allow(dead_code))]
    pub open_dialogs: Option<bool>,
    /// Quick search's hotkey (None = read again; Some(None) = off).
    #[cfg(windows)]
    pub quick: Option<Option<crate::platform::windows::quick::Hotkey>>,
    #[cfg(windows)]
    pub extras_error: Option<String>,
    #[cfg(windows)]
    pub desktop_shortcut: bool,
    /// Page shown in Settings.
    pub page: Page,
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
                self.set_icon_view(size);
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
        for (v, name, tip) in [
            (
                ViewMode::Photos,
                "Photos",
                "Pictures in their own shapes, filling the width (Ctrl+Shift+9)",
            ),
            (
                ViewMode::Columns,
                "Columns",
                "Folders side by side, like Finder. Left and Right move between them (Ctrl+Shift+0)",
            ),
        ] {
            if ui.radio(view == v, name).on_hover_text(tip).clicked() {
                self.set_view(v);
                ui.close();
            }
        }
        if view == ViewMode::Photos {
            ui.horizontal(|ui| {
                ui.label("Photo size");
                for (size, name) in crate::settings::IconSize::ALL
                    .into_iter()
                    .zip(["XL", "L", "M", "S"])
                {
                    let on = self.settings.icon_size == size;
                    if ui
                        .selectable_label(on, name)
                        .on_hover_text(size.label())
                        .clicked()
                    {
                        self.settings.icon_size = size;
                        self.settings_dirty = true;
                        super::apply_style(ui.ctx(), &self.settings);
                    }
                }
            });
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
            self.show_hidden_changed();
        }
        ui.separator();
        if ui
            .checkbox(&mut self.settings.per_folder_view, "Remember view per folder")
            .on_hover_text("Off: one layout, sort and grouping for every folder (change it once, it applies everywhere). Only Downloads always keeps its own.\nOn: each folder keeps its own, like Explorer.")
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
        ui.label(egui::RichText::new("Then by").small().weak())
            .on_hover_text("Orders items the first sort calls equal. Shift+click on a column header does the same.");
        for (k, label) in [
            (None, "(None)"),
            (Some(SortKey::Name), "Name"),
            (Some(SortKey::Modified), "Date modified"),
            (Some(SortKey::Type), "Type"),
            (Some(SortKey::Size), "Size"),
        ] {
            if k == Some(sort.key) {
                continue;
            }
            let on = sort.then == k;
            if ui.radio(on, label).clicked() {
                self.actions.push(match k {
                    Some(k) => super::Action::SortThen(k),
                    None => super::Action::NoSortThen,
                });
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

    /// "Hidden items" was switched: every folder and the sidebar follow.
    pub(super) fn show_hidden_changed(&mut self) {
        self.settings_dirty = true;
        for p in self.tabs.iter_mut().flat_map(|t| &mut t.panes) {
            p.rows_dirty = true;
        }
        self.side_tree.reload(&self.ctx, self.settings.show_hidden);
    }

    pub(super) fn settings_window(&mut self, ctx: &egui::Context) {
        // Recording a shortcut blocks every other key, so it must end when
        // its page isn't showing (closed window, another page).
        if !self.settings_ui.open || self.settings_ui.page != Page::Keyboard {
            self.settings_ui.recording = None;
        }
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
        let screen = ctx.content_rect();
        // Fits any window size (Swift's window can be as small as 480 x 320).
        let min = egui::vec2(400.0, 240.0);
        let max = (screen.size() - egui::vec2(16.0, 16.0)).max(min);
        let size = (screen.size() - egui::vec2(40.0, 40.0))
            .clamp(min, egui::vec2(880.0, 660.0))
            .min(max);
        let (d, pal) = (design::now(), theme::pal_ctx(ctx));
        let round = if d.flat() { d.card } else { d.pane.max(d.card) };
        let glass = d.tabs == design::Tabs::Glass;
        let fill = if glass { pal.gap } else { d.page_fill(&pal) };
        let line = if glass {
            egui::Stroke::new(1.0, pal.text.gamma_multiply(0.18))
        } else {
            egui::Stroke::new(1.0, theme::mix(pal.card_stroke, pal.text, 0.06))
        };
        let frame = egui::Frame::new()
            .fill(fill)
            .stroke(line)
            .corner_radius(round)
            .shadow(ctx.global_style().visuals.window_shadow);
        egui::Window::new("Settings")
            .id(egui::Id::unique("settings"))
            .title_bar(false)
            .frame(frame)
            .resizable(true)
            .default_size(size)
            .min_size(min)
            .max_size(max)
            .pivot(egui::Align2::CENTER_CENTER)
            .default_pos(screen.center())
            .show(ctx, |ui| self.settings_body(ui, d, &pal, f32::from(round)));
    }

    /// The pages on the left and the open one on the right, shaped like the
    /// main window in the same design.
    fn settings_body(&mut self, ui: &mut Ui, d: &design::Design, pal: &Pal, round: f32) {
        let (all, _) = ui.allocate_exact_size(ui.available_size(), egui::Sense::hover());
        design::backdrop(ui.painter(), all.shrink(0.5), round, d, pal);
        if d.tabs == design::Tabs::Glass {
            // Buttons and fields are panes too, not solid blocks.
            let light = egui::Color32::WHITE;
            let (rest, over) = if pal.dark { (0.08, 0.14) } else { (0.7, 0.95) };
            let line = egui::Stroke::new(1.0, pal.text.gamma_multiply(0.13));
            let v = ui.visuals_mut();
            v.text_edit_bg_color = Some(light.gamma_multiply(rest * 0.7));
            let w = &mut v.widgets;
            for (w, t) in [
                (&mut w.inactive, rest),
                (&mut w.hovered, over),
                (&mut w.active, rest * 0.7),
                (&mut w.open, over),
            ] {
                w.weak_bg_fill = light.gamma_multiply(t);
                w.bg_stroke = line;
            }
        }
        let small = all.width() < 640.0;
        let gap = if d.side_boxed && !d.flat() {
            f32::from(d.gap)
        } else {
            0.0
        };
        let nav_w = if small { 174.0 } else { 206.0 };
        let nav = egui::Rect::from_min_max(
            all.min + egui::vec2(gap, gap),
            egui::pos2(all.left() + gap + nav_w, all.bottom() - gap),
        );
        if gap > 0.0 {
            // A floating panel, like the sidebar.
            ui.painter().rect(
                nav,
                egui::CornerRadius::same(d.pane),
                d.side_fill(pal),
                d.pane_line(pal),
                egui::StrokeKind::Inside,
            );
        } else {
            let line = d.pane_line(pal);
            ui.painter().vline(nav.right(), all.y_range(), line);
        }
        let head = 52.0;
        ui.painter().text(
            egui::pos2(nav.left() + 18.0, nav.top() + head / 2.0),
            egui::Align2::LEFT_CENTER,
            "Settings",
            theme::semibold(16.0),
            pal.text,
        );
        let list = egui::Rect::from_min_max(
            egui::pos2(nav.left() + 6.0, nav.top() + head),
            nav.max - egui::vec2(6.0, 8.0),
        );
        ui.scope_builder(egui::UiBuilder::new().max_rect(list), |ui| {
            ui.spacing_mut().item_spacing.y = 2.0;
            egui::ScrollArea::vertical()
                .id_salt("settings-nav")
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    for page in Page::ALL {
                        if nav_item(ui, page, self.settings_ui.page == page) {
                            self.settings_ui.page = page;
                        }
                    }
                });
        });
        // The page. Its scroll bar runs along the window's edge.
        let side = if small { 16.0 } else { 24.0 };
        let body = egui::Rect::from_min_max(
            egui::pos2(nav.right() + side, all.top() + 1.0),
            egui::pos2(all.right() - 6.0, all.bottom() - 1.0),
        );
        ui.scope_builder(egui::UiBuilder::new().max_rect(body), |ui| {
            let page = self.settings_ui.page;
            ui.add_space(16.0);
            page_title(ui, page.label(), page.blurb());
            egui::ScrollArea::vertical()
                .id_salt(("settings-page", page as u8))
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    ui.set_max_width(ui.available_width() - side + 8.0);
                    self.settings_page(ui, page);
                    ui.add_space(12.0);
                });
        });
        // Last, so it is on top.
        let r = egui::Rect::from_center_size(
            egui::pos2(all.right() - 27.0, all.top() + 27.0),
            egui::vec2(32.0, 32.0),
        );
        let resp = ui
            .interact(r, ui.scope_id().with("close"), egui::Sense::click())
            .on_hover_text("Close (Esc)");
        resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, "Close settings"));
        let t = super::fx::fade(ui.ctx(), resp.id, resp.hovered(), 0.12);
        ui.painter()
            .rect_filled(r, d.corner(), pal.hover.gamma_multiply(t));
        super::icons::glyph(
            ui.painter(),
            egui::Rect::from_center_size(r.center(), egui::vec2(14.0, 14.0)),
            super::icons::Glyph::Close,
            theme::mix(pal.text2, pal.text, t),
        );
        if resp.clicked() {
            self.settings_ui.open = false;
        }
    }

    fn settings_page(&mut self, ui: &mut Ui, page: Page) {
        match page {
            Page::General => {
                card(ui, None, |ui| self.about_ui(ui));
                card(ui, Some("Updates"), |ui| self.updates_ui(ui));
                card(ui, Some("Settings location"), |ui| self.portable_ui(ui));
                #[cfg(windows)]
                card(ui, Some("Install"), |ui| self.install_ui(ui));
            }
            Page::Appearance => self.appearance_page(ui),
            Page::Files => self.files_page(ui),
            Page::Dual => self.dual_page(ui),
            Page::Keyboard => {
                card(ui, None, |ui| {
                    if self.shortcuts_ui(ui) {
                        self.settings_dirty = true;
                    }
                });
            }
            Page::Integration => self.integration_page(ui),
            Page::Uploads => card(ui, None, |ui| self.browser_uploads_ui(ui)),
            Page::Downloads => self.downloads_page(ui),
            Page::Nearby => self.nearby_page(ui),
            Page::Cloud => {
                card(ui, Some("Google Drive"), |ui| self.gdrive_settings(ui));
                if self
                    .gdrive
                    .detect
                    .as_ref()
                    .is_some_and(|d| d.rclone.is_some())
                {
                    card(
                        ui,
                        Some("More accounts (Google Drive, OneDrive, Dropbox…)"),
                        |ui| self.remotes_settings(ui),
                    );
                }
            }
        }
    }

    fn appearance_page(&mut self, ui: &mut Ui) {
        self.themes_refresh();
        let mut dirty = false;
        card(ui, Some("Look"), |ui| {
            let s = &mut self.settings;
            row(
                ui,
                "Theme",
                Some("Follow Windows, or always light or dark."),
                |ui| {
                    dirty |= segmented(
                        ui,
                        &mut s.theme,
                        &[
                            (Theme::System, "System"),
                            (Theme::Light, "Light"),
                            (Theme::Dark, "Dark"),
                        ],
                    );
                },
            );
            rule(ui);
            dirty |= super::themes_ui::designs(ui, s);
            rule(ui);
            dirty |= super::themes_ui::gallery(ui, s);
            rule(ui);
            if cfg!(windows) {
                row(
                    ui,
                    "Swift's file icons",
                    Some(
                        "Swift's own icons for files and folders instead of Windows' ones. Programs keep theirs.",
                    ),
                    |ui| dirty |= switch(ui, &mut s.swift_icons).changed(),
                );
                rule(ui);
            }
            row(ui, "Accent colour", None, |ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                let text = theme::pal(ui).text;
                // Right-to-left layout: draw the swatches in reverse.
                // The first is the theme's own colour (Swift's is orange).
                let dark = theme::pal(ui).dark;
                let own = theme::own_accent(dark);
                let mut all = theme::ACCENTS.to_vec();
                let first = ("The theme's own", [own.r(), own.g(), own.b()]);
                if s.colors.is_empty() {
                    all[0] = first;
                } else {
                    all.insert(0, first);
                }
                for (i, (name, c)) in all.iter().enumerate().rev() {
                    let on = s.accent.map_or(i == 0, |a| i > 0 && a == *c);
                    let (r, resp) =
                        ui.allocate_exact_size(egui::vec2(24.0, 24.0), egui::Sense::click());
                    let col = egui::Color32::from_rgb(c[0], c[1], c[2]);
                    ui.painter().circle_filled(
                        r.center(),
                        if resp.hovered() { 9.5 } else { 8.5 },
                        col,
                    );
                    if on {
                        ui.painter()
                            .circle_stroke(r.center(), 11.0, egui::Stroke::new(1.5, text));
                    }
                    if resp.on_hover_text(*name).clicked() && !on {
                        s.accent = if i == 0 { None } else { Some(*c) };
                        dirty = true;
                    }
                }
            });
            rule(ui);
            row(ui, "Text size", None, |ui| {
                // Applied when the slider is let go, or on a click or typed
                // number (never mid-drag: the slider would move away).
                let r = ui.add(egui::Slider::new(&mut s.ui_scale, 0.8..=1.6).step_by(0.05));
                dirty |= r.drag_stopped() || (r.changed() && !r.dragged());
            });
            rule(ui);
            row(
                ui,
                "Row height",
                Some("How tightly rows are packed."),
                |ui| {
                    use crate::settings::Density;
                    dirty |= segmented(
                        ui,
                        &mut s.density,
                        &[
                            (Density::Compact, "Compact"),
                            (Density::Comfortable, "Comfortable"),
                            (Density::Roomy, "Roomy"),
                        ],
                    );
                },
            );
            rule(ui);
            row(ui, "Animations", Some("Fades and smooth movement."), |ui| {
                dirty |= switch(ui, &mut s.animations).changed();
            });
            rule(ui);
            row(
                ui,
                "Selection bar",
                Some(
                    "A floating bar with Copy, Cut, Rename, Convert and Delete when files are selected.",
                ),
                |ui| {
                    dirty |= switch(ui, &mut s.selection_bar).changed();
                },
            );
        });
        dirty |= self.own_themes_ui(ui);
        if dirty {
            self.settings_dirty = true;
            super::apply_style(ui.ctx(), &self.settings);
        }
    }

    fn files_page(&mut self, ui: &mut Ui) {
        let mut dirty = false;
        let hidden_was = self.settings.show_hidden;
        let out = self.out.clone();
        let mut rules = false;
        card(ui, Some("Browsing"), |ui| {
            let s = &mut self.settings;
            row(ui, "New folders open in", None, |ui| {
                dirty |= segmented(
                    ui,
                    &mut s.default_view,
                    &[
                        (ViewMode::Details, "Details"),
                        (ViewMode::List, "List"),
                        (ViewMode::Grid, "Icons"),
                        (ViewMode::Tiles, "Tiles"),
                        (ViewMode::Content, "Content"),
                        (ViewMode::Photos, "Photos"),
                        (ViewMode::Columns, "Columns"),
                    ],
                );
            });
            rule(ui);
            row(
                ui,
                "Folder rules",
                Some("Sort new files into folders, rename them or clear out old ones."),
                |ui| rules = ui.button("Set up…").clicked(),
            );
            rule(ui);
            switch_row(ui, &mut dirty, &mut s.show_hidden, "Hidden items", None);
            rule(ui);
            switch_row(
                ui,
                &mut dirty,
                &mut s.show_extensions,
                "File name extensions",
                None,
            );
            rule(ui);
            switch_row(
                ui,
                &mut dirty,
                &mut s.single_click,
                "Open with a single click",
                Some("Like a web page: one click opens, hover selects."),
            );
            rule(ui);
            switch_row(
                ui,
                &mut dirty,
                &mut s.drag_whole_row,
                "Drag from anywhere on a row",
                Some(
                    "Off, like File Explorer: drag by the icon or name (or anywhere on a selected item); dragging from blank space draws a selection box.",
                ),
            );
            rule(ui);
            switch_row(
                ui,
                &mut dirty,
                &mut s.git_status,
                "Git status",
                Some(
                    "In a code folder: M beside changed files, U beside new ones, and the branch in the status bar. Swift only reads; it never runs git.",
                ),
            );
            rule(ui);
            switch_row(
                ui,
                &mut dirty,
                &mut s.save_thumbnails,
                "Remember thumbnails",
                Some(
                    "Folders of pictures open faster the second time. Takes up to 200 MB of disk space.",
                ),
            );
            row(ui, "Saved thumbnails", None, |ui| {
                if ui.button("Clear").clicked() {
                    let out = out.clone();
                    let _ = std::thread::Builder::new()
                        .name("clear-thumbs".into())
                        .spawn(move || {
                            let n = crate::thumbstore::clear();
                            out.send(super::Msg::Toast(
                                ToastKind::Info,
                                format!("Cleared {} of saved thumbnails", crate::util::fmt_size(n)),
                            ));
                        });
                }
            });
            rule(ui);
            switch_row(
                ui,
                &mut dirty,
                &mut s.paste_as_file,
                "Paste copied pictures and text as files",
                Some(
                    "Ctrl+V in a folder saves a copied picture as PNG and copied text as a text file.",
                ),
            );
        });
        card(ui, Some("Search"), |ui| {
            let s = &mut self.settings;
            switch_row(
                ui,
                &mut dirty,
                &mut s.fuzzy_search,
                "Fuzzy filename search",
                Some("Also find names with letters in between (\"rprt\" finds report)."),
            );
            #[cfg(windows)]
            {
                rule(ui);
                let was = s.instant_search;
                switch_row(
                    ui,
                    &mut dirty,
                    &mut s.instant_search,
                    "Instant whole-drive search",
                    Some(
                        "Reads the NTFS index like Everything. Needs administrator; ~50 MB per million files.",
                    ),
                );
                if was && !s.instant_search {
                    crate::platform::windows::mft::clear();
                }
            }
        });
        card(ui, Some("Convert dial"), |ui| {
            let s = &mut self.settings;
            switch_row(
                ui,
                &mut dirty,
                &mut s.dial_shift,
                "Shift opens the dial while dragging",
                Some(
                    "Shift: formats, Ctrl+Shift: tools. F8 and F9 always work. Also in the right-click menu.",
                ),
            );
            rule(ui);
            switch_row(
                ui,
                &mut dirty,
                &mut s.convert_subfolder,
                "Put results in a \"Converted\" folder",
                Some("Off: next to the original. Nothing is ever overwritten."),
            );
            rule(ui);
            row(
                ui,
                "Office files (Word, Excel, PowerPoint)",
                Some(if crate::convert::office::available() {
                    "Converted with Microsoft Office or LibreOffice."
                } else {
                    "Needs Microsoft Office or LibreOffice installed."
                }),
                |_| {},
            );
            rule(ui);
            let ff = crate::convert::ffmpeg::exe();
            row(
                ui,
                "ffmpeg (audio and video)",
                Some(if ff.is_some() {
                    "Found."
                } else {
                    "Not found: put ffmpeg.exe next to swift.exe or on PATH."
                }),
                |_| {},
            );
        });
        card(ui, Some("Copying and moving"), |ui| {
            let s = &mut self.settings;
            switch_row(
                ui,
                &mut dirty,
                &mut s.queue_transfers,
                "One transfer at a time",
                Some("Queue copies and moves instead of running them together."),
            );
            rule(ui);
            switch_row(
                ui,
                &mut dirty,
                &mut s.verify_copies,
                "Verify copies",
                Some(
                    "Re-read every copied file and compare checksums. Slower, catches bad drives.",
                ),
            );
        });
        if self.settings.show_hidden != hidden_was {
            self.show_hidden_changed();
        }
        if rules {
            self.settings_ui.open = false;
            self.open_rules();
        }
        if dirty {
            self.settings_dirty = true;
            super::apply_style(ui.ctx(), &self.settings);
        }
    }

    fn dual_page(&mut self, ui: &mut Ui) {
        let mut dirty = false;
        card(ui, Some("Layout"), |ui| {
            let s = &mut self.settings;
            row(ui, "Panes", None, |ui| {
                dirty |= segmented(
                    ui,
                    &mut s.dual_stacked,
                    &[(false, "Side by side"), (true, "One above the other")],
                );
            });
            rule(ui);
            row(
                ui,
                "Pane sizes",
                Some("Or drag the divider; double-click it for equal sizes."),
                |ui| {
                    if ui.button("Equal sizes").clicked() {
                        s.dual_ratio = 0.5;
                        dirty = true;
                    }
                },
            );
            rule(ui);
            switch_row(
                ui,
                &mut dirty,
                &mut s.dual_at_start,
                "Start in dual pane",
                None,
            );
            rule(ui);
            switch_row(
                ui,
                &mut dirty,
                &mut s.fkey_bar,
                "Button bar",
                Some("View, edit, copy or move to the other pane, new folder, delete."),
            );
        });
        card(ui, Some("Behaviour"), |ui| {
            let s = &mut self.settings;
            switch_row(
                ui,
                &mut dirty,
                &mut s.sync_nav,
                "Synchronous browsing",
                Some("Open or leave a folder in one pane and the other follows."),
            );
            rule(ui);
            switch_row(
                ui,
                &mut dirty,
                &mut s.commander_keys,
                "Commander keys",
                Some("Total Commander keys: F3–F8 and Tab. Refresh moves to Ctrl+R."),
            );
        });
        if dirty {
            self.settings_dirty = true;
            super::apply_style(ui.ctx(), &self.settings);
        }
    }

    fn integration_page(&mut self, ui: &mut Ui) {
        if !cfg!(windows) {
            card(ui, Some("Default file manager"), |ui| {
                ui.label(
                    "To open folders in Swift from other apps, run:\nxdg-mime default swift.desktop inode/directory",
                );
            });
            card(ui, Some("Quick search"), |ui| {
                ui.label(
                    "Finds apps, files and settings from any program. Add a keyboard shortcut in \
                     your system's settings (for example Alt+Space) that runs:\nswift --quick-search",
                );
                if ui.button("Try it").clicked() {
                    self.open_quick_search();
                }
            });
            return;
        }
        let mut fm_click: Option<bool> = None;
        card(ui, Some("Default file manager"), |ui| {
            let enabled = self
                .settings_ui
                .fm_enabled
                .unwrap_or(self.settings.default_file_manager);
            ui.add_enabled_ui(!self.settings_ui.fm_busy, |ui| {
                row(
                    ui,
                    if enabled {
                        "Swift opens folders and drives"
                    } else {
                        "Explorer opens folders and drives"
                    },
                    Some("For your user only. Turning it off restores the previous setting."),
                    |ui| {
                        if enabled {
                            if ui.button("Use Explorer").clicked() {
                                fm_click = Some(false);
                            }
                        } else if ui.button("Use Swift").clicked() {
                            fm_click = Some(true);
                        }
                    },
                );
            });
            #[cfg(windows)]
            ui.collapsing("Registry keys this changes", |ui| {
                for k in crate::platform::windows::default_fm::KEYS {
                    ui.monospace(k);
                }
            });
        });
        #[cfg(windows)]
        card(ui, Some("Shortcuts into Swift"), |ui| {
            if windows_extras_ui(ui, &mut self.settings_ui, &mut self.settings.dialog_jump) {
                self.settings_dirty = true;
            }
        });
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
        {
            {
                if let Some(n) = &self.settings_ui.shortcut_note {
                    ui.colored_label(theme::pal(ui).danger, n);
                }
                for (i, a) in ALL.into_iter().enumerate() {
                    if i > 0 {
                        rule(ui);
                    }
                    row(ui, a.label(), None, |ui| {
                        // Right to left.
                        let bound = binding(&self.settings.shortcuts, a);
                        let clear = egui::Button::new("Clear");
                        if ui.add_enabled(bound.is_some(), clear).clicked() {
                            self.settings.shortcuts.insert(a.id().into(), String::new());
                            changed = true;
                        }
                        let custom = self.settings.shortcuts.contains_key(a.id());
                        if ui.add_enabled(custom, egui::Button::new("Reset")).clicked() {
                            self.settings.shortcuts.remove(a.id());
                            changed = true;
                        }
                        let recording = self.settings_ui.recording == Some(a);
                        let text = if recording {
                            "Press keys…".to_string()
                        } else {
                            bound.map_or("None".into(), |b| b.text())
                        };
                        let mut rt = RichText::new(text).monospace();
                        if recording {
                            rt = rt.color(theme::pal(ui).on_accent);
                        }
                        let btn = egui::Button::new(rt)
                            .min_size(egui::vec2(150.0, 26.0))
                            .selected(recording);
                        if ui.add(btn).clicked() {
                            self.settings_ui.recording = if recording { None } else { Some(a) };
                            self.settings_ui.shortcut_note = None;
                        }
                    });
                }
                if !self.settings.shortcuts.is_empty() && ui.button("Reset all shortcuts").clicked()
                {
                    self.settings.shortcuts.clear();
                    changed = true;
                }
            }
        }
        changed
    }

    /// Settings location and portable mode.
    fn portable_ui(&mut self, ui: &mut Ui) {
        let pal = theme::pal(ui);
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
        let pal = theme::pal(ui);
        // Narrow window: the buttons go on their own line under the version.
        let narrow = ui.available_width() < 420.0;
        ui.horizontal(|ui| {
            let (r, _) = ui.allocate_exact_size(egui::vec2(36.0, 36.0), egui::Sense::hover());
            let tex = ui
                .ctx()
                .data_mut(|d| d.get_temp::<egui::TextureHandle>(egui::Id::unique("app-icon")));
            let tex = tex.unwrap_or_else(|| {
                let img = egui::ColorImage::from_rgba_unmultiplied(
                    [128, 128],
                    &crate::icon_art::icon_rgba(128),
                );
                let t = ui
                    .ctx()
                    .load_texture("app-icon", img, crate::thumbs::SMOOTH);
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
                if matches!(self.update, State::Idle) {
                    ui.add_space(8.0);
                }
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
            if !narrow {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    self.update_buttons(ui);
                });
            }
        });
        if narrow {
            ui.add_space(6.0);
            ui.horizontal_wrapped(|ui| self.update_buttons(ui));
        }
    }

    /// Check for updates / Update now / Restart (right to left in a row).
    fn update_buttons(&mut self, ui: &mut Ui) {
        use crate::update::State;
        match self.update.clone() {
            State::Available(_) if ui.button("Update now").clicked() => self.run_update(),
            State::Ready(exe) if ui.button("Restart to update").clicked() => {
                self.restart_into(&exe)
            }
            // The download failed: Setup installs over this copy instead.
            State::Failed(_)
                if crate::update::uses_releases()
                    && ui
                        .button("Download Setup")
                        .on_hover_text(
                            "Opens the download page. Run Swift-Setup from there: it replaces \
                             the installed Swift, so you never end up with two.",
                        )
                        .clicked() =>
            {
                if let Err(e) = opener::open(crate::update::download_page()) {
                    self.toast(ToastKind::Error, format!("Could not open the browser: {e}"));
                }
            }
            _ => {}
        }
        if ui
            .add_enabled(!self.update.busy(), egui::Button::new("Check for updates"))
            .clicked()
        {
            self.check_for_updates(true);
        }
    }

    /// "Updates" section.
    fn updates_ui(&mut self, ui: &mut Ui) {
        let mut dirty = false;
        switch_row(
            ui,
            &mut dirty,
            &mut self.settings.check_updates,
            "Check when Swift starts",
            Some("Nothing is downloaded or installed until you click Update."),
        );
        if dirty {
            self.settings_dirty = true;
        }
        let pal = theme::pal(ui);
        rule(ui);
        ui.add_space(6.0);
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

/// "Running", or a Start button when a switched-on helper isn't.
#[cfg(windows)]
fn helper_state(ui: &mut Ui, flag: &str) {
    use crate::platform::windows::helpers;
    let pal = theme::pal(ui);
    if helpers::is_running(flag) {
        ui.label(egui::RichText::new("Running").small().color(pal.text2));
    } else if ui
        .small_button("Start")
        .on_hover_text("The background helper isn't running")
        .clicked()
    {
        std::thread::spawn(helpers::start_missing);
    }
}

/// Quick search anywhere: on or off, and its hotkey.
#[cfg(windows)]
fn quick_search_ui(ui: &mut Ui, st: &mut SettingsUi) {
    use crate::platform::windows::quick::{self, Hotkey};
    let now = *st.quick.get_or_insert_with(quick::wanted);
    let mut new = now;
    let desc = match now {
        None => {
            "A search box for apps, files and settings that opens over any program with a hotkey."
                .to_string()
        }
        Some(k) if quick::active() => format!("Press {} in any program.", k.label()),
        Some(k) => format!(
            "{} isn't Swift's yet. If this stays, another program uses it: choose another one.",
            k.label()
        ),
    };
    row(ui, "Quick search anywhere", Some(&desc), |ui| {
        let mut on = now.is_some();
        if switch(ui, &mut on)
            .on_hover_text(format!(
                "Runs a small background helper (started at sign-in while this is on).\n\
                 Registry: {}",
                quick::KEYS.join("\n")
            ))
            .changed()
        {
            new = on.then_some(Hotkey::Alt);
        }
        if let Some(k) = now {
            helper_state(ui, quick::AGENT);
            egui::ComboBox::from_id_salt("quick-key")
                .selected_text(k.label())
                .show_ui(ui, |ui| {
                    for o in Hotkey::ALL {
                        if ui.selectable_label(o == k, o.label()).clicked() {
                            new = Some(o);
                        }
                    }
                });
        }
    });
    if new != now {
        st.extras_error = std::env::current_exe()
            .and_then(|exe| quick::set(&exe, new))
            .err()
            .map(|e| e.to_string());
        st.quick = None;
    }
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
    let mut m = menu;
    row(
        ui,
        "\"Open in Swift\" in Explorer's menu",
        Some("Right-click a folder in Explorer to open it here."),
        |ui| {
            if switch(ui, &mut m)
                .on_hover_text(fm::MENU_KEYS.join("\n"))
                .changed()
            {
                st.extras_error = set(m, fm::set_menu_entry);
                st.menu_entry = None;
            }
        },
    );
    rule(ui);
    let mut w = wine;
    let win_e_desc = if !wine {
        "Turn off any time to give Win+E back to Explorer."
    } else if crate::platform::windows::hotkey::win_e_active() {
        "Active: Swift's background helper answers Win+E."
    } else {
        "Explorer keeps Win+E until it restarts: sign out and back in, or restart Explorer (closes its windows)."
    };
    row(ui, "Win+E opens Swift", Some(win_e_desc), |ui| {
        if switch(ui, &mut w)
            .on_hover_text(fm::WIN_E_KEYS.join("\n"))
            .changed()
        {
            st.extras_error = set(w, fm::set_win_e);
            st.win_e = None;
        }
        if wine
            && !crate::platform::windows::hotkey::win_e_active()
            && ui.button("Restart Explorer").clicked()
        {
            std::thread::spawn(fm::restart_explorer);
        }
    });
    rule(ui);
    let catch_on = *st
        .explorer_catch
        .get_or_insert_with(fm::explorer_catch_wanted);
    let mut c = catch_on;
    row(
        ui,
        "Open folders from other apps in Swift",
        Some(
            "\"Show in folder\" in browsers, \"Reveal in File Explorer\" in editors and other \
             apps call File Explorer directly, past the default setting. With this on, a new \
             Explorer window on a folder is closed and the folder opens in Swift instead, with \
             the same file selected. Explorer windows that were already open, and Home, This \
             PC, phones and Control Panel, stay in Explorer.",
        ),
        |ui| {
            if switch(ui, &mut c)
                .on_hover_text(format!(
                    "Runs a small background helper (started at sign-in while this is on) that \
                     watches Explorer's list of open windows. Nothing is injected into Explorer.\n\
                     Registry: {}",
                    fm::CATCH_KEYS.join("\n")
                ))
                .changed()
            {
                st.extras_error = set(c, fm::set_explorer_catch);
                st.explorer_catch = None;
            }
            if catch_on {
                helper_state(ui, "--explorer-agent");
            }
        },
    );
    rule(ui);
    let dlg_on = *st
        .open_dialogs
        .get_or_insert_with(crate::platform::windows::dialogs::is_enabled);
    let mut d = dlg_on;
    row(
        ui,
        "Use Swift for file dialogs in other apps",
        Some(
            "When an app or a website shows Windows' Open, Save or Select Folder dialog, Swift opens \
             instead, in the same folder, and hands over what you choose. Hold Shift to get \
             Windows' dialog.",
        ),
        |ui| {
            if switch(ui, &mut d)
                .on_hover_text(format!(
                    "Runs a small background helper (started at sign-in while this is on). \
                     Nothing is injected into other programs.\nRegistry: {}",
                    crate::platform::windows::dialogs::KEY
                ))
                .changed()
            {
                st.extras_error = set(d, crate::platform::windows::dialogs::set_enabled);
                st.open_dialogs = None;
            }
            if dlg_on {
                helper_state(ui, "--dialog-agent");
            }
        },
    );
    rule(ui);
    quick_search_ui(ui, st);
    rule(ui);
    let mut jump = false;
    row(
        ui,
        "Ctrl+G in Open and Save dialogs",
        Some(
            "Jumps a Windows file dialog to Swift's folder and types the selected names; you press Open.",
        ),
        |ui| {
            jump = switch(ui, dialog_jump)
                .on_hover_text(
                    "Works while Swift is running. No registry changes, nothing is injected \
                     into other programs, and Ctrl+G is taken only while such a dialog is in front.",
                )
                .changed();
        },
    );
    if let Some(e) = &st.extras_error {
        ui.colored_label(theme::pal(ui).danger, e);
    }
    jump
}

#[cfg(windows)]
impl App {
    /// "Install Swift" (per user): Start menu, Settings › Apps entry.
    fn install_ui(&mut self, ui: &mut Ui) {
        use crate::platform::windows::install;
        ui.add_space(2.0);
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
        ui.label(
            "Works in Chrome, Edge and Firefox. Shift+click an upload button for the usual \
             dialog.",
        );
        ui.add_space(4.0);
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

/// Settings pages (left column).
#[derive(Clone, Copy, PartialEq, Eq, Default, Debug)]
pub enum Page {
    #[default]
    General,
    Appearance,
    Files,
    Dual,
    Keyboard,
    Integration,
    Uploads,
    Downloads,
    Nearby,
    Cloud,
}

impl Page {
    pub const ALL: [Page; 10] = [
        Page::General,
        Page::Appearance,
        Page::Files,
        Page::Dual,
        Page::Keyboard,
        Page::Integration,
        Page::Uploads,
        Page::Downloads,
        Page::Nearby,
        Page::Cloud,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Page::General => "General",
            Page::Appearance => "Appearance",
            Page::Files => "Files & folders",
            Page::Dual => "Dual pane",
            Page::Keyboard => "Keyboard",
            Page::Integration => "Integration",
            Page::Uploads => "Browser uploads",
            Page::Downloads => "Downloads",
            Page::Nearby => "Send over Wi-Fi",
            Page::Cloud => "Cloud drives",
        }
    }

    /// Its icon in the left column.
    fn icon(self) -> &'static [super::vector::El] {
        use super::icons::line;
        match self {
            Page::General => line::SLIDERS,
            Page::Appearance => line::PALETTE,
            Page::Files => line::FOLDER,
            Page::Dual => line::COLUMNS,
            Page::Keyboard => line::KEYBOARD,
            Page::Integration => line::LINK,
            Page::Uploads => line::UPLOAD,
            Page::Downloads => line::DOWNLOAD,
            Page::Nearby => line::WIFI,
            Page::Cloud => line::CLOUD,
        }
    }

    /// The colours of its tile, in designs with tiles.
    fn tile(self) -> (u32, u32) {
        match self {
            Page::General => (0xA5B1C0FF, 0x6C7A8CFF),
            Page::Appearance => (0xC08BFFFF, 0x7A3BE0FF),
            Page::Files => (0xFFCB45FF, 0xF09A0CFF),
            Page::Dual => (0x9C8CFFFF, 0x5F48E0FF),
            Page::Keyboard => (0x8794A6FF, 0x4E5B6CFF),
            Page::Integration => (0x40D0C4FF, 0x0E8C99FF),
            Page::Uploads => (0xFFA94DFF, 0xF2650FFF),
            Page::Downloads => (0x5FB0FFFF, 0x2468E0FF),
            Page::Nearby => (0x4FD594FF, 0x16975FFF),
            Page::Cloud => (0x6CC4FFFF, 0x2B86E0FF),
        }
    }

    pub fn blurb(self) -> &'static str {
        match self {
            Page::General => "Version, updates and where Swift keeps its settings.",
            Page::Appearance => "Design, colours and sizes.",
            Page::Files => "How folders show and how files are copied.",
            Page::Dual => "Two folders side by side.",
            Page::Keyboard => "Click a shortcut, then press the new keys. Esc cancels.",
            Page::Integration => {
                if cfg!(windows) {
                    "Open Swift from Windows: Win+E, Explorer's menu and file dialogs."
                } else {
                    "Open folders in Swift from other apps."
                }
            }
            Page::Downloads => "Swift's own download manager, for big files and slow sites.",
            Page::Nearby => "Files straight from PC to PC, without cable or cloud.",
            Page::Uploads => "Upload buttons on web pages open Swift.",
            Page::Cloud => "Google Drive and other cloud storage through rclone.",
        }
    }
}

// ---------------------------------------------------------------------------
// Settings widgets.

/// A row in the left column. True when clicked.
fn nav_item(ui: &mut Ui, page: Page, selected: bool) -> bool {
    let (d, pal) = (design::now(), theme::pal(ui));
    let size = egui::vec2(ui.available_width(), d.side_row.max(30.0));
    let (r, resp) = ui.allocate_exact_size(size, egui::Sense::click());
    resp.widget_info(|| {
        egui::WidgetInfo::selected(egui::Role::Button, true, selected, page.label())
    });
    let on = super::fx::fade(ui.ctx(), resp.id.with("on"), selected, 0.15);
    let hov = super::fx::fade(ui.ctx(), resp.id.with("hov"), resp.hovered(), 0.12);
    let row = r.shrink2(egui::vec2(0.0, 0.5));
    let p = ui.painter();
    if selected {
        p.add(design::side_pill(row, d.corner(), d, &pal));
    } else if hov > 0.0 {
        p.rect_filled(row, d.corner(), pal.hover.gamma_multiply(hov));
    }
    if d.select == design::Select::Bar && on > 0.0 {
        let bar = egui::Rect::from_center_size(
            egui::pos2(row.left() + 1.5, row.center().y),
            egui::vec2(3.0, 16.0 * on),
        );
        p.rect_filled(bar, 1.5, pal.accent);
    }
    let icon = egui::Rect::from_center_size(
        egui::pos2(row.left() + 20.0, row.center().y),
        egui::vec2(17.0, 17.0),
    );
    let text = theme::mix(pal.text2, pal.text, on.max(hov));
    match d.icons {
        design::Icons::Tile => super::art::tile_with(p, icon.expand(2.5), page.tile(), page.icon()),
        design::Icons::Outline => super::vector::draw(p, icon, page.icon(), pal.accent),
        design::Icons::Plain => super::vector::draw(p, icon, page.icon(), text),
        design::Icons::Picture => {
            super::vector::draw(p, icon, page.icon(), theme::mix(pal.text2, pal.accent, on))
        }
    }
    let label = egui::Rect::from_min_max(
        egui::pos2(row.left() + 38.0, row.top()),
        egui::pos2(row.right() - 6.0, row.bottom()),
    );
    let font = if selected {
        theme::semibold(13.5)
    } else {
        egui::FontId::proportional(13.5)
    };
    super::view::paint_text(p, label, page.label(), font, text, false);
    resp.clicked()
}

fn page_title(ui: &mut Ui, title: &str, blurb: &str) {
    let pal = theme::pal(ui);
    ui.spacing_mut().item_spacing.y = 4.0;
    ui.label(
        RichText::new(title)
            .font(theme::semibold(21.0))
            .color(pal.text),
    );
    ui.label(RichText::new(blurb).size(13.0).color(pal.text3));
    ui.add_space(12.0);
    ui.spacing_mut().item_spacing.y = 6.0;
}

/// A group of rows, with an optional small title above it.
pub(super) fn card(ui: &mut Ui, title: Option<&str>, add: impl FnOnce(&mut Ui)) {
    let (d, pal) = (design::now(), theme::pal(ui));
    if let Some(t) = title {
        let (font, space) = d.heading_font();
        ui.horizontal(|ui| {
            ui.add_space(2.0);
            ui.label(
                RichText::new(d.heading(t))
                    .font(font)
                    .extra_letter_spacing(space)
                    .color(pal.text2),
            );
        });
        ui.add_space(2.0);
    }
    let back = ui.painter().add(egui::Shape::Noop);
    let pad = if d.radius > 10 { 18 } else { 16 };
    let r = egui::Frame::new()
        .inner_margin(egui::Margin::symmetric(pad, 8))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            add(ui);
        })
        .response
        .rect;
    ui.painter().set(back, d.card(r, &pal));
    ui.add_space(14.0);
}

/// Label (and a short description) on the left, the control on the right.
pub(super) fn row(ui: &mut Ui, label: &str, desc: Option<&str>, control: impl FnOnce(&mut Ui)) {
    let pal = theme::pal(ui);
    let w = ui.available_width();
    ui.allocate_ui_with_layout(
        egui::vec2(w, 38.0),
        egui::Layout::left_to_right(egui::Align::Center),
        |ui| {
            ui.set_min_height(38.0);
            match desc {
                // A single label sits directly in the row, so the row's
                // centring lines it up with the control.
                None => {
                    ui.label(RichText::new(label).color(pal.text));
                }
                Some(d) => {
                    ui.vertical(|ui| {
                        ui.set_max_width((w * 0.55).max(160.0));
                        ui.add_space(4.0);
                        ui.label(RichText::new(label).color(pal.text));
                        ui.label(RichText::new(d).small().color(pal.text3));
                        ui.add_space(4.0);
                    });
                }
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), control);
        },
    );
}

pub(super) fn switch_row(
    ui: &mut Ui,
    dirty: &mut bool,
    on: &mut bool,
    label: &str,
    desc: Option<&str>,
) {
    row(ui, label, desc, |ui| {
        *dirty |= switch(ui, on).changed();
    });
}

/// Thin line between rows.
pub(super) fn rule(ui: &mut Ui) {
    let pal = theme::pal(ui);
    let (r, _) =
        ui.allocate_exact_size(egui::vec2(ui.available_width(), 1.0), egui::Sense::hover());
    ui.painter()
        .rect_filled(r, 0.0, pal.text.gamma_multiply(0.075));
}

/// Corners of a control this high: round in the soft designs, square in
/// Studio.
fn control_round(height: f32) -> f32 {
    let d = design::now();
    match d.field {
        design::Field::Pill => height / 2.0,
        _ => f32::from(d.radius.min(7)),
    }
}

/// An on/off switch.
pub(super) fn switch(ui: &mut Ui, on: &mut bool) -> egui::Response {
    let (d, pal) = (design::now(), theme::pal(ui));
    let (r, mut resp) = ui.allocate_exact_size(egui::vec2(40.0, 22.0), egui::Sense::click());
    if resp.clicked() {
        *on = !*on;
        resp.mark_changed();
    }
    let value = *on;
    resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::CheckBox, true, value, ""));
    let t = super::fx::fade(ui.ctx(), resp.id, *on, 0.16);
    let hov = super::fx::fade(ui.ctx(), resp.id.with("hov"), resp.hovered(), 0.12);
    // Square in Studio, round everywhere else.
    let square = d.tabs == design::Tabs::Line;
    let round = if square { 3.0 } else { 11.0 };
    let p = ui.painter();
    // Off: an outline. On: filled with the accent.
    let edge = theme::mix(pal.content, pal.text, 0.42 + 0.15 * hov);
    p.rect(
        r,
        round,
        pal.text.gamma_multiply(0.05 + 0.04 * hov),
        egui::Stroke::new(1.0, edge.gamma_multiply(1.0 - t)),
        egui::StrokeKind::Inside,
    );
    let full = theme::mix(pal.accent, pal.text, 0.1 * hov);
    p.rect_filled(r, round, full.gamma_multiply(t));
    let x = egui::lerp((r.left() + 11.0)..=(r.right() - 11.0), t);
    let c = egui::pos2(x, r.center().y);
    let knob = theme::mix(edge, pal.on_accent, t);
    let half = 5.5 + 1.0 * t + 0.6 * hov;
    if square {
        let k = egui::Rect::from_center_size(c, egui::Vec2::splat(half * 2.0));
        p.rect_filled(k, 1.5, knob);
    } else {
        p.circle_filled(c, half, knob);
    }
    if resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    resp
}

/// A choice between a few words in one control; a raised piece slides to
/// the chosen one. A list instead when there is no room. True when the
/// value changed.
pub(super) fn segmented<T: PartialEq + Copy>(
    ui: &mut Ui,
    value: &mut T,
    opts: &[(T, &str)],
) -> bool {
    const H: f32 = 32.0;
    const EDGE: f32 = 3.0;
    let (d, pal) = (design::now(), theme::pal(ui));
    let texts: Vec<_> = opts
        .iter()
        .map(|(_, label)| {
            ui.painter().layout_no_wrap(
                (*label).to_string(),
                egui::FontId::proportional(13.0),
                egui::Color32::PLACEHOLDER,
            )
        })
        .collect();
    let widths: Vec<f32> = texts
        .iter()
        .map(|t| (t.size().x + 26.0).max(48.0).round())
        .collect();
    let total = widths.iter().sum::<f32>() + 2.0 * EDGE;
    let now = opts.iter().position(|(v, _)| v == value);
    let mut chosen = None;
    if total > ui.available_width() {
        egui::ComboBox::from_id_salt(ui.next_auto_id())
            .selected_text(now.map_or("", |i| opts[i].1))
            .show_ui(ui, |ui| {
                for (i, (_, label)) in opts.iter().enumerate() {
                    if ui.selectable_label(now == Some(i), *label).clicked() {
                        chosen = Some(i);
                    }
                }
            });
    } else {
        let (r, resp) = ui.allocate_exact_size(egui::vec2(total, H), egui::Sense::hover());
        let p = ui.painter().clone();
        let round = control_round(H);
        // The track: a dent in the card.
        let (track, line) = if d.tabs == design::Tabs::Glass {
            (pal.text.gamma_multiply(0.05), pal.text.gamma_multiply(0.1))
        } else {
            (pal.text.gamma_multiply(0.06), pal.text.gamma_multiply(0.05))
        };
        let line = egui::Stroke::new(1.0, line);
        p.rect(r, round, track, line, egui::StrokeKind::Inside);
        let knob = p.add(egui::Shape::Noop);
        let mut x = r.left() + EDGE;
        for (i, (text, w)) in texts.into_iter().zip(widths).enumerate() {
            let cell = egui::Rect::from_min_size(
                egui::pos2(x, r.top() + EDGE),
                egui::vec2(w, H - 2.0 * EDGE),
            );
            x += w;
            let on = now == Some(i);
            let c = ui.interact(cell, resp.id.with(i), egui::Sense::click());
            c.widget_info(|| {
                egui::WidgetInfo::selected(egui::Role::RadioButton, true, on, opts[i].1)
            });
            if on {
                let left =
                    super::fx::glide(ui.ctx(), resp.id.with("x"), cell.left() - r.left(), 0.16);
                let wide = super::fx::glide(ui.ctx(), resp.id.with("w"), w, 0.16);
                let k = egui::Rect::from_min_size(
                    egui::pos2(r.left() + left, cell.top()),
                    egui::vec2(wide, cell.height()),
                );
                let inner = (round - EDGE).max(1.0);
                p.set(knob, segment_knob(k, inner, d, &pal));
            } else if c.hovered() {
                p.rect_filled(cell, (round - EDGE).max(1.0), pal.hover);
                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
            }
            let solid = matches!(d.tabs, design::Tabs::Capsule | design::Tabs::Line);
            let color = match on {
                true if solid => pal.on_accent,
                true => pal.text,
                _ if c.hovered() => pal.text,
                _ => pal.text2,
            };
            let at = cell.center() - text.size() / 2.0;
            p.galley(egui::pos2(at.x.round(), at.y.round()), text, color);
            if c.clicked() && !on {
                chosen = Some(i);
            }
        }
    }
    let Some(i) = chosen else { return false };
    *value = opts[i].0;
    true
}

/// The chosen piece, made like the design's open tab.
fn segment_knob(r: egui::Rect, round: f32, d: &design::Design, pal: &Pal) -> egui::Shape {
    use design::Tabs;
    let corner = egui::CornerRadius::same(round as u8);
    let filled = |r, round, c| egui::epaint::RectShape::filled(r, round, c).into();
    match d.tabs {
        Tabs::Capsule | Tabs::Line => filled(r, corner, pal.accent),
        Tabs::Glass => design::pane(r, corner, pal, 2.0),
        Tabs::Button | Tabs::Joined => {
            let raised = if pal.dark {
                theme::mix(pal.button, pal.text, 0.15)
            } else {
                pal.button
            };
            let line = egui::Stroke::new(1.0, pal.text.gamma_multiply(0.09));
            // A short accent line under the word, like the tab's.
            let mark = egui::Rect::from_center_size(
                egui::pos2(r.center().x, r.bottom() - 2.5),
                egui::vec2((r.width() * 0.34).max(12.0), 2.0),
            );
            egui::Shape::Vec(vec![
                egui::epaint::RectShape::new(r, corner, raised, line, egui::StrokeKind::Inside)
                    .into(),
                filled(mark, egui::CornerRadius::same(1), pal.accent),
            ])
        }
    }
}
