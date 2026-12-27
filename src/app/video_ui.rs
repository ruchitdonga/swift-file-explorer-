//! The video player inside Quick Look: picture, and a bar with play, seek,
//! volume, speed, loop and full screen.

use super::quicklook::Content;
use super::{App, fx, icons, theme};
use crate::video::{SPEEDS, Sound, State};
use eframe::egui::{self, Color32, CornerRadius, Key, Rect, Sense, Ui, pos2, vec2};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

pub const BAR_H: f32 = 46.0;
/// Full screen: the bar goes when the mouse rests this long.
const REST: f64 = 2.5;

enum Engine {
    Ffmpeg {
        player: crate::video::Player,
        tex: Option<egui::TextureHandle>,
    },
    #[cfg(windows)]
    Windows(crate::platform::windows::video::Player),
}

pub struct Video {
    engine: Option<Engine>,
    /// Why nothing plays.
    error: Option<String>,
    path: PathBuf,
    speed: f64,
    repeat: bool,
    /// Where the seek bar is being dragged to, and the last jump sent.
    drag: Option<(f64, Instant)>,
}

macro_rules! each {
    ($self:ident, $p:ident => $e:expr) => {
        match &$self.engine {
            Some(Engine::Ffmpeg { player: $p, .. }) => Some($e),
            #[cfg(windows)]
            Some(Engine::Windows($p)) => Some($e),
            None => None,
        }
    };
}

impl Video {
    pub fn open(ctx: &egui::Context, hwnd: isize, path: &Path, sound: Sound) -> Self {
        let mut v = Self {
            engine: None,
            error: None,
            path: path.to_path_buf(),
            speed: 1.0,
            repeat: false,
            drag: None,
        };
        #[cfg(windows)]
        {
            let wake = ctx.clone();
            v.engine =
                crate::platform::windows::video::Player::open(hwnd, path, sound, move || {
                    wake.request_repaint()
                })
                .map(Engine::Windows);
        }
        let _ = hwnd;
        if v.engine.is_none() {
            v.use_ffmpeg(ctx, sound);
        }
        v
    }

    fn use_ffmpeg(&mut self, ctx: &egui::Context, sound: Sound) {
        self.engine = None;
        let wake = ctx.clone();
        match crate::video::Player::open(&self.path, sound, move || wake.request_repaint()) {
            Some(player) => {
                player.speed(self.speed);
                player.repeat(self.repeat);
                self.engine = Some(Engine::Ffmpeg { player, tex: None });
            }
            None => {
                self.error = Some(
                    if cfg!(windows) {
                        "Windows can't play this kind of video. With ffmpeg installed, Swift can."
                    } else {
                        "Install ffmpeg to play videos here."
                    }
                    .into(),
                )
            }
        }
    }

    fn state(&self) -> State {
        let mut s = each!(self, p => p.state()).unwrap_or_default();
        if self.error.is_some() {
            s.error.clone_from(&self.error);
        }
        s
    }

    fn toggle(&self) {
        let on = !self.state().playing;
        each!(self, p => p.play(on));
    }

    fn seek(&self, to: f64) {
        let total = self.state().total;
        let to = to.clamp(0.0, (total - 0.05).max(0.0));
        each!(self, p => p.seek(to));
    }

    pub fn sound(&self, s: Sound) {
        each!(self, p => p.sound(s));
    }

    fn set_speed(&mut self, v: f64) {
        self.speed = v;
        each!(self, p => p.speed(v));
    }

    fn set_repeat(&mut self, on: bool) {
        self.repeat = on;
        each!(self, p => p.repeat(on));
    }

    /// Windows' player draws in its own window, which egui can't cover:
    /// take it off the screen (menus, closing).
    pub fn hide(&mut self) {
        #[cfg(windows)]
        if let Some(Engine::Windows(p)) = &mut self.engine {
            p.place(None);
        }
    }
}

pub fn time_text(s: f64) -> String {
    let s = s.max(0.0) as u64;
    if s >= 3600 {
        format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)
    } else {
        format!("{}:{:02}", s / 60, s % 60)
    }
}

/// The largest rectangle of this shape in the middle of `area`.
fn fit(area: Rect, aspect: f32) -> Rect {
    let w = area.width().min(area.height() * aspect);
    Rect::from_center_size(area.center(), vec2(w, w / aspect))
}

