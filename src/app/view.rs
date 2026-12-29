//! The file list: virtualized Details view (rows painted directly, only the
//! visible ones are laid out), plus List and Grid views.

use super::Action;
use super::design::{self, Select};
use super::icons;
use super::pane::Pane;
use crate::model::{Entry, Row, SortKey, flags};
use crate::settings::{Column, ColumnSpec, ViewMode};
use crate::util;
use eframe::egui::{
    self, Align2, Color32, CornerRadius, FontId, Pos2, Rect, Sense, Stroke, StrokeKind, Ui, pos2,
    vec2,
};
use eframe::epaint::text::{LayoutJob, TextFormat, TextWrapping};

static ROW_H_BITS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0x41E0_0000); // 28.0

static DRAG_ANYWHERE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Drag unselected files from anywhere on their row. Off (the default) is
/// File Explorer's way, see `drags_item`. Settings.
pub fn set_drag_anywhere(on: bool) {
    DRAG_ANYWHERE.store(on, std::sync::atomic::Ordering::Relaxed);
}

/// Details row height (set from Settings › Density).
pub fn row_h() -> f32 {
    f32::from_bits(ROW_H_BITS.load(std::sync::atomic::Ordering::Relaxed))
}

pub fn set_row_height(h: f32) {
    ROW_H_BITS.store(h.to_bits(), std::sync::atomic::Ordering::Relaxed);
}
pub const HEADER_H: f32 = 26.0;

/// Per-pane scrolling / rubber band state.
pub struct ViewState {
    pub scroll_y: f32,
    pub view_h: f32,
    /// Selection box start in content coordinates, plus whether it flips
    /// the items it touches (Ctrl held).
    pub band: Option<(Pos2, bool)>,
    pub band_base: Vec<u32>,
    /// Content-space rect of the list body (for drop targets etc.).
    pub body: Rect,
}

impl Default for ViewState {
    fn default() -> Self {
        Self {
            scroll_y: 0.0,
            view_h: 0.0,
            band: None,
            band_base: Vec::new(),
            body: Rect::NOTHING,
        }
    }
}

/// Per-frame inputs from the app.
pub struct ViewCtx<'a> {
    pub columns: &'a mut Vec<ColumnSpec>,
    pub show_ext: bool,
    pub focused: bool,
    pub is_search: bool,
    /// Recycle Bin: "Original location" / "Date deleted" headers.
    pub recycle: bool,
    pub type_name: &'a dyn Fn(&Entry) -> String,
    /// Extra per-entry text for metadata columns (lazy).
    pub meta_text: &'a mut dyn FnMut(&Pane, u32, Column) -> Option<String>,
    /// Draw an icon (system icon / thumbnail); returns false to fall back.
    pub draw_icon: &'a mut dyn FnMut(&egui::Painter, Rect, &Pane, u32, bool) -> bool,
    /// The same for a file that isn't in the pane (the Columns view).
    pub draw_side: &'a mut dyn FnMut(&egui::Painter, Rect, &Entry, &std::path::Path) -> bool,
    pub renaming: Option<u32>,
    pub cut: &'a dyn Fn(&Pane, u32) -> bool,
    /// Folder size for the Size column.
    pub dir_size: &'a mut dyn FnMut(&Pane, u32) -> DirSize,
    /// Compare mode: a colour mark for the entry (only here, newer…).
    pub mark: &'a dyn Fn(&Pane, u32) -> Option<Color32>,
}

/// What the Size column shows for a folder.
pub enum DirSize {
    /// Not computed here (network / cloud / setting off).
    Blank,
    Pending,
    Bytes(u64),
}

pub fn display_name(e: &Entry, show_ext: bool) -> &str {
    if show_ext || e.is_dir() {
        &e.name
    } else {
        crate::model::stem_of(&e.name)
    }
}

/// Paint single-line text truncated with "…" to fit `rect`.
pub fn paint_text(
    p: &egui::Painter,
    rect: Rect,
    text: &str,
    font: FontId,
    color: Color32,
    right: bool,
) {
    if text.is_empty() || rect.width() < 4.0 {
        return;
    }
    let mut job = LayoutJob::single_section(text.to_owned(), TextFormat::simple(font, color));
    job.wrap = TextWrapping::truncate_at_width(rect.width());
    let g = p.layout_job(job);
    let y = rect.center().y - g.size().y / 2.0;
    let x = if right {
        rect.right() - g.size().x
    } else {
        rect.left()
    };
    p.galley(pos2(x, y), g, color);
}

fn sort_key_for(col: Column) -> Option<SortKey> {
    match col {
        Column::Name => Some(SortKey::Name),
        Column::Size => Some(SortKey::Size),
        Column::Modified => Some(SortKey::Modified),
        Column::Created => Some(SortKey::Created),
        Column::Type => Some(SortKey::Type),
        Column::Path => Some(SortKey::Path),
        _ => None,
    }
}

fn col_title(col: Column, recycle: bool) -> &'static str {
    match col {
        Column::Path if recycle => "Original location",
        Column::Modified if recycle => "Date deleted",
        c => c.title(),
    }
}

/// Effective columns for this pane (search results get a Folder column).
fn effective_columns(cx: &ViewCtx) -> Vec<ColumnSpec> {
    let mut cols = cx.columns.clone();
    if cx.is_search && !cols.iter().any(|c| c.col == Column::Path) {
        let pos = cols
            .iter()
            .position(|c| c.col == Column::Name)
            .map_or(1, |p| p + 1);
        cols.insert(
            pos,
            ColumnSpec {
                col: Column::Path,
                width: Column::Path.default_width(),
            },
        );
    }
    cols
}

/// Empty space kept to the right of the rows, as in File Explorer: a click
/// there clears the selection and a drag starts a selection box.
fn blank_strip(width: f32) -> f32 {
    (width * 0.05).clamp(24.0, 48.0)
}

/// Column x-ranges. The columns keep their own width and leave the rest of
/// the pane empty; Name, until it is resized, takes up to 560. In a narrow
/// pane the columns shrink instead of running off the edge.
fn layout_columns(cols: &[ColumnSpec], left: f32, width: f32) -> Vec<(Column, f32, f32)> {
    let width = width - blank_strip(width);
    let least = |c: Column| match c {
        Column::Size => 80.0,
        Column::Name => 110.0,
        Column::Modified | Column::Created | Column::DateTaken => 90.0,
        _ => 60.0,
    };
    // Too narrow for all of them: leave out the last ones (never Name, and
    // Size only once nothing else is left).
    let mut cols: Vec<ColumnSpec> = cols.to_vec();
    while cols.iter().map(|c| least(c.col)).sum::<f32>() > width - 4.0 {
        let Some(k) = cols
            .iter()
            .rposition(|c| !matches!(c.col, Column::Name | Column::Size))
            .or_else(|| {
                cols.iter()
                    .rposition(|c| c.col == Column::Size && cols.len() > 1)
            })
        else {
            break;
        };
        cols.remove(k);
    }
    let mut ws: Vec<f32> = cols
        .iter()
        .map(|c| c.width.max(c.col.min_width()))
        .collect();
    let room = width - 4.0;
    let name = cols.iter().position(|c| c.col == Column::Name);
    let total: f32 = ws.iter().sum();
    if total <= room {
        if let Some(n) = name
            && cols[n].width == Column::Name.default_width()
        {
            ws[n] = (ws[n] + room - total).min(560.0_f32.max(ws[n]));
        }
    } else {
        // Take the missing width from Name and Folder first, then from
        // the others in proportion to what they can spare.
        let mut over = total - room;
        for floor in [200.0, 150.0] {
            for (c, w) in cols.iter().zip(&mut ws) {
                if matches!(c.col, Column::Name | Column::Path) {
                    let cut = (*w - floor).clamp(0.0, over);
                    *w -= cut;
                    over -= cut;
                }
            }
        }
        let spare: f32 = cols
            .iter()
            .zip(&ws)
            .map(|(c, w)| (w - least(c.col)).max(0.0))
            .sum();
        let k = if spare > 0.0 {
            (over / spare).min(1.0)
        } else {
            0.0
        };
        for (c, w) in cols.iter().zip(&mut ws) {
            *w -= (*w - least(c.col)).max(0.0) * k;
        }
    }
    let mut x = left;
    cols.iter()
        .zip(ws)
        .map(|(c, w)| {
            let r = (c.col, x, x + w);
            x += w;
            r
        })
        .collect()
}

