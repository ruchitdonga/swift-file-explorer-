//! The small controls of menus, panels and dialogs: check marks, choices,
//! dropdowns, headings. They follow the design and the colour theme, and
//! show clearly on every surface, also when they are off.

use super::design::{self, Tabs};
use super::icons::{self, Glyph};
use super::{fx, theme};
use eframe::egui::{
    self, Color32, CursorIcon, FontId, Rect, Response, RichText, Sense, Shape, Stroke, StrokeKind,
    Ui, pos2, vec2,
};

const BOX: f32 = 18.0;
const ROW: f32 = 28.0;

/// The outline of something that is off: always visible on what's behind it.
fn edge(pal: &theme::Pal, hov: f32) -> Color32 {
    let base = design::now().float_fill(pal);
    theme::mix(base, pal.text, 0.42 + 0.2 * hov)
}

fn tick(p: &egui::Painter, r: Rect, color: Color32) {
    let at = |x: f32, y: f32| r.min + vec2(x * r.width(), y * r.height());
    let pts = vec![at(0.24, 0.53), at(0.43, 0.71), at(0.77, 0.32)];
    p.add(Shape::line(pts, Stroke::new(1.8, color)));
}

/// A check box or choice circle in `r`, `on` from 0 to 1.
fn mark(p: &egui::Painter, r: Rect, on: f32, hov: f32, circle: bool, pal: &theme::Pal) {
    let round = match design::now().tabs {
        _ if circle => r.width() / 2.0,
        Tabs::Line => 2.0,
        Tabs::Capsule => 6.0,
        _ => 5.0,
    };
    let line = Stroke::new(1.3, edge(pal, hov).gamma_multiply(1.0 - on));
    let fill = pal.text.gamma_multiply(0.05 + 0.05 * hov);
    p.rect(r, round, fill, line, StrokeKind::Inside);
    if on > 0.0 {
        let full = theme::mix(pal.accent, pal.text, 0.1 * hov);
        p.rect_filled(r, round, full.gamma_multiply(on));
        let c = pal.on_accent.gamma_multiply(on);
        if circle {
            p.circle_filled(r.center(), r.width() * 0.22, c);
        } else {
            tick(p, r, c);
        }
    }
}

fn marked(ui: &mut Ui, on: bool, text: &str, circle: bool) -> Response {
    let pal = theme::pal(ui);
    let gap = if text.is_empty() { 0.0 } else { 8.0 };
    let room = (ui.available_width() - BOX - gap).max(40.0);
    let font = FontId::proportional(14.0);
    let g = ui.painter().layout(text.into(), font, pal.text, room);
    let size = vec2(
        BOX + gap + if text.is_empty() { 0.0 } else { g.size().x },
        (g.size().y + 6.0).max(if text.is_empty() { 22.0 } else { ROW }),
    );
    let (r, resp) = ui.allocate_exact_size(size, Sense::click());
    let t = fx::fade(ui.ctx(), resp.id.with("on"), on, 0.12);
    let hov = fx::fade(ui.ctx(), resp.id.with("hov"), resp.hovered(), 0.12);
    let b = Rect::from_center_size(
        pos2(r.left() + BOX / 2.0, r.center().y),
        egui::Vec2::splat(BOX),
    );
    let p = ui.painter();
    mark(p, b, t, hov, circle, &pal);
    if resp.has_focus() {
        let line = Stroke::new(1.0, pal.accent);
        p.rect_stroke(b.expand(2.5), 6.0, line, StrokeKind::Outside);
    }
    let at = pos2(b.right() + gap, r.center().y - g.size().y / 2.0);
    p.galley(at, g, pal.text);
    resp.on_hover_cursor(CursorIcon::PointingHand)
}

/// A check box with its text (or alone, with an empty one).
pub fn check(ui: &mut Ui, on: &mut bool, text: impl AsRef<str>) -> Response {
    // The click of this frame shows at once.
    let text = text.as_ref();
    let mut resp = marked(ui, *on, text, false);
    if resp.clicked() {
        *on = !*on;
        resp.mark_changed();
    }
    let (v, enabled) = (*on, ui.is_enabled());
    resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::CheckBox, enabled, v, text));
    resp
}

