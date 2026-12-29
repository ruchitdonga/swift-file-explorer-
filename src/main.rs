#![cfg_attr(windows, windows_subsystem = "windows")]
//! Swift: a fast, low-RAM file explorer.
// Helpers for later milestones are written ahead of their UI wiring.

mod app;
mod audio;
mod convert;
mod diff;
mod dirsize;
mod downloads;
mod fs;
mod gdrive;
mod git;
mod hash;
mod icon_art;
mod ipc;
mod jobs;
mod keep;
mod locks;
mod memory;
mod meta;
mod model;
mod msg;
mod nearby;
mod picker;
mod platform;
mod quick;
mod raster;
mod settings;
mod setup;
mod tags;
mod thumbs;
mod thumbstore;
mod torrents;
mod update;
mod util;
mod video;

/// Headless benchmarks (no window): `--bench-list DIR`, `--bench-search DIR QUERY [--contents]`.
fn bench_cli(args: &[String]) -> bool {
    use std::sync::Arc;
    use std::sync::atomic::Ordering;
    match args.first().map(String::as_str) {
        Some("--bench-list") => {
            let dir = PathBuf::from(args.get(1).map_or(".", String::as_str));
            let t0 = Instant::now();
            let mut entries = Vec::new();
            let c = jobs::Cancel::new();
            if let Err(e) = fs::list::list_dir(&dir, false, &c, |b| {
                entries.extend(b);
                true
            }) {
                eprintln!("error: {e}");
            }
            let listed = t0.elapsed();
            let order = model::sort_order(
                &entries,
                model::SortSpec::default(),
                &model::SortCtx {
                    dirs: &[],
                    scores: None,
                },
            );
            println!(
                "LIST entries={} list_ms={:.1} sort_ms={:.1} total_ms={:.1}",
                entries.len(),
                listed.as_secs_f64() * 1000.0,
                (t0.elapsed() - listed).as_secs_f64() * 1000.0,
                t0.elapsed().as_secs_f64() * 1000.0
            );
            std::hint::black_box(order);
            true
        }
        Some("--bench-search") => {
            let dir = PathBuf::from(args.get(1).map_or(".", String::as_str));
            let q = fs::search::Query::new(args.get(2).map_or("", String::as_str));
            let contents = args.iter().any(|a| a == "--contents");
            let stats = Arc::new(fs::search::Stats::default());
            let t0 = Instant::now();
            let first = Arc::new(std::sync::Mutex::new(None::<f64>));
            let f2 = first.clone();
            let send = move |ev: fs::search::SearchEvent| {
                if let fs::search::SearchEvent::Batch(_) = ev
                    && let Ok(mut f) = f2.lock()
                {
                    f.get_or_insert(t0.elapsed().as_secs_f64() * 1000.0);
                }
                true
            };
            if contents {
                fs::content_search::run(&dir, &q, &jobs::Cancel::new(), &stats, send);
            } else {
                fs::search::run(&dir, &q, &jobs::Cancel::new(), &stats, send);
            }
            println!(
                "SEARCH scanned={} matches={} first_ms={:.1} total_ms={:.1}",
                stats.scanned.load(Ordering::Relaxed),
                stats.matches.load(Ordering::Relaxed),
                first.lock().ok().and_then(|f| *f).unwrap_or(-1.0),
                t0.elapsed().as_secs_f64() * 1000.0
            );
            true
        }
        _ => false,
    }
}

use std::path::PathBuf;
use std::time::Instant;

