//! Tab bar, navigation buttons and the editable path bar.

use super::art::Place;
use super::design;
use super::icons::Glyph;
use super::pane::Location;
use super::theme;
use super::{Action, App, Msg};
use crate::settings::ViewMode;
use eframe::egui::{self, Color32, CornerRadius, Key, Modifiers, Rect, RichText, Ui, vec2};

pub const PATH_ID: &str = "pathbar";

#[derive(Clone, Copy)]
enum TabMenu {
    TogglePin,
    Duplicate,
    Close,
    CloseOthers,
    Reopen,
    NewWindow,
}

/// The icon of an open place, in its tab and in the address bar.
fn place_icon(p: &egui::Painter, r: Rect, loc: &Location, pal: &theme::Pal) {
    let place = match loc {
        Location::Folder(_) => Place::Folder,
        Location::Archive { file, .. } => {
            let ext = file.extension().unwrap_or_default().to_string_lossy();
            return super::art::archive(p, r, &ext);
        }
        Location::Tagged(t) => {
            p.circle_filled(r.center(), 5.0, crate::tags::color(*t));
            return;
        }
        Location::Home => Place::Home,
        Location::ThisPc | Location::DiskUsage(_) => Place::Pc,
        Location::Network => Place::Network,
        Location::Memory => Place::Memory,
        Location::Downloads => Place::Manager,
        Location::Gallery => Place::Gallery,
        Location::RecycleBin => Place::Trash,
        Location::Duplicates(..) => Place::Search,
    };
    design::now().place_icon(p, r, place, pal);
}

/// The tab under the pointer while it is being pulled out of the window.
fn tab_ghost(ctx: &egui::Context, at: egui::Pos2, title: &str, loc: &Location, pal: &theme::Pal) {
    let p = ctx.layer_painter(egui::LayerId::new(
        egui::Order::Tooltip,
        egui::Id::unique("tab-ghost"),
    ));
    let r = Rect::from_min_size(at + vec2(-24.0, -16.0), vec2(210.0, 54.0));
    let round = CornerRadius::same(theme::radius().min(10));
    p.rect(
        r,
        round,
        pal.chrome,
        egui::Stroke::new(1.0, pal.accent),
        egui::StrokeKind::Inside,
    );
    let icon = Rect::from_min_size(r.min + vec2(10.0, 9.0), vec2(16.0, 16.0));
    place_icon(&p, icon, loc, pal);
    let line = |y: f32| {
        Rect::from_min_max(
            egui::pos2(r.left() + 34.0, r.top() + y),
            egui::pos2(r.right() - 10.0, r.top() + y + 22.0),
        )
    };
    super::view::paint_text(&p, line(6.0), title, theme::semibold(13.0), pal.text, false);
    super::view::paint_text(
        &p,
        line(26.0),
        "Let go to open a new window",
        egui::FontId::proportional(11.5),
        pal.text3,
        false,
    );
}

