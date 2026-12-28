//! The floating selection bar: when files are selected, a dark pill slides
//! up at the bottom of the file pane with the common actions (Copy, Cut,
//! Rename, Convert, Delete). Delete sends to the Recycle Bin, as always.

use super::App;
use super::design::{self, Tabs};
use super::icons::Glyph;
use super::ops_ui::Cmd;
use super::pane::Location;
use eframe::egui::{self, Color32, CornerRadius, Rect, RichText, Stroke, vec2};

const ID: &str = "swift-selbar";

impl App {
    /// Draw the bar over `pane` (the focused pane's rect).
    pub(super) fn selection_bar(&mut self, ctx: &egui::Context, pane: Rect) {
        let p = self.pane();
        let n = p.sel.len();
        let folder_like = matches!(
            p.loc,
            Location::Folder(_) | Location::Gallery | Location::Tagged(_)
        );
        let show = self.settings.selection_bar
            && self.opts.pick.is_none()
            && folder_like
            && n > 0
            && self.ops.rename.is_none()
            && self.ops.menu.is_none()
            && self.dial.open.is_none()
            && p.vs.band.is_none()
            // Never over a window or dialog.
            && !self.settings_ui.open
            && self.props.is_none()
            && !self.palette.open
            && !self.quicklook.open
            && self.ops.dialog.is_none();
        // Messages move up to make room for the bar.
        ctx.data_mut(|d| d.insert_temp(egui::Id::unique("selbar-shown"), show));
        // Keep the last count while it slides away.
        let count = if show {
            ctx.data_mut(|d| d.insert_temp(egui::Id::unique((ID, "n")), n));
            n
        } else {
            ctx.data(|d| d.get_temp::<usize>(egui::Id::unique((ID, "n"))))
                .unwrap_or(0)
        };
        let t = super::fx::fade(ctx, super::fx::id(ID), show, 0.22);
        if t <= 0.01 || count == 0 {
            return;
        }
        let pal = super::theme::pal_ctx(ctx);
        let dark = pal.dark;
        let d = design::now();
        // Swift's own and the round one are darker than the window in light
        // mode; the others are the same surface as their menus.
        let own = matches!(d.tabs, Tabs::Button | Tabs::Capsule);
        let mix = super::theme::mix;
        let (bg, fg, dim) = match (own, dark) {
            (true, true) => (
                mix(pal.chrome, pal.text, 0.13),
                mix(pal.text, Color32::WHITE, 0.3),
                mix(pal.chrome, pal.text, 0.7),
            ),
            (true, false) => (pal.text, pal.chrome, mix(pal.text, pal.chrome, 0.7)),
            _ => (d.float_fill(&pal), pal.text, pal.text2),
        };
        let line = if own {
            Stroke::NONE
        } else {
            d.float_line(&pal)
        };
        let round = match d.tabs {
            Tabs::Button => 14,
            Tabs::Capsule | Tabs::Glass => 20,
            _ => d.card,
        };
        let accent = super::themes::readable(pal.accent, &[bg], 4.5);
        let paths = self.pane().selected_paths();
        let convert = crate::convert::dial_items(&paths, false, &self.settings.dial_usage);
        let mut cmd: Option<Cmd> = None;
        let mut conv: Option<&'static str> = None;
        let pos = egui::pos2(pane.center().x, pane.bottom() - 16.0 + (1.0 - t) * 18.0);
        egui::Area::new(egui::Id::unique(ID))
            .order(egui::Order::Foreground)
            .pivot(egui::Align2::CENTER_BOTTOM)
            .fixed_pos(pos)
            .interactable(show)
            .show(ctx, |ui| {
                ui.multiply_opacity(t);
                egui::Frame::new()
                    .fill(bg)
                    .stroke(line)
                    .corner_radius(round)
                    .inner_margin(egui::Margin::symmetric(6, 5))
                    .shadow(d.float_shadow(dark, true))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 2.0;
                            let label = if count == 1 {
                                "1 selected".to_string()
                            } else {
                                format!("{count} selected")
                            };
                            ui.add_space(8.0);
                            ui.label(RichText::new(label).strong().color(accent));
                            ui.add_space(6.0);
                            let b = |ui: &mut egui::Ui, text: &str, enabled: bool| {
                                bar_button(ui, text, enabled, fg, dim, None)
                            };
                            if b(ui, "Copy", true).clicked() {
                                cmd = Some(Cmd::Copy);
                            }
                            if b(ui, "Cut", true).clicked() {
                                cmd = Some(Cmd::Cut);
                            }
                            if b(ui, "Rename", true).clicked() {
                                cmd = Some(Cmd::Rename);
                            }
                            if !convert.is_empty() {
                                let r = bar_button(
                                    ui,
                                    "Convert",
                                    true,
                                    fg,
                                    dim,
                                    Some(Glyph::ChevronDown),
                                );
                                egui::Popup::menu(&r)
                                    .close_behavior(egui::PopupCloseBehavior::CloseOnClick)
                                    .show(|ui| {
                                        ui.set_width(170.0);
                                        for it in &convert {
                                            let l = crate::convert::label_for(it);
                                            if super::toolbar::menu_row(ui, None, &l, "", true) {
                                                conv = Some(*it);
                                            }
                                        }
                                    });
                            }
                            if b(ui, "Delete", true)
                                .on_hover_text("Move to the Recycle Bin (Del)")
                                .clicked()
                            {
                                cmd = Some(Cmd::Trash);
                            }
                            let x = bar_button(ui, "", true, fg, dim, Some(Glyph::Close))
                                .on_hover_text("Clear the selection (Esc)");
                            if x.clicked() {
                                cmd = Some(Cmd::SelectNone);
                            }
                        });
                    });
            });
        if let Some(c) = cmd {
            self.run_cmd(ctx, c);
        }
        if let Some(item) = conv {
            *self
                .settings
                .dial_usage
                .entry(item.to_string())
                .or_default() += 1;
            self.settings_dirty = true;
            if let Some(job) = self.start_item(ctx, paths, item) {
                self.dial.cards.push(job);
            }
        }
    }
}