fn main() {
    let t0 = Instant::now();
    platform::tune_allocator();
    let args: Vec<String> = std::env::args().skip(1).collect();
    if bench_cli(&args) {
        return;
    }
    if args.iter().any(|a| a == "--version") {
        println!("swift {}", env!("CARGO_PKG_VERSION"));
        return;
    }
    // The torrent engine, started by Swift itself (see torrents.rs).
    if args.first().is_some_and(|a| a == torrents::ARG) {
        torrents::serve(std::io::stdin(), std::io::stdout());
        return;
    }
    // The administrator part of "Clean memory" (see memory.rs).
    if let Some(code) = memory::helper_main(&args) {
        std::process::exit(code);
    }
    #[cfg(windows)]
    if args.iter().any(|a| a == "--uninstall") {
        platform::windows::install::uninstall_from_cli();
        return;
    }
    #[cfg(target_os = "linux")]
    if args.iter().any(|a| a == "--uninstall") {
        match platform::linux::install::uninstall() {
            Ok(()) => println!("Swift was uninstalled (your settings are kept)."),
            Err(e) => eprintln!("swift: uninstall failed: {e}"),
        }
        return;
    }
    // Swift-Setup-<version>.exe (or --setup): the installer window.
    if setup::is_setup_launch(&args) {
        app::setup_ui::run();
        return;
    }
    // Started by the browser as the "Swift file picker" host.
    if picker::is_host_launch(&args) {
        let msg = picker::read_host_message().unwrap_or_default();
        if let Some(f) = picker::parse_fetch(&msg) {
            picker::answer_fetch(&f, &settings::Settings::load());
        } else if let Some(req) = picker::parse_request(&msg) {
            picker::exit_when_browser_leaves();
            let settings = settings::Settings::load();
            let start = settings.last_folder.clone().filter(|p| p.is_dir());
            run_ui(settings, start, false, t0, Some(req.clone()));
            picker::answer(&req);
        }
        return;
    }
    // Another app's file dialog asked for files (see dialogs.rs).
    if args.iter().any(|a| a == "--pick-dialog") {
        let req = picker::PickRequest::for_dialog(&args);
        #[cfg(debug_assertions)]
        if picker::fake_pick() {
            return;
        }
        let settings = settings::Settings::load();
        let start = req
            .folder
            .clone()
            .or_else(|| settings.last_folder.clone())
            .filter(|p| p.is_dir());
        run_ui(settings, start, false, t0, Some(req.clone()));
        req.print_result();
        return;
    }
    // The window of quick search (see quick.rs).
    if args.iter().any(|a| a == quick::ARG) {
        app::quick_ui::run();
        return;
    }
    #[cfg(windows)]
    if args.iter().any(|a| a == platform::windows::quick::AGENT) {
        platform::windows::quick::run_agent();
        return;
    }
    #[cfg(windows)]
    if args.iter().any(|a| a == "--dialog-agent") {
        platform::windows::dialogs::run_agent();
        return;
    }
    #[cfg(windows)]
    if args.iter().any(|a| a == "--explorer-agent") {
        platform::windows::explorer_catch::run_agent();
        return;
    }
    #[cfg(windows)]
    if args.iter().any(|a| a == "--win-e-agent") {
        platform::windows::hotkey::run_agent();
        return;
    }
    update::cleanup();
    #[cfg(windows)]
    if !std::env::args().any(|a| a == "--bench-startup") {
        update::refresh_helpers();
    }
    let mut start: Option<PathBuf> = None;
    let mut bench_startup = false;
    for a in std::env::args_os().skip(1) {
        match a.to_str() {
            Some("--bench-startup") => bench_startup = true,
            Some(s) if s.starts_with("--") => {}
            _ => {
                let p = path_arg(a);
                start = Some(std::path::absolute(&p).unwrap_or(p));
            }
        }
    }
    let settings = settings::Settings::load();
    run_ui(settings, start, bench_startup, t0, None);
}

/// A path from the command line. Windows starts Swift for a drive with
/// `"C:\"`, and the backslash turns the closing quote into part of the
/// argument: `C:"`, or `C:" ` (some launchers add a space at the end).
fn path_arg(a: std::ffi::OsString) -> PathBuf {
    match a.to_str().and_then(|s| s.trim_end().strip_suffix('"')) {
        Some(s) if cfg!(windows) || s.ends_with(':') => PathBuf::from(format!("{s}\\")),
        _ => PathBuf::from(a),
    }
}