impl App {
    pub(super) fn tab_bar(&mut self, ui: &mut Ui) {
        let pal = theme::pal(ui);
        let mut close = None;
        let mut activate = None;
        let mut menu: Option<(usize, TabMenu)> = None;
        let n = self.tabs.len();
        let can_reopen = !self.closed.is_empty();
        let n_pinned = self.tabs.iter().filter(|t| t.pinned).count();
        // Leave room for +, the workspace button and the update pill.
        let pill = if matches!(
            self.update,
            crate::update::State::Available(_)
                | crate::update::State::Working(_)
                | crate::update::State::Ready(_)
        ) {
            170.0
        } else {
            0.0
        };
        let space_name = self.ws.title().map(str::to_string);
        let space_w = space_name.as_ref().map_or(30.0, |n| {
            let text = n.clone();
            let t = ui
                .painter()
                .layout_no_wrap(text, theme::semibold(12.5), pal.text);
            (t.size().x + 40.0).ceil().min(150.0)
        });
        let room = ui.available_width() - 50.0 - space_w - pill - n_pinned as f32 * 48.0;
        // Many tabs: shrink, down to icon-only (title in the tooltip).
        let tab_w = (room / (n - n_pinned).max(1) as f32 - 4.0).clamp(40.0, 210.0);
        let narrow = tab_w < 76.0;
        let mut sel_rect: Option<Rect> = None;
        let mut rects: Vec<Rect> = Vec::with_capacity(n);
        let mut dragging: Option<usize> = None;
        let mut dropped: Option<usize> = None;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            if super::custom_frame() {
                // As tall as the window buttons, so the tabs sit centred.
                ui.set_min_height(42.0);
            }
            // The active tab's background is part of the content layer below
            // and slides to whichever tab is active (painted under the tabs).
            let d = design::now();
            let floor = ui.max_rect().top() + if super::custom_frame() { 42.0 } else { 34.0 };
            let active_bg = ui.painter().add(egui::Shape::Noop);
            for (i, t) in self.tabs.iter().enumerate() {
                let title = t.pane().loc.title();
                let sel = i == self.active;
                let w = if t.pinned { 44.0 } else { tab_w };
                let (rect, _) = ui.allocate_exact_size(vec2(w, 34.0), egui::Sense::hover());
                let resp = ui.interact(
                    rect,
                    ui.scope_id().with(("tab", t.uid)),
                    egui::Sense::click_and_drag(),
                );
                rects.push(rect);
                if resp.dragged() && n > 1 {
                    dragging = Some(i);
                }
                if resp.drag_stopped() && n > 1 {
                    dropped = Some(i);
                }
                let painter = ui.painter_at(rect);
                let hovered = resp.contains_pointer(); // also on its ×
                let hov = super::fx::fade(
                    ui.ctx(),
                    ui.scope_id().with(("tabhov", t.uid)),
                    hovered && !sel,
                    0.12,
                );
                if !sel && d.tabs == design::Tabs::Glass {
                    // Faint panes, so the row has no holes between names.
                    painter.add(design::pane(
                        rect.shrink2(vec2(0.0, 2.0)),
                        d.corner(),
                        &pal,
                        0.4 + 0.5 * hov,
                    ));
                } else if !sel && hov > 0.0 {
                    painter.rect_filled(
                        rect.shrink2(vec2(0.0, 3.0)),
                        if d.tabs == design::Tabs::Capsule {
                            CornerRadius::same(14)
                        } else {
                            CornerRadius::same(d.radius.min(7))
                        },
                        pal.hover.gamma_multiply(hov),
                    );
                }
                if sel {
                    sel_rect = Some(rect);
                }
                let ir = if t.pinned || narrow {
                    Rect::from_center_size(rect.center(), vec2(16.0, 16.0))
                } else {
                    Rect::from_min_size(
                        egui::pos2(rect.left() + 10.0, rect.center().y - 8.0),
                        vec2(16.0, 16.0),
                    )
                };
                if t.pinned {
                    painter.circle_filled(
                        egui::pos2(rect.right() - 7.0, rect.top() + 7.0),
                        2.5,
                        pal.accent,
                    );
                }
                // Narrow tabs have room for the × only in place of the icon.
                let show_close = !t.pinned
                    && n > 1
                    && if narrow {
                        sel && hovered
                    } else {
                        sel || hovered
                    };
                if !narrow || !show_close {
                    place_icon(&painter, ir, &t.pane().loc, &pal);
                }
                let mut closed = false;
                if !t.pinned && !narrow {
                    let text_right = rect.right() - if show_close { 30.0 } else { 8.0 };
                    super::view::paint_text(
                        &painter,
                        Rect::from_min_max(
                            egui::pos2(ir.right() + 8.0, rect.top()),
                            egui::pos2(text_right, rect.bottom()),
                        ),
                        &title,
                        if sel {
                            theme::semibold(13.0)
                        } else {
                            egui::FontId::proportional(13.0)
                        },
                        if sel { pal.text } else { pal.text3 },
                        false,
                    );
                }
                // The × is there even before it shows, so a quick click on a
                // tab the pointer has only just reached still closes it.
                if !t.pinned && n > 1 && (!narrow || show_close) {
                    let center = if narrow {
                        rect.center()
                    } else {
                        egui::pos2(rect.right() - 15.0, rect.center().y)
                    };
                    let cr = Rect::from_center_size(center, vec2(20.0, 20.0));
                    // It also takes drags: a hand that moves a little, or
                    // holds the button a moment, still means "close", and
                    // must not start dragging the tab underneath.
                    let cresp = ui
                        .interact(
                            cr.expand(3.0),
                            ui.scope_id().with(("tabclose", t.uid)),
                            egui::Sense::click_and_drag(),
                        )
                        .on_hover_text("Close tab (Ctrl+W)");
                    let on = cresp.contains_pointer();
                    if show_close || on {
                        if on {
                            painter.rect_filled(
                                cr,
                                CornerRadius::same(theme::radius().min(10)),
                                pal.hover,
                            );
                        }
                        super::icons::glyph(
                            &painter,
                            Rect::from_center_size(cr.center(), vec2(10.0, 10.0)),
                            Glyph::Close,
                            if on { pal.text } else { pal.text3 },
                        );
                    }
                    // Pressed and let go on the ×, however long that took.
                    let held = cresp.id.with("held");
                    let (down, up) =
                        ui.input(|i| (i.pointer.primary_down(), i.pointer.primary_released()));
                    let was = ui.data(|d| d.get_temp::<bool>(held)).unwrap_or(false);
                    let press = ui.input(|i| i.pointer.primary_pressed()) && on;
                    ui.data_mut(|d| d.insert_temp(held, press || (was && down)));
                    if cresp.clicked() || (up && was && on) {
                        close = Some(i);
                        closed = true;
                    }
                    if cresp.middle_clicked() {
                        close = Some(i);
                    }
                }
                if !closed && (resp.clicked() || resp.drag_started()) {
                    activate = Some(i);
                }
                if resp.middle_clicked() {
                    close = Some(i);
                }
                let pinned = t.pinned;
                let folder = t.pane().path().is_some();
                resp.on_hover_text(&title).context_menu(|ui| {
                    ui.set_min_width(210.0);
                    ui.set_max_width(210.0);
                    let pin_label = if pinned { "Unpin tab" } else { "Pin tab" };
                    if menu_row(ui, None, pin_label, "", true) {
                        menu = Some((i, TabMenu::TogglePin));
                        ui.close();
                    }
                    if menu_row(ui, None, "Duplicate tab", "", true) {
                        menu = Some((i, TabMenu::Duplicate));
                        ui.close();
                    }
                    if menu_row(
                        ui,
                        None,
                        "Move to new window",
                        "",
                        !pinned && n > 1 && folder,
                    ) {
                        menu = Some((i, TabMenu::NewWindow));
                        ui.close();
                    }
                    ui.separator();
                    if menu_row(
                        ui,
                        Some(Glyph::Close),
                        "Close tab",
                        "Ctrl+W",
                        !pinned && n > 1,
                    ) {
                        menu = Some((i, TabMenu::Close));
                        ui.close();
                    }
                    if menu_row(ui, None, "Close other tabs", "", n > 1) {
                        menu = Some((i, TabMenu::CloseOthers));
                        ui.close();
                    }
                    if menu_row(ui, None, "Reopen closed tab", "Ctrl+Shift+T", can_reopen) {
                        menu = Some((i, TabMenu::Reopen));
                        ui.close();
                    }
                });
            }
            if let Some(t) = sel_rect {
                let x = super::fx::glide(ui.ctx(), super::fx::id("tab-x"), t.left(), 0.22);
                let w = super::fx::glide(ui.ctx(), super::fx::id("tab-w"), t.width(), 0.22);
                let r =
                    Rect::from_min_size(egui::pos2(x, t.top() + 2.0), vec2(w, t.height() - 4.0));
                let shape = design::tab_shape(d, r, floor, &pal);
                ui.painter().set(active_bg, shape);
            }
            let (r, resp) = ui.allocate_exact_size(vec2(30.0, 30.0), egui::Sense::click());
            if resp.hovered() {
                ui.painter().rect_filled(
                    r,
                    CornerRadius::same((theme::radius() + 2).min(15)),
                    pal.hover,
                );
            }
            super::icons::glyph(
                ui.painter(),
                Rect::from_center_size(r.center(), vec2(12.0, 12.0)),
                Glyph::Plus,
                pal.text2,
            );
            if resp.on_hover_text("New tab (Ctrl+T)").clicked() {
                self.new_tab_here();
            }
            // Not in Open and Save dialogs.
            if self.opts.pick.is_none() {
                self.workspace_button(ui, &pal, space_name.as_deref(), space_w);
            }
            self.update_pill(ui);
            if super::custom_frame() {
                title_bar_rest(ui, &pal);
            }
        });
        if let Some(i) = activate {
            self.active = i;
            self.pathbar.editing = false;
        }
        // Drag to reorder: swap with the neighbour the pointer moved over,
        // staying within the pinned or the unpinned group.
        // Pulled away from the row: it becomes a window of its own.
        let at = ui.ctx().pointer_latest_pos();
        let away = |i: usize, p: egui::Pos2| {
            let tab = &self.tabs[i];
            let whole = ui.ctx().content_rect();
            !tab.pinned
                && tab.pane().path().is_some()
                && ((p.y - rects[i].center().y).abs() > 60.0
                    || p.x < whole.left() - 20.0
                    || p.x > whole.right() + 20.0)
        };
        let torn = dropped.zip(at).filter(|&(i, p)| away(i, p));
        let pulling = dragging.zip(at).filter(|&(i, p)| away(i, p));
        if let Some((i, p)) = pulling {
            ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
            let title = self.tabs[i].pane().loc.title();
            tab_ghost(ui.ctx(), p, &title, &self.tabs[i].pane().loc, &pal);
        } else if let (Some(i), Some(x)) = (dragging, at.map(|p| p.x)) {
            ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
            let pinned = self.tabs[i].pinned;
            let j = if i + 1 < n && x > rects[i + 1].center().x {
                Some(i + 1)
            } else if i > 0 && x < rects[i - 1].center().x {
                Some(i - 1)
            } else {
                None
            };
            if let Some(j) = j
                && self.tabs[j].pinned == pinned
            {
                self.tabs.swap(i, j);
                if self.active == i {
                    self.active = j;
                } else if self.active == j {
                    self.active = i;
                }
            }
        }
        if let Some((i, p)) = torn {
            let origin = ui.ctx().input(|i| i.viewport().inner_rect).map(|r| r.min);
            self.tear_off(i, origin.map(|o| o + p.to_vec2() - vec2(120.0, 20.0)));
            return;
        }
        if let Some(i) = close {
            self.close_tab(i);
        }
        if let Some((i, m)) = menu {
            self.tab_menu(i, m);
        }
    }

    /// Move a tab into a window of its own.
    fn tear_off(&mut self, i: usize, at: Option<egui::Pos2>) {
        let Some(p) = self.tabs.get(i).and_then(|t| t.pane().path()) else {
            return;
        };
        let p = p.to_path_buf();
        if self.tabs.len() > 1 && self.spawn_window(Some(p), at) {
            self.close_tab(i);
        }
    }

    fn tab_menu(&mut self, i: usize, m: TabMenu) {
        if i >= self.tabs.len() {
            return;
        }
        let uid = self.tabs[i].uid;
        let active_uid = self.tabs[self.active].uid;
        match m {
            TabMenu::TogglePin => {
                let mut t = self.tabs.remove(i);
                t.pinned = !t.pinned;
                // Pinned tabs go to the end of the pinned group; unpinned
                // ones to the start of the rest.
                let at = self.tabs.iter().filter(|t| t.pinned).count();
                self.tabs.insert(at, t);
            }
            TabMenu::Duplicate => {
                let loc = self.tabs[i].pane().loc.clone();
                self.open_tab(loc, true);
                return;
            }
            TabMenu::Close => {
                self.close_tab(i);
                return;
            }
            TabMenu::Reopen => {
                self.reopen_tab();
                return;
            }
            TabMenu::NewWindow => {
                self.tear_off(i, None);
                return;
            }
            TabMenu::CloseOthers => {
                let tabs = std::mem::take(&mut self.tabs);
                for (at, t) in tabs.into_iter().enumerate() {
                    if t.uid == uid || t.pinned {
                        self.tabs.push(t);
                    } else {
                        self.retire_tab(t, at);
                    }
                }
            }
        }
        self.settings_dirty = true;
        self.active = self
            .tabs
            .iter()
            .position(|t| t.uid == active_uid)
            .or_else(|| self.tabs.iter().position(|t| t.uid == uid))
            .unwrap_or(0);
    }

    pub(super) fn new_tab_here(&mut self) {
        let loc = self.pane().loc.clone();
        self.open_tab(loc, true);
    }

    /// Workspaces: sets of tabs. The open one's name is on the button.
    fn workspace_button(&mut self, ui: &mut Ui, pal: &theme::Pal, name: Option<&str>, w: f32) {
        let (r, resp) = ui.allocate_exact_size(vec2(w, 30.0), egui::Sense::click());
        resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, "Workspaces"));
        let round = CornerRadius::same((theme::radius() + 2).min(15));
        if name.is_some() {
            let fill = pal
                .accent
                .gamma_multiply(if pal.dark { 0.14 } else { 0.16 });
            ui.painter().rect_filled(r, round, fill);
        }
        if resp.hovered() {
            ui.painter().rect_filled(r, round, pal.hover);
        }
        super::icons::glyph(
            ui.painter(),
            Rect::from_center_size(egui::pos2(r.left() + 15.0, r.center().y), vec2(13.0, 13.0)),
            Glyph::Grid,
            if name.is_some() {
                pal.accent
            } else {
                pal.text2
            },
        );
        if let Some(name) = name {
            let area = Rect::from_min_max(
                egui::pos2(r.left() + 28.0, r.top()),
                egui::pos2(r.right() - 10.0, r.bottom()),
            );
            let font = theme::semibold(12.5);
            super::view::paint_text(ui.painter(), area, name, font, pal.text, false);
        }
        let resp = resp.on_hover_text("Workspaces: sets of tabs to switch between");
        let shown = egui::Popup::menu(&resp)
            .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
            .show(|ui| theme::form_popup(ui, |ui| self.workspace_menu(ui)));
        if shown.is_none() {
            self.workspace_menu_closed();
        }
    }

    /// Navigation group, address field, search, view switch and toggles.
    pub(super) fn toolbar(&mut self, ui: &mut Ui) {
        let pal = theme::pal(ui);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            let (can_back, can_fwd, can_up) = {
                let p = self.pane();
                (
                    !p.back.is_empty(),
                    !p.fwd.is_empty(),
                    match &p.loc {
                        Location::Archive { .. } => true,
                        Location::DiskUsage(d) => d.parent().is_some(),
                        _ => p.path().and_then(|x| x.parent()).is_some(),
                    },
                )
            };
            let clicked = segmented_icons(
                ui,
                &pal,
                &[
                    (Glyph::Back, can_back, "Back (Alt+Left)"),
                    (Glyph::Forward, can_fwd, "Forward (Alt+Right)"),
                    (Glyph::Up, can_up, "Up (Backspace)"),
                ],
            );
            match clicked {
                Some(0) => self.go_back(),
                Some(1) => self.go_forward(),
                Some(2) => self.go_up(),
                _ => {}
            }
            ui.add_space(-4.0);
            self.refresh_button(ui, &pal);
            ui.add_space(4.0);
            // The address bar takes the room; search keeps a fixed width.
            let search_w = 300.0_f32.min(ui.available_width() * 0.32);
            let path_w = (ui.available_width() - search_w - 8.0).max(80.0);
            ui.allocate_ui(vec2(path_w, 34.0), |ui| self.path_bar(ui));
            ui.allocate_ui(vec2(search_w, 34.0), |ui| self.search_box(ui));
        });
    }

    /// The arrow makes one turn for each refresh.
    fn refresh_button(&mut self, ui: &mut Ui, pal: &theme::Pal) {
        let since = self.refreshed.map_or(9.0, |t| t.elapsed().as_secs_f32());
        let turn = super::fx::progress(ui.ctx(), since, 0.0, 0.6);
        let angle = if turn < 1.0 {
            turn * std::f32::consts::TAU
        } else {
            0.0
        };
        // With the commander keys on, F5 copies.
        let tip = if self.settings.commander_keys {
            "Refresh (Ctrl+R)"
        } else {
            "Refresh (F5)"
        };
        let r = flat_icon_turned(ui, pal, Glyph::Refresh, true, false, tip, "refresh", angle);
        if r.clicked() {
            self.refresh();
        }
    }

    /// The Inspector, dual pane and Settings toggles (right end of the
    /// command row).
    fn pane_toggles(&mut self, ui: &mut Ui) {
        let pal = theme::pal(ui);
        // Right to left: Settings, dual pane, Inspector, then the views.
        if boxed_toggle(ui, &pal, Glyph::Settings, self.settings_ui.open, "Settings").clicked() {
            self.settings_ui.open = !self.settings_ui.open;
        }
        let dual = self.tab().panes.len() > 1;
        if boxed_toggle(ui, &pal, Glyph::Dual, dual, "Dual pane (F3)").clicked() {
            self.toggle_dual();
        }
        if boxed_toggle(
            ui,
            &pal,
            Glyph::Preview,
            self.settings.preview_open,
            "Inspector (Alt+P)",
        )
        .clicked()
        {
            self.toggle_preview();
        }
        ui.add_space(8.0);
        let view = self.pane().view;
        if let Some(v) = view_switch(
            ui,
            &pal,
            [
                (Glyph::Grid, view == ViewMode::Grid, "Grid"),
                (Glyph::List, view == ViewMode::List, "List"),
                (Glyph::Details, view == ViewMode::Details, "Details"),
            ],
        ) {
            self.set_view([ViewMode::Grid, ViewMode::List, ViewMode::Details][v]);
        }
    }

    /// File commands in the FILES header strip (laid out right to left).
    /// Second toolbar row: the commands from the left (Explorer style),
    /// the pane toggles on the right.
    pub(super) fn command_row(&mut self, ui: &mut Ui) {
        let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 34.0), egui::Sense::hover());
        let mut right = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(r)
                .layout(egui::Layout::right_to_left(egui::Align::Center)),
        );
        right.spacing_mut().item_spacing.x = 2.0;
        self.pane_toggles(&mut right);
        let used = right.min_rect();
        let left_r = Rect::from_min_max(r.min, egui::pos2(used.left() - 12.0, r.bottom()));
        let mut left = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(left_r)
                .layout(egui::Layout::left_to_right(egui::Align::Center)),
        );
        left.set_clip_rect(left_r.intersect(ui.clip_rect()));
        self.command_bar(&mut left);
    }

    pub(super) fn command_bar(&mut self, ui: &mut Ui) {
        use super::ops_ui::Cmd;
        let pal = theme::pal(ui);
        let zip = self.pane().zip().is_some();
        let in_folder = matches!(self.pane().loc, Location::Folder(_));
        let has_sel = !self.pane().sel.is_empty();
        let recycle = self.pane().loc == Location::RecycleBin;
        let mut cmd: Option<Cmd> = None;
        ui.spacing_mut().item_spacing.x = 2.0;
        let room = ui.available_width();
        // Compare (and its Copy and Sync buttons) needs room too.
        let extra = match (self.tab().panes.len() > 1, self.compare.is_some()) {
            (false, _) => 0.0,
            (true, false) => 150.0,
            (true, true) => 300.0,
        };
        let compact = room < 590.0 + extra;
        // Very narrow: Sort, View and "…" stay; editing is on the selection
        // bar, in the right-click menu and on the keyboard.
        let tiny = room < 400.0 + extra * 0.4;
        ui.ctx()
            .data_mut(|d| d.insert_temp(egui::Id::unique("strip-compact"), compact));
        let new_btn = new_button(ui, &pal, in_folder || zip);
        egui::Popup::menu(&new_btn)
            .close_behavior(egui::PopupCloseBehavior::CloseOnClick)
            .show(|ui| {
                ui.set_width(230.0);
                if menu_item(ui, Glyph::NewFolder, "Folder", "Ctrl+Shift+N") {
                    cmd = Some(Cmd::NewFolder);
                }
                if menu_item(ui, Glyph::Rename, "Text document", "") {
                    cmd = Some(Cmd::NewFile);
                }
            });
        vsep(ui, &pal);
        let in_archive = matches!(self.pane().loc, Location::Archive { .. });
        let on = has_sel && !recycle && !in_archive;
        for (g, label, c, en, col) in [
            (Glyph::Cut, "Cut", Cmd::Cut, on, None),
            (
                Glyph::Copy,
                "Copy",
                Cmd::Copy,
                on || has_sel && in_archive,
                None,
            ),
            (Glyph::Paste, "Paste", Cmd::Paste, in_folder || zip, None),
            (
                Glyph::Rename,
                "Rename",
                Cmd::Rename,
                on || has_sel && zip,
                None,
            ),
            (
                Glyph::Delete,
                "Delete",
                Cmd::Trash,
                on || has_sel && zip,
                None,
            ),
        ] {
            if !tiny && strip_button(ui, &pal, g, label, en, col, false).clicked() {
                cmd = Some(c);
            }
        }
        vsep(ui, &pal);
        let sort_btn = strip_button(ui, &pal, Glyph::Sort, "Sort", true, None, true);
        egui::Popup::menu(&sort_btn)
            .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
            .show(|ui| self.view_menu(ui));
        let view_btn = strip_button(ui, &pal, Glyph::Grid, "View", true, None, true);
        egui::Popup::menu(&view_btn)
            .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
            .show(|ui| self.layout_menu(ui));
        if self.tab().panes.len() > 1 {
            let on = self.compare.is_some();
            if strip_button(
                ui,
                &pal,
                Glyph::Dual,
                "Compare",
                true,
                on.then_some(pal.accent),
                false,
            )
            .clicked()
            {
                cmd = Some(Cmd::Compare);
            }
            if let Some((only, newer)) = self.compare_counts()
                && strip_button(
                    ui,
                    &pal,
                    Glyph::Copy,
                    &format!("Copy {} →", only + newer),
                    only + newer > 0,
                    None,
                    false,
                )
                .on_hover_text("Copy files that are only here or newer here to the other side")
                .clicked()
            {
                cmd = Some(Cmd::CopyDifferences);
            }
            if self.compare.is_some()
                && strip_button(ui, &pal, Glyph::Refresh, "Sync", true, None, false)
                    .on_hover_text(
                        "Both ways: copy what's only on one side or newer on one side to the other",
                    )
                    .clicked()
            {
                cmd = Some(Cmd::SyncFolders);
            }
        }
        ui.add_space(6.0);
        // "See more", like Explorer's … button.
        let more = more_button(ui, &pal).on_hover_text("See more");
        egui::Popup::menu(&more)
            .close_behavior(egui::PopupCloseBehavior::CloseOnClick)
            .show(|ui| {
                ui.set_min_width(230.0);
                ui.set_max_width(260.0);
                let undo_ok = self.ops.journal.can_undo();
                if menu_row(ui, Some(Glyph::Refresh), "Refresh", "F5", true) {
                    cmd = Some(Cmd::Refresh);
                }
                ui.separator();
                if menu_row(ui, Some(Glyph::Back), "Undo", "Ctrl+Z", undo_ok) {
                    cmd = Some(Cmd::Undo);
                }
                if menu_row(
                    ui,
                    Some(Glyph::Forward),
                    "Redo",
                    "Ctrl+Y",
                    self.ops.journal.can_redo(),
                ) {
                    cmd = Some(Cmd::Redo);
                }
                ui.separator();
                if menu_row(ui, None, "Pin to Quick access", "", in_folder) {
                    cmd = Some(if has_sel { Cmd::Pin } else { Cmd::PinCurrent });
                }
                if menu_row(ui, None, "Open in new window", "Ctrl+N", in_folder) {
                    cmd = Some(Cmd::NewWindow);
                }
                if cfg!(windows) && menu_row(ui, None, "Share", "", has_sel) {
                    cmd = Some(Cmd::Share);
                }
                ui.separator();
                if menu_row(ui, Some(Glyph::Grid), "Select all", "Ctrl+A", true) {
                    cmd = Some(Cmd::SelectAll);
                }
                if menu_row(ui, None, "Select none", "", has_sel) {
                    cmd = Some(Cmd::SelectNone);
                }
                if menu_row(ui, None, "Invert selection", "", true) {
                    cmd = Some(Cmd::InvertSelection);
                }
                ui.separator();
                if menu_row(ui, None, "Memory (RAM)", "", true) {
                    self.actions.push(Action::Navigate(Location::Memory));
                }
                if menu_row(ui, None, "Download manager", "", true) {
                    self.actions.push(Action::Navigate(Location::Downloads));
                }
                ui.separator();
                if menu_row(ui, Some(Glyph::Settings), "Properties", "Alt+Enter", true) {
                    cmd = Some(Cmd::Properties);
                }
                if menu_row(ui, Some(Glyph::Settings), "Options", "", true) {
                    self.settings_ui.open = true;
                }
            });
        if let Some(c) = cmd {
            self.actions.push(Action::Cmd(c));
        }
    }

    /// The icons view at this size.
    pub(super) fn set_icon_view(&mut self, size: crate::settings::IconSize) {
        self.settings.icon_size = size;
        self.settings_dirty = true;
        super::apply_style(&self.ctx, &self.settings);
        self.thumbs.clear_queue();
        self.set_view(crate::settings::ViewMode::Grid);
        self.remember_view();
    }

    pub(super) fn set_view(&mut self, v: crate::settings::ViewMode) {
        let p = self.pane_mut();
        if p.view != v {
            p.view = v;
            p.rows_dirty = true;
            if let Some(c) = p.cursor {
                p.scroll_to_row = Some(c);
            }
            self.thumbs.clear_queue();
            self.remember_view();
        }
    }

    pub(super) fn begin_path_edit(&mut self) {
        let text = match &self.pane().loc {
            Location::Folder(p) => crate::fs::paths::display(p),
            other => other.title(),
        };
        self.pathbar.text = text;
        self.pathbar.editing = true;
        self.pathbar.request_focus = true;
        self.pathbar.base = None;
        self.pathbar.select_all = true;
    }

    fn path_bar(&mut self, ui: &mut Ui) {
        let id = egui::Id::unique(PATH_ID);
        if self.pathbar.editing {
            // Tab = autocomplete (must be consumed before the TextEdit).
            let tab = ui.memory(|m| m.has_focus(id))
                && ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Tab));
            // The same shape as when it isn't being edited.
            let corner = design::now().field_corner(34.0);
            let fill = design::now().field_fill(&theme::pal(ui), true);
            ui.visuals_mut().text_edit_bg_color = Some(fill);
            let w = &mut ui.visuals_mut().widgets;
            for v in [&mut w.inactive, &mut w.hovered, &mut w.active, &mut w.open] {
                v.corner_radius = corner;
            }
            let side = if design::now().field == design::Field::Pill {
                14
            } else {
                8
            };
            let te = egui::TextEdit::singleline(&mut self.pathbar.text)
                .id(id)
                .lock_focus(true)
                .desired_width(ui.available_width())
                .min_size(vec2(0.0, 30.0))
                .font(egui::FontId::proportional(13.0))
                .margin(egui::Margin::symmetric(side, 7))
                .hint_text("Path, web address or command (cmd, powershell, code .)");
            let out = te.show(ui);
            let resp = out.response;
            if self.pathbar.request_focus {
                resp.request_focus();
                self.pathbar.request_focus = false;
                let mut state = out.state;
                let n = self.pathbar.text.chars().count();
                let range = if std::mem::take(&mut self.pathbar.select_all) {
                    egui::text::CCursorRange::two(
                        egui::text::CCursor::new(0),
                        egui::text::CCursor::new(n),
                    )
                } else {
                    egui::text::CCursorRange::one(egui::text::CCursor::new(n))
                };
                state.cursor.set_char_range(Some(range));
                state.store(ui.ctx(), id);
            }
            if resp.changed() {
                self.pathbar.base = None;
            }
            if tab {
                self.request_completion();
            }
            if resp.lost_focus() {
                if ui.input(|i| i.key_pressed(Key::Enter)) {
                    let text = self.pathbar.text.trim().to_string();
                    self.pathbar.editing = false;
                    self.go_to_typed(text);
                } else if !tab {
                    self.pathbar.editing = false;
                }
            }
            if ui.input(|i| i.key_pressed(Key::Escape)) {
                self.pathbar.editing = false;
            }
            return;
        }
        // Breadcrumb mode: an inset field with clickable segments.
        let pal = theme::pal(ui);
        let mut edit = false;
        let (rect, bg) =
            ui.allocate_exact_size(vec2(ui.available_width(), 34.0), egui::Sense::click());
        // Clickable path pieces on the bar itself; a soft box on hover.
        let hov = super::fx::fade(
            ui.ctx(),
            egui::Id::unique("pathbar-hov"),
            bg.hovered(),
            0.12,
        );
        let d = design::now();
        let corner = d.field_corner(rect.height());
        if d.field != design::Field::Bare {
            ui.painter().rect(
                rect,
                corner,
                d.field_fill(&pal, false),
                d.field_line(&pal),
                egui::StrokeKind::Inside,
            );
        }
        if hov > 0.0 {
            ui.painter()
                .rect_filled(rect, corner, pal.hover.gamma_multiply(hov));
        }
        let mut inner = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(rect.shrink2(vec2(
                    if d.field == design::Field::Pill {
                        13.0
                    } else {
                        9.0
                    },
                    2.0,
                )))
                .layout(egui::Layout::left_to_right(egui::Align::Center)),
        );
        let ui = &mut inner;
        // Never draw outside the field (long paths used to run into search).
        ui.set_clip_rect(rect.shrink(1.0));
        ui.spacing_mut().item_spacing.x = 0.0;
        let (ir, _) = ui.allocate_exact_size(vec2(23.0, 16.0), egui::Sense::hover());
        let icon_rect = Rect::from_min_size(ir.min, vec2(16.0, 16.0));
        place_icon(ui.painter(), icon_rect, &self.pane().loc, &pal);
        match self.pane().loc.clone() {
            Location::Folder(p) => {
                let crumbs = crate::fs::paths::breadcrumbs(&p);
                let labels: Vec<String> = crumbs.iter().map(|(l, _)| l.clone()).collect();
                let (skip, shown) = fit_crumbs(ui, &labels, ui.available_width());
                if skip > 0 {
                    ui.label(
                        RichText::new("…")
                            .color(pal.text3)
                            .font(egui::FontId::proportional(13.0)),
                    );
                    chevron(ui, &pal);
                }
                let last = crumbs.len().saturating_sub(1);
                for (i, (_, path)) in crumbs.iter().enumerate().skip(skip) {
                    if i > skip {
                        chevron(ui, &pal);
                    }
                    let text = RichText::new(shown[i - skip].as_str())
                        .font(if i == last {
                            theme::semibold(13.0)
                        } else {
                            egui::FontId::proportional(13.0)
                        })
                        .color(if i == last { pal.text } else { pal.text3 });
                    // The current folder is a small pill.
                    let btn = if i == last && d.field == design::Field::Bare {
                        egui::Button::new(text)
                            .fill(pal.button)
                            .stroke(egui::Stroke::NONE)
                            .corner_radius(theme::radius())
                    } else {
                        egui::Button::new(text).frame(false)
                    };
                    let b = ui.add(btn.min_size(vec2(0.0, 26.0)));
                    b.context_menu(|ui| {
                        if address_menu(ui, &crate::fs::paths::display(path)) {
                            edit = true;
                        }
                    });
                    if b.clicked() {
                        self.actions
                            .push(Action::Navigate(Location::Folder(path.clone())));
                    }
                }
            }
            Location::Archive { file, inner } => {
                // Folder crumbs, then the archive, then folders inside it.
                let mut crumbs: Vec<(String, Location)> = Vec::new();
                if let Some(dir) = file.parent() {
                    for (label, path) in crate::fs::paths::breadcrumbs(dir) {
                        crumbs.push((label, Location::Folder(path)));
                    }
                }
                crumbs.push((
                    file.file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_default(),
                    Location::Archive {
                        file: file.clone(),
                        inner: String::new(),
                    },
                ));
                let mut acc = String::new();
                for part in inner.split('/').filter(|s| !s.is_empty()) {
                    if !acc.is_empty() {
                        acc.push('/');
                    }
                    acc.push_str(part);
                    crumbs.push((
                        part.to_string(),
                        Location::Archive {
                            file: file.clone(),
                            inner: acc.clone(),
                        },
                    ));
                }
                let labels: Vec<String> = crumbs.iter().map(|(l, _)| l.clone()).collect();
                let (skip, shown) = fit_crumbs(ui, &labels, ui.available_width());
                if skip > 0 {
                    ui.label(
                        RichText::new("…")
                            .color(pal.text3)
                            .font(egui::FontId::proportional(13.0)),
                    );
                    chevron(ui, &pal);
                }
                let last = crumbs.len().saturating_sub(1);
                for (i, (_, loc)) in crumbs.into_iter().enumerate().skip(skip) {
                    if i > skip {
                        chevron(ui, &pal);
                    }
                    let label = shown[i - skip].clone();
                    let is_archive =
                        matches!(&loc, Location::Archive { inner, .. } if inner.is_empty());
                    let text = RichText::new(label)
                        .font(egui::FontId::proportional(13.0))
                        .color(if i == last {
                            pal.text
                        } else if is_archive {
                            pal.accent
                        } else {
                            pal.text3
                        });
                    if ui
                        .add(
                            egui::Button::new(text)
                                .frame(false)
                                .min_size(vec2(0.0, 24.0)),
                        )
                        .clicked()
                    {
                        self.actions.push(Action::Navigate(loc));
                    }
                }
            }
            other => {
                ui.label(
                    RichText::new(other.title())
                        .color(pal.text)
                        .font(egui::FontId::proportional(13.0)),
                );
            }
        }
        let address = match &self.pane().loc {
            Location::Folder(p) => crate::fs::paths::display(p),
            Location::Archive { file, inner } if inner.is_empty() => {
                crate::fs::paths::display(file)
            }
            Location::Archive { file, inner } => {
                format!("{}/{inner}", crate::fs::paths::display(file))
            }
            other => other.title(),
        };
        bg.context_menu(|ui| {
            if address_menu(ui, &address) {
                edit = true;
            }
        });
        if bg.clicked() || edit {
            self.begin_path_edit();
        }
    }

    /// Ask a worker for completion candidates (it lists the directory).
    fn request_completion(&mut self) {
        let text = self.pathbar.text.clone();
        let (input, cycle) = match &self.pathbar.base {
            Some(base) if text == self.pathbar.last => (base.clone(), self.pathbar.cycle + 1),
            _ => (text, 0),
        };
        self.pathbar.cycle = cycle;
        let generation = crate::jobs::next_gen();
        self.pathbar.generation = generation;
        self.pathbar.request_focus = true;
        let out = self.out.clone();
        let _ = std::thread::Builder::new()
            .name("complete".into())
            .spawn(move || {
                let candidates = crate::fs::paths::completion_candidates(&input);
                out.send(Msg::Completion {
                    generation,
                    input,
                    candidates,
                });
            });
    }

    /// Navigate to a typed path: folders open, files open in their app.
    /// Address bar Enter, like Explorer: a path (absolute, `~`, or relative
    /// to this folder), a web address, or else a command run in this folder
    /// (`cmd`, `powershell`, `wt`, `code .`, `notepad notes.txt`...).
    fn go_to_typed(&mut self, text: String) {
        if text.is_empty() {
            return;
        }
        let out = self.out.clone();
        let here = self.pane().path().map(std::path::Path::to_path_buf);
        let _ = std::thread::Builder::new()
            .name("goto".into())
            .spawn(move || {
                let mut target = crate::fs::paths::expand_user(&text);
                if !target.is_absolute()
                    && !text.starts_with('~')
                    && let Some(h) = &here
                {
                    let rel = h.join(&target);
                    if rel.exists() {
                        target = rel;
                    }
                }
                // `\\server` has no metadata but lists its shares.
                if cfg!(windows) && crate::fs::list::unc_server(&target).is_some() {
                    out.send(Msg::GoTo(target));
                    return;
                }
                match std::fs::metadata(&target) {
                    Ok(m) if m.is_dir() => {
                        out.send(Msg::GoTo(target));
                    }
                    Ok(_) => {
                        out.send(Msg::OpenPath(target));
                    }
                    Err(e) if target.is_absolute() && looks_like_path(&text) => {
                        out.send(Msg::Toast(
                            super::ToastKind::Error,
                            crate::fs::paths::describe_io_error(&e, &target),
                        ));
                    }
                    Err(_) => {
                        let lower = text.to_ascii_lowercase();
                        let r = if lower.starts_with("http://") || lower.starts_with("https://") {
                            opener::open(&text).map_err(|e| e.to_string())
                        } else {
                            run_command(&text, here.as_deref())
                        };
                        if let Err(e) = r {
                            out.send(Msg::Toast(super::ToastKind::Error, e));
                        }
                    }
                };
            });
    }
}