/// A row of a menu: hovers like the others, `on` shows a mark on the left.
fn menu_marked(ui: &mut Ui, on: bool, text: &str, circle: bool, w: f32) -> Response {
    let pal = theme::pal(ui);
    let enabled = ui.is_enabled();
    let font = FontId::proportional(14.0);
    let g = ui.painter().layout_no_wrap(text.into(), font, pal.text);
    let (r, resp) = ui.allocate_exact_size(vec2(w.max(g.size().x + 46.0), ROW), Sense::click());
    let p = ui.painter();
    if enabled && (resp.hovered() || resp.has_focus()) {
        design::menu_pick(p, r, &pal, false);
    }
    let t = fx::fade(ui.ctx(), resp.id.with("on"), on, 0.12);
    let c = pos2(r.left() + 17.0, r.center().y);
    let accent = theme_accent(&pal).gamma_multiply(t);
    if circle {
        p.circle_filled(c, 3.5 * t, accent);
    } else if t > 0.0 {
        tick(
            p,
            Rect::from_center_size(c, egui::Vec2::splat(17.0)),
            accent,
        );
    }
    let at = pos2(r.left() + 34.0, r.center().y - g.size().y / 2.0);
    p.galley(at, g, pal.text);
    let role = if circle {
        egui::Role::RadioButton
    } else {
        egui::Role::CheckBox
    };
    resp.widget_info(|| egui::WidgetInfo::selected(role, enabled, on, text));
    resp
}

/// The accent, readable on a menu.
fn theme_accent(pal: &theme::Pal) -> Color32 {
    super::themes::readable(pal.accent, &[design::now().float_fill(pal)], 3.0)
}

/// Something in a menu that is on or off.
pub fn menu_check(ui: &mut Ui, on: &mut bool, text: &str) -> Response {
    let w = ui.available_width();
    let mut resp = menu_marked(ui, *on, text, false, w);
    if resp.clicked() {
        *on = !*on;
        resp.mark_changed();
    }
    resp
}

/// One of several choices in a menu.
pub fn menu_radio(ui: &mut Ui, on: bool, text: &str) -> Response {
    let w = ui.available_width();
    menu_marked(ui, on, text, true, w)
}

/// Choices in two columns, `left` of them in the first. Returns the one that
/// was clicked.
pub fn menu_radios(ui: &mut Ui, opts: &[(bool, &str, &str)], left: usize) -> Option<usize> {
    let mut hit = None;
    ui.columns(2, |cols| {
        for (i, (on, text, tip)) in opts.iter().enumerate() {
            let mut r = menu_radio(&mut cols[usize::from(i >= left)], *on, text);
            if !tip.is_empty() {
                r = r.on_hover_text(*tip);
            }
            if r.clicked() {
                hit = Some(i);
            }
        }
    });
    hit
}

/// A small heading in a menu, in line with its rows.
pub fn heading(ui: &mut Ui, text: &str) -> Response {
    title(ui, text, 8.0)
}

/// A small heading, `inset` from the left.
pub fn title(ui: &mut Ui, text: &str, inset: f32) -> Response {
    let (d, pal) = (design::now(), theme::pal(ui));
    let (font, space) = d.heading_font();
    ui.add_space(4.0);
    let r = ui.horizontal(|ui| {
        ui.add_space(inset);
        ui.label(
            RichText::new(d.heading(text))
                .font(font)
                .extra_letter_spacing(space)
                .color(pal.text2),
        )
    });
    r.inner
}

/// A thin line across, with some air.
pub fn line(ui: &mut Ui) {
    ui.add_space(3.0);
    super::settings_ui::rule(ui);
    ui.add_space(3.0);
}

/// A dropdown list. Its rows are `option`s.
pub fn combo(id: impl std::hash::Hash + std::fmt::Debug) -> egui::ComboBox<'static> {
    egui::ComboBox::from_id_salt(id).icon(|ui, r, _, open| {
        let pal = theme::pal(ui);
        let c = if open { pal.text } else { pal.text2 };
        let r = Rect::from_center_size(r.center(), egui::Vec2::splat(12.0));
        icons::glyph(ui.painter(), r, Glyph::ChevronDown, c);
    })
}