#[test]
fn drive_argument() {
    assert_eq!(path_arg("C:\"".into()), PathBuf::from("C:\\"));
    assert_eq!(path_arg("C:\" ".into()), PathBuf::from("C:\\"));
    assert_eq!(path_arg("/tmp/a b".into()), PathBuf::from("/tmp/a b"));
}

/// The window: normally Swift itself, or with `pick` the browser upload
/// picker (no session saved, no background services).
fn run_ui(
    settings: settings::Settings,
    start: Option<PathBuf>,
    bench_startup: bool,
    t0: Instant,
    pick: Option<picker::PickRequest>,
) {
    let [w, h] = settings.window_size;
    let title = match &pick {
        Some(p) if p.for_app => {
            let what = match p.kind {
                picker::Kind::Open => "Open",
                picker::Kind::Save => "Save",
                picker::Kind::Folder => "Choose a folder",
            };
            match (p.site.is_empty(), p.kind) {
                (true, _) => format!("{what} - Swift"),
                (_, picker::Kind::Open) => format!("{what} in {} - Swift", p.site),
                _ => format!("{what} from {} - Swift", p.site),
            }
        }
        Some(p) if !p.site.is_empty() => format!("Choose files to upload to {} - Swift", p.site),
        Some(_) => "Choose files to upload - Swift".to_string(),
        None => "Swift".to_string(),
    };
    let mut viewport = eframe::egui::ViewportBuilder::default()
        .with_title(title)
        .with_app_id("swift")
        .with_inner_size([w, h])
        .with_min_inner_size([480.0, 320.0])
        .with_drag_and_drop(true)
        .with_icon(std::sync::Arc::new(eframe::egui::IconData {
            rgba: icon_art::icon_rgba(64),
            width: 64,
            height: 64,
        }));
    // Windows: tabs in the title bar like File Explorer (Swift draws the
    // title bar; SWIFT_CUSTOM_FRAME=1 tries it elsewhere).
    let custom_frame = pick.is_none()
        && (cfg!(windows) || std::env::var("SWIFT_CUSTOM_FRAME").is_ok_and(|v| v == "1"));
    // A tab pulled out of another window: open where it was let go.
    let at = std::env::args().find_map(|a| {
        let (x, y) = a.strip_prefix("--at=")?.split_once(',')?;
        Some([x.parse::<f32>().ok()?, y.parse::<f32>().ok()?])
    });
    if let Some(at) = at.filter(|p| p.iter().all(|v| v.is_finite())) {
        viewport = viewport.with_position(at);
    }
    if custom_frame {
        viewport = viewport.with_decorations(false);
        app::set_custom_frame(true);
    }
    if pick.is_some() {
        // Started by the browser, which may keep the foreground: show above
        // it at first (lowered again after the first frames).
        viewport = viewport.with_always_on_top();
    }
    let options = eframe::NativeOptions {
        viewport,
        multisampling: 0,
        depth_buffer: 0,
        stencil_buffer: 0,
        // Ctrl+C/X/V must reach the file list as keys (files on the
        // clipboard have no text, so egui would drop Ctrl+V). Text fields
        // get the clipboard events from App::raw_input_hook instead.
        clipboard_shortcuts: false,
        ..Default::default()
    };
    let opts = app::Options {
        start,
        bench_startup,
        t0,
        pick,
    };
    let r = eframe::run_native(
        "Swift",
        options,
        Box::new(move |cc| Ok(Box::new(app::App::new(cc, settings, opts)))),
    );
    // The window is gone; disconnecting cloud drives can take a few seconds.
    gdrive::finish_unmounts();
    downloads::finish();
    if let Err(e) = r {
        eprintln!("swift: {e}");
        #[cfg(windows)]
        platform::windows::error_box(&format!(
            "Swift's window could not open: {e}\n\nThis usually means the graphics driver is \
             missing or too old (Swift needs OpenGL 2.1 or newer). Installing the latest \
             driver from your PC's or graphics card's maker fixes it."
        ));
        std::process::exit(1);
    }
}
