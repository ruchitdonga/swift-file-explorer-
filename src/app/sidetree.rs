//! Expandable folders in the sidebar (like File Explorer's navigation pane)
//! and dropping files onto sidebar folders.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use eframe::egui::{self, CornerRadius, FontId, Rect, Sense, Stroke, Ui, pos2, vec2};

use super::App;
use super::pane::Location;

/// Most subfolders listed under one folder.
const MAX_KIDS: usize = 2000;
/// Hovering a closed folder this long while dragging opens it.
const DRAG_OPEN: Duration = Duration::from_millis(700);

type Kids = Arc<Mutex<HashMap<PathBuf, Vec<PathBuf>>>>;

#[derive(Default)]
pub struct SideTree {
    open: HashSet<PathBuf>,
    kids: Kids,
    loading: Arc<Mutex<HashSet<PathBuf>>>,
    /// Folder under the pointer during a drag, and since when.
    drag_hover: Option<(PathBuf, Instant)>,
    /// Folder rows that take drops this frame (visible part, folder).
    pub zones: Vec<(Rect, PathBuf)>,
}

impl SideTree {
    pub fn is_open(&self, p: &Path) -> bool {
        self.open.contains(p)
    }

    /// Subfolders, once read. `None` while reading or not asked for yet.
    fn kids(&self, p: &Path) -> Option<Vec<PathBuf>> {
        self.kids.lock().ok()?.get(p).cloned()
    }

    fn toggle(&mut self, ctx: &egui::Context, p: &Path, show_hidden: bool) {
        if !self.open.remove(p) {
            self.open.insert(p.to_path_buf());
            // Read again on every open so new folders show up.
            self.load(ctx, p, show_hidden);
        }
    }

    /// These folders changed on disk: read the open ones again.
    pub fn changed(&self, ctx: &egui::Context, dirs: &[PathBuf], show_hidden: bool) {
        for d in dirs.iter().filter(|d| self.open.contains(*d)) {
            self.load(ctx, d, show_hidden);
        }
    }

    /// Read every open folder again (hidden items were switched).
    pub fn reload(&self, ctx: &egui::Context, show_hidden: bool) {
        for d in &self.open {
            self.load(ctx, d, show_hidden);
        }
    }

    /// Reads the subfolders on a worker: a slow or network folder never
    /// blocks the window. Only names are read, so cloud files stay online.
    fn load(&self, ctx: &egui::Context, p: &Path, show_hidden: bool) {
        if let Ok(mut l) = self.loading.lock()
            && !l.insert(p.to_path_buf())
        {
            return;
        }
        let (kids, loading, ctx, dir) = (
            self.kids.clone(),
            self.loading.clone(),
            ctx.clone(),
            p.to_path_buf(),
        );
        let spawned = std::thread::Builder::new()
            .name("side-tree".into())
            .spawn(move || {
                let list = subfolders(&dir, show_hidden);
                if let Ok(mut k) = kids.lock() {
                    k.insert(dir.clone(), list);
                }
                if let Ok(mut l) = loading.lock() {
                    l.remove(&dir);
                }
                ctx.request_repaint();
            });
        if spawned.is_err()
            && let Ok(mut l) = self.loading.lock()
        {
            l.remove(p);
        }
    }

    /// Topmost drop zone under `pos`.
    pub fn zone_at(&self, pos: egui::Pos2) -> Option<&PathBuf> {
        self.zones
            .iter()
            .rev()
            .find(|(r, _)| r.contains(pos))
            .map(|(_, p)| p)
    }
}

/// Folders directly inside `dir`, sorted by name; hidden ones only when
/// hidden items are shown. Links are skipped (no loops). Never panics.
pub fn subfolders(dir: &Path, show_hidden: bool) -> Vec<PathBuf> {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut out: Vec<(String, PathBuf)> = Vec::new();
    for e in rd.flatten() {
        let Ok(ft) = e.file_type() else { continue };
        if !ft.is_dir() || ft.is_symlink() {
            continue;
        }
        let name = e.file_name().to_string_lossy().into_owned();
        if !show_hidden && hidden(&e, &name) {
            continue;
        }
        out.push((name, e.path()));
        if out.len() >= MAX_KIDS {
            break;
        }
    }
    out.sort_by(|a, b| crate::util::natural_cmp(&a.0, &b.0));
    out.into_iter().map(|(_, p)| p).collect()
}