/// Typed text that is clearly meant as a path (so a missing one is an
/// error, not a command).
fn looks_like_path(t: &str) -> bool {
    let b = t.as_bytes();
    t.starts_with('/')
        || t.starts_with('~')
        || t.starts_with("\\\\")
        || (b.len() >= 2 && b[1] == b':' && b[0].is_ascii_alphabetic())
}

/// Run an address-bar command in `dir`, the way Explorer does.
fn run_command(cmd: &str, dir: Option<&std::path::Path>) -> Result<(), String> {
    let program = cmd.split_whitespace().next().unwrap_or("");
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // `start` finds programs on PATH and in App Paths (wt, code...),
        // and gives console programs (cmd, powershell) their own window.
        let mut c = std::process::Command::new("cmd");
        c.raw_arg(format!("/C start \"\" {cmd}"))
            .creation_flags(0x0800_0000); // the outer cmd stays hidden
        if let Some(d) = dir {
            c.current_dir(d);
        }
        c.spawn()
            .map(|_| ())
            .map_err(|e| format!("Could not run {program}: {e}"))
    }
    #[cfg(not(windows))]
    {
        if crate::platform::which(program, &[]).is_none() {
            return Err(format!("Not a folder, file or command: {cmd}"));
        }
        let shells = ["bash", "sh", "zsh", "fish", "dash"];
        if shells.contains(&program) && cmd.split_whitespace().count() == 1 {
            // A shell needs a window: open a terminal here.
            if let Some(d) = dir {
                return crate::platform::open_terminal(d).map_err(|e| e.to_string());
            }
        }
        let mut c = std::process::Command::new("sh");
        c.args(["-c", cmd])
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null());
        if let Some(d) = dir {
            c.current_dir(d);
        }
        c.spawn()
            .map(|_| ())
            .map_err(|e| format!("Could not run {program}: {e}"))
    }
}