pub fn show(ui: &mut Ui, pane: &mut Pane, cx: &mut ViewCtx, actions: &mut Vec<Action>) {
    match pane.view {
        ViewMode::Details => details(ui, pane, cx, actions),
        ViewMode::List => list(ui, pane, cx, actions),
        ViewMode::Grid | ViewMode::Tiles => grid(ui, pane, cx, actions),
        ViewMode::Content => content(ui, pane, cx, actions),
        ViewMode::Photos => super::photos::show(ui, pane, cx, actions),
        ViewMode::Columns if super::columns::on(pane) => {
            super::columns::show(ui, pane, cx, actions)
        }
        // An archive or a search has no folders beside it.
        ViewMode::Columns => list(ui, pane, cx, actions),
    }
}

fn header(
    ui: &mut Ui,
    pane: &mut Pane,
    cx: &mut ViewCtx,
    actions: &mut Vec<Action>,
    cols: &[(Column, f32, f32)],
) {
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), HEADER_H), Sense::click());
    let p = ui.painter_at(rect);
    let vis = ui.visuals();
    let pal = super::theme::pal(ui);
    let line = Stroke::new(1.0, pal.divider);
    p.line_segment(
        [
            rect.left_bottom() + vec2(4.0, -0.5),
            rect.right_bottom() + vec2(-4.0, -0.5),
        ],
        line,
    );
    let header_hovered = resp.hovered() || ui.rect_contains_pointer(rect);
    p.line_segment(
        [
            rect.left_bottom() - vec2(0.0, 0.5),
            rect.right_bottom() - vec2(0.0, 0.5),
        ],
        Stroke::new(1.0, pal.divider),
    );
    let font = if design::now().caps {
        super::theme::semibold(11.0)
    } else {
        super::theme::semibold(12.0)
    };
    let text_col = pal.text3;
    for (i, &(col, x0, x1)) in cols.iter().enumerate() {
        let r = Rect::from_min_max(pos2(x0, rect.top()), pos2(x1, rect.bottom()));
        let id = ui.scope_id().with(("col", pane.id, i));
        let cresp = ui.interact(r.shrink2(vec2(3.0, 0.0)), id, Sense::click());
        if cresp.hovered() {
            p.rect_filled(r.shrink2(vec2(1.0, 4.0)), CornerRadius::same(4), pal.hover);
        }
        let _ = vis;
        let right = col == Column::Size;
        paint_text(
            &p,
            r.shrink2(vec2(8.0, 0.0)),
            &design::now().heading(col_title(col, cx.recycle)),
            font.clone(),
            text_col,
            right,
        );
        if let Some(k) = sort_key_for(col) {
            if pane.sort.uses(k) {
                let first = pane.sort.key == k;
                // A small chevron right beside the column's name.
                let tw = p
                    .layout_no_wrap(
                        design::now().heading(col_title(col, cx.recycle)),
                        font.clone(),
                        text_col,
                    )
                    .size()
                    .x;
                let x = if right {
                    r.right() - 8.0 - tw - 10.0
                } else {
                    r.left() + 8.0 + tw + 10.0
                };
                super::icons::glyph(
                    &p,
                    Rect::from_center_size(pos2(x, rect.center().y), vec2(10.0, 10.0)),
                    if if first {
                        pane.sort.ascending
                    } else {
                        pane.sort.then_ascending
                    } {
                        super::icons::Glyph::ChevronUp
                    } else {
                        super::icons::Glyph::ChevronDown
                    },
                    if first { pal.accent } else { pal.text3 },
                );
            }
            if cresp.clicked() {
                // Shift+click: the second sort.
                actions.push(if ui.input(|i| i.modifiers.shift) {
                    Action::SortThen(k)
                } else {
                    Action::SortBy(k)
                });
            }
        }
        if header_hovered {
            p.line_segment(
                [pos2(x1, rect.top() + 8.0), pos2(x1, rect.bottom() - 8.0)],
                line,
            );
        }
        // Resize handle.
        if col != Column::Path {
            let h = Rect::from_center_size(pos2(x1, rect.center().y), vec2(8.0, HEADER_H));
            let hresp = ui.interact(h, id.with("resize"), Sense::drag());
            if hresp.hovered() || hresp.dragged() {
                ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
            }
            if hresp.dragged()
                && let Some(spec) = cx.columns.iter_mut().find(|c| c.col == col)
            {
                // From the width on screen, which can differ from the saved one.
                spec.width = (x1 - x0 + hresp.drag_delta().x).clamp(40.0, 1200.0);
            }
        }
        cresp.context_menu(|ui| column_menu(ui, cx));
    }
    resp.context_menu(|ui| column_menu(ui, cx));
}

fn column_menu(ui: &mut Ui, cx: &mut ViewCtx) {
    ui.set_width(210.0);
    ui.spacing_mut().item_spacing.y = 1.0;
    super::ctl::heading(ui, "Columns");
    for col in Column::PICKABLE {
        let mut on = cx.columns.iter().any(|c| c.col == col);
        let enabled = col != Column::Name;
        if ui
            .add_enabled_ui(enabled, |ui| {
                super::ctl::menu_check(ui, &mut on, col.title())
            })
            .inner
            .changed()
        {
            if on {
                cx.columns.push(ColumnSpec {
                    col,
                    width: col.default_width(),
                });
            } else {
                cx.columns.retain(|c| c.col != col);
            }
        }
    }
    super::ctl::line(ui);
    if super::toolbar::menu_row(ui, None, "Reset columns", "", true) {
        *cx.columns = crate::settings::default_columns();
        ui.close();
    }
}

/// Handle a click on a row with Explorer's modifier semantics.
fn click_row(pane: &mut Pane, row: usize, mods: egui::Modifiers) {
    let Some(Row::Item(i)) = pane.rows.get(row).copied() else {
        return;
    };
    if mods.shift {
        let a = pane.anchor.unwrap_or(row);
        pane.select_range(a, row, mods.command);
        pane.cursor = Some(row);
    } else if mods.command {
        pane.sel.toggle(i);
        pane.cursor = Some(row);
        pane.anchor = Some(row);
    } else {
        pane.select_only_row(row);
    }
}

