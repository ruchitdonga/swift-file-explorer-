//! UI motion: small, quick animations built on egui's animation helpers.
//! They only request repaints while something is moving, so an idle
//! window stays at zero CPU. Settings › Animations turns them all off.

use eframe::egui::{self, Context, Id};

const ON_KEY: &str = "swift-fx-on";

/// Remember the setting where painters can read it.
pub fn set_enabled(ctx: &Context, on: bool) {
    ctx.data_mut(|d| d.insert_temp(Id::unique(ON_KEY), on));
}

pub fn enabled(ctx: &Context) -> bool {
    ctx.data(|d| d.get_temp::<bool>(Id::unique(ON_KEY)).unwrap_or(true))
}

/// 0..1 that eases toward `on` over `secs`.
pub fn fade(ctx: &Context, id: Id, on: bool, secs: f32) -> f32 {
    if !enabled(ctx) {
        return if on { 1.0 } else { 0.0 };
    }
    ctx.animate_bool_with_time_and_easing(id, on, secs, emath_ease_out)
}

/// A value that glides toward `target`.
pub fn glide(ctx: &Context, id: Id, target: f32, secs: f32) -> f32 {
    if !enabled(ctx) {
        return target;
    }
    ctx.animate_value_with_time(id, target, secs)
}

fn emath_ease_out(t: f32) -> f32 {
    ease_out(t)
}

/// Cubic ease-out.
pub fn ease_out(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    1.0 - (1.0 - t).powi(3)
}

/// Progress 0..1 of an animation that started `elapsed` seconds ago and
/// lasts `secs`, after `delay`. Asks for another frame while running.
pub fn progress(ctx: &Context, elapsed: f32, delay: f32, secs: f32) -> f32 {
    if !enabled(ctx) {
        return 1.0;
    }
    let t = ((elapsed - delay) / secs).clamp(0.0, 1.0);
    if t < 1.0 {
        ctx.request_repaint();
    }
    ease_out(t)
}

/// Entrance for list rows after a folder opens: each row fades and
/// slides up a little, staggered by its position on screen.
/// Returns (opacity, y offset).
pub fn row_entrance(ctx: &Context, since: f32, visible_index: usize) -> (f32, f32) {
    let delay = (visible_index.min(24) as f32) * 0.012;
    let p = progress(ctx, since, delay, 0.22);
    (p, (1.0 - p) * 8.0)
}

pub fn id(salt: impl std::hash::Hash + std::fmt::Debug) -> Id {
    egui::Id::unique(("fx", salt))
}