/// How many leading breadcrumbs to hide (shown as "…") so the rest fit in
/// `avail` points, plus the labels to draw. The last segment is always
/// shown; if even it doesn't fit, it is shortened in the middle.
/// Right-click menu of the address bar (as in Explorer). True = edit.
fn address_menu(ui: &mut Ui, address: &str) -> bool {
    if ui.button("Copy address").clicked() {
        ui.ctx().copy_text(address.to_string());
        ui.close();
    }
    if ui.button("Edit address").clicked() {
        ui.close();
        return true;
    }
    false
}

fn fit_crumbs(ui: &Ui, labels: &[String], avail: f32) -> (usize, Vec<String>) {
    const CHEVRON: f32 = 16.0;
    const PAD: f32 = 10.0; // frameless button padding
    let font = theme::mono(12.0);
    let width = |s: &str| {
        ui.painter()
            .layout_no_wrap(s.to_string(), font.clone(), Color32::WHITE)
            .size()
            .x
            + PAD
    };
    let n = labels.len();
    if n == 0 {
        return (0, Vec::new());
    }
    let ellipsis = width("…") + CHEVRON;
    let mut used = 0.0;
    let mut first = n;
    for i in (0..n).rev() {
        let w = width(&labels[i]) + if i + 1 < n { CHEVRON } else { 0.0 };
        let reserve = if i > 0 { ellipsis } else { 0.0 };
        if i + 1 < n && used + w + reserve > avail {
            break;
        }
        used += w;
        first = i;
    }
    let mut shown: Vec<String> = labels[first..].to_vec();
    let room = avail - if first > 0 { ellipsis } else { 0.0 };
    if let Some(last) = shown.last_mut()
        && width(last) > room
    {
        // Middle-ellipsis the last name until it fits.
        let chars: Vec<char> = last.chars().collect();
        let mut keep = chars.len();
        while keep > 4 {
            keep -= 1;
            let head = keep.div_ceil(2);
            let tail = keep / 2;
            let s: String = chars[..head]
                .iter()
                .chain(std::iter::once(&'…'))
                .chain(chars[chars.len() - tail..].iter())
                .collect();
            if width(&s) <= room {
                *last = s;
                break;
            }
        }
    }
    (first, shown)
}

