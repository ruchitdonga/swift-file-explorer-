//! Preview pane (Alt+P) and the Properties window (Alt+Enter).
//! File contents and folder sizes are read on workers; online-only cloud
//! files are never opened.

use super::pane::Location;
use super::{App, Msg};
use crate::jobs::{Cancel, JobSlot};
use crate::model::{Kind, flags};
use egui::{RichText, Ui, vec2};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

const PREVIEW_PX: u32 = 768;
const TEXT_BYTES: usize = 64 * 1024;

pub enum PreviewData {
    Image(Vec<u8>, [usize; 2]),
    Text(String, bool),
    Folder(usize),
    Nothing,
}

enum Content {
    None,
    Loading,
    Image(egui::TextureHandle),
    Text(String, bool),
    Folder(usize),
    Info,
}

pub struct PreviewState {
    /// When the current content arrived (fade-in).
    loaded_at: std::time::Instant,
    key: Option<(PathBuf, i64)>,
    content: Content,
    job: JobSlot,
}

impl Default for PreviewState {
    fn default() -> Self {
        Self {
            loaded_at: std::time::Instant::now(),
            key: None,
            content: Content::None,
            job: JobSlot::default(),
        }
    }
}

/// Read what the preview pane shows (worker only).
pub fn load_preview(path: &Path, kind: Kind, is_dir: bool, cancel: &Cancel) -> PreviewData {
    if is_dir {
        let n = std::fs::read_dir(crate::fs::paths::long_path(path))
            .map(|rd| rd.take_while(|_| !cancel.is_cancelled()).count())
            .unwrap_or(0);
        return PreviewData::Folder(n);
    }
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy())
        .unwrap_or_default();
    let ext = crate::model::ext_of(&name);
    if ext.eq_ignore_ascii_case("pdf")
        && let Some((rgba, size)) = crate::convert::pdf::first_page(path, PREVIEW_PX * 2)
    {
        return PreviewData::Image(rgba, size);
    }
    if (kind == Kind::Image && crate::thumbs::can_thumb(ext)) || crate::thumbs::can_shell_thumb(ext)
    {
        if let Some((rgba, size)) = crate::thumbs::thumbnail(path, PREVIEW_PX) {
            return PreviewData::Image(rgba, size);
        }
        if kind == Kind::Image {
            return PreviewData::Nothing;
        }
    }
    if crate::model::is_text_ext(ext) {
        use std::io::Read;
        let Ok(f) = std::fs::File::open(crate::fs::paths::long_path(path)) else {
            return PreviewData::Nothing;
        };
        let mut buf = Vec::with_capacity(TEXT_BYTES);
        if f.take(TEXT_BYTES as u64 + 1).read_to_end(&mut buf).is_err() {
            return PreviewData::Nothing;
        }
        let more = buf.len() > TEXT_BYTES;
        buf.truncate(TEXT_BYTES);
        return match crate::util::decode_text(&buf) {
            Some(t) => PreviewData::Text(t, more),
            None => PreviewData::Nothing,
        };
    }
    PreviewData::Nothing
}

/// What the Properties window shows; filled in by a worker.
#[derive(Default)]
pub struct PropsInfo {
    pub created: Option<i64>,
    pub accessed: Option<i64>,
    pub modified: Option<i64>,
    pub readonly: bool,
    pub hidden: bool,
}

pub struct Props {
    pub paths: Vec<PathBuf>,
    pub info: Option<PropsInfo>,
    pub bytes: Arc<AtomicU64>,
    pub files: Arc<AtomicU64>,
    pub dirs: Arc<AtomicU64>,
    pub done: Arc<AtomicBool>,
    pub cancel: Cancel,
    pub generation: u64,
    pub cloud: bool,
}

impl Drop for Props {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}

fn secs(t: std::io::Result<std::time::SystemTime>) -> Option<i64> {
    let t = t.ok()?;
    Some(match t.duration_since(std::time::UNIX_EPOCH) {
        Ok(d) => d.as_secs() as i64,
        Err(e) => -(e.duration().as_secs() as i64),
    })
}