/// A round button of the bar; `draw` paints into the given square.
fn button(ui: &mut Ui, tip: &str, draw: impl FnOnce(&egui::Painter, Rect, Color32)) -> bool {
    let pal = theme::pal(ui);
    let (r, resp) = ui.allocate_exact_size(vec2(34.0, 34.0), Sense::click());
    let hov = fx::fade(ui.ctx(), resp.id.with("hov"), resp.hovered(), 0.12);
    ui.painter()
        .circle_filled(r.center(), 17.0, pal.hover.gamma_multiply(hov));
    draw(
        ui.painter(),
        icons::icon_rect(r, 20.0),
        theme::mix(pal.text2, pal.text, hov),
    );
    resp.on_hover_text(tip).clicked()
}

/// A slim slider with a round handle, 0..1. Returns the wanted value and
/// whether it was let go.
fn slider(ui: &mut Ui, w: f32, v: f32, name: &str) -> (egui::Response, Option<f32>) {
    let pal = theme::pal(ui);
    let (r, resp) = ui.allocate_exact_size(vec2(w, 34.0), Sense::click_and_drag());
    let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
    resp.widget_info(|| egui::WidgetInfo::slider(true, f64::from(v), name));
    let line = Rect::from_center_size(r.center(), vec2(r.width() - 12.0, 0.0));
    let to = (resp.dragged() || resp.clicked())
        .then(|| resp.interact_pointer_pos())
        .flatten()
        .map(|p| ((p.x - line.left()) / line.width()).clamp(0.0, 1.0));
    let v = to.unwrap_or(v).clamp(0.0, 1.0);
    let on = fx::fade(
        ui.ctx(),
        resp.id.with("on"),
        resp.hovered() || resp.dragged(),
        0.12,
    );
    let track = line.expand2(vec2(0.0, 2.0 + on));
    let p = ui.painter();
    p.rect_filled(track, 3.0, theme::mix(pal.field, pal.text3, 0.45));
    let x = track.left() + track.width() * v;
    p.rect_filled(
        Rect::from_min_max(track.min, pos2(x, track.bottom())),
        3.0,
        pal.accent,
    );
    p.circle_filled(pos2(x, line.center().y), 5.0 + 2.0 * on, pal.accent);
    (resp, to)
}

fn play_shape(p: &egui::Painter, r: Rect, color: Color32, playing: bool) {
    let c = r.center();
    if playing {
        for dx in [-4.5, 4.5] {
            p.rect_filled(
                Rect::from_center_size(c + vec2(dx, 0.0), vec2(4.5, 15.0)),
                1.5,
                color,
            );
        }
    } else {
        p.add(egui::Shape::convex_polygon(
            vec![
                c + vec2(-5.0, -8.0),
                c + vec2(8.5, 0.0),
                c + vec2(-5.0, 8.0),
            ],
            color,
            egui::Stroke::new(1.5, color),
        ));
    }
}

impl App {
    fn video_sound(&self) -> Sound {
        Sound {
            volume: self.settings.video_volume,
            muted: self.settings.video_muted,
        }
    }

    pub(super) fn open_video(&mut self, path: &Path) -> Content {
        #[cfg(windows)]
        let hwnd = self.hwnd;
        #[cfg(not(windows))]
        let hwnd = 0;
        Content::Video(Box::new(Video::open(
            &self.ctx,
            hwnd,
            path,
            self.video_sound(),
        )))
    }

    /// Keys of the player. True = used.
    pub(super) fn video_key(&mut self, key: Key, m: egui::Modifiers) -> bool {
        let Content::Video(v) = &mut self.quicklook.content else {
            return false;
        };
        let jump = |v: &Video, by: f64| v.seek(v.state().pos + by);
        match key {
            Key::P | Key::K if !m.any() => v.toggle(),
            Key::ArrowLeft if m.shift => jump(v, -5.0),
            Key::ArrowRight if m.shift => jump(v, 5.0),
            Key::J if !m.any() => jump(v, -10.0),
            Key::L if !m.any() => jump(v, 10.0),
            Key::M if !m.any() => {
                self.settings.video_muted = !self.settings.video_muted;
                self.settings_dirty = true;
                let s = self.video_sound();
                if let Content::Video(v) = &self.quicklook.content {
                    v.sound(s);
                }
            }
            _ => return false,
        }
        self.quicklook.moved = self.ctx.input(|i| i.time);
        true
    }