fn chevron(ui: &mut Ui, pal: &theme::Pal) {
    let (r, _) = ui.allocate_exact_size(vec2(16.0, 16.0), egui::Sense::hover());
    super::icons::glyph(
        ui.painter(),
        Rect::from_center_size(r.center(), vec2(12.0, 12.0)),
        Glyph::ChevronRight,
        pal.text3,
    );
}

/// A gap between command groups, with a line in some designs.
fn vsep(ui: &mut Ui, _pal: &theme::Pal) {
    design::separator(ui);
}

/// A boxed group of icon buttons with dividers. Returns the clicked index.
fn segmented_icons(ui: &mut Ui, pal: &theme::Pal, items: &[(Glyph, bool, &str)]) -> Option<usize> {
    // Flat icon buttons: no box, a soft rounded highlight on hover.
    let mut clicked = None;
    ui.spacing_mut().item_spacing.x = 2.0;
    for (i, (g, on, tip)) in items.iter().enumerate() {
        if flat_icon(ui, pal, *g, *on, false, tip, ("seg", i)).clicked() {
            clicked = Some(i);
        }
    }
    ui.spacing_mut().item_spacing.x = 6.0;
    clicked
}

/// A flat 32×30 icon button. `on` = a toggle that is switched on (accent
/// tint, accent icon). Hover and the on state fade.
fn flat_icon(
    ui: &mut Ui,
    pal: &theme::Pal,
    g: Glyph,
    enabled: bool,
    on: bool,
    tip: &str,
    salt: impl std::hash::Hash + std::fmt::Debug,
) -> egui::Response {
    flat_icon_turned(ui, pal, g, enabled, on, tip, salt, 0.0)
}

