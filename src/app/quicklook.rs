//! Quick Look (Space): a large preview over the window. Arrow keys flip
//! through the folder, Enter opens, Space or Esc closes. Images at full
//! size, videos (see `video_ui`), text, PDF/Office previews from the Windows
//! shell, an audio player, and folder contents.

use super::pane::Location;
use super::{App, Msg, theme};
use crate::jobs::JobSlot;
use eframe::egui::{self, Color32, CornerRadius, Key, Modifiers, RichText, vec2};
use std::path::{Path, PathBuf};
use std::time::Instant;

const IMAGE_PX: u32 = 2048;
const TEXT_BYTES: usize = 256 * 1024;

pub enum QlData {
    Image(Vec<u8>, [usize; 2]),
    Text(String, bool),
    Folder(Vec<String>, usize),
    Info,
}

pub(super) enum Content {
    Loading,
    Video(Box<super::video_ui::Video>),
    Image(egui::TextureHandle),
    Text(String, bool),
    Folder(Vec<String>, usize),
    Audio,
    /// Hosted Windows preview handler (Office...), drawn in a child window.
    #[cfg_attr(not(windows), allow(dead_code))]
    Native,
    Info,
}

/// Types shown with the system's preview handler (Windows) when one is
/// installed. Images, text, PDF and audio keep Swift's own previews.
#[cfg(windows)]
fn native_preview(ext: &str) -> bool {
    matches!(
        ext.to_ascii_lowercase().as_str(),
        "doc"
            | "docx"
            | "docm"
            | "dot"
            | "dotx"
            | "rtf"
            | "odt"
            | "xls"
            | "xlsx"
            | "xlsm"
            | "xlsb"
            | "ods"
            | "ppt"
            | "pptx"
            | "pptm"
            | "pps"
            | "ppsx"
            | "odp"
            | "msg"
            | "eml"
            | "vsd"
            | "vsdx"
            | "pub"
            | "one"
    )
}

pub struct QuickLook {
    pub open: bool,
    key: Option<(PathBuf, i64)>,
    pub(super) content: Content,
    job: JobSlot,
    opened_at: Instant,
    loaded_at: Instant,
    /// Image viewer: zoom relative to "fit", pan offset, full screen.
    zoom: f32,
    pan: egui::Vec2,
    pub(super) full: bool,
    /// When the mouse last moved (hides the video bar in full screen).
    pub(super) moved: f64,
    #[cfg(windows)]
    native: Option<crate::platform::windows::preview_host::Host>,
    #[cfg(windows)]
    native_clsid: Option<windows::core::GUID>,
}

impl Default for QuickLook {
    fn default() -> Self {
        Self {
            open: false,
            key: None,
            content: Content::Loading,
            job: JobSlot::default(),
            opened_at: Instant::now(),
            loaded_at: Instant::now(),
            zoom: 1.0,
            pan: egui::Vec2::ZERO,
            full: false,
            moved: 0.0,
            #[cfg(windows)]
            native: None,
            #[cfg(windows)]
            native_clsid: None,
        }
    }
}

/// Load a preview (worker only). Never reads cloud placeholders (the
/// caller checks).
fn load(path: &Path, is_dir: bool) -> QlData {
    if is_dir {
        let mut names: Vec<String> = std::fs::read_dir(crate::fs::paths::long_path(path))
            .map(|rd| {
                rd.flatten()
                    .map(|e| e.file_name().to_string_lossy().into_owned())
                    .collect()
            })
            .unwrap_or_default();
        let n = names.len();
        names.sort_by(|a, b| crate::util::natural_cmp(a, b));
        names.truncate(200);
        return QlData::Folder(names, n);
    }
    let ext = path
        .extension()
        .map(|e| e.to_string_lossy().into_owned())
        .unwrap_or_default();
    if ext.eq_ignore_ascii_case("pdf")
        && let Some((rgba, size)) = crate::convert::pdf::first_page(path, IMAGE_PX)
    {
        return QlData::Image(rgba, size);
    }
    if crate::thumbs::can_thumb(&ext) || crate::thumbs::can_shell_thumb(&ext) {
        let px = if crate::thumbs::can_thumb(&ext) {
            IMAGE_PX
        } else {
            1024
        };
        if let Some((rgba, size)) = crate::thumbs::thumbnail(path, px) {
            return QlData::Image(rgba, size);
        }
    }
    if crate::model::is_text_ext(&ext) {
        use std::io::Read;
        if let Ok(f) = std::fs::File::open(crate::fs::paths::long_path(path)) {
            let mut buf = Vec::new();
            if f.take(TEXT_BYTES as u64 + 1).read_to_end(&mut buf).is_ok() {
                let more = buf.len() > TEXT_BYTES;
                buf.truncate(TEXT_BYTES);
                if let Some(t) = crate::util::decode_text(&buf) {
                    return QlData::Text(t, more);
                }
            }
        }
    }
    QlData::Info
}