/// Clicks on empty space clear the selection, drags there start a box, and
/// files dropped there go to the open folder.
pub(super) fn background(ui: &Ui, pane: &mut Pane, body: Rect, actions: &mut Vec<Action>) {
    let bg = ui.interact(
        body,
        ui.scope_id().with(("bg", pane.id)),
        Sense::click_and_drag(),
    );
    if bg.clicked() && !ui.input(|i| i.modifiers.command || i.modifiers.shift) {
        pane.sel.clear();
    }
    if bg.secondary_clicked()
        && let Some(pos) = bg.interact_pointer_pos()
    {
        pane.sel.clear();
        actions.push(Action::ContextMenu {
            pane: pane.id,
            pos,
            on_item: false,
        });
    }
    if bg.drag_started() {
        let origin = ui
            .input(|i| i.pointer.press_origin())
            .unwrap_or(body.center());
        start_band(pane, origin, ui.input(|i| i.modifiers));
    }
    actions.push(Action::DropZone {
        pane: pane.id,
        rect: body,
        idx: None,
    });
}

/// Shared row interaction (click, double-click, context menu, drag start).
pub(super) fn row_interact(
    ui: &Ui,
    pane: &mut Pane,
    row: usize,
    resp: &egui::Response,
    drag_area: &[Rect],
    check: Rect,
    actions: &mut Vec<Action>,
) {
    let mods = ui.input(|i| i.modifiers);
    let Some(Row::Item(i)) = pane.rows.get(row).copied() else {
        return;
    };
    let on_check = resp
        .interact_pointer_pos()
        .is_some_and(|p| check.expand(3.0).contains(p));
    if resp.clicked() && on_check {
        // Item check box: add to / remove from the selection.
        pane.sel.toggle(i);
        pane.cursor = Some(row);
        pane.anchor = Some(row);
        return;
    }
    if resp.clicked() {
        click_row(pane, row, mods);
        if SINGLE_CLICK.load(std::sync::atomic::Ordering::Relaxed) && !mods.any() {
            actions.push(Action::OpenEntry {
                pane: pane.id,
                idx: i,
            });
        }
    }
    if resp.double_clicked() {
        pane.select_only_row(row);
        actions.push(Action::OpenEntry {
            pane: pane.id,
            idx: i,
        });
    }
    if resp.secondary_clicked() {
        if !pane.sel.contains(i) {
            pane.select_only_row(row);
        }
        pane.cursor = Some(row);
        if let Some(pos) = resp.interact_pointer_pos() {
            actions.push(Action::ContextMenu {
                pane: pane.id,
                pos,
                on_item: true,
            });
        }
    }
    if resp.middle_clicked() && pane.list.entries.get(i as usize).is_some_and(Entry::is_dir) {
        actions.push(Action::OpenInNewTab {
            pane: pane.id,
            idx: i,
        });
    }
    if resp.drag_started() {
        let origin = ui
            .input(|inp| inp.pointer.press_origin())
            .or(resp.interact_pointer_pos())
            .unwrap_or(resp.rect.center());
        let on_name = drag_area.iter().any(|r| r.contains(origin));
        let anywhere = DRAG_ANYWHERE.load(std::sync::atomic::Ordering::Relaxed);
        if drags_item(anywhere, on_name, pane.sel.contains(i)) {
            // Drag the item(s): select first if needed.
            if !pane.sel.contains(i) {
                pane.select_only_row(row);
            }
            actions.push(Action::StartDrag { pane: pane.id });
        } else {
            start_band(pane, origin, mods);
        }
    }
}

/// Does a drag that starts on an item move the item (true) or draw a
/// selection box (false)? Like File Explorer: the icon and name drag it, a
/// selected item drags from anywhere, blank space next to it draws a box.
fn drags_item(anywhere: bool, on_name: bool, selected: bool) -> bool {
    anywhere || on_name || selected
}

/// Start a selection box. Ctrl flips the items it touches, Shift adds them,
/// otherwise it replaces the selection.
fn start_band(pane: &mut Pane, origin: Pos2, mods: egui::Modifiers) {
    let additive = mods.command || mods.shift;
    let content = pos2(origin.x, origin.y - pane.vs.body.top() + pane.vs.scroll_y);
    pane.vs.band = Some((content, mods.command));
    pane.vs.band_base = if additive {
        pane.sel.iter().collect()
    } else {
        Vec::new()
    };
    if !additive {
        pane.sel.clear();
    }
}

/// Update an active rubber band. `rows_in` maps a content-space rect to
/// the rows it touches.
pub(super) fn update_band(
    ui: &Ui,
    pane: &mut Pane,
    rows_in: &dyn Fn(Rect) -> Vec<usize>,
) -> Option<Rect> {
    let (start, flip) = pane.vs.band?;
    let (down, pos) = ui.input(|i| (i.pointer.primary_down(), i.pointer.interact_pos()));
    let pos = pos?;
    let body = pane.vs.body;
    // Auto-scroll near the edges.
    if pos.y < body.top() + 10.0 {
        pane.vs.scroll_y = (pane.vs.scroll_y - 12.0).max(0.0);
        ui.ctx().request_repaint();
    } else if pos.y > body.bottom() - 10.0 {
        pane.vs.scroll_y += 12.0;
        ui.ctx().request_repaint();
    }
    let cur = pos2(pos.x, pos.y - body.top() + pane.vs.scroll_y);
    let content_rect = Rect::from_two_pos(start, cur);
    pane.sel.clear();
    for &i in &pane.vs.band_base {
        pane.sel.set(i, true);
    }
    let rows = rows_in(content_rect);
    for &r in &rows {
        if let Some(Row::Item(i)) = pane.rows.get(r) {
            pane.sel
                .set(*i, !(flip && pane.vs.band_base.binary_search(i).is_ok()));
        }
    }
    if let Some(&last) = rows.last() {
        pane.cursor = Some(last);
    }
    if !down {
        pane.vs.band = None;
        pane.vs.band_base.clear();
        return None;
    }
    let screen = Rect::from_two_pos(pos2(start.x, start.y + body.top() - pane.vs.scroll_y), pos);
    Some(screen)
}

pub(super) fn paint_band(ui: &Ui, r: Rect) {
    let c = ui.visuals().selection.bg_fill;
    ui.painter().rect(
        r,
        CornerRadius::same(1),
        c.gamma_multiply(0.25),
        Stroke::new(1.0, c),
        StrokeKind::Inside,
    );
}

/// Scroll so `row` is visible (row-based views).
fn scroll_into_view(pane: &mut Pane, row: usize, row_h: f32) -> Option<f32> {
    let y0 = row as f32 * row_h;
    let y1 = y0 + row_h;
    let view = pane.vs.view_h.max(row_h);
    if y0 < pane.vs.scroll_y {
        Some(y0)
    } else if y1 > pane.vs.scroll_y + view {
        Some(y1 - view)
    } else {
        None
    }
}