/// The same with its icon turned by `angle` radians.
#[allow(clippy::too_many_arguments)]
fn flat_icon_turned(
    ui: &mut Ui,
    pal: &theme::Pal,
    g: Glyph,
    enabled: bool,
    on: bool,
    tip: &str,
    salt: impl std::hash::Hash + std::fmt::Debug,
    angle: f32,
) -> egui::Response {
    let sense = if enabled {
        egui::Sense::click()
    } else {
        egui::Sense::hover()
    };
    let (r, resp) = ui.allocate_exact_size(vec2(34.0, 34.0), sense);
    let id = ui.scope_id().with(("flat", salt));
    let hov = super::fx::fade(ui.ctx(), id.with("h"), enabled && resp.hovered(), 0.12);
    let on_t = super::fx::fade(ui.ctx(), id.with("o"), on, 0.16);
    let p = ui.painter();
    let cr = CornerRadius::same((theme::radius() + 2).min(17));
    if on_t > 0.0 {
        p.rect_filled(r, cr, pal.accent.gamma_multiply(0.14 * on_t));
    }
    if enabled && resp.is_pointer_button_down_on() {
        p.rect_filled(r, cr, pal.pressed);
    } else if hov > 0.0 {
        p.rect_filled(r, cr, pal.hover.gamma_multiply(hov));
    }
    let c = if !enabled {
        pal.text3.gamma_multiply(0.55)
    } else {
        theme::mix(pal.text, pal.accent, on_t)
    };
    super::icons::glyph_turned(
        p,
        Rect::from_center_size(r.center(), vec2(16.0, 16.0)),
        g,
        c,
        angle,
    );
    resp.on_hover_text(tip)
}

/// A boxed square toggle with an icon (accent when on).
fn boxed_toggle(ui: &mut Ui, pal: &theme::Pal, g: Glyph, on: bool, tip: &str) -> egui::Response {
    flat_icon(ui, pal, g, true, on, tip, ("toggle", tip))
}