impl App {
    pub(super) fn open_quicklook(&mut self) {
        if self.pane().focused_entry().is_none() && self.pane().selected().is_empty() {
            return;
        }
        self.quicklook.open = true;
        self.quicklook.key = None;
        self.quicklook.opened_at = Instant::now();
    }

    pub(super) fn close_quicklook(&mut self) {
        self.quicklook.open = false;
        self.quicklook.key = None;
        self.quicklook.job.stop();
        self.quicklook.content = Content::Loading;
        self.audio.stop();
        if self.quicklook.full {
            self.quicklook_full(false);
        }
        #[cfg(windows)]
        {
            self.quicklook.native = None;
        }
    }

    pub(super) fn quicklook_full(&mut self, on: bool) {
        self.quicklook.full = on;
        self.ctx
            .send_viewport_cmd(egui::ViewportCommand::Fullscreen(on));
    }

    /// Keys while Quick Look is open. Returns true when handled.
    pub(super) fn quicklook_key(&mut self, key: Key, m: Modifiers) -> bool {
        if !self.quicklook.open {
            return false;
        }
        if self.video_key(key, m) {
            return true;
        }
        let image = matches!(self.quicklook.content, Content::Image(_));
        match key {
            Key::Escape if self.quicklook.full => self.quicklook_full(false),
            Key::Escape | Key::Space => self.close_quicklook(),
            Key::F if !m.any() => self.quicklook_full(!self.quicklook.full),
            Key::Plus | Key::Equals if image => {
                self.quicklook.zoom = (self.quicklook.zoom * 1.25).min(40.0)
            }
            Key::Minus if image => self.quicklook.zoom = (self.quicklook.zoom / 1.25).max(0.1),
            Key::Num0 if image => {
                self.quicklook.zoom = 1.0;
                self.quicklook.pan = egui::Vec2::ZERO;
            }
            Key::R if image && !m.any() => {
                let ctx = self.ctx.clone();
                self.run_cmd(&ctx, super::ops_ui::Cmd::RotateRight);
            }
            Key::Delete if !m.any() => {
                // Recycle Bin, as always; Quick Look moves on to the next item.
                let ctx = self.ctx.clone();
                self.run_cmd(&ctx, super::ops_ui::Cmd::Trash);
            }
            Key::ArrowLeft | Key::ArrowUp => {
                super::keys::move_cursor(self.pane_mut(), -1, Modifiers::NONE)
            }
            Key::ArrowRight | Key::ArrowDown => {
                super::keys::move_cursor(self.pane_mut(), 1, Modifiers::NONE)
            }
            Key::Enter => {
                self.close_quicklook();
                self.open_selection();
            }
            Key::P if !m.any() => self.audio.toggle(),
            _ => {}
        }
        true
    }

    pub(super) fn on_quicklook(&mut self, generation: u64, data: QlData) {
        if !self.quicklook.job.is_current(generation) {
            return;
        }
        self.quicklook.job.finish(generation);
        self.quicklook.loaded_at = Instant::now();
        self.quicklook.content = match data {
            QlData::Image(rgba, size) => {
                let img = egui::ColorImage::from_rgba_unmultiplied(size, &rgba);
                Content::Image(
                    self.ctx
                        .load_texture("quicklook", img, crate::thumbs::SMOOTH),
                )
            }
            QlData::Text(t, more) => Content::Text(t, more),
            QlData::Folder(n, c) => Content::Folder(n, c),
            QlData::Info => Content::Info,
        };
    }