/// Colour strip for a file type (folders amber, images green…).
pub fn type_color(e: &Entry) -> Color32 {
    use crate::model::Kind;
    if e.is_dir() {
        return Color32::from_rgb(0xC9, 0xA2, 0x27);
    }
    match e.kind() {
        Kind::Image => Color32::from_rgb(0x2F, 0xA6, 0x7A),
        Kind::Video => Color32::from_rgb(0x8E, 0x62, 0xD9),
        Kind::Audio => Color32::from_rgb(0xD9, 0x6A, 0xB5),
        Kind::Archive => Color32::from_rgb(0xB0, 0x7A, 0x3A),
        Kind::Code => Color32::from_rgb(0x3C, 0xA9, 0xC9),
        Kind::Document => Color32::from_rgb(0x3C, 0x7D, 0xD9),
        Kind::Executable => Color32::from_rgb(0xD9, 0x53, 0x4F),
        _ => Color32::from_rgb(0x8D, 0x8E, 0x91),
    }
}

fn group_header(ui: &Ui, p: &egui::Painter, rect: Rect, pane: &Pane, g: u16, hovered: bool) {
    let Some(group) = pane.groups.get(g as usize) else {
        return;
    };
    let v = ui.visuals();
    if hovered {
        p.rect_filled(rect, CornerRadius::same(3), v.widgets.hovered.weak_bg_fill);
    }
    let c = v.strong_text_color();
    let ax = rect.left() + 12.0;
    let ay = rect.center().y;
    let tri = if group.collapsed {
        vec![
            pos2(ax - 3.0, ay - 5.0),
            pos2(ax + 3.0, ay),
            pos2(ax - 3.0, ay + 5.0),
        ]
    } else {
        vec![
            pos2(ax - 5.0, ay - 3.0),
            pos2(ax + 5.0, ay - 3.0),
            pos2(ax, ay + 3.0),
        ]
    };
    p.add(egui::Shape::convex_polygon(
        tri,
        v.weak_text_color(),
        Stroke::NONE,
    ));
    let label = format!("{} ({})", group.label, group.count);
    let g = p.layout_no_wrap(label, FontId::proportional(13.5), c);
    let tx = rect.left() + 24.0;
    let w = g.size().x;
    p.galley(pos2(tx, rect.center().y - g.size().y / 2.0), g, c);
    let lx = tx + w + 8.0;
    if lx < rect.right() - 8.0 {
        p.line_segment(
            [
                pos2(lx, rect.center().y),
                pos2(rect.right() - 8.0, rect.center().y),
            ],
            v.widgets.noninteractive.bg_stroke,
        );
    }
}

fn details(ui: &mut Ui, pane: &mut Pane, cx: &mut ViewCtx, actions: &mut Vec<Action>) {
    let cols_spec = effective_columns(cx);
    let full = ui.available_rect_before_wrap();
    let cols = layout_columns(&cols_spec, full.left(), full.width());
    header(ui, pane, cx, actions, &cols);
    row_body(ui, pane, cx, actions, &cols, row_h(), false, false);
}

fn list(ui: &mut Ui, pane: &mut Pane, cx: &mut ViewCtx, actions: &mut Vec<Action>) {
    let full = ui.available_rect_before_wrap();
    let w = (full.width() - blank_strip(full.width())).min(720.0);
    let cols = vec![(Column::Name, full.left(), full.left() + w)];
    row_body(
        ui,
        pane,
        cx,
        actions,
        &cols,
        (row_h() - 6.0).max(20.0),
        true,
        false,
    );
}

/// Explorer's Content layout: tall rows with a big icon, name over
/// "type · size", and the date on the right.
fn content(ui: &mut Ui, pane: &mut Pane, cx: &mut ViewCtx, actions: &mut Vec<Action>) {
    let full = ui.available_rect_before_wrap();
    let w = full.width() - blank_strip(full.width());
    let cols = vec![(Column::Name, full.left(), full.left() + w)];
    row_body(ui, pane, cx, actions, &cols, 54.0, true, true);
}