/// A flat button for the bar: light text, a soft highlight on hover.
fn bar_button(
    ui: &mut egui::Ui,
    text: &str,
    enabled: bool,
    fg: Color32,
    dim: Color32,
    glyph: Option<Glyph>,
) -> egui::Response {
    let font = egui::FontId::proportional(13.0);
    let tw = ui
        .painter()
        .layout_no_wrap(text.to_string(), font.clone(), fg)
        .size()
        .x;
    let gw = if glyph.is_some() { 14.0 } else { 0.0 };
    let w = tw + gw + if text.is_empty() { 16.0 } else { 22.0 };
    let sense = if enabled {
        egui::Sense::click()
    } else {
        egui::Sense::hover()
    };
    let (r, resp) = ui.allocate_exact_size(vec2(w, 30.0), sense);
    let hov = super::fx::fade(
        ui.ctx(),
        ui.scope_id().with(("selbar-hov", text)),
        enabled && resp.hovered(),
        0.12,
    );
    if hov > 0.0 {
        ui.painter().rect(
            r,
            CornerRadius::same(match design::now().tabs {
                Tabs::Capsule | Tabs::Glass => 15,
                Tabs::Button => 9,
                _ => super::theme::radius(),
            }),
            fg.gamma_multiply(0.12 * hov),
            Stroke::NONE,
            egui::StrokeKind::Inside,
        );
    }
    let c = if enabled { fg } else { dim.gamma_multiply(0.6) };
    let x0 = r.center().x - (tw + gw) / 2.0;
    ui.painter().text(
        egui::pos2(x0, r.center().y),
        egui::Align2::LEFT_CENTER,
        text,
        font,
        c,
    );
    if let Some(g) = glyph {
        let side = if text.is_empty() { 12.0 } else { 10.0 };
        super::icons::glyph(
            ui.painter(),
            Rect::from_center_size(
                egui::pos2(x0 + tw + gw / 2.0 + 1.0, r.center().y),
                vec2(side, side),
            ),
            g,
            c,
        );
    }
    resp
}
