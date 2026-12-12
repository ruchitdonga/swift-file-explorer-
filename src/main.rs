#![cfg_attr(windows, windows_subsystem = "windows")]
//! Swift: a fast, low-RAM file explorer.
// Helpers for later milestones are written ahead of their UI wiring.
#![allow(dead_code)]

mod app;
mod fs;
mod jobs;
mod model;
mod msg;
mod platform;
mod settings;
mod util;

use std::path::PathBuf;
use std::time::Instant;

fn main() {
    let t0 = Instant::now();
    let mut start: Option<PathBuf> = None;
    let mut bench_startup = false;
    for a in std::env::args_os().skip(1) {
        match a.to_str() {
            Some("--bench-startup") => bench_startup = true,
            Some(s) if s.starts_with("--") => {}
            _ => start = Some(PathBuf::from(a)),
        }
    }
    let settings = settings::Settings::load();
    let [w, h] = settings.window_size;
    let viewport = eframe::egui::ViewportBuilder::default()
        .with_title("Swift")
        .with_app_id("swift")
        .with_inner_size([w, h])
        .with_min_inner_size([480.0, 320.0])
        .with_drag_and_drop(true);
    let options = eframe::NativeOptions {
        viewport,
        multisampling: 0,
        depth_buffer: 0,
        stencil_buffer: 0,
        ..Default::default()
    };
    let opts = app::Options {
        start,
        bench_startup,
        t0,
    };
    let r = eframe::run_native(
        "Swift",
        options,
        Box::new(move |cc| Ok(Box::new(app::App::new(cc, settings, opts)))),
    );
    if let Err(e) = r {
        eprintln!("swift: {e}");
        std::process::exit(1);
    }
}
