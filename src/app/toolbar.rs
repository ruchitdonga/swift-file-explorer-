//! Tab bar, navigation buttons and the editable path bar.

use super::icons::Glyph;
use super::pane::Location;
use super::theme;
use super::{Action, App, Msg};
use eframe::egui::{self, Color32, CornerRadius, Key, Modifiers, Rect, RichText, Stroke, Ui, vec2};

pub const PATH_ID: &str = "pathbar";

impl App {
    pub(super) fn tab_bar(&mut self, ui: &mut Ui) {
        let pal = theme::pal(ui);
        let mut close = None;
        let mut activate = None;
        let n = self.tabs.len();
        // Tabs share the row; each between 110 and 220 px wide.
        let room = ui.available_width() - 44.0;
        let tab_w = (room / n as f32 - 4.0).clamp(110.0, 220.0);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            for (i, t) in self.tabs.iter().enumerate() {
                let title = t.pane().loc.title();
                let sel = i == self.active;
                let (rect, resp) = ui.allocate_exact_size(vec2(tab_w, 34.0), egui::Sense::click());
                let painter = ui.painter_at(rect.expand(1.0));
                let hovered = resp.hovered();
                if sel {
                    painter.rect(
                        rect,
                        CornerRadius::same(theme::RADIUS),
                        pal.content,
                        Stroke::new(1.0, pal.card_stroke),
                        egui::StrokeKind::Inside,
                    );
                } else if hovered {
                    painter.rect_filled(rect, CornerRadius::same(theme::RADIUS), pal.hover);
                }
                let ir = Rect::from_min_size(
                    egui::pos2(rect.left() + 10.0, rect.center().y - 8.0),
                    vec2(16.0, 16.0),
                );
                match t.pane().loc {
                    Location::Home => super::icons::home(&painter, ir, pal.accent),
                    _ => super::icons::folder(&painter, ir, false),
                }
                let show_close = n > 1 && (sel || hovered);
                let text_right = rect.right() - if show_close { 34.0 } else { 10.0 };
                super::view::paint_text(
                    &painter,
                    Rect::from_min_max(
                        egui::pos2(ir.right() + 8.0, rect.top()),
                        egui::pos2(text_right, rect.bottom()),
                    ),
                    &title,
                    if sel {
                        theme::semibold(13.5)
                    } else {
                        egui::FontId::proportional(13.5)
                    },
                    if sel { pal.text } else { pal.text2 },
                    false,
                );
                let mut closed = false;
                if show_close {
                    let cr = Rect::from_center_size(
                        egui::pos2(rect.right() - 18.0, rect.center().y),
                        vec2(22.0, 22.0),
                    );
                    let cresp = ui
                        .interact(
                            cr,
                            ui.scope_id().with(("tabclose", i)),
                            egui::Sense::click(),
                        )
                        .on_hover_text("Close tab (Ctrl+W)");
                    if cresp.hovered() {
                        painter.rect_filled(cr, CornerRadius::same(4), pal.hover);
                    }
                    super::icons::glyph(
                        &painter,
                        Rect::from_center_size(cr.center(), vec2(12.0, 12.0)),
                        Glyph::Close,
                        if cresp.hovered() { pal.text } else { pal.text2 },
                    );
                    if cresp.clicked() {
                        close = Some(i);
                        closed = true;
                    }
                }
                if !closed && resp.clicked() {
                    activate = Some(i);
                }
                if resp.middle_clicked() {
                    close = Some(i);
                }
                resp.on_hover_text(&title);
            }
            if super::icons::glyph_button(ui, Glyph::Plus, true, "New tab (Ctrl+T)").clicked() {
                self.new_tab_here();
            }
        });
        if let Some(i) = activate {
            self.active = i;
            self.pathbar.editing = false;
        }
        if let Some(i) = close {
            self.close_tab(i);
        }
    }

    pub(super) fn new_tab_here(&mut self) {
        let loc = self.pane().loc.clone();
        self.open_tab(loc, true);
    }

    /// Navigation buttons, address bar and search box.
    pub(super) fn toolbar(&mut self, ui: &mut Ui) {
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            let (can_back, can_fwd, can_up) = {
                let p = self.pane();
                (
                    !p.back.is_empty(),
                    !p.fwd.is_empty(),
                    p.path().and_then(|x| x.parent()).is_some(),
                )
            };
            use super::icons::glyph_button;
            if glyph_button(ui, Glyph::Back, can_back, "Back (Alt+Left)").clicked() {
                self.go_back();
            }
            if glyph_button(ui, Glyph::Forward, can_fwd, "Forward (Alt+Right)").clicked() {
                self.go_forward();
            }
            if glyph_button(ui, Glyph::Up, can_up, "Up (Backspace)").clicked() {
                self.go_up();
            }
            if glyph_button(ui, Glyph::Refresh, true, "Refresh (F5)").clicked() {
                self.refresh();
            }
            ui.add_space(4.0);
            let search_w = 300.0_f32.min(ui.available_width() * 0.32);
            let path_w = (ui.available_width() - search_w - 8.0).max(100.0);
            ui.allocate_ui(vec2(path_w, 34.0), |ui| self.path_bar(ui));
            ui.add_space(4.0);
            ui.allocate_ui(vec2(search_w, 34.0), |ui| self.search_box(ui));
        });
        ui.add_space(4.0);
    }

    /// Explorer-style command bar: New, clipboard and file commands, Sort,
    /// View, and the pane toggles.
    pub(super) fn command_bar(&mut self, ui: &mut Ui) {
        use super::ops_ui::Cmd;
        let pal = theme::pal(ui);
        let in_folder = matches!(self.pane().loc, Location::Folder(_));
        let has_sel = !self.pane().sel.is_empty();
        let recycle = self.pane().loc == Location::RecycleBin;
        let mut cmd: Option<Cmd> = None;
        ui.add_space(2.0);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            // New ▾ (accent)
            let new_btn = accent_button(ui, &pal, Glyph::Plus, "New", in_folder);
            egui::Popup::menu(&new_btn)
                .close_behavior(egui::PopupCloseBehavior::CloseOnClick)
                .show(|ui| {
                    ui.set_min_width(200.0);
                    if menu_item(ui, Glyph::NewFolder, "Folder", "Ctrl+Shift+N") {
                        cmd = Some(Cmd::NewFolder);
                    }
                    if menu_item(ui, Glyph::Rename, "Text document", "") {
                        cmd = Some(Cmd::NewFile);
                    }
                });
            vsep(ui, &pal);
            for (g, tip, c, on) in [
                (Glyph::Cut, "Cut (Ctrl+X)", Cmd::Cut, has_sel && !recycle),
                (Glyph::Copy, "Copy (Ctrl+C)", Cmd::Copy, has_sel && !recycle),
                (Glyph::Paste, "Paste (Ctrl+V)", Cmd::Paste, in_folder),
                (
                    Glyph::Rename,
                    "Rename (F2)",
                    Cmd::Rename,
                    has_sel && !recycle,
                ),
                (
                    Glyph::Delete,
                    "Delete to Recycle Bin (Del)",
                    Cmd::Trash,
                    has_sel && !recycle,
                ),
            ] {
                if super::icons::glyph_button(ui, g, on, tip).clicked() {
                    cmd = Some(c);
                }
            }
            vsep(ui, &pal);
            let sort_btn = text_button(ui, &pal, Glyph::Sort, "Sort", true);
            egui::Popup::menu(&sort_btn)
                .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
                .show(|ui| self.view_menu(ui));
            use crate::settings::ViewMode;
            let view = self.pane().view;
            let view_glyph = match view {
                ViewMode::Details => Glyph::Details,
                ViewMode::List => Glyph::List,
                ViewMode::Grid => Glyph::Grid,
            };
            let view_btn = text_button(ui, &pal, view_glyph, "View", true);
            let mut set_view = None;
            egui::Popup::menu(&view_btn)
                .close_behavior(egui::PopupCloseBehavior::CloseOnClick)
                .show(|ui| {
                    ui.set_min_width(220.0);
                    for (g, v, label, keys) in [
                        (Glyph::Grid, ViewMode::Grid, "Large icons", "Ctrl+Shift+2"),
                        (Glyph::List, ViewMode::List, "List", "Ctrl+Shift+5"),
                        (Glyph::Details, ViewMode::Details, "Details", "Ctrl+Shift+6"),
                    ] {
                        if checked_item(ui, g, label, keys, view == v) {
                            set_view = Some(v);
                        }
                    }
                    ui.separator();
                    if checked_item(
                        ui,
                        Glyph::Preview,
                        "Preview pane",
                        "Alt+P",
                        self.settings.preview_open,
                    ) {
                        self.toggle_preview();
                    }
                    let dual = self.tab().panes.len() > 1;
                    if checked_item(ui, Glyph::Dual, "Dual pane", "F3", dual) {
                        self.toggle_dual();
                    }
                });
            if let Some(v) = set_view {
                self.set_view(v);
            }
            // Right side.
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 2.0;
                if super::icons::glyph_button(ui, Glyph::Settings, true, "Settings").clicked() {
                    self.settings_ui.open = !self.settings_ui.open;
                }
                let dual = self.tab().panes.len() > 1;
                if super::icons::toggle_button(ui, Glyph::Dual, dual, "Dual pane (F3)").clicked() {
                    self.toggle_dual();
                }
                if super::icons::toggle_button(
                    ui,
                    Glyph::Preview,
                    self.settings.preview_open,
                    "Preview pane (Alt+P)",
                )
                .clicked()
                {
                    self.toggle_preview();
                }
            });
        });
        ui.add_space(6.0);
        if let Some(c) = cmd {
            self.actions.push(Action::Cmd(c));
        }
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
            let te = egui::TextEdit::singleline(&mut self.pathbar.text)
                .id(id)
                .lock_focus(true)
                .desired_width(ui.available_width())
                .min_size(vec2(0.0, 34.0))
                .margin(egui::Margin::symmetric(10, 8))
                .hint_text("Type a path, e.g. C:\\Users or \\\\server\\share");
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
                    let target = crate::fs::paths::expand_user(&self.pathbar.text);
                    self.pathbar.editing = false;
                    self.go_to_typed(target);
                } else if !tab {
                    self.pathbar.editing = false;
                }
            }
            if ui.input(|i| i.key_pressed(Key::Escape)) {
                self.pathbar.editing = false;
            }
            return;
        }
        // Breadcrumb mode: a rounded field with clickable segments.
        let pal = theme::pal(ui);
        let (rect, bg) =
            ui.allocate_exact_size(vec2(ui.available_width(), 34.0), egui::Sense::click());
        ui.painter().rect(
            rect,
            CornerRadius::same(theme::RADIUS),
            if bg.hovered() {
                pal.field_hover
            } else {
                pal.field
            },
            Stroke::new(1.0, pal.field_stroke),
            egui::StrokeKind::Inside,
        );
        let mut inner = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(rect.shrink2(vec2(8.0, 3.0)))
                .layout(egui::Layout::left_to_right(egui::Align::Center)),
        );
        let ui = &mut inner;
        ui.spacing_mut().item_spacing.x = 0.0;
        let (ir, _) = ui.allocate_exact_size(vec2(22.0, 16.0), egui::Sense::hover());
        let icon_rect = Rect::from_min_size(ir.min, vec2(16.0, 16.0));
        match self.pane().loc {
            Location::Folder(_) => super::icons::folder(ui.painter(), icon_rect, false),
            _ => super::icons::home(ui.painter(), icon_rect, pal.accent),
        }
        match self.pane().loc.clone() {
            Location::Folder(p) => {
                let crumbs = crate::fs::paths::breadcrumbs(&p);
                // Keep the tail visible when the path is long.
                let skip = crumbs.len().saturating_sub(6);
                if skip > 0 {
                    ui.label(RichText::new("…").color(pal.text3));
                    chevron(ui, &pal);
                }
                let last = crumbs.len().saturating_sub(1);
                for (i, (label, path)) in crumbs.iter().enumerate().skip(skip) {
                    if i > skip {
                        chevron(ui, &pal);
                    }
                    let text = RichText::new(label.as_str()).color(if i == last {
                        pal.text
                    } else {
                        pal.text2
                    });
                    if ui
                        .add(
                            egui::Button::new(text)
                                .frame(false)
                                .min_size(vec2(0.0, 26.0)),
                        )
                        .clicked()
                    {
                        self.actions
                            .push(Action::Navigate(Location::Folder(path.clone())));
                    }
                }
            }
            other => {
                ui.label(RichText::new(other.title()).color(pal.text));
            }
        }
        if bg.clicked() {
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
    fn go_to_typed(&mut self, target: std::path::PathBuf) {
        let out = self.out.clone();
        let _ = std::thread::Builder::new()
            .name("goto".into())
            .spawn(move || {
                // `\\server` has no metadata but lists its shares.
                if cfg!(windows) && crate::fs::list::unc_server(&target).is_some() {
                    out.send(Msg::GoTo(target));
                    return;
                }
                match std::fs::metadata(&target) {
                    Ok(m) if m.is_dir() => out.send(Msg::GoTo(target)),
                    Ok(_) => out.send(Msg::OpenPath(target)),
                    Err(e) => out.send(Msg::Toast(
                        super::ToastKind::Error,
                        crate::fs::paths::describe_io_error(&e, &target),
                    )),
                };
            });
    }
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

fn vsep(ui: &mut Ui, pal: &theme::Pal) {
    ui.add_space(4.0);
    let (r, _) = ui.allocate_exact_size(vec2(1.0, 24.0), egui::Sense::hover());
    ui.painter().rect_filled(r, CornerRadius::ZERO, pal.divider);
    ui.add_space(4.0);
}

/// Filled accent button with an icon, a label and a dropdown chevron.
fn accent_button(
    ui: &mut Ui,
    pal: &theme::Pal,
    g: Glyph,
    label: &str,
    enabled: bool,
) -> egui::Response {
    let galley =
        ui.painter()
            .layout_no_wrap(label.to_string(), theme::semibold(14.0), pal.on_accent);
    let w = 12.0 + 16.0 + 8.0 + galley.size().x + 6.0 + 12.0 + 10.0;
    let sense = if enabled {
        egui::Sense::click()
    } else {
        egui::Sense::hover()
    };
    let (rect, resp) = ui.allocate_exact_size(vec2(w, 32.0), sense);
    let fill = if !enabled {
        pal.accent.gamma_multiply(0.4)
    } else if resp.is_pointer_button_down_on() {
        theme::mix(pal.accent, pal.chrome, 0.2)
    } else if resp.hovered() {
        theme::mix(
            pal.accent,
            if pal.dark {
                Color32::WHITE
            } else {
                Color32::BLACK
            },
            0.1,
        )
    } else {
        pal.accent
    };
    let p = ui.painter();
    p.rect_filled(rect, CornerRadius::same(theme::RADIUS), fill);
    let mut x = rect.left() + 12.0;
    super::icons::glyph(
        p,
        Rect::from_min_size(egui::pos2(x, rect.center().y - 8.0), vec2(16.0, 16.0)),
        g,
        pal.on_accent,
    );
    x += 24.0;
    let gh = galley.size().y;
    let gw = galley.size().x;
    p.galley(
        egui::pos2(x, rect.center().y - gh / 2.0),
        galley,
        pal.on_accent,
    );
    x += gw + 6.0;
    super::icons::glyph(
        p,
        Rect::from_min_size(egui::pos2(x, rect.center().y - 6.0), vec2(12.0, 12.0)),
        Glyph::ChevronDown,
        pal.on_accent,
    );
    resp.on_hover_text("Create a new folder or file")
}

/// Frameless button with icon + label + chevron (Sort ▾, View ▾).
fn text_button(
    ui: &mut Ui,
    pal: &theme::Pal,
    g: Glyph,
    label: &str,
    enabled: bool,
) -> egui::Response {
    let galley = ui.painter().layout_no_wrap(
        label.to_string(),
        egui::FontId::proportional(14.0),
        pal.text,
    );
    let w = 10.0 + 16.0 + 8.0 + galley.size().x + 6.0 + 12.0 + 8.0;
    let (rect, resp) = ui.allocate_exact_size(vec2(w, 32.0), egui::Sense::click());
    let p = ui.painter();
    if resp.is_pointer_button_down_on() {
        p.rect_filled(rect, CornerRadius::same(theme::RADIUS), pal.pressed);
    } else if resp.hovered() {
        p.rect_filled(rect, CornerRadius::same(theme::RADIUS), pal.hover);
    }
    let c = if enabled { pal.text } else { pal.text3 };
    let mut x = rect.left() + 10.0;
    super::icons::glyph(
        p,
        Rect::from_min_size(egui::pos2(x, rect.center().y - 8.0), vec2(16.0, 16.0)),
        g,
        c,
    );
    x += 24.0;
    let gh = galley.size().y;
    let gw = galley.size().x;
    p.galley(egui::pos2(x, rect.center().y - gh / 2.0), galley, c);
    x += gw + 6.0;
    super::icons::glyph(
        p,
        Rect::from_min_size(egui::pos2(x, rect.center().y - 6.0), vec2(12.0, 12.0)),
        Glyph::ChevronDown,
        pal.text2,
    );
    resp
}

/// Menu row with an icon, label and shortcut. Returns true when clicked.
pub(super) fn menu_item(ui: &mut Ui, g: Glyph, label: &str, keys: &str) -> bool {
    row_item(ui, Some(g), label, keys, None, true)
}

/// Menu row that can be disabled and may have no icon (context menu).
pub(super) fn menu_row(ui: &mut Ui, g: Option<Glyph>, label: &str, keys: &str, on: bool) -> bool {
    row_item(ui, g, label, keys, None, on)
}

fn checked_item(ui: &mut Ui, g: Glyph, label: &str, keys: &str, on: bool) -> bool {
    row_item(ui, Some(g), label, keys, Some(on), true)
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
        p.rect_filled(rect, CornerRadius::same(4), pal.hover);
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
