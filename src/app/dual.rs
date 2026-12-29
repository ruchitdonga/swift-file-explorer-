//! Dual pane customisation: layout (side by side or stacked), a draggable
//! divider, swap panes, same folder on both sides, synchronous browsing.

use super::pane::Location;
use super::{App, ToastKind, ctl};
use eframe::egui::{self, CornerRadius, Rect, Ui, vec2};

impl App {
    /// Where each pane goes. Dual pane also draws the divider, which can
    /// be dragged (double-click: equal sizes, right-click: options).
    pub(super) fn pane_rects(&mut self, ui: &mut Ui, full: Rect, n: usize, gap: f32) -> Vec<Rect> {
        if n < 2 {
            return vec![full];
        }
        let stacked = self.settings.dual_stacked;
        let ratio = self.settings.dual_ratio.clamp(0.15, 0.85);
        let (first, second, divider) = if stacked {
            let h = (full.height() - gap) * ratio;
            let a = Rect::from_min_size(full.min, vec2(full.width(), h));
            let b = Rect::from_min_max(egui::pos2(full.left(), a.bottom() + gap), full.max);
            let d = Rect::from_min_max(
                egui::pos2(full.left(), a.bottom()),
                egui::pos2(full.right(), b.top()),
            );
            (a, b, d)
        } else {
            let w = (full.width() - gap) * ratio;
            let a = Rect::from_min_size(full.min, vec2(w, full.height()));
            let b = Rect::from_min_max(egui::pos2(a.right() + gap, full.top()), full.max);
            let d = Rect::from_min_max(
                egui::pos2(a.right(), full.top()),
                egui::pos2(b.left(), full.bottom()),
            );
            (a, b, d)
        };
        // A wider grab area than the visible gap.
        let grab = if stacked {
            divider.expand2(vec2(0.0, 4.0))
        } else {
            divider.expand2(vec2(4.0, 0.0))
        };
        let resp = ui
            .interact(
                grab,
                egui::Id::unique("dual-divider"),
                egui::Sense::click_and_drag(),
            )
            .on_hover_text(
                "Drag to resize · double-click for equal sizes · right-click for options",
            );
        if resp.hovered() || resp.dragged() {
            ui.ctx().set_cursor_icon(if stacked {
                egui::CursorIcon::ResizeVertical
            } else {
                egui::CursorIcon::ResizeHorizontal
            });
            let pal = super::theme::pal(ui);
            let c = divider.center();
            let bar = if stacked {
                Rect::from_center_size(c, vec2(40.0, 3.0))
            } else {
                Rect::from_center_size(c, vec2(3.0, 40.0))
            };
            ui.painter()
                .rect_filled(bar, CornerRadius::same(2), pal.accent);
        }
        if resp.dragged()
            && let Some(p) = ui.ctx().pointer_latest_pos()
        {
            let r = if stacked {
                (p.y - full.top()) / full.height().max(1.0)
            } else {
                (p.x - full.left()) / full.width().max(1.0)
            };
            self.settings.dual_ratio = r.clamp(0.15, 0.85);
            self.settings_dirty = true;
        }
        if resp.double_clicked() {
            self.settings.dual_ratio = 0.5;
            self.settings_dirty = true;
        }
        resp.context_menu(|ui| self.dual_menu(ui));
        vec![first, second]
    }

    /// Dual pane options (divider right-click, command palette, Settings).
    pub(super) fn dual_menu(&mut self, ui: &mut Ui) {
        ui.set_min_width(240.0);
        ui.set_max_width(280.0);
        ui.spacing_mut().item_spacing.y = 1.0;
        use super::toolbar::menu_row;
        let s = &mut self.settings;
        let mut changed = false;
        changed |= {
            let hit = ctl::menu_radio(ui, !s.dual_stacked, "Side by side").clicked();
            let was = s.dual_stacked;
            s.dual_stacked &= !hit;
            was != s.dual_stacked
        };
        changed |= {
            let hit = ctl::menu_radio(ui, s.dual_stacked, "One above the other").clicked();
            let was = s.dual_stacked;
            s.dual_stacked |= hit;
            was != s.dual_stacked
        };
        ctl::line(ui);
        if menu_row(ui, None, "Equal sizes", "", true) {
            s.dual_ratio = 0.5;
            changed = true;
        }
        changed |= ctl::menu_check(ui, &mut s.sync_nav, "Synchronous browsing").changed();
        changed |= ctl::menu_check(ui, &mut s.fkey_bar, "Button bar (View, Copy, Move…)").changed();
        changed |= ctl::menu_check(ui, &mut s.dual_at_start, "Start in dual pane").changed();
        ctl::line(ui);
        let swap = menu_row(ui, None, "Swap panes", "Ctrl+U", true);
        let same = menu_row(ui, None, "Same folder in the other pane", "", true);
        if changed {
            self.settings_dirty = true;
        }
        if swap {
            self.swap_panes();
            ui.close();
        }
        if same {
            self.same_folder_other();
            ui.close();
        }
    }

    /// Ctrl+U: exchange the two panes.
    pub(super) fn swap_panes(&mut self) {
        let a = self.active;
        if self.tabs[a].panes.len() == 2 {
            self.tabs[a].panes.swap(0, 1);
            self.tabs[a].focus = 1 - self.tabs[a].focus.min(1);
            self.compare = None;
        }
    }

    /// Show the focused pane's folder in the other pane too.
    pub(super) fn same_folder_other(&mut self) {
        let a = self.active;
        if self.tabs[a].panes.len() < 2 {
            self.toast(ToastKind::Info, "Open dual pane first");
            return;
        }
        let loc = self.tabs[a].pane().loc.clone();
        let other = 1 - self.tabs[a].focus.min(1);
        let cloud = self.is_cloud_location(&loc);
        let out = self.out.clone();
        self.tabs[a].panes[other].navigate(loc, true, &out, &self.settings, cloud);
    }

    /// Synchronous browsing: the focused pane went from `from` to `to`.
    /// Into a subfolder → the other pane enters its subfolder of the same
    /// name; up one level → the other pane goes up too.
    pub(super) fn sync_other(&mut self, from: &Location, to: &Location) {
        let a = self.active;
        if !self.settings.sync_nav || self.tabs[a].panes.len() < 2 {
            return;
        }
        let (Some(from), Some(to)) = (from.path(), to.path()) else {
            return;
        };
        let other = 1 - self.tabs[a].focus.min(1);
        let Some(op) = self.tabs[a].panes[other]
            .path()
            .map(std::path::Path::to_path_buf)
        else {
            return;
        };
        let target = if to.parent() == Some(from) {
            to.file_name().map(|n| op.join(n)).filter(|p| p.is_dir())
        } else if from.parent() == Some(to) {
            op.parent().map(std::path::Path::to_path_buf)
        } else {
            None
        };
        if let Some(t) = target {
            let loc = Location::Folder(t);
            let cloud = self.is_cloud_location(&loc);
            let out = self.out.clone();
            self.tabs[a].panes[other].navigate(loc, true, &out, &self.settings, cloud);
        }
    }
}
