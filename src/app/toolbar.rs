//! Tab bar, navigation buttons and the editable path bar.

use super::pane::Location;
use super::{Action, App, Msg};
use eframe::egui::{self, Key, Modifiers, RichText, Ui, vec2};

pub const PATH_ID: &str = "pathbar";

impl App {
    pub(super) fn tab_bar(&mut self, ui: &mut Ui) {
        let mut close = None;
        let mut activate = None;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            for (i, t) in self.tabs.iter().enumerate() {
                let title = t.pane().loc.title();
                let sel = i == self.active;
                let frame = egui::Frame::new()
                    .inner_margin(egui::Margin::symmetric(8, 3))
                    .corner_radius(egui::CornerRadius {
                        nw: 6,
                        ne: 6,
                        sw: 0,
                        se: 0,
                    })
                    .fill(if sel {
                        ui.visuals().panel_fill
                    } else {
                        ui.visuals().faint_bg_color
                    })
                    .stroke(if sel {
                        ui.visuals().widgets.noninteractive.bg_stroke
                    } else {
                        egui::Stroke::NONE
                    });
                let r = frame.show(ui, |ui| {
                    ui.set_max_width(200.0);
                    ui.horizontal(|ui| {
                        let lbl = ui.add(
                            egui::Label::new(if sel {
                                RichText::new(&title).strong()
                            } else {
                                RichText::new(&title)
                            })
                            .truncate()
                            .sense(egui::Sense::click()),
                        );
                        if lbl.clicked() {
                            activate = Some(i);
                        }
                        if lbl.middle_clicked() {
                            close = Some(i);
                        }
                        if self.tabs.len() > 1
                            && ui
                                .small_button("×")
                                .on_hover_text("Close tab (Ctrl+W)")
                                .clicked()
                        {
                            close = Some(i);
                        }
                    });
                });
                let resp = r.response.interact(egui::Sense::click());
                if resp.clicked() {
                    activate = Some(i);
                }
                if resp.middle_clicked() {
                    close = Some(i);
                }
            }
            if ui.button("+").on_hover_text("New tab (Ctrl+T)").clicked() {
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

    pub(super) fn toolbar(&mut self, ui: &mut Ui) {
        ui.add_space(2.0);
        ui.horizontal(|ui| {
            let (can_back, can_fwd, can_up) = {
                let p = self.pane();
                (
                    !p.back.is_empty(),
                    !p.fwd.is_empty(),
                    p.path().and_then(|x| x.parent()).is_some(),
                )
            };
            use super::icons::{Glyph, glyph_button};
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
            let search_w = 260.0_f32.min(ui.available_width() * 0.30);
            let right_w = 7.0 * 34.0 + 12.0;
            let path_w = (ui.available_width() - search_w - right_w - 12.0).max(100.0);
            ui.allocate_ui(vec2(path_w, 28.0), |ui| self.path_bar(ui));
            ui.allocate_ui(vec2(search_w, 28.0), |ui| self.search_box(ui));
            ui.add_space(4.0);
            use crate::settings::ViewMode;
            let view = self.pane().view;
            for (g, v, tip) in [
                (Glyph::Details, ViewMode::Details, "Details (Ctrl+Shift+6)"),
                (Glyph::List, ViewMode::List, "List (Ctrl+Shift+5)"),
                (
                    Glyph::Grid,
                    ViewMode::Grid,
                    "Grid with thumbnails (Ctrl+Shift+2)",
                ),
            ] {
                let r = glyph_button(ui, g, true, tip);
                if view == v {
                    ui.painter().rect_stroke(
                        r.rect,
                        egui::CornerRadius::same(4),
                        ui.visuals().selection.stroke,
                        egui::StrokeKind::Inside,
                    );
                }
                if r.clicked() {
                    self.set_view(v);
                }
            }
            let sort_btn = glyph_button(ui, Glyph::Sort, true, "Sort, group and show");
            egui::Popup::menu(&sort_btn)
                .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
                .show(|ui| self.view_menu(ui));
            if glyph_button(ui, Glyph::Preview, true, "Preview pane (Alt+P)").clicked() {
                self.toggle_preview();
            }
            if glyph_button(ui, Glyph::Dual, true, "Dual pane (F3)").clicked() {
                self.toggle_dual();
            }
            if glyph_button(ui, Glyph::Settings, true, "Settings").clicked() {
                self.settings_ui.open = !self.settings_ui.open;
            }
        });
        ui.add_space(2.0);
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
        // Breadcrumb mode.
        let frame = egui::Frame::new()
            .stroke(ui.visuals().widgets.inactive.bg_stroke)
            .corner_radius(4)
            .inner_margin(egui::Margin::symmetric(4, 2));
        let r = frame.show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 0.0;
                match self.pane().loc.clone() {
                    Location::Folder(p) => {
                        let crumbs = crate::fs::paths::breadcrumbs(&p);
                        // Keep the tail visible when the path is long.
                        let skip = crumbs.len().saturating_sub(8);
                        if skip > 0 {
                            ui.label("… ");
                        }
                        for (i, (label, path)) in crumbs.iter().enumerate().skip(skip) {
                            if i > skip {
                                ui.weak(" › ");
                            }
                            if ui
                                .add(egui::Button::new(label.as_str()).frame(false))
                                .clicked()
                            {
                                self.actions
                                    .push(Action::Navigate(Location::Folder(path.clone())));
                            }
                        }
                    }
                    other => {
                        ui.label(other.title());
                    }
                }
                let rest = ui.available_rect_before_wrap();
                let blank = ui.allocate_rect(rest, egui::Sense::click());
                if blank.clicked() {
                    self.begin_path_edit();
                }
            });
        });
        if r.response.interact(egui::Sense::click()).clicked() {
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