/// With Swift's own title bar: the empty space after the tabs drags the
/// window (double-click maximises), then minimise, maximise and close.
fn title_bar_rest(ui: &mut Ui, pal: &theme::Pal) {
    let ctx = ui.ctx().clone();
    let maximized = ctx.input(|i| i.viewport().maximized.unwrap_or(false));
    let btn = vec2(46.0, 42.0);
    let drag_w = (ui.available_width() - btn.x * 3.0).max(0.0);
    let (_, drag) = ui.allocate_exact_size(vec2(drag_w, btn.y), egui::Sense::click_and_drag());
    if drag.drag_started() {
        ctx.send_viewport_cmd(egui::ViewportCommand::StartDrag);
    }
    if drag.double_clicked() {
        ctx.send_viewport_cmd(egui::ViewportCommand::Maximized(!maximized));
    }
    ui.spacing_mut().item_spacing.x = 0.0;
    let tips = [
        "Minimize",
        if maximized { "Restore" } else { "Maximize" },
        "Close",
    ];
    for (k, tip) in tips.into_iter().enumerate() {
        let (r, resp) = ui.allocate_exact_size(btn, egui::Sense::click());
        let hov = super::fx::fade(&ctx, ui.scope_id().with(("winbtn", k)), resp.hovered(), 0.1);
        let close = k == 2;
        if hov > 0.0 {
            let bg = if close {
                Color32::from_rgb(0xC4, 0x2B, 0x1C)
            } else {
                pal.hover
            };
            ui.painter()
                .rect_filled(r, CornerRadius::ZERO, bg.gamma_multiply(hov));
        }
        let c = if close && hov > 0.5 {
            Color32::WHITE
        } else {
            pal.text
        };
        let s = egui::Stroke::new(1.0, c);
        let m = r.center();
        let p = ui.painter();
        match k {
            0 => {
                p.hline((m.x - 5.0)..=(m.x + 5.0), m.y + 0.5, s);
            }
            1 if maximized => {
                p.rect_stroke(
                    Rect::from_center_size(m + vec2(-1.5, 1.5), vec2(8.0, 8.0)),
                    CornerRadius::same(1),
                    s,
                    egui::StrokeKind::Middle,
                );
                p.line_segment([m + vec2(0.5, -4.5), m + vec2(5.5, -4.5)], s);
                p.line_segment([m + vec2(5.5, -4.5), m + vec2(5.5, 0.5)], s);
            }
            1 => {
                p.rect_stroke(
                    Rect::from_center_size(m, vec2(10.0, 10.0)),
                    CornerRadius::same(1),
                    s,
                    egui::StrokeKind::Middle,
                );
            }
            _ => {
                p.line_segment([m + vec2(-5.0, -5.0), m + vec2(5.0, 5.0)], s);
                p.line_segment([m + vec2(5.0, -5.0), m + vec2(-5.0, 5.0)], s);
            }
        }
        if resp.on_hover_text(tip).clicked() {
            ctx.send_viewport_cmd(match k {
                0 => egui::ViewportCommand::Minimized(true),
                1 => egui::ViewportCommand::Maximized(!maximized),
                _ => egui::ViewportCommand::Close,
            });
        }
    }
}

/// Three view icons in a bordered group; a raised thumb slides to the
/// active one. Laid out right to left (items in that order).
fn view_switch(ui: &mut Ui, pal: &theme::Pal, items: [(Glyph, bool, &str); 3]) -> Option<usize> {
    let cell = vec2(30.0, 26.0);
    let (rect, _) =
        ui.allocate_exact_size(vec2(cell.x * 3.0 + 6.0, cell.y + 6.0), egui::Sense::hover());
    let p = ui.painter().clone();
    p.rect(
        rect,
        CornerRadius::same(theme::radius() + 1),
        design::now().field_fill(pal, false),
        design::now().field_line(pal),
        egui::StrokeKind::Inside,
    );
    // Visual order left to right: Details, List, Grid.
    let cells: Vec<Rect> = (0..3)
        .map(|k| Rect::from_min_size(rect.min + vec2(3.0 + cell.x * k as f32, 3.0), cell))
        .collect();
    let order = [2usize, 1, 0];
    let mut clicked = None;
    if let Some(k) = order.iter().position(|&i| items[i].1) {
        let x = super::fx::glide(
            ui.ctx(),
            ui.scope_id().with("viewthumb"),
            cells[k].left(),
            0.18,
        );
        let thumb = Rect::from_min_size(egui::pos2(x, cells[k].top()), cell);
        let round = CornerRadius::same(theme::radius().saturating_sub(1));
        if design::now().tabs == design::Tabs::Glass {
            p.add(design::pane(thumb, round, pal, 1.6));
        } else {
            let fill = if pal.dark { pal.button } else { pal.selected };
            p.rect_filled(thumb, round, fill);
        }
    }
    for (k, &i) in order.iter().enumerate() {
        let (g, on, tip) = items[i];
        let resp = ui
            .interact(
                cells[k],
                ui.scope_id().with(("view", k)),
                egui::Sense::click(),
            )
            .on_hover_text(tip);
        super::icons::glyph(
            &p,
            Rect::from_center_size(cells[k].center(), vec2(14.0, 14.0)),
            g,
            if on {
                pal.accent
            } else if resp.hovered() {
                pal.text
            } else {
                pal.text3
            },
        );
        if resp.clicked() {
            clicked = Some(i);
        }
    }
    clicked
}

/// The command bar's main button: "+ New", filled with the accent.
fn new_button(ui: &mut Ui, pal: &theme::Pal, enabled: bool) -> egui::Response {
    if !design::now().labels {
        return strip_button(ui, pal, Glyph::Plus, "New", enabled, None, true);
    }
    let font = theme::semibold(13.0);
    let tw = ui
        .painter()
        .layout_no_wrap("New".into(), font.clone(), pal.on_accent)
        .size()
        .x;
    let sense = if enabled {
        egui::Sense::click()
    } else {
        egui::Sense::hover()
    };
    let (r, resp) = ui.allocate_exact_size(vec2(tw + 40.0, 30.0), sense);
    let hov = super::fx::fade(ui.ctx(), ui.scope_id().with("newbtn"), resp.hovered(), 0.12);
    let fill = if !enabled {
        pal.accent.gamma_multiply(0.4)
    } else if resp.is_pointer_button_down_on() {
        theme::mix(pal.accent, Color32::BLACK, 0.12)
    } else {
        theme::mix(pal.accent, Color32::WHITE, 0.1 * hov)
    };
    let p = ui.painter();
    p.rect_filled(r, CornerRadius::same(theme::radius()), fill);
    super::icons::glyph(
        p,
        Rect::from_center_size(egui::pos2(r.left() + 16.0, r.center().y), vec2(12.0, 12.0)),
        Glyph::Plus,
        pal.on_accent,
    );
    p.text(
        egui::pos2(r.left() + 26.0, r.center().y),
        egui::Align2::LEFT_CENTER,
        "New",
        font,
        pal.on_accent,
    );
    resp.on_hover_text("New folder or file")
}

/// "See more" (…) in a soft box.
fn more_button(ui: &mut Ui, pal: &theme::Pal) -> egui::Response {
    let (r, resp) = ui.allocate_exact_size(vec2(34.0, 30.0), egui::Sense::click());
    let hov = super::fx::fade(
        ui.ctx(),
        ui.scope_id().with("morebtn"),
        resp.hovered(),
        0.12,
    );
    if hov > 0.0 {
        ui.painter().rect_filled(
            r,
            CornerRadius::same(theme::radius()),
            pal.hover.gamma_multiply(hov),
        );
    }
    super::icons::glyph(
        ui.painter(),
        Rect::from_center_size(r.center(), vec2(14.0, 14.0)),
        Glyph::More,
        pal.text2,
    );
    resp
}