#[cfg(windows)]
fn hidden(e: &std::fs::DirEntry, _name: &str) -> bool {
    use std::os::windows::fs::MetadataExt;
    // Hidden or system (junctions like "My Music" are both).
    e.metadata()
        .map(|m| m.file_attributes() & 0x6 != 0)
        .unwrap_or(false)
}

#[cfg(not(windows))]
fn hidden(_e: &std::fs::DirEntry, name: &str) -> bool {
    name.starts_with('.')
}

/// The expand arrow: `>` closed, `v` open.
pub fn paint_chevron(p: &egui::Painter, c: egui::Pos2, open: bool, col: egui::Color32) {
    let s = 3.2;
    let pts = if open {
        vec![
            pos2(c.x - s, c.y - s * 0.5),
            pos2(c.x, c.y + s * 0.5),
            pos2(c.x + s, c.y - s * 0.5),
        ]
    } else {
        vec![
            pos2(c.x - s * 0.5, c.y - s),
            pos2(c.x + s * 0.5, c.y),
            pos2(c.x - s * 0.5, c.y + s),
        ]
    };
    p.add(egui::Shape::line(pts, Stroke::new(1.4, col)));
}

impl App {
    /// Expand arrow at `c` for folder `path`; returns true when clicked.
    /// Hidden once the folder is known to have no subfolders.
    pub(super) fn side_chevron(&mut self, ui: &mut Ui, c: egui::Pos2, path: &Path) -> bool {
        let open = self.side_tree.is_open(path);
        if open && self.side_tree.kids(path).is_some_and(|k| k.is_empty()) {
            return false;
        }
        let r = Rect::from_center_size(c, vec2(16.0, 22.0));
        let resp = ui.interact(
            r,
            ui.scope_id()
                .with(("side-chev", path, c.x as i32, c.y as i32)),
            Sense::click(),
        );
        let pal = super::theme::pal(ui);
        let col = if resp.hovered() { pal.text } else { pal.text3 };
        paint_chevron(&ui.painter_at(r), c, open, col);
        if resp.clicked() {
            let show_hidden = self.settings.show_hidden;
            self.side_tree.toggle(ui.ctx(), path, show_hidden);
            return true;
        }
        false
    }

    /// Makes a sidebar row a drop target for `path`: highlights it while
    /// something is dragged over it, and opens it after a short hover.
    pub(super) fn side_drop_row(&mut self, ui: &Ui, rect: Rect, path: &Path) {
        let vis = rect.intersect(ui.clip_rect());
        if vis.height() <= 0.0 || vis.width() <= 0.0 {
            return;
        }
        self.side_tree.zones.push((vis, path.to_path_buf()));
        if self.ops.drag.is_none() && ui.ctx().input(|i| i.raw.hovered_files.is_empty()) {
            return;
        }
        let over = ui
            .ctx()
            .pointer_latest_pos()
            .is_some_and(|p| vis.contains(p));
        if !over {
            if self
                .side_tree
                .drag_hover
                .as_ref()
                .is_some_and(|(p, _)| p == path)
            {
                self.side_tree.drag_hover = None;
            }
            return;
        }
        let dragging_self = self
            .ops
            .drag
            .as_ref()
            .is_some_and(|d| d.paths.iter().any(|p| p == path));
        if dragging_self {
            return;
        }
        let pal = super::theme::pal(ui);
        ui.painter().with_clip_rect(ui.clip_rect()).rect(
            rect.shrink2(vec2(super::design::now().row_pad.x, 1.0)),
            CornerRadius::same(super::theme::radius()),
            pal.hover,
            Stroke::new(1.5, pal.accent),
            egui::StrokeKind::Inside,
        );
        // Spring-loaded folder: open it after a short hover.
        match &self.side_tree.drag_hover {
            Some((p, t)) if p == path => {
                if t.elapsed() >= DRAG_OPEN && !self.side_tree.is_open(path) {
                    let show_hidden = self.settings.show_hidden;
                    self.side_tree.toggle(ui.ctx(), path, show_hidden);
                }
            }
            _ => self.side_tree.drag_hover = Some((path.to_path_buf(), Instant::now())),
        }
        ui.ctx().request_repaint_after(Duration::from_millis(100));
    }

