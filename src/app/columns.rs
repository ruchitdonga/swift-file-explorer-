//! The Columns view, like Finder's: the folders above on the left, the
//! open folder, and what is selected in it on the right (a folder's
//! contents, or a picture and facts about a file).
//!
//! The open folder's column is the ordinary list, so selecting, dragging,
//! renaming and the menus work in it as everywhere. The columns beside it
//! are for looking and moving around.

use super::pane::{Location, Pane};
use super::view::{self, ViewCtx};
use super::{Action, App, Msg, design, icons, theme};
use crate::model::{Entry, SortCtx, SortSpec, flags, sort_order};
use crate::settings::{Column, ViewMode};
use eframe::egui::{self, CornerRadius, FontId, Rect, Sense, Ui, pos2, vec2};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// Columns are at least this wide.
const MIN_W: f32 = 230.0;

#[derive(Default)]
struct List {
    /// `None` until read; empty also when it can't be.
    items: Option<Arc<Vec<Entry>>>,
    stale: bool,
    busy: bool,
    /// The row that leads on from here when it was last scrolled to, and
    /// how far down the list is.
    placed: Option<usize>,
    y: f32,
}

#[derive(Default)]
pub struct PaneColumns {
    lists: HashMap<PathBuf, List>,
    /// How the lists were sorted and filtered.
    how: Option<(SortSpec, bool, bool)>,
    /// How many folders above fit (from the last frame).
    above: usize,
    job: crate::jobs::JobSlot,
    generation: u64,
}

impl PaneColumns {
    /// These folders changed on the disk.
    pub fn changed(&mut self, dirs: &[PathBuf]) {
        for (d, l) in &mut self.lists {
            l.stale |= dirs.iter().any(|x| crate::fs::paths::same_path(x, d));
        }
    }

    pub fn dirs(&self) -> impl Iterator<Item = &PathBuf> {
        self.lists.keys()
    }

    /// The first item of a folder shown beside this one.
    pub fn first_in(&self, dir: &Path) -> Option<Box<str>> {
        let l = self.lists.get(dir)?.items.as_ref()?;
        l.first().map(|e| e.name.clone())
    }
}

/// Does this pane show columns? (Only real folders have them.)
pub fn on(p: &Pane) -> bool {
    p.view == ViewMode::Columns && matches!(p.loc, Location::Folder(_)) && p.search.is_none()
}

/// The one selected folder.
fn chosen(p: &Pane) -> Option<PathBuf> {
    let mut it = p.sel.iter();
    let i = it.next().filter(|_| it.next().is_none())?;
    p.list.entries.get(i as usize).filter(|e| e.is_dir())?;
    p.list.path_of(i)
}

impl App {
    /// Read the folders beside the open one.
    pub(super) fn columns_tick(&mut self) {
        let (hidden, system) = (self.settings.show_hidden, self.settings.show_system);
        for p in &mut self.tabs[self.active].panes {
            if !on(p) {
                if p.columns.how.is_some() {
                    p.columns = PaneColumns::default();
                }
                continue;
            }
            let Some(here) = p.path().map(Path::to_path_buf) else {
                continue;
            };
            // Sorting by a search score or the like has no meaning there.
            let how = Some((p.sort, hidden, system));
            let next = chosen(p);
            let cloud = p.cloud_volume;
            let c = &mut p.columns;
            if c.how != how {
                c.how = how;
                (c.generation, _) = c.job.start();
                for l in c.lists.values_mut() {
                    l.stale = true;
                    l.busy = false;
                }
            }
            // This one too: it is "above" as soon as a folder in it opens.
            let wanted: Vec<PathBuf> = here
                .ancestors()
                .take(c.above + 1)
                .map(Path::to_path_buf)
                .chain(next)
                .collect();
            c.lists.retain(|d, _| wanted.contains(d));
            for dir in wanted {
                let l = c.lists.entry(dir.clone()).or_default();
                if l.busy || (l.items.is_some() && !l.stale) {
                    continue;
                }
                l.busy = true;
                l.stale = false;
                let (pane, generation, sort) = (p.id, c.generation, p.sort);
                let out = self.out.clone();
                let _ = std::thread::Builder::new()
                    .name("column".into())
                    .spawn(move || {
                        let items = read(&dir, cloud, sort, hidden, system);
                        out.send(Msg::Column {
                            pane,
                            generation,
                            dir,
                            items: Arc::new(items),
                        });
                    });
            }
        }
    }

    pub(super) fn on_column(
        &mut self,
        pane: u64,
        generation: u64,
        dir: PathBuf,
        items: Arc<Vec<Entry>>,
    ) {
        if let Some(p) = self.pane_by_id(pane)
            && p.columns.generation == generation
            && let Some(l) = p.columns.lists.get_mut(&dir)
        {
            l.busy = false;
            l.items = Some(items);
        }
    }