/// Body for Details/List/Content: one row per entry, virtualized with show_rows.
#[allow(clippy::too_many_arguments)]
pub(super) fn row_body(
    ui: &mut Ui,
    pane: &mut Pane,
    cx: &mut ViewCtx,
    actions: &mut Vec<Action>,
    cols: &[(Column, f32, f32)],
    row_h: f32,
    compact: bool,
    content: bool,
) {
    let body = ui.available_rect_before_wrap();
    pane.vs.body = body;
    background(ui, pane, body, actions);

    let mut sa = egui::ScrollArea::vertical()
        .id_salt(("rows", pane.id))
        .auto_shrink([false, false]);
    if let Some(r) = pane.scroll_to_row.take()
        && let Some(y) = scroll_into_view(pane, r, row_h)
    {
        pane.vs.scroll_y = y;
        sa = sa.vertical_scroll_offset(y);
    } else if pane.vs.band.is_some() {
        sa = sa.vertical_scroll_offset(pane.vs.scroll_y);
    }
    let focused = cx.focused;
    let ring = key_ring(ui, pane);
    let font = FontId::proportional(13.0);
    let weak = super::theme::pal(ui).text2;
    let strong = ui.visuals().text_color();
    // Extra empty rows at the end so there is always room to start an
    // area select below the last item.
    let n_rows = pane.rows.len();
    // Rows end where their columns end; group headings go all the way.
    let rows_right = cols.last().map_or(body.right(), |c| {
        c.2 + 4.0 + f32::from(design::now().radius.saturating_sub(4))
    });
    let out = sa.show_rows(ui, row_h, n_rows + 3, |ui, range| {
        let range = range.start.min(n_rows)..range.end.min(n_rows);
        ui.spacing_mut().item_spacing.y = 0.0;
        pane.visible = range.clone();
        let entries = std::sync::Arc::clone(&pane.list.entries);
        let first_row = range.start;
        let since = pane.shown_at.elapsed().as_secs_f32();
        for row in range {
            let w = match pane.rows[row] {
                Row::Header(_) => body.width(),
                Row::Item(_) => (rows_right - body.left()).min(body.width()),
            };
            let (rect, resp) = ui.allocate_exact_size(vec2(w, row_h), Sense::click_and_drag());
            let mut p = ui.painter_at(rect.intersect(body));
            // Entrance after opening a folder: fade + small rise, staggered.
            let (op, dy) = super::fx::row_entrance(ui.ctx(), since, row - first_row);
            if op < 1.0 {
                p.multiply_opacity(op);
            }
            let rect = rect.translate(vec2(0.0, dy));
            match pane.rows[row] {
                Row::Header(g) => {
                    group_header(ui, &p, rect, pane, g, resp.hovered());
                    if resp.clicked() {
                        pane.toggle_group(g);
                    }
                }
                Row::Item(i) => {
                    let selected = pane.sel.contains(i);
                    let pal = super::theme::pal(ui);
                    let d = design::now();
                    // Filled with the accent: the text needs its colour. Else
                    // it is a soft tint and text stays as it is.
                    let solid = selected && focused && d.select == Select::Solid;
                    let pill = rect.shrink2(d.row_pad);
                    let r6 = d.corner();
                    if d.stripes && row % 2 == 1 {
                        p.rect_filled(rect, 0, pal.text.gamma_multiply(0.025));
                    }
                    let hov = super::fx::fade(
                        ui.ctx(),
                        ui.scope_id().with(("rowhov", pane.id, i)),
                        resp.hovered(),
                        0.12,
                    );
                    // The selection fades in and out; dark mode adds a glow.
                    let sel_t = super::fx::fade(
                        ui.ctx(),
                        ui.scope_id().with(("rowsel", pane.id, i)),
                        selected,
                        0.14,
                    );
                    if sel_t > 0.0 {
                        design::selection(&p, pill, r6, d, &pal, sel_t, resp.hovered(), focused);
                    }
                    if !selected && hov > 0.0 {
                        p.rect_filled(pill, r6, pal.hover.gamma_multiply(hov));
                    }
                    if focused && pane.cursor == Some(row) && !selected && ring > 0.0 {
                        p.rect_stroke(
                            pill,
                            r6,
                            Stroke::new(1.0, pal.accent.gamma_multiply(0.8 * ring)),
                            StrokeKind::Inside,
                        );
                    }
                    let e = &entries[i as usize];
                    // An accent bar on the left (fades in).
                    if sel_t > 0.0 && d.select == Select::Bar {
                        let h = 14.0 * sel_t;
                        p.rect_filled(
                            Rect::from_center_size(
                                pos2(pill.left() + 3.5, rect.center().y),
                                vec2(3.0, h),
                            ),
                            CornerRadius::same(2),
                            pal.accent,
                        );
                    }
                    let (strong, weak) = if solid {
                        (
                            pal.on_accent,
                            super::theme::mix(pal.accent, pal.on_accent, 0.7),
                        )
                    } else {
                        (strong, weak)
                    };
                    let cut = (cx.cut)(pane, i);
                    let mut name_rect = Rect::NOTHING;
                    let mut check_rect = Rect::NOTHING;
                    for &(col, x0, x1) in cols {
                        let cell =
                            Rect::from_min_max(pos2(x0, rect.top()), pos2(x1, rect.bottom()));
                        match col {
                            Column::Name => {
                                let cb_x = if check_boxes() { 22.0 } else { 0.0 };
                                if cb_x > 0.0 {
                                    check_rect = Rect::from_center_size(
                                        pos2(cell.left() + 24.0, cell.center().y),
                                        vec2(14.0, 14.0),
                                    );
                                    if selected || resp.hovered() {
                                        paint_check(ui, &p, check_rect, selected, solid);
                                    }
                                }
                                let isz = if content { 36.0 } else { 16.0 };
                                let icon = Rect::from_min_size(
                                    pos2(cell.left() + 18.0 + cb_x, cell.center().y - isz / 2.0),
                                    vec2(isz, isz),
                                );
                                if !(cx.draw_icon)(&p, icon, pane, i, content) {
                                    icons::entry(&p, icon, e.kind(), e.ext());
                                }
                                if e.flags & flags::CLOUD != 0 {
                                    icons::cloud_badge(&p, icon);
                                } else if e.flags & flags::PINNED != 0 {
                                    icons::pin_badge(&p, icon);
                                }
                                if e.flags & flags::SYMLINK != 0 {
                                    icons::link_badge(&p, icon);
                                }
                                let mut text_r = Rect::from_min_max(
                                    pos2(icon.right() + 8.0, cell.top()),
                                    pos2(cell.right() - 6.0, cell.bottom()),
                                );
                                if let Some(mc) = (cx.mark)(pane, i) {
                                    let c = pos2(cell.right() - 12.0, cell.center().y);
                                    p.circle_filled(c, 4.5, mc);
                                    text_r.max.x -= 16.0;
                                }
                                text_r.max.x -= super::git_ui::mark(&p, text_r, pane, i, &pal);
                                if cx.renaming == Some(i) {
                                    actions.push(Action::RenameEditor { rect: text_r });
                                } else {
                                    let c = if e.is_hidden() || cut {
                                        strong.gamma_multiply(0.55)
                                    } else {
                                        strong
                                    };
                                    let name = display_name(e, cx.show_ext);
                                    if content {
                                        // Date on the right, then name over details.
                                        let date = crate::util::fmt_time(e.mtime);
                                        let dw = p
                                            .layout_no_wrap(date.clone(), font.clone(), weak)
                                            .size()
                                            .x;
                                        let right = Rect::from_min_max(
                                            pos2(text_r.right() - dw - 4.0, text_r.top()),
                                            text_r.max,
                                        );
                                        paint_text(&p, right, &date, font.clone(), weak, true);
                                        text_r.max.x = right.left() - 12.0;
                                        let mid = text_r.center().y;
                                        let top = Rect::from_min_max(
                                            text_r.min,
                                            pos2(text_r.right(), mid + 1.0),
                                        );
                                        let bot = Rect::from_min_max(
                                            pos2(text_r.left(), mid - 1.0),
                                            text_r.max,
                                        );
                                        paint_text(
                                            &p,
                                            top,
                                            name,
                                            super::theme::semibold(13.5),
                                            c,
                                            false,
                                        );
                                        let mut info = crate::model::type_name(&e.name, e.is_dir());
                                        if !e.is_dir() {
                                            info.push_str(&format!(
                                                "  ·  {}",
                                                crate::util::fmt_size(e.size)
                                            ));
                                        }
                                        paint_text(
                                            &p,
                                            bot,
                                            &info,
                                            FontId::proportional(12.0),
                                            weak,
                                            false,
                                        );
                                    } else if let Some(line) = pane.list.lines.get(&i) {
                                        let txt = format!("{name}   — {line}");
                                        paint_text(&p, text_r, &txt, font.clone(), c, false);
                                    } else {
                                        paint_text(&p, text_r, name, font.clone(), c, false);
                                    }
                                    let name_font = if content {
                                        super::theme::semibold(13.5)
                                    } else {
                                        font.clone()
                                    };
                                    let w = p
                                        .layout_no_wrap(name.to_owned(), name_font, c)
                                        .size()
                                        .x
                                        .min(text_r.width());
                                    // Full row height: no dead strip above or
                                    // below the name.
                                    name_rect = Rect::from_min_max(
                                        pos2(icon.left() - 4.0, rect.top()),
                                        pos2(text_r.left() + w + 6.0, rect.bottom()),
                                    );
                                }
                            }
                            _ if compact => {}
                            Column::Size => {
                                let size = if e.is_dir() {
                                    match (cx.dir_size)(pane, i) {
                                        DirSize::Bytes(b) => Some(b),
                                        DirSize::Pending => {
                                            let r = cell.shrink2(vec2(8.0, 0.0));
                                            paint_text(&p, r, "…", font.clone(), weak, true);
                                            None
                                        }
                                        DirSize::Blank => None,
                                    }
                                } else {
                                    Some(e.size)
                                };
                                if let Some(size) = size {
                                    let txt = crate::util::fmt_size(size);
                                    let r = cell.shrink2(vec2(8.0, 0.0));
                                    paint_text(&p, r, &txt, font.clone(), weak, true);
                                }
                            }
                            col => {
                                let txt = cell_text(pane, cx, e, i, col);
                                let r = cell.shrink2(vec2(8.0, 0.0));
                                paint_text(&p, r, &txt, font.clone(), weak, col == Column::Size);
                            }
                        }
                    }
                    row_interact(ui, pane, row, &resp, &[name_rect], check_rect, actions);
                    if e.is_dir() {
                        actions.push(Action::DropZone {
                            pane: pane.id,
                            rect,
                            idx: Some(i),
                        });
                    }
                }
            }
        }
    });
    pane.vs.scroll_y = out.state.clamped_offset().y;
    pane.vs.view_h = out.inner_rect.height();
    let n = pane.rows.len();
    if let Some(r) = update_band(ui, pane, &|cr: Rect| {
        if cr.left() > rows_right {
            return Vec::new(); // only the empty space beside the rows
        }
        let a = (cr.top() / row_h).floor().max(0.0) as usize;
        let b = (cr.bottom() / row_h).floor().max(0.0) as usize;
        (a..=b).filter(|&r| r < n).collect()
    }) {
        paint_band(ui, r);
    }
    if pane.rows.is_empty() {
        empty_message(ui, pane, body);
    }
}