/// Stat the items and add up folder sizes (worker only). Doesn't follow
/// symlinks; never opens files.
pub fn measure(
    paths: &[PathBuf],
    bytes: &AtomicU64,
    files: &AtomicU64,
    dirs: &AtomicU64,
    cancel: &Cancel,
) -> PropsInfo {
    let mut info = PropsInfo::default();
    if let [one] = paths
        && let Ok(md) = one.symlink_metadata()
    {
        info.created = secs(md.created());
        info.accessed = secs(md.accessed());
        info.modified = secs(md.modified());
        info.readonly = md.permissions().readonly();
        let name = one
            .file_name()
            .map(|n| n.to_string_lossy())
            .unwrap_or_default();
        info.hidden = crate::fs::list::flags_from_meta(&name, &md, false) & flags::HIDDEN != 0;
    }
    let mut stack: Vec<PathBuf> = paths.to_vec();
    while let Some(p) = stack.pop() {
        if cancel.is_cancelled() {
            break;
        }
        let Ok(md) = p.symlink_metadata() else {
            continue;
        };
        if md.is_dir() {
            dirs.fetch_add(1, Ordering::Relaxed);
            if let Ok(rd) = std::fs::read_dir(crate::fs::paths::long_path(&p)) {
                stack.extend(rd.flatten().map(|e| e.path()));
            }
        } else {
            files.fetch_add(1, Ordering::Relaxed);
            bytes.fetch_add(md.len(), Ordering::Relaxed);
        }
    }
    info
}

impl App {
    pub(super) fn on_preview(&mut self, generation: u64, data: PreviewData) {
        if !self.preview.job.is_current(generation) {
            return;
        }
        self.preview.job.finish(generation);
        self.preview.loaded_at = std::time::Instant::now();
        self.preview.content = match data {
            PreviewData::Image(rgba, size) => {
                let img = egui::ColorImage::from_rgba_unmultiplied(size, &rgba);
                Content::Image(self.ctx.load_texture("preview", img, crate::thumbs::SMOOTH))
            }
            PreviewData::Text(t, more) => Content::Text(t, more),
            PreviewData::Folder(n) => Content::Folder(n),
            PreviewData::Nothing => Content::Info,
        };
    }