/// A row of a dropdown list. True when it was chosen.
pub fn option(ui: &mut Ui, on: bool, text: &str) -> bool {
    let pal = theme::pal(ui);
    let font = FontId::proportional(14.0);
    let g = ui
        .painter()
        .layout_no_wrap(text.into(), font, Color32::PLACEHOLDER);
    let w = ui.available_width().max(g.size().x + 24.0);
    let (r, resp) = ui.allocate_exact_size(vec2(w, ROW), Sense::click());
    let mut c = pal.text;
    if on || resp.hovered() || resp.has_focus() {
        c = design::menu_pick(ui.painter(), r, &pal, on);
    }
    let at = pos2(r.left() + 12.0, r.center().y - g.size().y / 2.0);
    ui.painter().galley(at, g, c);
    resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, on, text));
    resp.clicked()
}

/// `option` for a value. True when it changed.
pub fn option_value<T: PartialEq>(ui: &mut Ui, value: &mut T, this: T, text: &str) -> bool {
    let on = *value == this;
    let hit = option(ui, on, text) && !on;
    if hit {
        *value = this;
    }
    hit
}

/// A text field with room around the text.
pub fn field<'a>(text: &'a mut String, hint: &str, w: f32) -> egui::TextEdit<'a> {
    egui::TextEdit::singleline(text)
        .hint_text(hint.to_string())
        .margin(egui::Margin::symmetric(8, 6))
        .desired_width(w)
}

/// The button that does it, in the accent colour.
pub fn primary(ui: &mut Ui, text: &str, enabled: bool) -> Response {
    let pal = theme::pal(ui);
    let b = egui::Button::new(RichText::new(text).color(pal.on_accent))
        .fill(pal.accent)
        .min_size(vec2(84.0, 30.0));
    ui.add_enabled(enabled, b)
}

/// A long menu scrolls where the window is too low for it.
pub fn tall<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> R {
    let h = (ui.ctx().content_rect().height() - 40.0).max(120.0);
    egui::ScrollArea::vertical()
        .max_height(h)
        .min_scrolled_height(h)
        .auto_shrink([true, true])
        .show(ui, add)
        .inner
}

const PANEL_SEEN: &str = "panel-seen";

/// Was a [`panel`] open in the last frame?
pub fn panel_open(ctx: &egui::Context) -> bool {
    ctx.data(|d| d.get_temp::<u64>(egui::Id::unique(PANEL_SEEN)))
        .is_some_and(|seen| seen + 1 >= ctx.cumulative_pass_nr())
}

/// A panel with controls under a button, like the search filters. egui keeps
/// only one of its popups open, so a dropdown in a normal one would close the
/// panel it is in. This one remembers by itself that it's open.
pub fn panel(btn: &Response, add: impl FnOnce(&mut Ui)) -> bool {
    let ctx = btn.ctx.clone();
    let id = btn.id.with("panel-open");
    let was = ctx.data(|d| d.get_temp::<bool>(id)).unwrap_or(false);
    let mut open = was != btn.clicked();
    if open {
        // A click or Escape that ends a dropdown leaves the panel alone.
        let inner = was && egui::Popup::is_any_open(&ctx);
        egui::Popup::menu(btn)
            .open_bool(&mut open)
            .close_behavior(if inner {
                egui::PopupCloseBehavior::IgnoreClicks
            } else {
                egui::PopupCloseBehavior::CloseOnClickOutside
            })
            .show(|ui| theme::form_popup(ui, add));
        let escape = ctx.input(|i| i.key_pressed(egui::Key::Escape));
        if inner && escape {
            open = true;
        }
    }
    if open {
        let now = ctx.cumulative_pass_nr();
        ctx.data_mut(|d| d.insert_temp(egui::Id::unique(PANEL_SEEN), now));
    }
    if open != was {
        ctx.data_mut(|d| d.insert_temp(id, open));
        ctx.request_repaint();
    }
    open
}
