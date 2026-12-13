//! Search box, filters and debounce.

use super::App;
use crate::fs::search::{DateFilter, KindFilter, Query};
use eframe::egui::{self, Key, Ui};
use std::path::PathBuf;
use std::time::{Duration, Instant};

pub const DEBOUNCE: Duration = Duration::from_millis(120);
pub const SEARCH_ID: &str = "searchbox";

/// Search options shared by all panes.
#[derive(Clone, Debug, Default)]
pub struct SearchOpts {
    pub kind: KindFilter,
    pub date: DateFilter,
    pub min_mb: String,
    pub max_mb: String,
    pub whole_drive: bool,
    pub contents: bool,
}

impl SearchOpts {
    fn active(&self) -> bool {
        self.kind != KindFilter::Any
            || self.date != DateFilter::Any
            || !self.min_mb.trim().is_empty()
            || !self.max_mb.trim().is_empty()
    }
}

fn parse_mb(s: &str) -> Option<u64> {
    let v: f64 = s.trim().replace(',', ".").parse().ok()?;
    (v >= 0.0).then_some((v * 1024.0 * 1024.0) as u64)
}

impl App {
    pub(super) fn search_box(&mut self, ui: &mut Ui) {
        use super::icons::{Glyph, glyph};
        use super::theme;
        let pal = theme::pal(ui);
        let id = egui::Id::unique(SEARCH_ID);
        let folder = self.pane().loc.title();
        let (rect, _) =
            ui.allocate_exact_size(egui::vec2(ui.available_width(), 30.0), egui::Sense::hover());
        let focused = ui.memory(|m| m.has_focus(id));
        let hovered = ui.rect_contains_pointer(rect);
        let r = egui::CornerRadius::same(theme::RADIUS);
        ui.painter().rect(
            rect,
            r,
            if focused || hovered {
                pal.field_hover
            } else {
                pal.field
            },
            egui::Stroke::new(1.0, pal.field_stroke),
            egui::StrokeKind::Inside,
        );
        if focused {
            // Fluent focus: accent underline.
            let line = egui::Rect::from_min_max(
                egui::pos2(rect.left() + 1.0, rect.bottom() - 2.0),
                egui::pos2(rect.right() - 1.0, rect.bottom()),
            );
            ui.painter().rect_filled(
                line,
                egui::CornerRadius {
                    nw: 0,
                    ne: 0,
                    sw: theme::RADIUS,
                    se: theme::RADIUS,
                },
                pal.accent,
            );
        }
        glyph(
            ui.painter(),
            egui::Rect::from_min_size(
                egui::pos2(rect.left() + 10.0, rect.center().y - 8.0),
                egui::vec2(16.0, 16.0),
            ),
            Glyph::Search,
            pal.text2,
        );
        let mut inner = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(egui::Rect::from_min_max(
                    egui::pos2(rect.left() + 32.0, rect.top()),
                    egui::pos2(rect.right() - 2.0, rect.bottom()),
                ))
                .layout(egui::Layout::left_to_right(egui::Align::Center)),
        );
        let ui = &mut inner;
        ui.spacing_mut().item_spacing.x = 0.0;
        let filt_w = 34.0;
        let mut text = self.pane().search_text.clone();
        let te = egui::TextEdit::singleline(&mut text)
            .id(id)
            .frame(egui::Frame::NONE)
            .min_size(egui::vec2(0.0, 30.0))
            .align(egui::Align2::LEFT_CENTER)
            .hint_text(format!("Search {folder}"))
            .desired_width(ui.available_width() - filt_w - 4.0);
        let resp = ui.add(te);
        if std::mem::take(&mut self.focus_search) {
            resp.request_focus();
        }
        if resp.changed() {
            let p = self.pane_mut();
            p.search_text = text;
            p.search_dirty_at = Some(Instant::now());
        }
        if resp.has_focus() && ui.input(|i| i.key_pressed(Key::Escape)) {
            self.cancel_search();
        }
        if resp.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
            // Enter searches immediately (skip the debounce).
            self.pane_mut().search_dirty_at = Some(Instant::now() - DEBOUNCE);
        }
        let active =
            self.search_opts.active() || self.search_opts.whole_drive || self.search_opts.contents;
        let btn = super::icons::toggle_button(ui, Glyph::Group, active, "Search options");
        egui::Popup::menu(&btn)
            .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
            .show(|ui| {
                self.search_options_ui(ui);
            });
    }

    fn search_options_ui(&mut self, ui: &mut Ui) {
        let mut changed = false;
        let o = &mut self.search_opts;
        ui.set_min_width(240.0);
        ui.label(egui::RichText::new("Search in").strong());
        changed |= ui
            .radio_value(&mut o.whole_drive, false, "Current folder and subfolders")
            .changed();
        changed |= ui
            .radio_value(&mut o.whole_drive, true, "Whole drive")
            .changed();
        ui.separator();
        changed |= ui
            .checkbox(&mut o.contents, "Search file contents")
            .changed();
        changed |= ui
            .checkbox(&mut self.settings.fuzzy_search, "Fuzzy matching")
            .changed();
        ui.separator();
        egui::Grid::new("sfilters").num_columns(2).show(ui, |ui| {
            ui.label("Type");
            egui::ComboBox::from_id_salt("kind")
                .selected_text(o.kind.label())
                .show_ui(ui, |ui| {
                    for k in KindFilter::ALL {
                        changed |= ui.selectable_value(&mut o.kind, k, k.label()).changed();
                    }
                });
            ui.end_row();
            ui.label("Modified");
            egui::ComboBox::from_id_salt("date")
                .selected_text(o.date.label())
                .show_ui(ui, |ui| {
                    for d in DateFilter::ALL {
                        changed |= ui.selectable_value(&mut o.date, d, d.label()).changed();
                    }
                });
            ui.end_row();
            ui.label("Size (MB)");
            ui.horizontal(|ui| {
                changed |= ui
                    .add(
                        egui::TextEdit::singleline(&mut o.min_mb)
                            .hint_text("min")
                            .desired_width(50.0),
                    )
                    .changed();
                ui.label("–");
                changed |= ui
                    .add(
                        egui::TextEdit::singleline(&mut o.max_mb)
                            .hint_text("max")
                            .desired_width(50.0),
                    )
                    .changed();
            });
            ui.end_row();
        });
        ui.label(
            egui::RichText::new(
                "Tips: *.pdf globs · several words match in any order\n\
                 Type filters: ext:pdf,docx  type:image  size:>100MB  modified:week  modified:>2024-01-01",
            )
            .small()
            .weak(),
        );
        ui.separator();
        let text = self.pane().search_text.trim().to_string();
        let folder = self.pane().path().map(|p| p.to_path_buf());
        ui.add_enabled_ui(!text.is_empty() && folder.is_some(), |ui| {
            ui.horizontal(|ui| {
                ui.add(
                    egui::TextEdit::singleline(&mut self.saved_search_name)
                        .hint_text("Name")
                        .desired_width(110.0),
                );
                if ui
                    .button("Save search")
                    .on_hover_text("Keep this search in the sidebar")
                    .clicked()
                    && let Some(folder) = folder
                {
                    let name = match self.saved_search_name.trim() {
                        "" => text.clone(),
                        n => n.to_string(),
                    };
                    self.settings
                        .saved_searches
                        .push(crate::settings::SavedSearch {
                            name,
                            folder,
                            text: text.clone(),
                        });
                    self.saved_search_name.clear();
                    self.settings_dirty = true;
                    ui.close();
                }
            });
        });
        let o = &mut self.search_opts;
        if ui.button("Clear filters").clicked() {
            *o = SearchOpts::default();
            changed = true;
        }
        if changed {
            self.settings_dirty = true;
            let p = self.pane_mut();
            if !p.search_text.is_empty() || p.search.is_some() {
                p.search_dirty_at = Some(Instant::now());
            }
        }
    }

    /// Debounce tick: start / restart / end the search 120 ms after typing.
    pub(super) fn search_tick(&mut self, ctx: &egui::Context) {
        let Some(at) = self.pane().search_dirty_at else {
            return;
        };
        let wait = DEBOUNCE.saturating_sub(at.elapsed());
        if !wait.is_zero() {
            ctx.request_repaint_after(wait);
            return;
        }
        self.pane_mut().search_dirty_at = None;
        let text = self.pane().search_text.trim().to_string();
        let out = self.out.clone();
        if text.is_empty() && !self.search_opts.active() {
            self.pane_mut().end_search(&out);
            return;
        }
        let Some(folder) = self.pane().path().map(|p| p.to_path_buf()) else {
            return;
        };
        let root = if self.search_opts.whole_drive {
            self.volume_of(&folder)
        } else {
            folder
        };
        let o = &self.search_opts;
        let mut q = Query::new(&text);
        q.fuzzy = self.settings.fuzzy_search;
        q.kind = o.kind;
        q.date = o.date;
        q.min_size = parse_mb(&o.min_mb);
        q.max_size = parse_mb(&o.max_mb);
        q.include_hidden = self.settings.show_hidden;
        q.cloud_volume = self.pane().cloud_volume;
        q.instant = self.search_opts.whole_drive && self.settings.instant_search;
        // Typed filters (ext:, type:, size:, modified:) override the menu's.
        q.apply_filters();
        let content = o.contents && !q.text.is_empty();
        self.pane_mut().start_search(q, root, content, &out);
    }

    /// Mount point / drive root that contains `p`.
    fn volume_of(&self, p: &std::path::Path) -> PathBuf {
        self.drives
            .iter()
            .filter(|d| crate::fs::paths::is_within(p, &d.root))
            .max_by_key(|d| d.root.as_os_str().len())
            .map(|d| d.root.clone())
            .unwrap_or_else(|| crate::fs::paths::volume_root(p))
    }

    /// Esc: stop a running search, or leave search mode. True if handled.
    pub(super) fn cancel_search(&mut self) -> bool {
        let out = self.out.clone();
        let p = self.pane_mut();
        if p.stop_search() {
            return true;
        }
        if p.search.is_some() || !p.search_text.is_empty() {
            p.end_search(&out);
            return true;
        }
        false
    }

    pub(super) fn search_status(&self, ui: &mut Ui) {
        let Some(s) = &self.pane().search else { return };
        use std::sync::atomic::Ordering;
        let scanned = s.stats.scanned.load(Ordering::Relaxed);
        let matches = s.stats.matches.load(Ordering::Relaxed);
        let ms = s
            .done_ms
            .unwrap_or_else(|| s.started.elapsed().as_millis() as u64);
        if s.running() {
            ui.add(egui::Spinner::new().size(12.0));
        }
        let what = if s.content {
            "files searched"
        } else {
            "scanned"
        };
        let mut txt = format!(
            "{} {what} · {} matches · {ms} ms",
            crate::util::fmt_count(scanned as usize),
            crate::util::fmt_count(matches as usize)
        );
        if let Some(f) = s.first_ms {
            txt.push_str(&format!(" (first result {f} ms)"));
        }
        ui.label(txt);
        if s.stats.truncated.load(Ordering::Relaxed) {
            ui.colored_label(
                ui.visuals().warn_fg_color,
                format!(
                    "Showing the first {} results — more… (refine your search)",
                    crate::util::fmt_count(crate::fs::search::MAX_RESULTS as usize)
                ),
            );
        }
        if s.running() {
            ui.ctx().request_repaint_after(Duration::from_millis(100));
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn mb_parse() {
        assert_eq!(super::parse_mb("1"), Some(1_048_576));
        assert_eq!(super::parse_mb("0,5"), Some(524_288));
        assert_eq!(super::parse_mb("x"), None);
    }
}