pub(super) fn empty_message(ui: &Ui, pane: &Pane, body: Rect) {
    let msg = if pane.loading {
        if pane.is_slow() {
            "Still loading… the drive is slow to respond."
        } else {
            ""
        }
    } else if let Some(e) = &pane.error {
        e.as_str()
    } else if pane.trash.is_some() {
        "The Recycle Bin is empty."
    } else if pane.search.is_some() {
        "Nothing found."
    } else {
        "This folder is empty."
    };
    if !msg.is_empty() {
        ui.painter().text(
            pos2(body.center().x, body.top() + 60.0),
            Align2::CENTER_CENTER,
            msg,
            FontId::proportional(14.0),
            ui.visuals().weak_text_color(),
        );
    }
}

fn cell_text(pane: &Pane, cx: &mut ViewCtx, e: &Entry, i: u32, col: Column) -> String {
    match col {
        Column::Modified => util::fmt_time(e.mtime),
        Column::Size => {
            if e.is_dir() {
                String::new()
            } else {
                util::fmt_size(e.size)
            }
        }
        Column::Type => (cx.type_name)(e),
        Column::Path => {
            crate::fs::paths::display(std::path::Path::new(&*pane.list.dirs[e.dir as usize]))
        }
        c => (cx.meta_text)(pane, i, c).unwrap_or_default(),
    }
}

static ICON_PX: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0x42B8_0000); // 92.0

static CHECK_BOXES: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
static SINGLE_CLICK: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// View › Show › Item check boxes, and "single-click to open".
pub fn set_click_options(check_boxes: bool, single_click: bool) {
    CHECK_BOXES.store(check_boxes, std::sync::atomic::Ordering::Relaxed);
    SINGLE_CLICK.store(single_click, std::sync::atomic::Ordering::Relaxed);
}

pub(super) fn check_boxes() -> bool {
    CHECK_BOXES.load(std::sync::atomic::Ordering::Relaxed)
}

/// Draw an item check box (ticked = selected).
pub(super) fn paint_check(ui: &Ui, p: &egui::Painter, r: Rect, on: bool, solid: bool) {
    let pal = super::theme::pal(ui);
    let fill = if on {
        if solid { pal.on_accent } else { pal.accent }
    } else {
        pal.field
    };
    p.rect(
        r,
        CornerRadius::same(4),
        fill,
        if on {
            Stroke::NONE
        } else {
            Stroke::new(1.0, pal.text3.gamma_multiply(0.7))
        },
        StrokeKind::Inside,
    );
    if on {
        let c = if solid { pal.accent } else { pal.on_accent };
        let pts = vec![
            pos2(r.left() + r.width() * 0.22, r.center().y),
            pos2(r.left() + r.width() * 0.43, r.bottom() - r.height() * 0.25),
            pos2(r.right() - r.width() * 0.2, r.top() + r.height() * 0.25),
        ];
        p.add(egui::Shape::line(pts, Stroke::new(1.6, c)));
    }
}

/// Icon size of the icon layout (Settings / View › icon sizes).
pub fn set_icon_px(px: f32) {
    ICON_PX.store(px.to_bits(), std::sync::atomic::Ordering::Relaxed);
}

fn icon_px() -> f32 {
    f32::from_bits(ICON_PX.load(std::sync::atomic::Ordering::Relaxed))
}

/// Thumbnail resolution to ask for at the current icon size, in real
/// pixels (`ppp` = pixels per point: 1.5 at 150 % display scaling), in a
/// few steps so the cache is shared.
pub fn thumb_px(ppp: f32) -> u32 {
    let own = PICTURE_PX.load(std::sync::atomic::Ordering::Relaxed);
    let (side, most) = match own {
        0 => (icon_px(), 384),
        px => (px as f32, 768),
    };
    let need = side * ppp.max(1.0);
    [96, 128, 192, 256, 384, 512, 768]
        .into_iter()
        .find(|&b| b as f32 >= need * 0.95 || b == most)
        .unwrap_or(most)
}

/// Longest side of the picture drawn next, where it isn't an icon.
static PICTURE_PX: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

pub(super) fn set_picture_px(side: Option<f32>) {
    let px = side.map_or(0, |s| s.max(1.0) as u32);
    PICTURE_PX.store(px, std::sync::atomic::Ordering::Relaxed);
}

/// How high the lines of the Photos view are, from the icon size.
pub(super) fn photo_h() -> f32 {
    (icon_px() * 1.6).clamp(96.0, 320.0)
}

/// A Tiles cell: icon on the left; name, type and size on the right.
/// Returns the part that drags the item (icon and name).
#[allow(clippy::too_many_arguments)]
fn paint_tile(
    ui: &Ui,
    p: &egui::Painter,
    rect: Rect,
    e: &Entry,
    solid: bool,
    pane: &Pane,
    i: u32,
    cx: &mut ViewCtx,
    actions: &mut Vec<Action>,
) -> Rect {
    let pal = super::theme::pal(ui);
    let icon = Rect::from_min_size(
        pos2(rect.left() + 10.0, rect.center().y - 24.0),
        vec2(48.0, 48.0),
    );
    if !(cx.draw_icon)(p, icon, pane, i, true) {
        icons::entry(p, icons::icon_rect(icon, 40.0), e.kind(), e.ext());
    }
    let text = Rect::from_min_max(
        pos2(icon.right() + 10.0, rect.top() + 8.0),
        pos2(rect.right() - 8.0, rect.bottom() - 8.0),
    );
    if cx.renaming == Some(i) {
        actions.push(Action::RenameEditor {
            rect: Rect::from_min_size(text.min, vec2(text.width(), 22.0)),
        });
        return rect;
    }
    let (strong, weak) = if solid {
        (
            pal.on_accent,
            super::theme::mix(pal.accent, pal.on_accent, 0.7),
        )
    } else {
        (pal.text, pal.text3)
    };
    let strong = if e.is_hidden() || (cx.cut)(pane, i) {
        strong.gamma_multiply(0.55)
    } else {
        strong
    };
    let h = text.height() / 3.0;
    let line = |k: usize| {
        Rect::from_min_size(
            pos2(text.left(), text.top() + h * k as f32),
            vec2(text.width(), h),
        )
    };
    paint_text(
        p,
        line(0),
        display_name(e, cx.show_ext),
        super::theme::semibold(13.0),
        strong,
        false,
    );
    paint_text(
        p,
        line(1),
        &crate::model::type_name(&e.name, e.is_dir()),
        FontId::proportional(12.0),
        weak,
        false,
    );
    if !e.is_dir() {
        paint_text(
            p,
            line(2),
            &crate::util::fmt_size(e.size),
            FontId::proportional(12.0),
            weak,
            false,
        );
    }
    let name_w = p
        .layout_no_wrap(
            display_name(e, cx.show_ext).to_owned(),
            super::theme::semibold(13.0),
            strong,
        )
        .size()
        .x
        .min(text.width());
    Rect::from_min_max(
        icon.min - vec2(4.0, 4.0),
        pos2(text.left() + name_w + 6.0, icon.bottom() + 4.0),
    )
}