    /// Right arrow: into the selected folder, on its first item.
    pub(super) fn column_in(&mut self) {
        let p = self.pane();
        let Some(dir) = chosen(p) else { return };
        let name = p.columns.first_in(&dir);
        self.actions.push(Action::Reveal { dir, name });
    }
}

fn read(dir: &Path, cloud: bool, sort: SortSpec, hidden: bool, system: bool) -> Vec<Entry> {
    let mut all = Vec::new();
    let never = crate::jobs::Cancel::new();
    let _ = crate::fs::list::list_dir(dir, cloud, &never, |b| {
        all.extend(
            b.into_iter()
                .filter(|e| (hidden || !e.is_hidden()) && (system || e.flags & flags::SYSTEM == 0)),
        );
        true
    });
    let name: Box<str> = dir.to_string_lossy().into();
    let order = sort_order(
        &all,
        sort,
        &SortCtx {
            dirs: &[name],
            scores: None,
        },
    );
    let mut all: Vec<Option<Entry>> = all.into_iter().map(Some).collect();
    order
        .into_iter()
        .filter_map(|i| all[i as usize].take())
        .collect()
}

pub fn show(ui: &mut Ui, pane: &mut Pane, cx: &mut ViewCtx, actions: &mut Vec<Action>) {
    let full = ui.available_rect_before_wrap();
    let fit = ((full.width() / MIN_W) as usize).clamp(1, 6);
    let w = (full.width() / fit as f32).min(340.0);
    let here = pane.path().map(Path::to_path_buf).unwrap_or_default();
    let above: Vec<PathBuf> = here
        .ancestors()
        .skip(1)
        .take(fit.saturating_sub(2))
        .map(Path::to_path_buf)
        .collect();
    pane.columns.above = above.len();
    let pal = theme::pal(ui);
    let at = |k: usize| {
        Rect::from_min_size(
            pos2(full.left() + k as f32 * w, full.top()),
            vec2(w, full.height()),
        )
    };
    let mut child = here.clone();
    for (k, dir) in above.iter().enumerate() {
        side(
            ui,
            pane,
            cx,
            actions,
            at(above.len() - 1 - k),
            dir,
            Some(&child),
        );
        child = dir.clone();
    }
    // The open folder.
    let r = at(above.len());
    let mut mid = ui.new_child(egui::UiBuilder::new().max_rect(r.shrink2(vec2(2.0, 0.0))));
    mid.set_clip_rect(r.intersect(ui.clip_rect()));
    let cols = [(Column::Name, r.left() + 2.0, r.right() - 10.0)];
    view::row_body(
        &mut mid,
        pane,
        cx,
        actions,
        &cols,
        view::row_h(),
        true,
        false,
    );
    // What is selected in it.
    let next = above.len() + 1;
    if next < fit {
        if let Some(dir) = chosen(pane) {
            side(ui, pane, cx, actions, at(next), &dir, None);
        } else if pane.sel.len() == 1 {
            let last = Rect::from_min_max(at(next).min, pos2(full.right(), full.bottom()));
            facts(ui, pane, cx, actions, last);
        }
    }
    for k in 1..=next.min(fit - 1) {
        let x = at(k).left();
        ui.painter()
            .vline(x, full.y_range(), egui::Stroke::new(1.0, pal.divider));
    }
}