    pub(super) fn quicklook_ui(&mut self, ctx: &egui::Context) {
        if !self.quicklook.open {
            return;
        }
        let p = self.pane();
        let idx = p.focused_entry().or_else(|| p.selected().first().copied());
        let Some(idx) = idx else {
            self.close_quicklook();
            return;
        };
        let Some(e) = p.list.entries.get(idx as usize).cloned() else {
            self.close_quicklook();
            return;
        };
        let in_archive = matches!(p.loc, Location::Archive { .. });
        let position = p
            .rows
            .iter()
            .filter(|r| matches!(r, crate::model::Row::Item(_)))
            .position(|r| matches!(r, crate::model::Row::Item(i) if *i == idx));
        let count = p
            .rows
            .iter()
            .filter(|r| matches!(r, crate::model::Row::Item(_)))
            .count();
        let Some(path) = p.list.path_of(idx) else {
            return;
        };
        let key = (path.clone(), e.mtime);
        if self.quicklook.key.as_ref() != Some(&key) {
            self.quicklook.key = Some(key);
            self.audio.stop();
            self.quicklook.zoom = 1.0;
            self.quicklook.pan = egui::Vec2::ZERO;
            #[cfg(windows)]
            {
                self.quicklook.native = None;
                self.quicklook.native_clsid = None;
            }
            let cloud = e.flags & crate::model::flags::CLOUD != 0;
            #[cfg(windows)]
            let native = (!cloud && !in_archive && !e.is_dir() && native_preview(e.ext()))
                .then(|| crate::platform::windows::preview_host::handler_for(e.ext()))
                .flatten();
            #[cfg(not(windows))]
            let native: Option<()> = None;
            if let Some(_clsid) = native {
                self.quicklook.job.stop();
                #[cfg(windows)]
                {
                    self.quicklook.native_clsid = Some(_clsid);
                }
                self.quicklook.content = Content::Native;
            } else if cloud || in_archive {
                self.quicklook.job.stop();
                self.quicklook.content = Content::Info;
            } else if !e.is_dir() && crate::audio::can_play(e.ext()) {
                self.quicklook.job.stop();
                self.quicklook.content = Content::Audio;
                self.audio.play(path.clone());
            } else if !e.is_dir() && super::photos::is_video(e.ext()) {
                self.quicklook.job.stop();
                self.quicklook.moved = ctx.input(|i| i.time);
                self.quicklook.content = self.open_video(&path);
            } else {
                let (generation, cancel) = self.quicklook.job.start();
                self.quicklook.content = Content::Loading;
                let out = self.out.clone();
                let (p2, dir) = (path.clone(), e.is_dir());
                let _ = std::thread::Builder::new()
                    .name("quicklook".into())
                    .spawn(move || {
                        crate::platform::com_init();
                        let (o2, c2) = (out.clone(), cancel.clone());
                        let failed = move || {
                            if !c2.is_cancelled() {
                                let data = QlData::Info;
                                o2.send(Msg::QuickLook { generation, data });
                            }
                        };
                        let data = crate::jobs::guard(|| load(&p2, dir), failed);
                        if !cancel.is_cancelled() {
                            out.send(Msg::QuickLook { generation, data });
                        }
                    });
            }
        }

        let pal = theme::pal_ctx(ctx);
        let screen = ctx.content_rect();
        let appear = super::fx::progress(
            ctx,
            self.quicklook.opened_at.elapsed().as_secs_f32(),
            0.0,
            0.18,
        );
        let mut close = false;
        let mut open = false;
        let mut native_rect: Option<egui::Rect> = None;
        let bare = self.video_bare(ctx);
        let video = matches!(self.quicklook.content, Content::Video(_));
        let d = super::design::now();
        let (mut zoom, mut pan, full) =
            (self.quicklook.zoom, self.quicklook.pan, self.quicklook.full);
        egui::Area::new(egui::Id::unique("quicklook"))
            .order(egui::Order::Foreground)
            .fixed_pos(screen.min)
            .show(ctx, |ui| {
                // Dimmed backdrop; a click on it closes.
                let bg = ui.allocate_rect(screen, egui::Sense::click());
                ui.painter().rect_filled(
                    screen,
                    CornerRadius::ZERO,
                    Color32::from_black_alpha((150.0 * appear) as u8),
                );
                if bg.clicked() {
                    close = true;
                }
                let (w, h) = if full {
                    (screen.width(), screen.height())
                } else {
                    (
                        (screen.width() * 0.8).min(1200.0),
                        (screen.height() * 0.84).min(900.0),
                    )
                };
                let scale = 0.96 + 0.04 * appear;
                let panel = egui::Rect::from_center_size(screen.center(), vec2(w, h) * scale);
                ui.painter().rect(
                    panel,
                    CornerRadius::same(if full { 0 } else { d.float_corner() }),
                    d.float_fill(&pal).gamma_multiply(appear.max(0.01)),
                    d.float_line(&pal),
                    egui::StrokeKind::Inside,
                );
                if bare {
                    // A film in full screen, nothing else.
                    ui.painter().rect_filled(panel, 0.0, Color32::BLACK);
                    self.video_body(ui, panel, true);
                    return;
                }
                let mut child = ui.new_child(egui::UiBuilder::new().max_rect(panel.shrink(16.0)));
                child.multiply_opacity(appear);
                let ui = &mut child;
                // Header: name, details, position, close.
                ui.horizontal(|ui| {
                    let name = egui::Label::new(
                        RichText::new(&*e.name)
                            .font(theme::semibold(16.0))
                            .color(pal.text),
                    );
                    // A long name is cut short, never over the buttons.
                    let w = (ui.available_width() - 420.0).max(120.0);
                    ui.scope(|ui| {
                        ui.set_max_width(w);
                        ui.add(name.truncate());
                    });
                    let mut detail = crate::model::type_name(&e.name, e.is_dir());
                    if !e.is_dir() {
                        detail.push_str(&format!("  ·  {}", crate::util::fmt_size(e.size)));
                    }
                    ui.label(RichText::new(detail).color(pal.text3));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.button("Close").clicked() {
                            close = true;
                        }
                        if !in_archive && ui.button("Open").clicked() {
                            open = true;
                        }
                        if let Some(i) = position {
                            ui.label(
                                RichText::new(format!("{} / {}", i + 1, count))
                                    .font(theme::mono(12.0))
                                    .color(pal.text3),
                            );
                        }
                    });
                });
                ui.add_space(10.0);
                let body = ui.available_rect_before_wrap();
                let body = egui::Rect::from_min_max(body.min, body.max - vec2(0.0, 24.0));
                let fade = super::fx::progress(
                    ui.ctx(),
                    self.quicklook.loaded_at.elapsed().as_secs_f32(),
                    0.0,
                    0.2,
                );
                if video {
                    self.video_body(ui, body, false);
                }
                match &self.quicklook.content {
                    Content::Video(_) => {}
                    Content::Loading => {
                        ui.put(
                            egui::Rect::from_center_size(body.center(), vec2(32.0, 32.0)),
                            egui::Spinner::new(),
                        );
                    }
                    Content::Image(t) => {
                        // In points, so "actual size" is one picture pixel per
                        // screen pixel at any display scaling.
                        let s = t.resolution_vec2() / ui.ctx().pixels_per_point();
                        let fit = (body.width() / s.x).min(body.height() / s.y).min(1.5);
                        // Zoom with the wheel (around the pointer), drag to
                        // pan, double-click toggles fit / actual size.
                        let resp = ui.interact(
                            body,
                            ui.scope_id().with("ql-image"),
                            egui::Sense::click_and_drag(),
                        );
                        if resp.hovered() {
                            let dy = ui.input(|i| i.smooth_scroll_delta.y);
                            if dy != 0.0 {
                                let old = zoom;
                                zoom = (zoom * (dy * 0.0025).exp()).clamp(0.1, 40.0);
                                if let Some(p) = resp.hover_pos() {
                                    let c = body.center() + pan;
                                    pan += (p - c) * (1.0 - zoom / old);
                                }
                            }
                        }
                        if resp.dragged() {
                            pan += resp.drag_delta();
                        }
                        if resp.double_clicked() {
                            if (zoom - 1.0).abs() < 0.01 {
                                zoom = (1.0 / fit).max(1.0);
                            } else {
                                zoom = 1.0;
                                pan = egui::Vec2::ZERO;
                            }
                        }
                        if zoom > 1.0 {
                            resp.on_hover_cursor(egui::CursorIcon::Grab);
                        }
                        let k = fit * zoom;
                        let r = egui::Rect::from_center_size(body.center() + pan, s * k);
                        let p = ui.painter().with_clip_rect(body);
                        p.add(
                            egui::epaint::RectShape::filled(
                                r,
                                CornerRadius::same(6),
                                Color32::from_white_alpha((fade * 255.0) as u8),
                            )
                            .with_texture(
                                t.id(),
                                egui::Rect::from_min_max(
                                    egui::pos2(0.0, 0.0),
                                    egui::pos2(1.0, 1.0),
                                ),
                            ),
                        );
                    }
                    Content::Text(t, more) => {
                        let mut c = ui.new_child(egui::UiBuilder::new().max_rect(body));
                        egui::Frame::new()
                            .fill(pal.field)
                            .corner_radius(8)
                            .inner_margin(12)
                            .show(&mut c, |ui| {
                                egui::ScrollArea::both().auto_shrink([false, false]).show(
                                    ui,
                                    |ui| {
                                        ui.label(
                                            RichText::new(t.as_str())
                                                .font(theme::mono(12.5))
                                                .color(pal.text),
                                        );
                                        if *more {
                                            ui.label(
                                                RichText::new("… (preview shows the first 256 KB)")
                                                    .color(pal.text3),
                                            );
                                        }
                                    },
                                );
                            });
                    }
                    Content::Folder(names, n) => {
                        let mut c = ui.new_child(egui::UiBuilder::new().max_rect(body));
                        c.label(
                            RichText::new(crate::util::count_of(*n, "item"))
                                .font(theme::semibold(14.0))
                                .color(pal.text2),
                        );
                        egui::ScrollArea::vertical()
                            .auto_shrink([false, false])
                            .show(&mut c, |ui| {
                                for name in names {
                                    ui.label(RichText::new(name).color(pal.text));
                                }
                                if *n > names.len() {
                                    ui.label(
                                        RichText::new(format!("… and {} more", n - names.len()))
                                            .color(pal.text3),
                                    );
                                }
                            });
                    }
                    Content::Audio => {
                        let st = self.audio.snapshot();
                        let r = egui::Rect::from_center_size(
                            body.center(),
                            vec2(body.width().min(520.0), 150.0),
                        );
                        let mut c = ui.new_child(egui::UiBuilder::new().max_rect(r));
                        c.vertical_centered(|ui| {
                            let (ir, _) =
                                ui.allocate_exact_size(vec2(56.0, 56.0), egui::Sense::hover());
                            super::icons::entry(
                                ui.painter(),
                                ir,
                                crate::model::Kind::Audio,
                                e.ext(),
                            );
                            ui.add_space(8.0);
                            if let Some(err) = &st.error {
                                ui.label(RichText::new(err).color(pal.danger));
                            } else {
                                let total = st.total.map(|d| d.as_secs_f32()).unwrap_or(0.0);
                                let pos = st.pos.as_secs_f32();
                                let frac = if total > 0.0 {
                                    (pos / total).clamp(0.0, 1.0)
                                } else {
                                    0.0
                                };
                                let (bar, _) = ui.allocate_exact_size(
                                    vec2(ui.available_width(), 6.0),
                                    egui::Sense::hover(),
                                );
                                ui.painter()
                                    .rect_filled(bar, CornerRadius::same(3), pal.field);
                                ui.painter().rect_filled(
                                    egui::Rect::from_min_size(
                                        bar.min,
                                        vec2(bar.width() * frac, bar.height()),
                                    ),
                                    CornerRadius::same(3),
                                    pal.accent,
                                );
                                ui.add_space(6.0);
                                let fmt = |s: f32| {
                                    format!("{}:{:02}", (s / 60.0) as u32, (s % 60.0) as u32)
                                };
                                ui.label(
                                    RichText::new(format!(
                                        "{} / {}",
                                        fmt(pos),
                                        if total > 0.0 {
                                            fmt(total)
                                        } else {
                                            "–".into()
                                        }
                                    ))
                                    .font(theme::mono(12.0))
                                    .color(pal.text2),
                                );
                                ui.add_space(6.0);
                                if ui
                                    .button(if st.playing {
                                        "Pause  (P)"
                                    } else {
                                        "Play  (P)"
                                    })
                                    .clicked()
                                {
                                    self.audio.toggle();
                                }
                                ui.ctx()
                                    .request_repaint_after(std::time::Duration::from_millis(250));
                            }
                        });
                    }
                    Content::Native => {
                        // The preview handler's window covers this area.
                        native_rect = Some(body);
                        ui.put(
                            egui::Rect::from_center_size(body.center(), vec2(32.0, 32.0)),
                            egui::Spinner::new(),
                        );
                    }
                    Content::Info => {
                        let r = egui::Rect::from_center_size(body.center(), vec2(320.0, 220.0));
                        let mut c = ui.new_child(egui::UiBuilder::new().max_rect(r));
                        c.vertical_centered(|ui| {
                            let (ir, _) =
                                ui.allocate_exact_size(vec2(96.0, 96.0), egui::Sense::hover());
                            super::icons::entry(ui.painter(), ir, e.kind(), e.ext());
                            ui.add_space(8.0);
                            ui.label(
                                RichText::new(crate::util::fmt_time_full(e.mtime)).color(pal.text2),
                            );
                            if e.flags & crate::model::flags::CLOUD != 0 {
                                ui.label(
                                    RichText::new("Online-only: not downloaded for preview")
                                        .color(pal.text3),
                                );
                            } else if in_archive {
                                ui.label(
                                    RichText::new("Inside an archive: press Enter to open")
                                        .color(pal.text3),
                                );
                            } else {
                                ui.label(
                                    RichText::new("No preview for this type").color(pal.text3),
                                );
                            }
                        });
                    }
                }
                let hint = egui::pos2(panel.center().x, panel.bottom() - 18.0);
                ui.painter().text(
                    hint,
                    egui::Align2::CENTER_CENTER,
                    if matches!(self.quicklook.content, Content::Image(_)) {
                        "← →  browse   wheel  zoom   F  full screen   R  rotate   Del  delete   Esc  close"
                    } else if video {
                        "P  play   Shift + ← →  5 s   M  mute   F  full screen   ← →  other files   Esc  close"
                    } else {
                        "← →  browse     Enter  open     Space / Esc  close"
                    },
                    theme::mono(11.0),
                    pal.text3,
                );
            });
        self.quicklook.zoom = zoom;
        self.quicklook.pan = pan;
        #[cfg(windows)]
        self.native_tick(ctx, native_rect, &path, appear);
        #[cfg(not(windows))]
        let _ = native_rect;
        if open {
            self.close_quicklook();
            self.open_selection();
        } else if close {
            self.close_quicklook();
        }
    }

    /// Create or move the hosted preview once the open animation settles.
    #[cfg(windows)]
    fn native_tick(
        &mut self,
        ctx: &egui::Context,
        rect: Option<egui::Rect>,
        path: &Path,
        appear: f32,
    ) {
        use crate::platform::windows::preview_host::Host;
        let Some(r) = rect else {
            self.quicklook.native = None;
            return;
        };
        if appear < 1.0 {
            ctx.request_repaint();
            return;
        }
        let ppp = ctx.pixels_per_point();
        let px = [
            (r.left() * ppp).round() as i32,
            (r.top() * ppp).round() as i32,
            (r.width() * ppp).round() as i32,
            (r.height() * ppp).round() as i32,
        ];
        match &mut self.quicklook.native {
            Some(h) => h.set_rect(px),
            None => {
                let host = self
                    .quicklook
                    .native_clsid
                    .and_then(|c| Host::open(self.hwnd, &c, path, px));
                match host {
                    Some(h) => self.quicklook.native = Some(h),
                    None => {
                        // Handler failed (not installed properly, protected
                        // file...): fall back to the info card.
                        self.quicklook.native_clsid = None;
                        self.quicklook.content = Content::Info;
                    }
                }
            }
        }
    }
}