    pub(super) fn preview_ui(&mut self, ui: &mut Ui) {
        let p = self.pane();
        let item = p
            .focused_entry()
            .filter(|_| p.sel.len() <= 1)
            .or_else(|| (p.sel.len() == 1).then(|| p.sel.iter().next()).flatten())
            .and_then(|i| Some((p.list.entries.get(i as usize)?.clone(), p.list.path_of(i)?)));
        let n = p.sel.len();
        let Some((e, path)) = item else {
            self.preview.key = None;
            self.preview.job.stop();
            self.preview.content = Content::None;
            let pal = super::theme::pal(ui);
            let r = ui.available_rect_before_wrap();
            let c = r.center();
            super::icons::glyph(
                ui.painter(),
                egui::Rect::from_center_size(c - egui::vec2(0.0, 28.0), egui::vec2(40.0, 40.0)),
                super::icons::Glyph::Preview,
                pal.text3,
            );
            ui.painter().text(
                c + egui::vec2(0.0, 10.0),
                egui::Align2::CENTER_CENTER,
                if n > 1 {
                    format!("{n} items selected")
                } else {
                    "Select a file to preview".into()
                },
                super::theme::semibold(14.0),
                pal.text2,
            );
            if n <= 1 {
                ui.painter().text(
                    c + egui::vec2(0.0, 32.0),
                    egui::Align2::CENTER_CENTER,
                    "Images, text and folders show here",
                    egui::FontId::proportional(12.5),
                    pal.text3,
                );
            }
            return;
        };
        if matches!(self.pane().loc, Location::Archive { .. }) {
            // Inside an archive: details only (nothing is extracted to preview).
            if self.preview.key.as_ref() != Some(&(path.clone(), e.mtime)) {
                self.preview.job.stop();
                self.preview.content = Content::Info;
                self.preview.key = Some((path.clone(), e.mtime));
            }
        }
        let key = (path.clone(), e.mtime);
        if self.preview.key.as_ref() != Some(&key) {
            self.preview.key = Some(key);
            if e.flags & flags::CLOUD != 0 {
                // Online-only: show details, never download.
                self.preview.job.stop();
                self.preview.content = Content::Info;
            } else {
                let (generation, cancel) = self.preview.job.start();
                self.preview.content = Content::Loading;
                let out = self.out.clone();
                let (kind, dir) = (e.kind(), e.is_dir());
                let _ = std::thread::Builder::new()
                    .name("preview".into())
                    .spawn(move || {
                        let (o2, c2) = (out.clone(), cancel.clone());
                        let failed = move || {
                            if !c2.is_cancelled() {
                                let data = PreviewData::Nothing;
                                o2.send(Msg::Preview { generation, data });
                            }
                        };
                        let data =
                            crate::jobs::guard(|| load_preview(&path, kind, dir, &cancel), failed);
                        if !cancel.is_cancelled() {
                            out.send(Msg::Preview { generation, data });
                        }
                    });
            }
        }
        ui.add_space(4.0);
        ui.add(egui::Label::new(RichText::new(&*e.name).strong().size(15.0)).wrap());
        ui.weak(crate::model::type_name(&e.name, e.is_dir()));
        ui.add_space(6.0);
        match &self.preview.content {
            Content::Image(t) => {
                let s = t.resolution_vec2() / ui.ctx().pixels_per_point();
                let w = ui.available_width().min(s.x.max(1.0) * 1.5);
                // Room for the details and buttons below.
                let h = (ui.available_height() - 190.0).clamp(80.0, 360.0);
                let scale = (w / s.x).min(h / s.y.max(1.0));
                let a = super::fx::progress(
                    ui.ctx(),
                    self.preview.loaded_at.elapsed().as_secs_f32(),
                    0.0,
                    0.25,
                );
                ui.add(
                    egui::Image::new((t.id(), s * scale))
                        .corner_radius(8)
                        .tint(egui::Color32::from_white_alpha((a * 255.0) as u8)),
                );
            }
            Content::Text(t, more) => {
                egui::ScrollArea::vertical()
                    .max_height(ui.available_height() - 90.0)
                    .show(ui, |ui| {
                        ui.add(
                            egui::Label::new(RichText::new(t.as_str()).monospace().size(11.5))
                                .wrap(),
                        );
                        if *more {
                            ui.weak("…");
                        }
                    });
            }
            Content::Folder(n) => {
                ui.label(if *n == 1 {
                    "1 item".to_string()
                } else {
                    format!("{} items", crate::util::fmt_count(*n))
                });
            }
            Content::Loading => {
                ui.add(egui::Spinner::new());
            }
            Content::Info | Content::None => {
                let (r, _) =
                    ui.allocate_exact_size(vec2(ui.available_width(), 96.0), egui::Sense::hover());
                super::icons::entry(
                    ui.painter(),
                    super::icons::icon_rect(r, 80.0),
                    e.kind(),
                    e.ext(),
                );
            }
        }
        ui.add_space(8.0);
        let mut rows: Vec<(&str, String)> =
            vec![("Type", crate::model::type_name(&e.name, e.is_dir()))];
        if !e.is_dir() {
            rows.push(("Size", crate::util::fmt_size(e.size)));
        }
        rows.push(("Modified", crate::util::fmt_time_full(e.mtime)));
        if e.flags & flags::CLOUD != 0 {
            rows.push(("Status", "Online-only".into()));
        }
        inspector_rows(ui, &rows);
        // Quick actions for the item.
        ui.add_space(14.0);
        let pal = super::theme::pal(ui);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            let w = ((ui.available_width() - 8.0) / 2.0).max(60.0);
            let open = egui::Button::new(egui::RichText::new("Open").strong().color(pal.on_accent))
                .fill(pal.accent)
                .stroke(egui::Stroke::NONE)
                .corner_radius(super::theme::radius())
                .min_size(vec2(w, 34.0));
            if ui.add(open).clicked() {
                self.actions
                    .push(super::Action::Cmd(super::ops_ui::Cmd::Open));
            }
            let copy = egui::Button::new("Copy path")
                .fill(pal.field)
                .stroke(egui::Stroke::new(1.0, super::theme::card_edge(&pal)))
                .corner_radius(super::theme::radius())
                .min_size(vec2(w, 34.0));
            if ui.add(copy).clicked() {
                self.actions
                    .push(super::Action::Cmd(super::ops_ui::Cmd::CopyPath));
            }
        });
    }

    pub(super) fn show_properties(&mut self) {
        let p = self.pane();
        let mut paths = p.selected_paths();
        if paths.is_empty() {
            match &p.loc {
                Location::Folder(d) => paths.push(d.clone()),
                _ => return,
            }
        }
        let cloud = p.selected().iter().any(|i| {
            p.list
                .entries
                .get(*i as usize)
                .is_some_and(|e| e.flags & flags::CLOUD != 0)
        });
        let props = Props {
            paths: paths.clone(),
            info: None,
            bytes: Arc::default(),
            files: Arc::default(),
            dirs: Arc::default(),
            done: Arc::default(),
            cancel: Cancel::new(),
            generation: crate::jobs::next_gen(),
            cloud,
        };
        let (b, f, d, done, c, generation) = (
            props.bytes.clone(),
            props.files.clone(),
            props.dirs.clone(),
            props.done.clone(),
            props.cancel.clone(),
            props.generation,
        );
        self.props = Some(props);
        let out = self.out.clone();
        let _ = std::thread::Builder::new()
            .name("properties".into())
            .spawn(move || {
                let info = measure(&paths, &b, &f, &d, &c);
                done.store(true, Ordering::Relaxed);
                out.send(Msg::Props { generation, info });
            });
    }

    pub(super) fn on_props(&mut self, generation: u64, info: PropsInfo) {
        if let Some(p) = &mut self.props
            && p.generation == generation
        {
            p.info = Some(info);
        }
    }

    pub(super) fn properties_ui(&mut self, ctx: &egui::Context) {
        let Some(p) = &self.props else { return };
        let mut open = true;
        let mut native: Option<Option<&'static str>> = None;
        let title = match p.paths.as_slice() {
            [one] => format!(
                "{} Properties",
                one.file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| crate::fs::paths::display(one))
            ),
            many => format!("{} items", many.len()),
        };
        let done = p.done.load(Ordering::Relaxed);
        if !done {
            ctx.request_repaint_after(std::time::Duration::from_millis(100));
        }
        egui::Window::new(title)
            .id(egui::Id::unique("properties"))
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .default_width(360.0)
            .pivot(egui::Align2::CENTER_CENTER)
            .default_pos(ctx.content_rect().center())
            .show(ctx, |ui| {
                egui::Grid::new("props-grid")
                    .num_columns(2)
                    .spacing(vec2(12.0, 6.0))
                    .show(ui, |ui| {
                        if let [one] = p.paths.as_slice() {
                            let name = one
                                .file_name()
                                .map(|n| n.to_string_lossy())
                                .unwrap_or_default();
                            ui.weak("Type");
                            ui.label(crate::model::type_name(&name, one.is_dir()));
                            ui.end_row();
                        }
                        if let Some(parent) = p.paths.first().and_then(|x| x.parent()) {
                            ui.weak("Location");
                            ui.add(egui::Label::new(crate::fs::paths::display(parent)).wrap());
                            ui.end_row();
                        }
                        let bytes = p.bytes.load(Ordering::Relaxed);
                        ui.weak("Size");
                        ui.horizontal(|ui| {
                            let short = crate::util::fmt_size(bytes);
                            let exact = crate::util::count_of(bytes as usize, "byte");
                            ui.label(if short == exact {
                                exact
                            } else {
                                format!("{short} ({exact})")
                            });
                            if !done {
                                ui.add(egui::Spinner::new().size(12.0));
                            }
                        });
                        ui.end_row();
                        let (f, d) = (
                            p.files.load(Ordering::Relaxed),
                            p.dirs.load(Ordering::Relaxed),
                        );
                        let own_dirs = p.paths.iter().filter(|x| x.is_dir()).count() as u64;
                        if d > 0 {
                            ui.weak("Contains");
                            ui.label(format!(
                                "{} files, {} folders",
                                crate::util::fmt_count(f as usize),
                                crate::util::fmt_count(d.saturating_sub(own_dirs) as usize)
                            ));
                            ui.end_row();
                        }
                        if let Some(i) = &p.info {
                            for (label, t) in [
                                ("Created", i.created),
                                ("Modified", i.modified),
                                ("Accessed", i.accessed),
                            ] {
                                if let Some(t) = t {
                                    ui.weak(label);
                                    ui.label(crate::util::fmt_time_full(t));
                                    ui.end_row();
                                }
                            }
                            if p.paths.len() == 1 {
                                ui.weak("Attributes");
                                let mut a = Vec::new();
                                if i.readonly {
                                    a.push("Read-only");
                                }
                                if i.hidden {
                                    a.push("Hidden");
                                }
                                if p.cloud {
                                    a.push("Online-only");
                                }
                                ui.label(if a.is_empty() {
                                    "—".to_string()
                                } else {
                                    a.join(", ")
                                });
                                ui.end_row();
                            }
                        }
                    });
                if cfg!(windows) && p.paths.len() == 1 {
                    ui.add_space(6.0);
                    ui.horizontal(|ui| {
                        if ui.button("Windows properties…").clicked() {
                            native = Some(None);
                        }
                        if ui.button("Previous versions…").clicked() {
                            native = Some(Some("Previous Versions"));
                        }
                    });
                }
            });
        #[cfg(windows)]
        if let Some(page) = native
            && let Some(path) = self.props.as_ref().and_then(|p| p.paths.first().cloned())
            && !crate::platform::windows::shell::properties_dialog(self.hwnd, &path, page)
        {
            self.toast(super::ToastKind::Error, "Windows could not show the dialog");
        }
        #[cfg(not(windows))]
        let _ = native;
        if !open {
            self.props = None;
        }
    }
}