/// A folder beside the open one. `leads` is the item in it that the next
/// column shows.
fn side(
    ui: &mut Ui,
    pane: &mut Pane,
    cx: &mut ViewCtx,
    actions: &mut Vec<Action>,
    r: Rect,
    dir: &Path,
    leads: Option<&Path>,
) {
    let pal = theme::pal(ui);
    let Some(list) = pane.columns.lists.get_mut(dir) else {
        return;
    };
    let Some(items) = list.items.clone() else {
        return;
    };
    if items.is_empty() {
        ui.painter().text(
            pos2(r.center().x, r.top() + 40.0),
            egui::Align2::CENTER_CENTER,
            "Nothing here",
            FontId::proportional(12.5),
            pal.text3,
        );
        return;
    }
    let lead = leads.and_then(|l| {
        let n = l.file_name()?.to_string_lossy().into_owned();
        items.iter().position(|e| *e.name == *n)
    });
    let h = view::row_h();
    let mut ui = ui.new_child(egui::UiBuilder::new().max_rect(r.shrink2(vec2(2.0, 0.0))));
    ui.set_clip_rect(r.intersect(ui.clip_rect()));
    let mut sa = egui::ScrollArea::vertical()
        .id_salt(("column", pane.id, dir))
        .auto_shrink([false, false]);
    if lead.is_some() && list.placed != lead {
        list.placed = lead;
        let y = lead.unwrap_or(0) as f32 * h;
        if y < list.y || y + h > list.y + r.height() {
            sa = sa.vertical_scroll_offset((y - (r.height() - h) / 2.0).max(0.0));
        }
    }
    let d = design::now();
    let corner = CornerRadius::same(theme::radius().min(8));
    ui.spacing_mut().item_spacing.y = 0.0;
    let out = sa.show_rows(&mut ui, h, items.len() + 1, |ui, range| {
        ui.spacing_mut().item_spacing.y = 0.0;
        for k in range {
            let Some(e) = items.get(k) else { continue };
            let (row, resp) =
                ui.allocate_exact_size(vec2(ui.available_width() - 8.0, h), Sense::click());
            let p = ui.painter_at(row.intersect(ui.clip_rect()));
            let at = row.shrink2(vec2(2.0, 1.0));
            if lead == Some(k) {
                design::selection(&p, at, corner, d, &pal, 1.0, resp.hovered(), false);
            } else if resp.hovered() {
                p.rect_filled(at, corner, pal.hover);
            }
            let icon =
                Rect::from_center_size(pos2(row.left() + 25.5, row.center().y), vec2(16.0, 16.0));
            let path = dir.join(&*e.name);
            if !(cx.draw_side)(&p, icon, e, &path) {
                icons::entry(&p, icon, e.kind(), e.ext());
            }
            let mut text = Rect::from_min_max(
                pos2(row.left() + 41.5, row.top()),
                pos2(row.right() - 8.0, row.bottom()),
            );
            if e.is_dir() {
                text.max.x -= 14.0;
                icons::glyph(
                    &p,
                    Rect::from_center_size(
                        pos2(row.right() - 12.0, row.center().y),
                        vec2(11.0, 11.0),
                    ),
                    icons::Glyph::ChevronRight,
                    pal.text3,
                );
            }
            let c =
                ui.visuals()
                    .text_color()
                    .gamma_multiply(if e.is_hidden() { 0.55 } else { 1.0 });
            let name = view::display_name(e, cx.show_ext);
            view::paint_text(&p, text, name, FontId::proportional(13.0), c, false);
            if resp.middle_clicked() && e.is_dir() {
                actions.push(Action::OpenOther(Location::Folder(path)));
            } else if resp.clicked() {
                // In the folders above, a folder opens: its contents take
                // the next column. Anything else is selected where it is.
                actions.push(if leads.is_some() && e.is_dir() {
                    Action::Navigate(Location::Folder(path))
                } else {
                    Action::Reveal {
                        dir: dir.to_path_buf(),
                        name: Some(e.name.clone()),
                    }
                });
            }
        }
    });
    if let Some(l) = pane.columns.lists.get_mut(dir) {
        l.y = out.state.clamped_offset().y;
    }
}

/// A picture of the selected file, and what there is to say about it.
fn facts(ui: &mut Ui, pane: &mut Pane, cx: &mut ViewCtx, actions: &mut Vec<Action>, r: Rect) {
    let pal = theme::pal(ui);
    let Some(i) = pane.sel.iter().next() else {
        return;
    };
    let entries = Arc::clone(&pane.list.entries);
    let Some(e) = entries.get(i as usize) else {
        return;
    };
    let p = ui.painter_at(r);
    let side = (r.width() - 40.0).min(r.height() * 0.45).clamp(60.0, 420.0);
    let pic = Rect::from_min_size(
        pos2(r.center().x - side / 2.0, r.top() + 20.0),
        vec2(side, side),
    );
    view::set_picture_px(Some(side));
    if !(cx.draw_icon)(&p, pic, pane, i, true) {
        icons::entry(
            &p,
            icons::icon_rect(pic, side.min(110.0)),
            e.kind(),
            e.ext(),
        );
    }
    view::set_picture_px(None);
    let mut y = pic.bottom() + 14.0;
    let mut line = |text: &str, font: FontId, c: egui::Color32| {
        let row = Rect::from_min_size(pos2(r.left() + 18.0, y), vec2(r.width() - 36.0, 22.0));
        view::paint_text(&p, row, text, font, c, false);
        y += 22.0;
    };
    line(&e.name, theme::semibold(14.0), pal.text);
    let small = FontId::proportional(12.5);
    line(&(cx.type_name)(e), small.clone(), pal.text2);
    if e.flags & flags::ERR == 0 {
        line(&crate::util::fmt_size(e.size), small.clone(), pal.text2);
        line(&crate::util::fmt_time(e.mtime), small.clone(), pal.text2);
    }
    if let Some(d) = (cx.meta_text)(pane, i, Column::Dimensions) {
        line(&d, small, pal.text2);
    }
    // The second click of a double-click lands here when the columns moved
    // on after the first.
    let resp = ui.interact(r, ui.scope_id().with(("facts", pane.id)), Sense::click());
    if resp.double_clicked() {
        actions.push(Action::OpenEntry {
            pane: pane.id,
            idx: i,
        });
    }
}