/// One cell of the icon layout: the icon plus up to two lines of name.
pub fn grid_cell() -> egui::Vec2 {
    let s = icon_px();
    egui::Vec2::new((s + 20.0).max(84.0), s + 52.0)
}

fn grid(ui: &mut Ui, pane: &mut Pane, cx: &mut ViewCtx, actions: &mut Vec<Action>) {
    let body = ui.available_rect_before_wrap();
    pane.vs.body = body;
    // Tiles: wide cells with the icon on the left and three lines of text.
    let tiles = pane.view == ViewMode::Tiles;
    let cell = if tiles {
        egui::Vec2::new(260.0, 66.0)
    } else {
        grid_cell()
    };
    background(ui, pane, body, actions);
    let cols = ((body.width() - 8.0) / cell.x).floor().max(1.0) as usize;
    pane.grid_cols = cols;
    // Lines: group headers take a full line; items wrap within groups.
    let mut lines: Vec<(usize, usize)> = Vec::new(); // (start row, end row)
    let mut r = 0;
    while r < pane.rows.len() {
        if let Row::Header(_) = pane.rows[r] {
            lines.push((r, r + 1));
            r += 1;
            continue;
        }
        let start = r;
        while r < pane.rows.len() && r - start < cols && matches!(pane.rows[r], Row::Item(_)) {
            r += 1;
        }
        lines.push((start, r));
    }
    let header_h = row_h() + 6.0;
    // Variable line heights; ScrollArea::show_viewport with manual layout.
    let mut tops = Vec::with_capacity(lines.len() + 1);
    let mut y = 0.0;
    for &(s, _) in &lines {
        tops.push(y);
        y += if matches!(pane.rows[s], Row::Header(_)) {
            header_h
        } else {
            cell.y
        };
    }
    tops.push(y);
    let total_h = y;
    let mut sa = egui::ScrollArea::vertical()
        .id_salt(("grid", pane.id))
        .auto_shrink([false, false]);
    if let Some(row) = pane.scroll_to_row.take()
        && let Some(li) = lines.iter().position(|&(s, e)| row >= s && row < e)
    {
        let (y0, y1) = (tops[li], tops[li + 1]);
        let view = pane.vs.view_h.max(1.0);
        if y0 < pane.vs.scroll_y {
            pane.vs.scroll_y = y0;
            sa = sa.vertical_scroll_offset(y0);
        } else if y1 > pane.vs.scroll_y + view {
            pane.vs.scroll_y = y1 - view;
            sa = sa.vertical_scroll_offset(y1 - view);
        }
    } else if pane.vs.band.is_some() {
        sa = sa.vertical_scroll_offset(pane.vs.scroll_y);
    }
    let focused = cx.focused;
    let ring = key_ring(ui, pane);
    let out = sa.show_viewport(ui, |ui, viewport| {
        ui.set_height(total_h);
        ui.set_width(body.width());
        let origin = ui.max_rect().min;
        let entries = std::sync::Arc::clone(&pane.list.entries);
        let first = tops
            .partition_point(|&t| t <= viewport.min.y)
            .saturating_sub(1);
        let mut vis_start = usize::MAX;
        let mut vis_end = 0;
        let first_grid_row = lines.get(first).map_or(0, |l| l.0);
        for li in first..lines.len() {
            if tops[li] > viewport.max.y {
                break;
            }
            let (s, e) = lines[li];
            vis_start = vis_start.min(s);
            vis_end = vis_end.max(e);
            let top = origin.y + tops[li];
            if let Row::Header(g) = pane.rows[s] {
                grid_header(ui, pane, g, pos2(origin.x, top + 4.0), body.width());
                continue;
            }
            for (k, row) in (s..e).enumerate() {
                let Row::Item(i) = pane.rows[row] else {
                    continue;
                };
                let rect = Rect::from_min_size(pos2(origin.x + 4.0 + k as f32 * cell.x, top), cell)
                    .shrink(3.0);
                let resp = ui.interact(
                    rect,
                    ui.scope_id().with(("cell", pane.id, i)),
                    Sense::click_and_drag(),
                );
                let mut p = ui.painter_at(rect.intersect(body));
                let (op, dy) = super::fx::row_entrance(
                    ui.ctx(),
                    pane.shown_at.elapsed().as_secs_f32(),
                    row.saturating_sub(first_grid_row),
                );
                if op < 1.0 {
                    p.multiply_opacity(op);
                }
                let rect = rect.translate(vec2(0.0, dy));
                let selected = pane.sel.contains(i);
                let pal = super::theme::pal(ui);
                let d = design::now();
                // Tiles are never filled: the picture stays the brightest.
                let tile = if d.select == Select::Solid {
                    &design::DESIGNS[0]
                } else {
                    d
                };
                let r8 = CornerRadius::same((d.radius * 2).min(16));
                let hov = super::fx::fade(
                    ui.ctx(),
                    ui.scope_id().with(("cellhov", pane.id, i)),
                    resp.hovered(),
                    0.14,
                );
                // Hovered cells lift a little, with a soft shadow.
                let lift = !d.flat() && d.select != Select::Glass;
                let rect = rect.translate(vec2(0.0, if lift { -2.5 * hov } else { 0.0 }));
                if hov > 0.0 && !selected && lift {
                    p.add(
                        egui::epaint::Shadow {
                            offset: [0, 6],
                            blur: 16,
                            spread: 0,
                            color: Color32::from_black_alpha(
                                ((if pal.dark { 90.0 } else { 34.0 }) * hov) as u8,
                            ),
                        }
                        .as_shape(rect.shrink(4.0), r8),
                    );
                    p.rect_filled(
                        rect,
                        r8,
                        super::theme::mix(pal.content, pal.field, 0.6).gamma_multiply(hov),
                    );
                }
                let sel_t = super::fx::fade(
                    ui.ctx(),
                    ui.scope_id().with(("cellsel", pane.id, i)),
                    selected,
                    0.14,
                );
                if sel_t > 0.0 {
                    design::selection(&p, rect, r8, tile, &pal, sel_t, resp.hovered(), focused);
                    // Grid: an accent ring around the selected tile.
                    if d.select != Select::Glass {
                        let w = if d.flat() { 1.0 } else { 2.0 };
                        p.rect_stroke(
                            rect,
                            r8,
                            Stroke::new(w, pal.accent.gamma_multiply(sel_t)),
                            StrokeKind::Inside,
                        );
                    }
                }
                if !selected && hov > 0.0 {
                    p.rect_filled(rect, r8, pal.hover.gamma_multiply(hov * 0.6));
                }
                if focused && pane.cursor == Some(row) && !selected && ring > 0.0 {
                    p.rect_stroke(
                        rect,
                        r8,
                        Stroke::new(1.0, pal.accent.gamma_multiply(0.8 * ring)),
                        StrokeKind::Inside,
                    );
                }
                let e = &entries[i as usize];
                // Soft tint selection: normal text colours.
                let solid = false;
                if tiles {
                    let hit = paint_tile(ui, &p, rect, e, solid, pane, i, cx, actions);
                    let mut check_rect = Rect::NOTHING;
                    if check_boxes() {
                        check_rect =
                            Rect::from_min_size(rect.min + vec2(4.0, 4.0), vec2(14.0, 14.0));
                        if selected || resp.hovered() {
                            paint_check(ui, &p, check_rect, selected, solid);
                        }
                    }
                    row_interact(ui, pane, row, &resp, &[hit], check_rect, actions);
                    if e.is_dir() {
                        actions.push(Action::DropZone {
                            pane: pane.id,
                            rect,
                            idx: Some(i),
                        });
                    }
                    continue;
                }
                let icon = Rect::from_min_size(
                    pos2(rect.center().x - icon_px() / 2.0, rect.top() + 6.0),
                    vec2(icon_px(), icon_px()),
                );
                if !(cx.draw_icon)(&p, icon, pane, i, true) {
                    icons::entry(
                        &p,
                        icons::icon_rect(icon, icon_px() * 0.78),
                        e.kind(),
                        e.ext(),
                    );
                }
                let badge = icons::icon_rect(icon, icon_px() * 0.78);
                if e.flags & flags::CLOUD != 0 {
                    icons::cloud_badge(&p, badge);
                } else if e.flags & flags::PINNED != 0 {
                    icons::pin_badge(&p, badge);
                }
                super::git_ui::badge(&p, badge, pane, i, &pal);
                let text_r = Rect::from_min_max(
                    pos2(rect.left() + 4.0, icon.bottom() + 2.0),
                    pos2(rect.right() - 4.0, rect.bottom() - 2.0),
                );
                // The icon and the name drag the item; the rest of the cell
                // starts a selection box.
                let mut hits = [icon, Rect::NOTHING];
                if cx.renaming == Some(i) {
                    actions.push(Action::RenameEditor { rect: text_r });
                } else {
                    let name = display_name(e, cx.show_ext);
                    let base = if solid { pal.on_accent } else { pal.text };
                    let c = if e.is_hidden() || (cx.cut)(pane, i) {
                        base.gamma_multiply(0.55)
                    } else {
                        base
                    };
                    let mut job = LayoutJob::single_section(
                        name.to_owned(),
                        TextFormat::simple(FontId::proportional(12.5), c),
                    );
                    job.wrap = TextWrapping {
                        max_width: text_r.width(),
                        max_rows: 2,
                        break_anywhere: false,
                        overflow_character: Some('…'),
                    };
                    job.halign = egui::Align::Center;
                    let g = p.layout_job(job);
                    let text_h = g.size().y;
                    hits[1] = Rect::from_center_size(
                        pos2(text_r.center().x, text_r.top() + text_h / 2.0),
                        g.size() + vec2(8.0, 6.0),
                    );
                    p.galley(pos2(text_r.center().x, text_r.top()), g, c);
                    // Selected: a short accent bar just under the name.
                    if selected && d.select == Select::Bar {
                        let y = (text_r.top() + text_h + 4.0).min(rect.bottom() - 2.5);
                        p.rect_filled(
                            Rect::from_center_size(
                                pos2(rect.center().x, y),
                                vec2(rect.width() * 0.22, 3.0),
                            ),
                            CornerRadius::same(2),
                            pal.accent,
                        );
                    }
                }
                let mut check_rect = Rect::NOTHING;
                if check_boxes() {
                    check_rect = Rect::from_min_size(rect.min + vec2(8.0, 8.0), vec2(16.0, 16.0));
                    if selected || resp.hovered() {
                        paint_check(ui, &p, check_rect, selected, solid);
                    }
                }
                row_interact(ui, pane, row, &resp, &hits, check_rect, actions);
                if e.is_dir() {
                    actions.push(Action::DropZone {
                        pane: pane.id,
                        rect,
                        idx: Some(i),
                    });
                }
            }
        }
        if vis_start <= vis_end {
            pane.visible = vis_start..vis_end;
        }
    });
    pane.vs.scroll_y = out.state.clamped_offset().y;
    pane.vs.view_h = out.inner_rect.height();
    let rows_len = pane.rows.len();
    let lines_ref = &lines;
    let tops_ref = &tops;
    if let Some(r) = update_band(ui, pane, &|cr: Rect| {
        let mut v = Vec::new();
        for (li, &(s, e)) in lines_ref.iter().enumerate() {
            let (y0, y1) = (tops_ref[li], tops_ref[li + 1]);
            if y1 < cr.top() || y0 > cr.bottom() {
                continue;
            }
            for (k, row) in (s..e).enumerate() {
                let x0 = body.left() + 4.0 + k as f32 * cell.x;
                if x0 + cell.x >= cr.left() && x0 <= cr.right() && row < rows_len {
                    v.push(row);
                }
            }
        }
        v
    }) {
        paint_band(ui, r);
    }
    if pane.rows.is_empty() {
        empty_message(ui, pane, body);
    }
}