/// Inspector properties: quiet label on the left, value on the right,
/// a hairline between rows (no boxes).
fn inspector_rows(ui: &mut Ui, rows: &[(&str, String)]) {
    let pal = super::theme::pal(ui);
    let n = rows.len();
    for (i, (k, v)) in rows.iter().enumerate() {
        let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 30.0), egui::Sense::hover());
        let p = ui.painter();
        p.text(
            egui::pos2(r.left(), r.center().y),
            egui::Align2::LEFT_CENTER,
            *k,
            egui::FontId::proportional(12.5),
            pal.text3,
        );
        super::view::paint_text(
            p,
            egui::Rect::from_min_max(egui::pos2(r.left() + 84.0, r.top()), r.max),
            v,
            egui::FontId::proportional(12.5),
            pal.text,
            false,
        );
        if i + 1 < n {
            p.hline(
                r.left()..=r.right(),
                r.bottom() - 0.5,
                egui::Stroke::new(1.0, pal.divider),
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preview_reads_text_and_counts_folders() {
        let d = crate::fs::paths::test_dir("preview");
        std::fs::write(d.join("a.txt"), "hello").unwrap();
        std::fs::write(d.join("b.rs"), vec![b'x'; TEXT_BYTES + 10]).unwrap();
        std::fs::write(d.join("bin.txt"), [0u8, 1, 2]).unwrap();
        let c = Cancel::new();
        assert!(
            matches!(load_preview(&d.join("a.txt"), Kind::Document, false, &c), PreviewData::Text(t, false) if t == "hello")
        );
        assert!(
            matches!(load_preview(&d.join("b.rs"), Kind::Code, false, &c), PreviewData::Text(t, true) if t.len() == TEXT_BYTES)
        );
        assert!(matches!(
            load_preview(&d.join("bin.txt"), Kind::Document, false, &c),
            PreviewData::Nothing
        ));
        assert!(matches!(
            load_preview(&d, Kind::Folder, true, &c),
            PreviewData::Folder(3)
        ));
        let (b, f, n) = (AtomicU64::new(0), AtomicU64::new(0), AtomicU64::new(0));
        measure(std::slice::from_ref(&d), &b, &f, &n, &c);
        assert_eq!(f.load(Ordering::Relaxed), 3);
        assert_eq!(b.load(Ordering::Relaxed), 5 + TEXT_BYTES as u64 + 10 + 3);
        std::fs::remove_dir_all(&d).unwrap();
    }
}