    /// Subfolders of an open `parent`, indented by `depth`, recursively.
    pub(super) fn side_children(
        &mut self,
        ui: &mut Ui,
        parent: &Path,
        depth: usize,
        cur: &Location,
        nav: &mut Option<Location>,
    ) {
        if !self.side_tree.is_open(parent) {
            return;
        }
        let Some(kids) = self.side_tree.kids(parent) else {
            // Still reading: a quiet placeholder row.
            let (rect, _) =
                ui.allocate_exact_size(vec2(ui.available_width(), 26.0), Sense::hover());
            let pal = super::theme::pal(ui);
            ui.painter_at(rect).text(
                pos2(rect.left() + indent(depth) + 22.0, rect.center().y),
                egui::Align2::LEFT_CENTER,
                "Loading…",
                FontId::proportional(12.0),
                pal.text3,
            );
            return;
        };
        let dual = self.tabs[self.active].panes.len() > 1;
        for k in kids {
            let sel = cur.path() == Some(k.as_path());
            let (rect, resp) = ui.allocate_exact_size(
                vec2(
                    ui.available_width(),
                    super::design::now().side_row.min(32.0) - 2.0,
                ),
                Sense::click(),
            );
            let p = ui.painter_at(rect);
            super::sidebar::row_bg(&p, ui, rect, sel, &resp);
            let x = rect.left() + indent(depth);
            let ir = Rect::from_min_size(pos2(x + 14.0, rect.center().y - 7.0), vec2(14.0, 14.0));
            let pal = super::theme::pal(ui);
            super::design::now().place_icon(&p, ir.expand(2.0), super::art::Place::Folder, &pal);
            let name = k
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| crate::fs::paths::display(&k).to_string());
            super::view::paint_text(
                &p,
                Rect::from_min_max(
                    pos2(ir.right() + 8.0, rect.top()),
                    pos2(rect.right() - 4.0, rect.bottom()),
                ),
                &name,
                if sel {
                    super::theme::semibold(13.0)
                } else {
                    FontId::proportional(13.0)
                },
                if sel { pal.text } else { pal.text2 },
                false,
            );
            let chev = self.side_chevron(ui, pos2(x + 4.0, rect.center().y), &k);
            self.side_drop_row(ui, rect, &k);
            if resp.clicked() && !chev {
                *nav = Some(Location::Folder(k.clone()));
            }
            resp.on_hover_text(crate::fs::paths::display(&k).to_string())
                .context_menu(|ui| {
                    super::sidebar::other_pane_item(ui, &mut self.actions, &k, dual);
                });
            self.side_children(ui, &k, depth + 1, cur, nav);
        }
    }
}

/// Left offset of a tree row at `depth` (0 = first level under a sidebar row).
fn indent(depth: usize) -> f32 {
    34.0 + 14.0 * depth.min(12) as f32
}

/// Phones' own pictures (with their wallpaper, like Explorer's "This PC"),
/// loaded once per device on a worker. Windows only; elsewhere none.
#[derive(Default)]
pub struct DeviceIcons {
    ready: Arc<Mutex<HashMap<PathBuf, Option<egui::ColorImage>>>>,
    tex: HashMap<PathBuf, Option<egui::TextureHandle>>,
}

impl DeviceIcons {
    /// The picture for a phone storage, if Windows has one. The first call
    /// starts loading it; `None` until it's ready (or if there is none).
    pub fn get(&mut self, ctx: &egui::Context, storage: &Path) -> Option<egui::TextureHandle> {
        let landed = self.ready.lock().ok().and_then(|mut r| r.remove(storage));
        if let Some(img) = landed {
            let t = img.map(|img| {
                ctx.load_texture(
                    format!("device-{}", storage.display()),
                    img,
                    egui::TextureOptions::LINEAR,
                )
            });
            self.tex.insert(storage.to_path_buf(), t);
        }
        if let Some(t) = self.tex.get(storage) {
            return t.clone();
        }
        // Not asked for yet: mark it (no picture until it lands) and load.
        self.tex.insert(storage.to_path_buf(), None);
        #[cfg(windows)]
        {
            let (ready, ctx, storage) = (self.ready.clone(), ctx.clone(), storage.to_path_buf());
            let _ = std::thread::Builder::new()
                .name("device-icon".into())
                .spawn(move || {
                    let img = crate::platform::windows::devices::device_image(&storage, 96)
                        .map(|(px, s)| egui::ColorImage::from_rgba_unmultiplied(s, &px));
                    if let Ok(mut r) = ready.lock() {
                        r.insert(storage, img);
                    }
                    ctx.request_repaint();
                });
        }
        None
    }
}