    /// Full screen, and the mouse has not moved for a while?
    pub(super) fn video_bare(&mut self, ctx: &egui::Context) -> bool {
        let Content::Video(v) = &self.quicklook.content else {
            return false;
        };
        let (now, moved) = ctx.input(|i| (i.time, i.pointer.delta() != egui::Vec2::ZERO));
        if moved || !self.quicklook.full || v.drag.is_some() || !v.state().playing {
            self.quicklook.moved = now;
        }
        let bare = now - self.quicklook.moved > REST;
        if bare {
            ctx.set_cursor_icon(egui::CursorIcon::None);
        } else if self.quicklook.full {
            ctx.request_repaint_after(Duration::from_millis(300));
        }
        bare
    }

    /// The picture in `area` and the bar below it. `settled` once the
    /// window's opening animation is over.
    pub(super) fn video_body(&mut self, ui: &mut Ui, body: Rect, bare: bool, settled: bool) {
        let mut sound = self.video_sound();
        let Content::Video(v) = &mut self.quicklook.content else {
            return;
        };
        let pal = theme::pal(ui);
        let ctx = ui.ctx().clone();
        #[cfg_attr(not(windows), allow(unused_mut))]
        let mut st = v.state();
        // Windows' player gave up: ffmpeg may know this format.
        #[cfg(windows)]
        if st.error.is_some() && matches!(v.engine, Some(Engine::Windows(_))) {
            v.use_ffmpeg(&ctx, sound);
            st = v.state();
        }
        let area = if bare {
            body
        } else {
            Rect::from_min_max(body.min, body.max - vec2(0.0, BAR_H + 6.0))
        };
        if let Some(e) = &st.error {
            v.hide();
            ui.painter().text(
                area.center(),
                egui::Align2::CENTER_CENTER,
                e,
                egui::FontId::proportional(14.0),
                pal.text2,
            );
            return;
        }
        // Click = play / pause, twice = full screen.
        let resp = ui.interact(area, ui.scope_id().with("video"), Sense::click());
        let mut full = resp.double_clicked();
        if resp.clicked() || resp.double_clicked() {
            v.toggle();
        }
        match &mut v.engine {
            Some(Engine::Ffmpeg { player, tex }) => {
                if let Some(f) = player.frame() {
                    let img = egui::ColorImage::from_rgba_unmultiplied(f.size, &f.rgba);
                    match tex {
                        Some(t) => t.set(img, egui::TextureOptions::LINEAR),
                        None => {
                            *tex =
                                Some(ctx.load_texture("video", img, egui::TextureOptions::LINEAR))
                        }
                    }
                }
                if let Some(t) = tex {
                    let s = t.resolution_vec2();
                    let r = fit(area, s.x / s.y.max(1.0));
                    ui.painter().add(
                        egui::epaint::RectShape::filled(
                            r,
                            CornerRadius::same(if bare { 0 } else { 8 }),
                            Color32::WHITE,
                        )
                        .with_texture(t.id(), Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0))),
                    );
                }
            }
            #[cfg(windows)]
            Some(Engine::Windows(p)) => {
                let at = (settled && st.ready).then(|| {
                    let k = ctx.pixels_per_point();
                    let r = fit(area, p.aspect().unwrap_or(16.0 / 9.0));
                    [r.left(), r.top(), r.width(), r.height()].map(|v| (v * k).round() as i32)
                });
                p.place(at);
                if st.playing || !settled {
                    ctx.request_repaint_after(Duration::from_millis(60));
                }
            }
            None => {}
        }
        let _ = settled;
        if !st.ready {
            ui.put(
                Rect::from_center_size(area.center(), vec2(32.0, 32.0)),
                egui::Spinner::new(),
            );
        }
        if !bare {
            let bar = Rect::from_min_max(pos2(body.left(), body.bottom() - BAR_H), body.max);
            ui.painter()
                .rect_filled(bar, CornerRadius::same(BAR_H as u8 / 2), pal.field);
            let mut c = ui.new_child(
                egui::UiBuilder::new()
                    .max_rect(bar.shrink2(vec2(8.0, 6.0)))
                    .layout(egui::Layout::left_to_right(egui::Align::Center)),
            );
            let ui = &mut c;
            ui.spacing_mut().item_spacing.x = 4.0;
            let tip = if st.playing {
                "Pause  (P)"
            } else {
                "Play  (P)"
            };
            if button(ui, tip, |p, r, c| play_shape(p, r, c, st.playing)) {
                v.toggle();
            }
            let pos = v.drag.map_or(st.pos, |d| d.0);
            let mono = theme::mono(12.0);
            let time = format!("{} / {}", time_text(pos), time_text(st.total));
            let g = ui.painter().layout_no_wrap(time, mono, pal.text2);
            // As wide as the longest time, so that nothing jumps about.
            let w = (time_text(st.total).len() as f32 * 2.0 + 3.0) * 7.4;
            let (tr, _) = ui.allocate_exact_size(vec2(w.max(g.size().x), 34.0), Sense::hover());
            ui.painter().galley(
                pos2(tr.left(), tr.center().y - g.size().y / 2.0),
                g,
                pal.text2,
            );
            // Seek bar: what the buttons on the right leave.
            let right = 34.0 * 3.0 + 48.0 + 90.0 + 6.0 * 5.0;
            let w = (ui.available_width() - right).max(60.0);
            let at = if st.total > 0.0 { pos / st.total } else { 0.0 };
            let (resp, to) = slider(ui, w, at as f32, "Position");
            if let Some(to) = to
                && st.total > 0.0
            {
                let to = f64::from(to) * st.total;
                // While dragging, a jump now and then is enough.
                let last = v.drag.map(|d| d.1);
                if last.is_none_or(|t| t.elapsed() > Duration::from_millis(180)) {
                    v.seek(to);
                    v.drag = Some((to, Instant::now()));
                } else if let Some(d) = &mut v.drag {
                    d.0 = to;
                }
            }
            if resp.drag_stopped() || resp.clicked() {
                if let Some((to, _)) = v.drag {
                    v.seek(to);
                }
                v.drag = None;
            }
            if button(
                ui,
                if sound.muted {
                    "Sound on  (M)"
                } else {
                    "Mute  (M)"
                },
                |p, r, c| {
                    let els = if sound.muted || sound.volume <= 0.0 {
                        icons::line::MUTED
                    } else {
                        icons::line::VOLUME
                    };
                    super::vector::draw(p, r, els, c)
                },
            ) {
                sound.muted = !sound.muted;
            }
            let shown = if sound.muted { 0.0 } else { sound.volume };
            if let (_, Some(to)) = slider(ui, 90.0, shown, "Volume") {
                sound = Sound {
                    volume: to,
                    muted: false,
                };
            }
            // A click goes on to the next speed, a right-click back.
            let label = format!("{}×", v.speed);
            let (r, resp) = ui.allocate_exact_size(vec2(48.0, 28.0), Sense::click());
            if resp.hovered() {
                ui.painter().rect_filled(r, 14.0, pal.hover);
            }
            let color = if v.speed == 1.0 {
                pal.text2
            } else {
                pal.accent
            };
            ui.painter().text(
                r.center(),
                egui::Align2::CENTER_CENTER,
                label,
                theme::semibold(12.5),
                color,
            );
            let step = i32::from(resp.clicked()) - i32::from(resp.secondary_clicked());
            if step != 0 {
                let n = SPEEDS.len() as i32;
                let i = SPEEDS.iter().position(|s| *s == v.speed).unwrap_or(2) as i32;
                v.set_speed(SPEEDS[(i + step).rem_euclid(n) as usize]);
            }
            resp.on_hover_text("Speed (click: next, right-click: back)");
            let rep = v.repeat;
            if button(ui, "Play again and again", |p, r, c| {
                super::vector::draw(p, r, icons::line::REPEAT, if rep { pal.accent } else { c })
            }) {
                v.set_repeat(!rep);
            }
            full |= button(ui, "Full screen  (F)", |p, r, c| {
                super::vector::draw(p, r, icons::line::FULL, c)
            });
        }
        if sound != self.video_sound() {
            self.settings.video_volume = sound.volume;
            self.settings.video_muted = sound.muted;
            self.settings_dirty = true;
            if let Content::Video(v) = &self.quicklook.content {
                v.sound(sound);
            }
        }
        if full {
            self.quicklook_full(!self.quicklook.full);
        }
    }
}

#[test]
fn times_and_shapes() {
    assert_eq!(time_text(65.9), "1:05");
    assert_eq!(time_text(3725.0), "1:02:05");
    let area = Rect::from_min_size(pos2(0.0, 0.0), vec2(400.0, 300.0));
    assert_eq!(fit(area, 2.0).size(), vec2(400.0, 200.0));
    assert_eq!(fit(area, 0.5).size(), vec2(150.0, 300.0));
}