/// Compact header-strip button: icon + uppercase label (+ chevron).
fn strip_button(
    ui: &mut Ui,
    pal: &theme::Pal,
    g: Glyph,
    label: &str,
    enabled: bool,
    color: Option<Color32>,
    menu: bool,
) -> egui::Response {
    let font = egui::FontId::proportional(13.0);
    // Narrow panes (dual pane) show icons only; the label is the tooltip.
    // Some designs only name the menus.
    let compact = (!menu && !design::now().labels)
        || ui.ctx().data(|d| {
            d.get_temp::<bool>(egui::Id::unique("strip-compact"))
                .unwrap_or(false)
        });
    let text = if compact {
        String::new()
    } else {
        label.to_string()
    };
    let tw = if compact {
        -6.0
    } else {
        ui.painter()
            .layout_no_wrap(text.clone(), font.clone(), pal.text)
            .size()
            .x
    };
    // Icon and label (icon only when narrow).
    let icon = true;
    let w = 10.0 + if icon { 13.0 + 6.0 } else { 0.0 } + tw + if menu { 14.0 } else { 0.0 } + 10.0;
    let sense = if enabled {
        egui::Sense::click()
    } else {
        egui::Sense::hover()
    };
    let (r, resp) = ui.allocate_exact_size(vec2(w, 30.0), sense);
    let p = ui.painter();
    let hov = super::fx::fade(
        ui.ctx(),
        ui.scope_id().with(("striphov", label)),
        enabled && resp.hovered(),
        0.12,
    );
    if hov > 0.0 {
        p.rect_filled(
            r,
            CornerRadius::same(theme::radius()),
            pal.hover.gamma_multiply(hov),
        );
    }
    let c = if !enabled {
        pal.text3.gamma_multiply(0.55)
    } else {
        color.unwrap_or(pal.text)
    };
    let mut x = r.left() + 10.0;
    if icon {
        super::icons::glyph(
            p,
            Rect::from_min_size(egui::pos2(x, r.center().y - 6.5), vec2(13.0, 13.0)),
            g,
            c,
        );
        x += 19.0;
    }
    p.text(
        egui::pos2(x, r.center().y),
        egui::Align2::LEFT_CENTER,
        text,
        font,
        c,
    );
    if menu {
        super::icons::glyph(
            p,
            Rect::from_min_size(
                egui::pos2(x + tw + 3.0, r.center().y - 5.0),
                vec2(10.0, 10.0),
            ),
            Glyph::ChevronDown,
            c,
        );
    }
    if compact {
        resp.on_hover_text(label)
    } else {
        resp
    }
}

/// Menu row with an icon, label and shortcut. Returns true when clicked.
pub(super) fn menu_item(ui: &mut Ui, g: Glyph, label: &str, keys: &str) -> bool {
    row_item(ui, Some(g), label, keys, None, true)
}

/// Menu row that can be disabled and may have no icon (context menu).
pub(super) fn menu_row(ui: &mut Ui, g: Option<Glyph>, label: &str, keys: &str, on: bool) -> bool {
    row_item(ui, g, label, keys, None, on)
}

fn row_item(
    ui: &mut Ui,
    g: Option<Glyph>,
    label: &str,
    keys: &str,
    check: Option<bool>,
    enabled: bool,
) -> bool {
    let pal = theme::pal(ui);
    let w = ui.available_width().max(180.0);
    let sense = if enabled {
        egui::Sense::click()
    } else {
        egui::Sense::hover()
    };
    let (rect, resp) = ui.allocate_exact_size(vec2(w, 30.0), sense);
    let p = ui.painter();
    if enabled && resp.hovered() {
        design::menu_pick(p, rect, &pal, false);
    }
    let fg = if enabled { pal.text } else { pal.text3 };
    let mut x = rect.left() + 8.0;
    if let Some(on) = check {
        if on {
            p.rect_filled(
                Rect::from_min_size(
                    egui::pos2(rect.left() + 2.0, rect.center().y - 7.0),
                    vec2(3.0, 14.0),
                ),
                CornerRadius::same(2),
                pal.accent,
            );
        }
        x += 4.0;
    }
    if let Some(g) = g {
        super::icons::glyph(
            p,
            Rect::from_min_size(egui::pos2(x, rect.center().y - 8.0), vec2(16.0, 16.0)),
            g,
            if check == Some(true) { pal.accent } else { fg },
        );
    }
    x += 26.0;
    let keys_w = if keys.is_empty() {
        0.0
    } else {
        p.layout_no_wrap(
            keys.to_string(),
            egui::FontId::proportional(12.0),
            pal.text3,
        )
        .size()
        .x + 16.0
    };
    super::view::paint_text(
        p,
        Rect::from_min_max(
            egui::pos2(x, rect.top()),
            egui::pos2(rect.right() - 8.0 - keys_w, rect.bottom()),
        ),
        label,
        egui::FontId::proportional(14.0),
        fg,
        false,
    );
    if !keys.is_empty() {
        super::view::paint_text(
            p,
            Rect::from_min_max(
                egui::pos2(rect.right() - 8.0 - keys_w, rect.top()),
                egui::pos2(rect.right() - 8.0, rect.bottom()),
            ),
            keys,
            egui::FontId::proportional(12.0),
            pal.text3,
            true,
        );
    }
    resp.clicked()
}

/// Submenu row styled like [`menu_row`], with a right arrow.
pub(super) fn submenu_row<R>(
    ui: &mut Ui,
    g: Option<Glyph>,
    label: &str,
    width: f32,
    add: impl FnOnce(&mut Ui) -> R,
) {
    use egui::containers::menu::SubMenuButton;
    let pal = theme::pal(ui);
    let w = ui.available_width().max(180.0);
    let btn = egui::Button::new("").frame(false).min_size(vec2(w, 30.0));
    let (resp, _) = SubMenuButton::from_button(btn).ui(ui, |ui| {
        ui.set_min_width(width);
        ui.set_max_width(width);
        add(ui)
    });
    let rect = resp.rect;
    let p = ui.painter();
    if let Some(g) = g {
        super::icons::glyph(
            p,
            Rect::from_min_size(
                egui::pos2(rect.left() + 8.0, rect.center().y - 8.0),
                vec2(16.0, 16.0),
            ),
            g,
            pal.text,
        );
    }
    super::view::paint_text(
        p,
        Rect::from_min_max(
            egui::pos2(rect.left() + 34.0, rect.top()),
            egui::pos2(rect.right() - 24.0, rect.bottom()),
        ),
        label,
        egui::FontId::proportional(14.0),
        pal.text,
        false,
    );
    p.add(SubMenuButton::arrow_shape(
        Rect::from_center_size(
            egui::pos2(rect.right() - 14.0, rect.center().y),
            vec2(12.0, 12.0),
        ),
        pal.text3,
    ));
}

impl App {
    /// Right end of the tab bar: "Update" / progress / "Restart", shown only
    /// when there is something to do.
    fn update_pill(&mut self, ui: &mut Ui) {
        use crate::update::State;
        let (label, tip, enabled) = match &self.update {
            State::Available(c) => (
                "Update".to_string(),
                format!(
                    "{}:\n{}",
                    crate::update::changes(c.len()),
                    c.iter().take(8).cloned().collect::<Vec<_>>().join("\n")
                ),
                true,
            ),
            State::Working(step) => (
                step.clone(),
                "Updating Swift. You can keep working.".into(),
                false,
            ),
            State::Ready(_) => (
                "Restart to update".into(),
                "Restarts Swift into the new version. Your tabs come back.".into(),
                true,
            ),
            _ => return,
        };
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.add_space(6.0);
            let pal = theme::pal(ui);
            let text = RichText::new(label)
                .font(theme::semibold(12.5))
                .color(if enabled { pal.on_accent } else { pal.text2 });
            let btn = egui::Button::new(text)
                .fill(if enabled { pal.accent } else { pal.chrome })
                .corner_radius(CornerRadius::same(8))
                .min_size(vec2(0.0, 26.0));
            let r = ui.add_enabled(enabled, btn).on_hover_text(tip);
            if matches!(self.update, State::Working(_)) {
                ui.add(egui::Spinner::new().size(14.0));
                ui.ctx()
                    .request_repaint_after(std::time::Duration::from_millis(250));
            }
            if r.clicked() {
                match self.update.clone() {
                    State::Available(_) => self.run_update(),
                    State::Ready(exe) => self.restart_into(&exe),
                    _ => {}
                }
            }
        });
    }
}