/// A group's heading between lines of pictures; a click folds the group.
pub(super) fn grid_header(ui: &Ui, pane: &mut Pane, g: u16, at: Pos2, width: f32) {
    let rect = Rect::from_min_size(at, vec2(width, row_h()));
    let resp = ui.interact(rect, ui.scope_id().with(("gh", pane.id, g)), Sense::click());
    let p = ui.painter_at(rect);
    group_header(ui, &p, rect, pane, g, resp.hovered());
    if resp.clicked() {
        pane.toggle_group(g);
    }
}

/// Strength of the outline around the item the keyboard is on: shown only
/// while moving with the keys, then it fades. A click hides it at once.
pub(super) fn key_ring(ui: &Ui, pane: &mut Pane) -> f32 {
    const SHOW: f32 = 1.5;
    const FADE: f32 = 0.25;
    if ui.input(|i| i.pointer.any_pressed()) {
        pane.key_moved = None;
    }
    let Some(at) = pane.key_moved else { return 0.0 };
    let left = SHOW + FADE - at.elapsed().as_secs_f32();
    if left <= 0.0 {
        pane.key_moved = None;
        return 0.0;
    }
    let wait = (left - FADE).max(0.0);
    ui.ctx()
        .request_repaint_after(std::time::Duration::from_secs_f32(wait));
    (left / FADE).min(1.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn drag_or_select_like_explorer() {
        // (anywhere setting, on icon/name, already selected)
        assert!(drags_item(false, true, false), "name drags");
        assert!(
            drags_item(false, false, true),
            "selected drags from anywhere"
        );
        assert!(!drags_item(false, false, false), "blank space draws a box");
        assert!(drags_item(true, false, false), "whole-row setting");
    }

    #[test]
    fn details_leave_empty_space_beside_the_rows() {
        let cols = crate::settings::default_columns();
        for w in [200.0, 420.0, 800.0, 1800.0] {
            let end = layout_columns(&cols, 0.0, w).last().unwrap().2;
            assert!(end <= w - 24.0, "{w}: rows end at {end}");
        }
        let name = |c: &[ColumnSpec], w| {
            let l = layout_columns(c, 0.0, w);
            l.iter().find(|c| c.0 == Column::Name).map(|c| c.2 - c.1)
        };
        assert_eq!(name(&cols, 1800.0), Some(560.0), "wide, but not all of it");
        let mut mine = cols.clone();
        mine[0].width = 380.0;
        assert_eq!(name(&mine, 1800.0), Some(380.0), "a chosen width stays");
    }
}
