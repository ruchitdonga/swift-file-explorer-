//! The egui application: tabs, panes, sidebar, toolbar, status bar.
//! The UI thread never touches the disk; it only drains worker messages.

mod art;
mod columns;
mod commander;
mod compare;
mod ctl;
mod design;
mod dial_ui;
mod downloads_ui;
mod dual;
mod dupes_ui;
mod fonts;
mod fx;
mod gdrive_ui;
mod git_ui;
mod icons;
mod keys;
mod memory_ui;
mod nearby_ui;
mod ops_ui;
mod palette;
mod pane;
mod photos;
mod pick_ui;
mod places;
mod preview;
pub mod quick_ui;
mod quicklook;
mod remotes_ui;
mod rules_ui;
mod search_ui;
mod selbar;
mod settings_ui;
pub mod setup_ui;
mod shelf;
mod shortcuts;
mod sidebar;
mod sidetree;
mod sysicons;
mod theme;
mod themes;
mod themes_ui;
mod toolbar;
mod tools_ui;
mod treemap;
mod vector;
mod video_ui;
mod view;
mod watch;
mod workspaces;

use crate::fs::archive_view::Kind as ArchiveKind;
use crate::fs::list::ListEvent;
use crate::msg::{self, Outbox};
use crate::platform::{self, DriveInfo, UserFolders};
use crate::settings::Settings;
use crossbeam_channel::Receiver;
use eframe::egui::{self, Color32, CornerRadius, Pos2, Rect, Ui};
use pane::{Location, Pane};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// Messages from workers to the UI thread.
pub enum Msg {
    /// What folder rules would do.
    Rules(Option<u64>, Result<Vec<crate::fs::rules::Step>, String>),
    Shapes {
        pane: u64,
        generation: u64,
        found: Vec<photos::Shape>,
    },
    Column {
        pane: u64,
        generation: u64,
        dir: PathBuf,
        items: std::sync::Arc<Vec<crate::model::Entry>>,
    },
    Git {
        pane: u64,
        generation: u64,
        info: Option<std::sync::Arc<crate::git::Info>>,
    },
    MemoryInfo(Option<crate::memory::Usage>, Vec<crate::memory::AppUse>),
    MemoryCleaned(Result<crate::memory::Cleaned, String>),
    /// A download ended (the item, unless it was only paused).
    Download(Option<Box<crate::downloads::Item>>),
    /// Chosen in the window for .torrent files (empty: cancelled).
    TorrentFiles(Vec<PathBuf>),
    /// The same for theme files.
    ThemeFiles(Vec<PathBuf>),
    /// The user's own themes.
    Themes(Vec<themes::Own>),
    List {
        pane: u64,
        generation: u64,
        ev: ListEvent,
    },
    Search {
        pane: u64,
        generation: u64,
        ev: crate::fs::search::SearchEvent,
    },
    Sorted {
        pane: u64,
        generation: u64,
        order: Vec<u32>,
    },
    Drives(Vec<DriveInfo>),
    Capacity {
        root: PathBuf,
        total: u64,
        free: u64,
    },
    UserFolders(UserFolders),
    Fonts(Vec<(u8, String, Vec<u8>)>),
    Completion {
        generation: u64,
        input: String,
        candidates: Vec<(String, bool)>,
    },
    Toast(ToastKind, String),
    /// Default-file-manager registry state after a toggle.
    #[cfg_attr(not(windows), allow(dead_code))]
    DefaultFm(bool),
    GDrive(crate::gdrive::Event),
    GDriveDetect {
        d: crate::gdrive::Detect,
        auto: bool,
    },
    GDriveConnected(Result<(), String>),
    GDriveSignedOut(Result<(), String>),
    QuickLook {
        generation: u64,
        data: quicklook::QlData,
    },
    Dups {
        pane: u64,
        generation: u64,
        sets: Vec<crate::fs::dupes::DupSet>,
    },
    Tagged {
        pane: u64,
        generation: u64,
        entries: Vec<crate::model::Entry>,
        dirs: Vec<Box<str>>,
    },
    Recycle {
        pane: u64,
        generation: u64,
        result: Result<crate::fs::recycle::Listing, String>,
    },
    Preview {
        generation: u64,
        data: preview::PreviewData,
    },
    Props {
        generation: u64,
        info: preview::PropsInfo,
    },
    /// File operation finished / needs an answer.
    Op(ops_ui::OpMsg),
    /// A worker finished something that changed `dir`: refresh panes showing it.
    Changed(Vec<PathBuf>),
    /// A request from another app over the local control channel.
    Ipc(crate::ipc::Request),
    /// Windows names the items to select in the folder Swift started with.
    #[cfg(windows)]
    SelectHere(Vec<PathBuf>),
    Update(crate::update::State),
    /// Events from another rclone remote's mount manager.
    Remote(String, crate::gdrive::Event),
    RemoteConnected,
    /// Path bar resolved a typed folder / file.
    GoTo(PathBuf),
    OpenPath(PathBuf),
}

/// Things views ask the app to do after drawing.
pub enum Action {
    SortBy(crate::model::SortKey),
    /// Sort by this second (Shift+click), or no longer by a second one.
    SortThen(crate::model::SortKey),
    NoSortThen,
    /// Show a folder in the other pane (turns dual pane on if needed).
    OpenOther(Location),
    /// Open a folder with this item in it selected.
    Reveal {
        dir: PathBuf,
        name: Option<Box<str>>,
    },
    OpenEntry {
        pane: u64,
        idx: u32,
    },
    OpenInNewTab {
        pane: u64,
        idx: u32,
    },
    ContextMenu {
        pane: u64,
        pos: Pos2,
        on_item: bool,
    },
    StartDrag {
        pane: u64,
    },
    DropZone {
        pane: u64,
        rect: Rect,
        idx: Option<u32>,
    },
    /// Run a file command (buttons outside the context menu).
    Cmd(ops_ui::Cmd),
    RenameEditor {
        rect: Rect,
    },
    Navigate(Location),
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ToastKind {
    Info,
    Error,
}

pub struct Toast {
    kind: ToastKind,
    text: String,
    at: Instant,
}

pub struct Tab {
    panes: Vec<Pane>,
    focus: usize,
    /// Pinned tabs sit first, narrow, and survive Ctrl+W and restarts.
    pinned: bool,
    /// Stable id for drag-reordering.
    uid: u64,
}

impl Tab {
    fn pane(&self) -> &Pane {
        &self.panes[self.focus.min(self.panes.len() - 1)]
    }
    fn pane_mut(&mut self) -> &mut Pane {
        let f = self.focus.min(self.panes.len() - 1);
        &mut self.panes[f]
    }
}

#[derive(Default)]
struct PathBar {
    editing: bool,
    text: String,
    /// Tab presses since the last edit (cycling through completions).
    cycle: usize,
    generation: u64,
    request_focus: bool,
    select_all: bool,
    /// Input that produced the last full-match completion (for cycling).
    base: Option<String>,
    last: String,
}

pub struct Options {
    pub start: Option<PathBuf>,
    pub bench_startup: bool,
    pub t0: Instant,
    /// Browser upload picker mode (see `picker.rs`).
    pub pick: Option<crate::picker::PickRequest>,
}

/// A closed tab: where it was in the row, and what its panes showed.
struct ClosedTab {
    at: usize,
    focus: usize,
    panes: Vec<Location>,
}

pub struct App {
    ctx: egui::Context,
    settings: Settings,
    pick: pick_ui::PickState,
    nearby: nearby_ui::NearbyUi,
    settings_dirty: bool,
    last_save: Instant,
    /// Hash of the open tabs as last saved (see `tabs_hash`).
    saved_tabs: Option<u64>,
    out: Outbox<Msg>,
    rx: Receiver<Msg>,
    tabs: Vec<Tab>,
    active: usize,
    /// Swift has the focus, and how often it got it back.
    git_focus: (bool, u64),
    /// Tabs closed in this window, for "Reopen closed tab".
    closed: Vec<ClosedTab>,
    next_pane_id: u64,
    drives: Vec<DriveInfo>,
    user: UserFolders,
    toasts: Vec<Toast>,
    pathbar: PathBar,
    actions: Vec<Action>,
    opts: Options,
    frames: u64,
    focus_search: bool,
    search_opts: search_ui::SearchOpts,
    /// Script fallback fonts loaded or being loaded (fonts::CJK etc.).
    fonts_requested: u8,
    ops: ops_ui::OpsState,
    preview: preview::PreviewState,
    props: Option<preview::Props>,
    thumbs: crate::thumbs::Thumbs,
    meta: crate::meta::MetaCache,
    gdrive: gdrive_ui::GDriveUi,
    watch: watch::FolderWatch,
    palette: palette::Palette,
    quicklook: quicklook::QuickLook,
    audio: crate::audio::Audio,
    dirsizes: crate::dirsize::DirSizes,
    compare: Option<compare::Compare>,
    sysicons: sysicons::SysIcons,
    settings_ui: settings_ui::SettingsUi,
    themes: themes_ui::ThemesUi,
    rules: rules_ui::RulesUi,
    /// Windows (settings, rules, …) open now, and whether they get the keys.
    windows_open: usize,
    window_keys: bool,
    update: crate::update::State,
    checksum: Option<tools_ui::ChecksumWin>,
    locks: Option<tools_ui::LocksWin>,
    diff: Option<tools_ui::DiffWin>,
    taskbar_last: Option<(u64, bool)>,
    ws: workspaces::Spaces,
    saved_search_name: String,
    /// The shelf (session only).
    shelf: Vec<PathBuf>,
    side_tree: sidetree::SideTree,
    device_icons: sidetree::DeviceIcons,
    net: places::NetState,
    /// The last refresh the user asked for (turns the button's arrow).
    refreshed: Option<Instant>,
    mem: memory_ui::MemState,
    dl: downloads_ui::DlState,
    remotes: remotes_ui::Remotes,
    update_manual: bool,
    /// Native main window handle (Windows; 0 until found).
    #[cfg_attr(not(windows), allow(dead_code))]
    hwnd: isize,
    /// Theme the title bar was last styled for (Windows).
    #[cfg_attr(not(windows), allow(dead_code))]
    titlebar_dark: Option<bool>,
    /// The dial (convert / tools) and its jobs.
    dial: dial_ui::DialState,
}

impl App {
    pub fn new(cc: &eframe::CreationContext<'_>, settings: Settings, opts: Options) -> Self {
        let ctx = cc.egui_ctx.clone();
        theme::install_fonts(&ctx);
        apply_style(&ctx, &settings);
        let (out, rx) = msg::channel(Some(ctx.clone()));
        spawn_drive_watcher(out.clone());
        std::thread::spawn(crate::fs::archive_view::clean_temp);
        {
            let out = out.clone();
            let _ = std::thread::Builder::new()
                .name("user-dirs".into())
                .spawn(move || out.send(Msg::UserFolders(platform::user_folders())));
        }
        let home = directories::BaseDirs::new()
            .map(|b| b.home_dir().to_path_buf())
            .unwrap_or_else(|| PathBuf::from("/"));
        let mut app = Self {
            ctx: ctx.clone(),
            settings,
            pick: Default::default(),
            nearby: Default::default(),
            settings_dirty: false,
            last_save: Instant::now(),
            saved_tabs: None,
            out: out.clone(),
            rx,
            tabs: Vec::new(),
            active: 0,
            git_focus: (true, 0),
            closed: Vec::new(),
            next_pane_id: 1,
            drives: Vec::new(),
            user: UserFolders::default(),
            toasts: Vec::new(),
            pathbar: PathBar::default(),
            actions: Vec::new(),
            opts,
            frames: 0,
            focus_search: false,
            search_opts: Default::default(),
            fonts_requested: 0,
            ops: ops_ui::OpsState::default(),
            preview: preview::PreviewState::default(),
            props: None,
            thumbs: crate::thumbs::Thumbs::default(),
            meta: crate::meta::MetaCache::default(),
            gdrive: gdrive_ui::GDriveUi::default(),
            watch: watch::FolderWatch::new(out.clone()),
            palette: palette::Palette::default(),
            quicklook: quicklook::QuickLook::default(),
            audio: crate::audio::Audio::default(),
            dirsizes: crate::dirsize::DirSizes::default(),
            compare: None,
            sysicons: sysicons::SysIcons::default(),
            settings_ui: settings_ui::SettingsUi::default(),
            themes: themes_ui::ThemesUi::default(),
            rules: Default::default(),
            windows_open: 0,
            window_keys: false,
            update: crate::update::State::Idle,
            checksum: None,
            locks: None,
            diff: None,
            taskbar_last: None,
            ws: Default::default(),
            saved_search_name: String::new(),
            refreshed: None,
            shelf: Vec::new(),
            side_tree: sidetree::SideTree::default(),
            device_icons: sidetree::DeviceIcons::default(),
            net: places::NetState::default(),
            mem: memory_ui::MemState::default(),
            dl: downloads_ui::DlState::default(),
            remotes: remotes_ui::Remotes::default(),
            update_manual: false,
            hwnd: 0,
            titlebar_dark: None,
            dial: dial_ui::DialState::default(),
        };
        app.memory_auto_changed();
        let picking = app.opts.pick.is_some();
        let pinned = if picking {
            Vec::new()
        } else {
            app.settings.pinned_tabs.clone()
        };
        for p in pinned {
            app.open_tab(Location::Folder(p), false);
            if let Some(t) = app.tabs.last_mut() {
                t.pinned = true;
            }
        }
        let pinned_n = app.tabs.len();
        if !picking {
            app.ws = workspaces::Spaces::load(&app.settings.workspaces, app.opts.start.is_none());
        }
        let space = if picking { None } else { app.ws.first() };
        let mut start_tabs: Vec<Location> = Vec::new();
        let mut select: Option<Box<str>> = None;
        if let Some(mut p) = app.opts.start.clone() {
            // A file: its folder, with the file selected.
            if p.is_file()
                && let (Some(d), Some(n)) = (p.parent(), p.file_name())
            {
                select = Some(n.to_string_lossy().into());
                p = d.to_path_buf();
            }
            start_tabs.push(Location::Folder(p));
        } else if let Some(s) = &space {
            app.add_space_tabs(s);
        } else if !app.settings.tabs.is_empty() && !picking {
            start_tabs.extend(app.settings.tabs.iter().cloned().map(Location::Folder));
            app.active = pinned_n + app.settings.active_tab.min(start_tabs.len() - 1);
        } else if let Some(p) = app.settings.last_folder.clone() {
            start_tabs.push(Location::Folder(p));
        } else {
            start_tabs.push(Location::Folder(home));
        }
        if app.opts.start.is_some() {
            app.active = pinned_n;
        }
        for loc in start_tabs {
            app.open_tab(loc, false);
        }
        app.active = app.active.min(app.tabs.len() - 1);
        if select.is_some() {
            app.pane_mut().pending_select = select.into_iter().collect();
        }
        #[cfg(windows)]
        if let Some(dir) = app.opts.start.clone().filter(|p| !picking && p.is_dir()) {
            let out = app.out.clone();
            platform::windows::select_from::listen(dir, move |v| {
                out.send(Msg::SelectHere(v));
            });
        }
        if picking {
            // The picker is a plain window: no IPC, update check or mounts.
            return app;
        }
        if app.settings.dual_at_start {
            app.toggle_dual();
        }
        if !app.opts.bench_startup {
            crate::ipc::serve(app.out.clone(), Msg::Ipc);
            if app.settings.check_updates {
                app.check_for_updates(false);
            }
        }
        // "Mount when Swift starts" (the user ticked it): detect, then mount.
        if (app.settings.gdrive.configured && app.settings.gdrive.mount_at_startup)
            || !app.settings.cloud_auto_mount.is_empty()
        {
            app.gdrive_detect(true);
        }
        app
    }

    fn new_pane(&mut self, loc: Location) -> Pane {
        let id = self.next_pane_id;
        self.next_pane_id += 1;
        let mut p = Pane::new(id, loc.clone(), &self.settings);
        let cloud = self.is_cloud_location(&loc);
        p.navigate(loc, false, &self.out, &self.settings, cloud);
        p
    }

    fn open_tab(&mut self, loc: Location, activate: bool) {
        let p = self.new_pane(loc);
        self.next_pane_id += 1;
        self.tabs.push(Tab {
            panes: vec![p],
            focus: 0,
            pinned: false,
            uid: self.next_pane_id,
        });
        if activate {
            self.active = self.tabs.len() - 1;
        }
    }

    fn close_tab(&mut self, i: usize) {
        if self.tabs.len() <= 1 || i >= self.tabs.len() || self.tabs[i].pinned {
            return;
        }
        let t = self.tabs.remove(i);
        self.retire_tab(t, i);
        if self.active >= self.tabs.len() || self.active > i {
            self.active = self.active.saturating_sub(1);
        }
    }

    /// A tab leaves the row: remember it, then free what it holds.
    fn retire_tab(&mut self, mut t: Tab, at: usize) {
        const KEEP: usize = 25;
        self.closed.push(ClosedTab {
            at,
            focus: t.focus,
            panes: t.panes.iter().map(|p| p.loc.clone()).collect(),
        });
        if self.closed.len() > KEEP {
            self.closed.remove(0);
        }
        for p in &mut t.panes {
            p.release();
        }
    }

    /// Ctrl+Shift+T: the tab closed last comes back where it was.
    fn reopen_tab(&mut self) {
        let Some(c) = self.closed.pop() else {
            self.toast(ToastKind::Info, "No closed tab to reopen");
            return;
        };
        let mut locs = c.panes.into_iter();
        let Some(first) = locs.next() else { return };
        self.open_tab(first, true);
        for l in locs {
            let p = self.new_pane(l);
            self.tabs[self.active].panes.push(p);
        }
        if let Some(mut t) = self.tabs.pop() {
            t.focus = c.focus.min(t.panes.len() - 1);
            let pinned = self.tabs.iter().filter(|t| t.pinned).count();
            let at = c.at.clamp(pinned, self.tabs.len());
            self.tabs.insert(at, t);
            self.active = at;
        }
        self.pathbar.editing = false;
    }

    /// Another Swift window showing `target` (at this place on the screen).
    fn spawn_window(&mut self, target: Option<PathBuf>, at: Option<egui::Pos2>) -> bool {
        let started = std::env::current_exe().and_then(|exe| {
            let mut c = std::process::Command::new(exe);
            if let Some(p) = at {
                c.arg(format!("--at={},{}", p.x.round(), p.y.round()));
            }
            if let Some(t) = target {
                c.arg(t);
            }
            c.spawn()
        });
        if let Err(e) = &started {
            self.toast(ToastKind::Error, format!("Could not open a window: {e}"));
        }
        started.is_ok()
    }

    fn tab(&self) -> &Tab {
        &self.tabs[self.active]
    }

    fn pane(&self) -> &Pane {
        self.tab().pane()
    }

    fn pane_mut(&mut self) -> &mut Pane {
        let a = self.active;
        self.tabs[a].pane_mut()
    }

    fn pane_by_id(&mut self, id: u64) -> Option<&mut Pane> {
        self.tabs
            .iter_mut()
            .flat_map(|t| t.panes.iter_mut())
            .find(|p| p.id == id)
    }

    /// Is this location on a cloud volume whose files must never be read
    /// implicitly (Google Drive virtual drive / rclone mount)?
    fn is_cloud_location(&self, loc: &Location) -> bool {
        let Some(p) = loc.path() else { return false };
        self.drives
            .iter()
            .filter(|d| d.kind == platform::DriveKind::Cloud && d.root.as_os_str().len() > 1)
            .any(|d| crate::fs::paths::is_within(p, &d.root))
    }

    fn navigate(&mut self, loc: Location) {
        let cloud = self.is_cloud_location(&loc);
        if let Some(p) = loc.path() {
            self.settings.push_recent_folder(p.to_path_buf());
            self.settings_dirty = true;
        }
        self.pathbar.editing = false;
        let (out, settings) = (self.out.clone(), &self.settings);
        let a = self.active;
        let from = self.tabs[a].pane().loc.clone();
        self.tabs[a]
            .pane_mut()
            .navigate(loc.clone(), true, &out, settings, cloud);
        self.sync_other(&from, &loc);
    }

    fn go_back(&mut self) {
        let drives = self.drives.clone();
        let out = self.out.clone();
        let a = self.active;
        let settings = &self.settings;
        self.tabs[a]
            .pane_mut()
            .go_back(&out, settings, |l| cloud_of(&drives, l));
    }

    fn go_forward(&mut self) {
        let drives = self.drives.clone();
        let out = self.out.clone();
        let a = self.active;
        let settings = &self.settings;
        self.tabs[a]
            .pane_mut()
            .go_forward(&out, settings, |l| cloud_of(&drives, l));
    }

    fn go_up(&mut self) {
        let drives = self.drives.clone();
        let out = self.out.clone();
        let a = self.active;
        let settings = &self.settings;
        let from = self.tabs[a].pane().loc.clone();
        self.tabs[a]
            .pane_mut()
            .go_up(&out, settings, |l| cloud_of(&drives, l));
        let to = self.tabs[a].pane().loc.clone();
        self.sync_other(&from, &to);
    }

    /// F5 and the refresh button: read what the pane shows again.
    fn refresh(&mut self) {
        self.refreshed = Some(Instant::now());
        if self.pane().loc == Location::Network {
            self.net.forget();
        }
        let out = self.out.clone();
        self.pane_mut().reload(&out, true);
    }

    pub fn toast(&mut self, kind: ToastKind, text: impl Into<String>) {
        let text = text.into();
        if self.toasts.iter().any(|t| t.text == text) {
            return;
        }
        self.toasts.push(Toast {
            kind,
            text,
            at: Instant::now(),
        });
        if self.toasts.len() > 5 {
            self.toasts.remove(0);
        }
    }

    fn pump(&mut self) {
        let mut changed: Vec<PathBuf> = Vec::new();
        while let Ok(m) = self.rx.try_recv() {
            match m {
                Msg::List {
                    pane,
                    generation,
                    ev,
                } => {
                    let out = self.out.clone();
                    if let Some(p) = self.pane_by_id(pane) {
                        p.on_list(generation, ev, &out);
                    }
                }
                Msg::Search {
                    pane,
                    generation,
                    ev,
                } => {
                    let out = self.out.clone();
                    if let Some(p) = self.pane_by_id(pane) {
                        p.on_search(generation, ev, &out);
                    }
                }
                Msg::Sorted {
                    pane,
                    generation,
                    order,
                } => {
                    if let Some(p) = self.pane_by_id(pane) {
                        p.on_sorted(generation, order);
                    }
                }
                Msg::Drives(d) => self.merge_drives(d),
                Msg::Capacity { root, total, free } => {
                    if let Some(d) = self.drives.iter_mut().find(|d| d.root == root) {
                        d.total = total;
                        d.free = free;
                        d.has_capacity = true;
                    }
                }
                Msg::UserFolders(u) => self.user = u,
                Msg::Fonts(fonts) => {
                    for (_, name, bytes) in fonts {
                        fonts::install(&self.ctx, name, bytes);
                    }
                }
                Msg::Completion {
                    generation,
                    input,
                    candidates,
                } => {
                    if generation == self.pathbar.generation
                        && self.pathbar.editing
                        && let Some((t, full)) =
                            crate::fs::paths::complete(&input, &candidates, self.pathbar.cycle)
                    {
                        self.pathbar.base = full.then_some(input);
                        self.pathbar.last = t.clone();
                        self.pathbar.text = t;
                        self.pathbar.request_focus = true;
                    }
                }
                Msg::MemoryInfo(u, a) => self.on_memory_info(u, a),
                Msg::MemoryCleaned(r) => self.on_memory_cleaned(r),
                Msg::Download(i) => self.on_download_ended(i),
                Msg::TorrentFiles(l) => self.add_torrent_files(&l),
                Msg::ThemeFiles(l) => self.add_theme_files(&l),
                Msg::Themes(l) => self.on_themes(l),
                Msg::Toast(k, t) => self.toast(k, t),
                Msg::Op(m) => self.on_op_msg(m),
                Msg::DefaultFm(now) => self.on_default_fm(now),
                Msg::GDrive(e) => self.on_gdrive_event(e),
                Msg::GDriveDetect { d, auto } => self.on_gdrive_detect(d, auto),
                Msg::GDriveConnected(r) => self.on_gdrive_connected(r),
                Msg::GDriveSignedOut(r) => self.on_gdrive_signed_out(r),
                Msg::QuickLook { generation, data } => self.on_quicklook(generation, data),
                Msg::Dups {
                    pane,
                    generation,
                    sets,
                } => {
                    if let Some(p) = self.pane_by_id(pane) {
                        p.on_dups(generation, sets);
                    }
                }
                Msg::Tagged {
                    pane,
                    generation,
                    entries,
                    dirs,
                } => {
                    let out = self.out.clone();
                    if let Some(p) = self.pane_by_id(pane) {
                        p.on_tagged(generation, entries, dirs, &out);
                    }
                }
                Msg::Recycle {
                    pane,
                    generation,
                    result,
                } => {
                    let out = self.out.clone();
                    if let Some(p) = self.pane_by_id(pane) {
                        p.on_recycle(generation, result, &out);
                    }
                }
                Msg::Preview { generation, data } => self.on_preview(generation, data),
                Msg::Props { generation, info } => self.on_props(generation, info),
                Msg::Git {
                    pane,
                    generation,
                    info,
                } => self.on_git(pane, generation, info),
                Msg::Shapes {
                    pane,
                    generation,
                    found,
                } => self.on_shapes(pane, generation, found),
                Msg::Column {
                    pane,
                    generation,
                    dir,
                    items,
                } => self.on_column(pane, generation, dir, items),
                Msg::Changed(dirs) => changed.extend(dirs),
                Msg::Rules(v, plan) => self.on_rules(v, plan),
                Msg::GoTo(p) => self.navigate(Location::Folder(p)),
                Msg::Ipc(r) => self.on_ipc(r),
                #[cfg(windows)]
                Msg::SelectHere(paths) => {
                    let here = self.opts.start.clone();
                    let p = self.pane_mut();
                    // Not if the user went somewhere else meanwhile.
                    if p.path().is_some() && p.path() == here.as_deref() {
                        p.pending_select = paths
                            .iter()
                            .filter_map(|x| x.file_name())
                            .map(|n| n.to_string_lossy().into())
                            .collect();
                        // The list is usually there already.
                        p.rows_dirty = true;
                    }
                }
                Msg::Update(s) => self.on_update(s),
                Msg::Remote(n, e) => self.on_remote_event(n, e),
                Msg::RemoteConnected => self.on_remote_connected(),
                Msg::OpenPath(p) => self.open_file(p),
            }
        }
        if !changed.is_empty() {
            for d in &changed {
                self.dirsizes.invalidate(d);
            }
            self.rules_changed(&changed);
            self.refresh_dirs(&changed, true);
            self.side_tree
                .changed(&self.ctx, &changed, self.settings.show_hidden);
        }
        self.request_fonts();
    }

    /// Load fallback fonts for scripts that appear in visible listings.
    fn request_fonts(&mut self) {
        let mut need = 0u8;
        for t in &mut self.tabs {
            for p in &mut t.panes {
                let from = p.scripts_scanned;
                if from < p.list.len() {
                    for e in &p.list.entries[from..] {
                        need |= fonts::scripts_of(&e.name);
                    }
                    p.scripts_scanned = p.list.len();
                }
            }
        }
        let missing = need & !self.fonts_requested;
        if missing == 0 {
            return;
        }
        self.fonts_requested |= missing;
        let out = self.out.clone();
        let _ = std::thread::Builder::new()
            .name("fonts".into())
            .spawn(move || out.send(Msg::Fonts(fonts::load(missing))));
    }

    pub(super) fn toggle_dual(&mut self) {
        let a = self.active;
        if self.tabs[a].panes.len() > 1 {
            self.remember_other_pane();
            let mut p = self.tabs[a].panes.remove(1);
            p.release();
            self.tabs[a].focus = 0;
        } else {
            // The second pane opens where it was last time (if that folder
            // still exists), else in the same folder as the first.
            let loc = match self.settings.dual_other.clone() {
                Some(p) if p.is_dir() => Location::Folder(p),
                _ => self.tabs[a].pane().loc.clone(),
            };
            let p = self.new_pane(loc);
            self.tabs[a].panes.push(p);
            self.tabs[a].focus = 1;
        }
    }

    /// Store the second pane's folder for next time.
    fn remember_other_pane(&mut self) {
        let a = self.active;
        if let Some(p) = self.tabs[a].panes.get(1).and_then(|p| p.path()) {
            self.settings.dual_other = Some(p.to_path_buf());
            self.settings_dirty = true;
        }
    }

    /// "Open in other pane": show `loc` in the pane that isn't focused,
    /// turning dual pane on first if needed. Focus stays where it is.
    pub(super) fn open_in_other_pane(&mut self, loc: Location) {
        let a = self.active;
        if self.tabs[a].panes.len() < 2 {
            let p = self.new_pane(loc);
            self.tabs[a].panes.push(p);
            return; // focus stays on the first pane
        }
        let other = 1 - self.tabs[a].focus.min(1);
        let cloud = self.is_cloud_location(&loc);
        let out = self.out.clone();
        self.tabs[a].panes[other].navigate(loc, true, &out, &self.settings, cloud);
    }

    pub(super) fn toggle_preview(&mut self) {
        self.settings.preview_open = !self.settings.preview_open;
        self.settings_dirty = true;
    }

    /// Refresh every pane showing one of `dirs`.
    /// `keep_search`: search results are up to date already.
    fn refresh_dirs(&mut self, dirs: &[PathBuf], keep_search: bool) {
        let out = self.out.clone();
        for t in &mut self.tabs {
            for p in &mut t.panes {
                p.columns.changed(dirs);
                let open = match &p.loc {
                    Location::Archive { file, .. } => Some(file.as_path()),
                    l => l.path(),
                };
                if let Some(path) = open
                    && dirs.iter().any(|d| crate::fs::paths::same_path(d, path))
                    && !(keep_search && p.search.is_some())
                {
                    p.reload(&out, true);
                }
            }
        }
    }

    fn merge_drives(&mut self, mut d: Vec<DriveInfo>) {
        for nd in &mut d {
            if let Some(old) = self.drives.iter().find(|o| o.root == nd.root) {
                nd.total = old.total;
                nd.free = old.free;
                nd.has_capacity = old.has_capacity;
            }
        }
        self.drives = d;
    }

    fn handle_actions(&mut self, ctx: &egui::Context) {
        let actions = std::mem::take(&mut self.actions);
        for a in actions {
            match a {
                Action::SortBy(k) => {
                    let out = self.out.clone();
                    let p = self.pane_mut();
                    p.sort.click(k);
                    p.resort(&out);
                    self.remember_view();
                }
                Action::SortThen(k) => {
                    let out = self.out.clone();
                    let p = self.pane_mut();
                    p.sort.click_then(k);
                    p.resort(&out);
                    self.remember_view();
                }
                Action::NoSortThen => {
                    let out = self.out.clone();
                    let p = self.pane_mut();
                    p.sort = crate::model::SortSpec::by(p.sort.key, p.sort.ascending);
                    p.resort(&out);
                    self.remember_view();
                }
                Action::OpenEntry { pane, idx } => self.open_entry(pane, idx),
                Action::OpenInNewTab { pane, idx } => {
                    let path = self.pane_by_id(pane).and_then(|p| p.list.path_of(idx));
                    if let Some(path) = path {
                        self.open_tab(Location::Folder(path), false);
                    }
                }
                Action::Navigate(loc) => self.navigate(loc),
                Action::Reveal { dir, name } => {
                    self.navigate(Location::Folder(dir));
                    self.pane_mut().pending_select = name.into_iter().collect();
                }
                Action::OpenOther(loc) => self.open_in_other_pane(loc),
                Action::Cmd(c) => self.run_cmd(ctx, c),
                a @ (Action::ContextMenu { .. }
                | Action::StartDrag { .. }
                | Action::DropZone { .. }
                | Action::RenameEditor { .. }) => self.ops_action(ctx, a),
            }
        }
        self.ops_overlays(ctx);
    }

    /// A view, sort or grouping changed in the focused pane. Shared views
    /// (default): make it the view of every folder, open panes included.
    /// Per-folder views: remember it for this folder only.
    fn remember_view(&mut self) {
        let (path, view, sort, group) = {
            let p = self.pane();
            let Some(path) = p.path() else { return };
            (path.to_path_buf(), p.view, p.sort, p.group)
        };
        self.settings_dirty = true;
        let downloads = platform::downloads_folder();
        if self.settings.has_own_view(&path, downloads) {
            self.settings.remember_folder_view(&path, view, sort, group);
            return;
        }
        self.settings.default_view = view;
        self.settings.default_sort = sort;
        self.settings.default_group = group;
        let out = self.out.clone();
        for t in &mut self.tabs {
            for p in &mut t.panes {
                let shared = p
                    .path()
                    .is_some_and(|f| !self.settings.has_own_view(f, downloads));
                if !shared || p.search.is_some() {
                    continue;
                }
                let resort = p.sort != sort;
                p.view = view;
                p.sort = sort;
                if p.group != group {
                    p.group = group;
                    p.collapsed.clear();
                }
                p.rows_dirty = true;
                if resort {
                    p.resort(&out);
                }
            }
        }
    }

    fn open_entry(&mut self, pane: u64, idx: u32) {
        let Some(p) = self.pane_by_id(pane) else {
            return;
        };
        if p.loc == Location::RecycleBin {
            return; // items in the bin are restored, not opened
        }
        let Some(e) = p.list.entries.get(idx as usize) else {
            return;
        };
        let is_dir = e.is_dir();
        let name = e.name.to_string();
        // Inside an archive: folders navigate, files are extracted to a
        // temporary folder and opened from there.
        if let Location::Archive { file, inner } = p.loc.clone() {
            if is_dir {
                let inner = if inner.is_empty() {
                    name
                } else {
                    format!("{inner}/{name}")
                };
                self.navigate(Location::Archive { file, inner });
            } else {
                let out = self.out.clone();
                let _ = std::thread::Builder::new()
                    .name("archive-open".into())
                    .spawn(move || {
                        match crate::fs::archive_view::extract_for_open(&file, &inner, &name) {
                            Ok(t) => out.send(Msg::OpenPath(t)),
                            Err(e) => out.send(Msg::Toast(ToastKind::Error, e)),
                        };
                    });
            }
            return;
        }
        let Some(path) = p.list.path_of(idx) else {
            return;
        };
        if is_dir {
            self.navigate(Location::Folder(path));
        } else if matches!(
            crate::fs::archive_view::kind_of(&path),
            Some(ArchiveKind::Zip | ArchiveKind::Tar)
        ) {
            // Zip files open like folders (as in Explorer).
            self.navigate(Location::Archive {
                file: path,
                inner: String::new(),
            });
        } else {
            self.open_file(path);
        }
    }

    /// Open a file in its default app (on a worker: never blocks the UI).
    fn open_file(&mut self, path: PathBuf) {
        if self.opts.pick.is_some() {
            // Picking for the browser: opening a file chooses it.
            self.pick_confirm(Some(path));
            return;
        }
        if self.settings.downloads
            && crate::model::ext_of(&path.to_string_lossy()).eq_ignore_ascii_case("torrent")
            && path.is_absolute()
        {
            match self.add_download(&path.to_string_lossy()) {
                Ok(()) => self.open_tab(Location::Downloads, true),
                Err(e) => self.toast(ToastKind::Error, e),
            }
            return;
        }
        self.settings.push_recent_file(path.clone());
        self.settings_dirty = true;
        let out = self.out.clone();
        let _ = std::thread::Builder::new()
            .name("open".into())
            .spawn(move || {
                // A shortcut to a folder opens the folder here.
                #[cfg(windows)]
                if crate::model::ext_of(&path.to_string_lossy()).eq_ignore_ascii_case("lnk") {
                    crate::platform::com_init();
                    if let Some(t) = platform::windows::shell::resolve_lnk(&path)
                        && t.is_dir()
                    {
                        out.send(Msg::GoTo(t));
                        return;
                    }
                }
                if let Err(e) = opener::open(&path) {
                    out.send(Msg::Toast(
                        ToastKind::Error,
                        format!("Could not open {}: {e}", crate::fs::paths::display(&path)),
                    ));
                }
            });
    }

    fn save_settings(&mut self, force: bool) {
        if self.opts.pick.is_some() {
            return; // the picker never changes the saved session
        }
        if !self.settings_dirty && !force {
            return;
        }
        self.capture_session();
        let (text, turn) = (self.settings.to_toml(), crate::settings::turn());
        self.settings_dirty = false;
        self.last_save = Instant::now();
        self.saved_tabs = Some(self.tabs_hash());
        let space = self.space_snapshot();
        if force {
            let _ = crate::settings::save_blocking(&text, turn);
            let _ = space.save();
        } else {
            let out = self.out.clone();
            let _ = std::thread::Builder::new()
                .name("save".into())
                .spawn(move || {
                    let done = crate::settings::save_blocking(&text, turn).and(space.save());
                    if let Err(e) = done {
                        out.send(Msg::Toast(
                            ToastKind::Error,
                            format!("Could not save settings: {e}"),
                        ));
                    }
                });
        }
    }

    /// Look for a new version in the background. `manual`: the user asked,
    /// so report "up to date" and problems too.
    fn check_for_updates(&mut self, manual: bool) {
        if self.update.busy() {
            return;
        }
        self.update = crate::update::State::Checking;
        self.update_manual = manual;
        let out = self.out.clone();
        let _ = std::thread::Builder::new()
            .name("update".into())
            .spawn(move || {
                out.send(Msg::Update(crate::update::check_any()));
            });
    }

    /// Pull, build and get ready to restart (only on the user's click).
    fn run_update(&mut self) {
        if self.update.busy() {
            return;
        }
        self.update = crate::update::State::Working("Starting…".into());
        self.update_manual = true;
        let out = self.out.clone();
        let _ = std::thread::Builder::new()
            .name("update".into())
            .spawn(move || {
                let o2 = out.clone();
                let progress = move |s: String| {
                    o2.send(Msg::Update(crate::update::State::Working(s)));
                };
                let r = crate::update::update_any(&progress);
                out.send(Msg::Update(r));
            });
    }

    fn on_update(&mut self, s: crate::update::State) {
        use crate::update::State;
        match &s {
            State::UpToDate if self.update_manual => {
                self.toast(ToastKind::Info, "Swift is up to date");
            }
            State::Available(c)
                if self.update_manual || !matches!(self.update, State::Available(_)) =>
            {
                self.toast(
                    ToastKind::Info,
                    if c.len() == 1 && c[0].starts_with("Swift ") {
                        format!("{} is available. Click Update in the tab bar.", c[0])
                    } else {
                        format!(
                            "Update available ({}). Click Update in the tab bar.",
                            crate::update::changes(c.len())
                        )
                    },
                );
            }
            State::Ready(_) => self.toast(
                ToastKind::Info,
                "Update built. Click Restart in the tab bar.",
            ),
            State::Failed(e) if self.update_manual => self.toast(ToastKind::Error, e.clone()),
            State::Unavailable(e) if self.update_manual => self.toast(ToastKind::Info, e.clone()),
            _ => {}
        }
        // Background check problems stay quiet (shown in Settings only).
        self.update = s;
    }

    /// Save, start the new build, close this window.
    fn restart_into(&mut self, exe: &Path) {
        self.save_settings(true);
        match std::process::Command::new(exe).spawn() {
            // Stay until the new window is there and in front. Otherwise
            // Windows puts some other window there in the meantime.
            #[cfg(windows)]
            Ok(c) => {
                let ctx = self.ctx.clone();
                let _ = std::thread::Builder::new()
                    .name("restart".into())
                    .spawn(move || {
                        platform::windows::helpers::front_when_open(c.id());
                        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                        ctx.request_repaint();
                    });
            }
            #[cfg(not(windows))]
            Ok(_) => self.ctx.send_viewport_cmd(egui::ViewportCommand::Close),
            Err(e) => self.toast(
                ToastKind::Error,
                format!("Could not start the new version: {e}"),
            ),
        }
    }

    /// Mirror copy/move progress on the taskbar button (Windows).
    fn taskbar_tick(&mut self) {
        use std::sync::atomic::Ordering::Relaxed;
        let (mut done, mut total, mut paused) = (0u64, 0u64, false);
        for op in &self.ops.running {
            let p = &op.progress;
            done += p.done_bytes.load(Relaxed);
            total += p.total_bytes.load(Relaxed);
            paused |= p.paused.load(Relaxed);
        }
        if self.ops.running.is_empty() {
            (done, total) = self.dl.progress();
        }
        let state = (total > 0).then_some((done, total));
        // Only call into the shell when it changes by a visible step.
        let key = state.map(|(d, t)| (d * 200 / t.max(1), paused));
        if key == self.taskbar_last {
            return;
        }
        self.taskbar_last = key;
        #[cfg(windows)]
        platform::windows::shell::taskbar_progress(self.hwnd, state, paused);
    }

    /// Requests from other apps (see `ipc.rs`).
    fn on_ipc(&mut self, r: crate::ipc::Request) {
        let ctx = self.ctx.clone();
        use crate::ipc::{Request, Snapshot, state_json};
        match r {
            Request::State(tx) => {
                let p = self.pane();
                let focused = p.focused_entry().and_then(|i| p.list.path_of(i));
                let snap = Snapshot {
                    folder: p.path().map(Path::to_path_buf),
                    focused,
                    selected: p.selected_paths(),
                    hwnd: self.hwnd,
                };
                let _ = tx.send(state_json(&snap));
            }
            Request::Open { path, new_tab } => {
                let (dir, select) = if path.is_dir() {
                    (path, None)
                } else {
                    match (path.parent(), path.file_name()) {
                        (Some(d), Some(n)) => {
                            (d.to_path_buf(), Some(n.to_string_lossy().into_owned()))
                        }
                        _ => return,
                    }
                };
                if new_tab {
                    self.open_tab(Location::Folder(dir), true);
                } else {
                    self.navigate(Location::Folder(dir));
                }
                if let Some(n) = select {
                    self.pane_mut().pending_select = vec![n.into()];
                }
                ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
                ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
            }
            Request::Home => {
                self.open_tab(Location::Home, true);
                ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
                ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
            }
            Request::Paths(tx) => {
                let p = self.pane();
                let _ = tx.send((p.path().map(Path::to_path_buf), p.selected_paths()));
            }
            Request::Download(url, tx) => {
                let r = self.add_download(&url);
                if r.is_ok() {
                    self.toast(ToastKind::Info, "Downloading with Swift");
                }
                let _ = tx.send(r);
            }
            Request::Restart(tx) => {
                let busy = !self.ops.running.is_empty() || self.converting();
                if !busy && let Ok(exe) = std::env::current_exe() {
                    self.restart_into(&exe);
                }
                let _ = tx.send(!busy);
            }
            Request::Quit(tx) => {
                // Never cut a copy or conversion short.
                let busy = !self.ops.running.is_empty() || self.converting();
                if !busy {
                    self.save_settings(true);
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                }
                let _ = tx.send(!busy);
            }
        }
    }

    /// Text copied in egui (Ctrl+C in a text field, Copy buttons) goes to
    /// the system clipboard through Swift's own clipboard: eframe is built
    /// without its clipboard feature, so it would otherwise be dropped.
    fn forward_copies(&mut self, ctx: &egui::Context) {
        let mut copied = None;
        ctx.output_mut(|o| {
            o.commands.retain(|c| match c {
                egui::OutputCommand::CopyText(t) => {
                    copied = Some(t.clone());
                    false
                }
                _ => true,
            });
        });
        if let Some(t) = copied.filter(|t| !t.is_empty()) {
            self.clip().set_text(t);
        }
    }

    fn tabs_hash(&self) -> u64 {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        self.active.hash(&mut h);
        for t in &self.tabs {
            t.pinned.hash(&mut h);
            t.focus.hash(&mut h);
            for p in &t.panes {
                std::mem::discriminant(&p.loc).hash(&mut h);
                p.path().hash(&mut h);
            }
        }
        h.finish()
    }

    fn capture_session(&mut self) {
        let pinned = self.tabs.iter().filter(|t| t.pinned).count();
        self.settings.pinned_tabs = self
            .tabs
            .iter()
            .filter(|t| t.pinned)
            .filter_map(|t| t.pane().path().map(Path::to_path_buf))
            .collect();
        self.settings.tabs = self
            .tabs
            .iter()
            .filter(|t| !t.pinned)
            .filter_map(|t| t.pane().path().map(Path::to_path_buf))
            .collect();
        self.settings.active_tab = self.active.saturating_sub(pinned);
        self.settings.last_folder = self.pane().path().map(Path::to_path_buf);
        if let Some(p) = self.tabs[self.active].panes.get(1).and_then(|p| p.path()) {
            self.settings.dual_other = Some(p.to_path_buf());
        }
    }

    fn status_bar(&mut self, ui: &mut Ui) {
        let p = self.tab().pane();
        let pal = theme::pal(ui);
        ui.style_mut().override_font_id = Some(egui::FontId::proportional(12.0));
        ui.visuals_mut().override_text_color = Some(pal.text2);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 16.0;
            let n = p
                .rows
                .iter()
                .filter(|r| matches!(r, crate::model::Row::Item(_)))
                .count();
            ui.label(if n == 1 {
                "1 item".to_string()
            } else {
                format!("{} items", crate::util::fmt_count(n))
            });
            if !p.sel.is_empty() {
                let (bytes, files) = p.selected_size();
                let mut s = format!("{} selected", crate::util::fmt_count(p.sel.len()));
                if files > 0 {
                    s.push_str(&format!("  {}", crate::util::fmt_size(bytes)));
                }
                ui.label(s);
            }
            if p.search.is_none() {
                self.git_status_label(ui);
            }
            if p.search.is_some() {
                self.search_status(ui);
            } else if p.loading {
                ui.add(egui::Spinner::new().size(12.0));
                ui.label(if p.is_slow() {
                    "Waiting for slow drive…"
                } else {
                    "Loading…"
                });
            } else if let Some(ms) = p.load_ms {
                ui.weak(format!("listed in {ms} ms"));
            }
        });
    }

    fn central(&mut self, ui: &mut Ui) {
        let pal = theme::pal(ui);
        let a = self.active;
        let n = self.tabs[a].panes.len();
        let mut full = ui.available_rect_before_wrap();
        let d = design::now();
        let gap = if d.flat() { 6.0 } else { f32::from(d.gap) };
        if self.opts.pick.is_some() {
            let bar = Rect::from_min_max(
                egui::pos2(full.left(), full.bottom() - self.pick_height()),
                full.max,
            );
            full.max.y = bar.top() - gap;
            self.pick_bar(ui, bar);
        }
        // Dual pane: the F3…F8 bar along the bottom.
        if n > 1 && self.settings.fkey_bar {
            let bar = Rect::from_min_max(
                egui::pos2(full.left(), full.bottom() - commander::BAR_H),
                full.max,
            );
            full.max.y = bar.top() - gap;
            self.fkey_bar(ui, bar);
        }
        let rects = self.pane_rects(ui, full, n, gap);
        let focus_rect = rects.get(self.tabs[a].focus).copied();
        for (i, r) in rects.into_iter().enumerate() {
            let focused = self.tabs[a].focus == i;
            let mut corner = CornerRadius::same(d.pane);
            if d.inner_bar && n == 1 {
                // The command bar above is the panel's top.
                (corner.nw, corner.ne) = (0, 0);
            }
            if d.flat() {
                // Panels touch: only the lines between them.
                let line = d.pane_line(&pal);
                ui.painter().rect_filled(r, corner, d.list_fill(&pal));
                ui.painter().vline(r.left(), r.y_range(), line);
                ui.painter().vline(r.right() - 0.5, r.y_range(), line);
                ui.painter().hline(r.x_range(), r.top(), line);
            } else {
                ui.painter().rect(
                    r,
                    corner,
                    d.list_fill(&pal),
                    d.pane_line(&pal),
                    egui::StrokeKind::Inside,
                );
            }
            // Dual pane: the focused pane's outline fades in.
            let f = fx::fade(ui.ctx(), fx::id(("pane-focus", i)), n > 1 && focused, 0.18);
            if f > 0.0 {
                ui.painter().rect_stroke(
                    r,
                    corner,
                    egui::Stroke::new(1.5, pal.accent.gamma_multiply(f)),
                    egui::StrokeKind::Inside,
                );
            }
            let mut child = ui.new_child(egui::UiBuilder::new().max_rect(r).id_salt(("pane", i)));
            child.set_clip_rect(r.shrink(1.0));
            // Clicking anywhere in a pane focuses it.
            // (The pane's full rect: a fresh child Ui's min_rect is still
            // empty here, so ui_contains_pointer() was always false.)
            if child.rect_contains_pointer(r) && child.input(|i| i.pointer.any_pressed()) {
                self.tabs[a].focus = i;
            }
            child.spacing_mut().item_spacing.y = 0.0;
            // Dual pane: a slim title per pane (the commands are above).
            let top = if n > 1 {
                let title = self.tabs[a].panes[i].loc.title();
                theme::panel_header(&mut child, Some(icons::Glyph::Details), &title, |_| {})
                    .bottom()
            } else {
                r.top()
            };
            let body = Rect::from_min_max(egui::pos2(r.left(), top), r.max);
            let mut inner = child.new_child(egui::UiBuilder::new().max_rect(body));
            self.pane_ui(&mut inner, a, i, focused || n == 1);
        }
        if let Some(r) = focus_rect {
            let ctx = ui.ctx().clone();
            self.selection_bar(&ctx, r);
        }
    }

    fn pane_ui(&mut self, ui: &mut Ui, tab: usize, idx: usize, focused: bool) {
        let show_hidden = self.settings.show_hidden;
        let show_system = self.settings.show_system;
        let show_ext = self.settings.show_extensions;
        let only = self.pick_only();
        let renaming = ops_ui::renaming_in(&mut self.ops, &self.tabs[tab].panes[idx]);
        let cut_set = &self.ops.cut;
        let pane = &mut self.tabs[tab].panes[idx];
        let is_search = pane.search.is_some();
        if pane.only != only {
            pane.only = only;
            pane.rows_dirty = true;
        }
        // Search already filtered hidden files at the walker.
        pane.rebuild_rows(show_hidden || is_search, show_system);
        match pane.loc.clone() {
            Location::Folder(_)
            | Location::RecycleBin
            | Location::Gallery
            | Location::Archive { .. }
            | Location::Tagged(_) => {
                let recycle = pane.loc == Location::RecycleBin;
                if recycle {
                    let n = pane.list.len();
                    let sel = pane.sel.len();
                    ui.add_space(6.0);
                    ui.horizontal(|ui| {
                        ui.add_space(8.0);
                        if ui
                            .add_enabled(sel > 0, egui::Button::new("Restore selected"))
                            .clicked()
                        {
                            self.actions.push(Action::Cmd(ops_ui::Cmd::Restore));
                        }
                        if ui
                            .add_enabled(n > 0, egui::Button::new("Empty Recycle Bin"))
                            .clicked()
                        {
                            self.actions.push(Action::Cmd(ops_ui::Cmd::EmptyBin));
                        }
                    });
                    ui.add_space(2.0);
                }
                let local = self.tabs[tab].panes[idx]
                    .path()
                    .is_some_and(|p| self.is_local(p));
                let pane = &mut self.tabs[tab].panes[idx];
                let type_name =
                    |e: &crate::model::Entry| crate::model::type_name(&e.name, e.is_dir());
                let ctx = ui.ctx().clone();
                let meta = &mut self.meta;
                let mut meta_text = |pane: &Pane, i: u32, col: crate::settings::Column| {
                    use crate::model::flags;
                    let e = pane.list.entries.get(i as usize)?;
                    if e.flags & (flags::CLOUD | flags::DIR | flags::ERR) != 0 {
                        return None;
                    }
                    let path = pane.list.path_of(i)?;
                    meta.get(&ctx, &path, e.mtime)?.text(col)
                };
                let thumbs = &mut self.thumbs;
                let sysicons = &mut self.sysicons;
                // Asked for by the list and by the columns beside it.
                let sysicons = std::cell::RefCell::new(sysicons);
                let mut draw_icon =
                    |p: &egui::Painter, r: Rect, pane: &Pane, i: u32, large: bool| {
                        draw_thumb(thumbs, &ctx, p, r, pane, i, large)
                            || draw_sysicon(&mut sysicons.borrow_mut(), &ctx, p, r, pane, i, large)
                    };
                let mut draw_side =
                    |p: &egui::Painter, r: Rect, e: &crate::model::Entry, path: &Path| {
                        draw_sysicon_of(&mut sysicons.borrow_mut(), &ctx, p, r, e, path, false)
                    };
                let cut = |p: &Pane, i: u32| {
                    !cut_set.is_empty() && p.list.path_of(i).is_some_and(|x| cut_set.contains(&x))
                };
                // Folder sizes: local drives only (never network / cloud).
                let sizes_ok = !pane.cloud_volume && !recycle && local;
                let dirsizes = &mut self.dirsizes;
                let ctx2 = ui.ctx().clone();
                let mut dir_size = |p: &Pane, i: u32| {
                    if !sizes_ok {
                        return view::DirSize::Blank;
                    }
                    match p.list.path_of(i) {
                        Some(path) => match dirsizes.get(&ctx2, &path) {
                            Some(s) => view::DirSize::Bytes(s.bytes),
                            None => view::DirSize::Pending,
                        },
                        None => view::DirSize::Blank,
                    }
                };
                let compare = &self.compare;
                let mark = |p: &Pane, i: u32| {
                    compare::compare_mark(compare, p, i).or_else(|| {
                        p.list
                            .path_of(i)
                            .and_then(|x| crate::tags::tag_of(&x))
                            .map(crate::tags::color)
                    })
                };
                let mut cx = view::ViewCtx {
                    dir_size: &mut dir_size,
                    mark: &mark,
                    columns: &mut self.settings.columns,
                    show_ext,
                    focused,
                    is_search: is_search || recycle || matches!(pane.loc, Location::Tagged(_)),
                    recycle,
                    type_name: &type_name,
                    meta_text: &mut meta_text,
                    draw_icon: &mut draw_icon,
                    draw_side: &mut draw_side,
                    renaming,
                    cut: &cut,
                };
                view::show(ui, pane, &mut cx, &mut self.actions);
            }
            Location::Home => self.home_ui(ui),
            Location::ThisPc => self.this_pc_ui(ui),
            Location::Network => self.network_ui(ui),
            Location::Memory => self.memory_ui(ui),
            Location::Downloads => self.downloads_ui(ui),
            Location::Duplicates(..) => {
                let pane = &mut self.tabs[tab].panes[idx];
                if let Some(paths) = dupes_ui::show(ui, pane, &mut self.actions) {
                    // Drop them from the view now; the bin keeps them.
                    if let Some(sets) = &pane.dups {
                        let gone: std::collections::HashSet<&PathBuf> = paths.iter().collect();
                        let left: Vec<crate::fs::dupes::DupSet> = sets
                            .iter()
                            .map(|s| crate::fs::dupes::DupSet {
                                size: s.size,
                                folders: s.folders,
                                files: s
                                    .files
                                    .iter()
                                    .filter(|(p, _)| !gone.contains(p))
                                    .cloned()
                                    .collect(),
                            })
                            .filter(|s| s.files.len() > 1)
                            .collect();
                        pane.dups = Some(std::sync::Arc::new(left));
                    }
                    pane.dup_checked.clear();
                    self.trash_paths(paths);
                }
            }
            Location::DiskUsage(_) => {
                let pane = &mut self.tabs[tab].panes[idx];
                treemap::show(ui, pane, &mut self.actions);
            }
        }
    }

    fn home_ui(&mut self, ui: &mut Ui) {
        let pal = theme::pal(ui);
        let mut open_file: Option<PathBuf> = None;
        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                egui::Frame::new()
                    .inner_margin(egui::Margin::symmetric(18, 14))
                    .show(ui, |ui| {
                        ui.label(
                            egui::RichText::new("Home")
                                .font(theme::semibold(24.0))
                                .color(pal.text),
                        );
                        ui.add_space(14.0);
                        home_section(ui, &pal, "Quick access");
                        let mut tiles: Vec<(String, PathBuf)> = self
                            .settings
                            .pinned
                            .iter()
                            .map(|p| (Location::Folder(p.clone()).title(), p.clone()))
                            .collect();
                        for (name, p) in self.user.list() {
                            if !tiles.iter().any(|(_, t)| *t == p) {
                                tiles.push((name.to_string(), p));
                            }
                        }
                        ui.horizontal_wrapped(|ui| {
                            ui.spacing_mut().item_spacing = egui::vec2(10.0, 10.0);
                            for (name, p) in tiles {
                                let (r, resp) = ui.allocate_exact_size(
                                    egui::vec2(176.0, 64.0),
                                    egui::Sense::click(),
                                );
                                let hovered = resp.hovered();
                                ui.painter().rect(
                                    r,
                                    CornerRadius::same(theme::card_radius()),
                                    design::now().field_fill(&pal, hovered),
                                    egui::Stroke::new(
                                        1.0,
                                        if hovered {
                                            pal.field_stroke
                                        } else {
                                            pal.card_stroke
                                        },
                                    ),
                                    egui::StrokeKind::Inside,
                                );
                                design::now().place_icon(
                                    ui.painter(),
                                    Rect::from_min_size(
                                        egui::pos2(r.left() + 14.0, r.center().y - 15.0),
                                        egui::vec2(30.0, 30.0),
                                    ),
                                    art::user_folder(&name),
                                    &pal,
                                );
                                let tx = r.left() + 54.0;
                                view::paint_text(
                                    ui.painter(),
                                    Rect::from_min_max(
                                        egui::pos2(tx, r.top() + 12.0),
                                        egui::pos2(r.right() - 10.0, r.center().y + 2.0),
                                    ),
                                    &name,
                                    theme::semibold(14.0),
                                    pal.text,
                                    false,
                                );
                                view::paint_text(
                                    ui.painter(),
                                    Rect::from_min_max(
                                        egui::pos2(tx, r.center().y + 2.0),
                                        egui::pos2(r.right() - 10.0, r.bottom() - 10.0),
                                    ),
                                    &crate::fs::paths::display(&p),
                                    egui::FontId::proportional(12.0),
                                    pal.text3,
                                    false,
                                );
                                let resp = resp.on_hover_text(crate::fs::paths::display(&p));
                                if resp.clicked() {
                                    self.actions.push(Action::Navigate(Location::Folder(p)));
                                }
                            }
                        });
                        ui.add_space(22.0);
                        home_section(ui, &pal, "Recent folders");
                        if self.settings.recent_folders.is_empty() {
                            ui.label(
                                egui::RichText::new("Folders you open appear here.")
                                    .color(pal.text3),
                            );
                        }
                        for p in self.settings.recent_folders.iter().take(8) {
                            let name = Location::Folder(p.clone()).title();
                            if home_row(ui, &pal, None, &name, &crate::fs::paths::display(p)) {
                                self.actions
                                    .push(Action::Navigate(Location::Folder(p.clone())));
                            }
                        }
                        ui.add_space(22.0);
                        home_section(ui, &pal, "Recent files");
                        if self.settings.recent_files.is_empty() {
                            ui.label(
                                egui::RichText::new("Files you open from Swift appear here.")
                                    .color(pal.text3),
                            );
                        }
                        for p in self.settings.recent_files.iter().take(20) {
                            let name = p
                                .file_name()
                                .map(|n| n.to_string_lossy().into_owned())
                                .unwrap_or_default();
                            let ext = p
                                .extension()
                                .map(|e| e.to_string_lossy().into_owned())
                                .unwrap_or_default();
                            let folder = p
                                .parent()
                                .map(crate::fs::paths::display)
                                .unwrap_or_default();
                            if home_row(ui, &pal, Some(&ext), &name, &folder) {
                                open_file = Some(p.clone());
                            }
                        }
                    });
            });
        if let Some(p) = open_file {
            self.open_file(p);
        }
    }

    fn toasts_ui(&mut self, ctx: &egui::Context) {
        self.toasts.retain(|t| {
            t.at.elapsed()
                < Duration::from_secs(match t.kind {
                    ToastKind::Info => 5,
                    ToastKind::Error => 10,
                })
        });
        if self.toasts.is_empty() {
            return;
        }
        ctx.request_repaint_after(Duration::from_millis(500));
        let mut dismiss = None;
        let up = corner_y(ctx);
        let r = egui::Area::new(egui::Id::unique("toasts"))
            .anchor(egui::Align2::RIGHT_BOTTOM, egui::vec2(-16.0, up))
            .order(egui::Order::Foreground)
            .show(ctx, |ui| {
                for (i, t) in self.toasts.iter().enumerate() {
                    let age = t.at.elapsed().as_secs_f32();
                    let life = match t.kind {
                        ToastKind::Info => 5.0,
                        ToastKind::Error => 10.0,
                    };
                    // In: slide and fade (0.22 s). Out: fade over the last 0.35 s.
                    let out = ((life - age) / 0.35).clamp(0.0, 1.0);
                    if out < 1.0 {
                        ui.ctx().request_repaint();
                    }
                    let p = fx::progress(ui.ctx(), age, 0.0, 0.22) * fx::ease_out(out);
                    // Slide in from the right while fading in.
                    let shift = egui::emath::TSTransform::from_translation(egui::vec2(
                        (1.0 - p) * 40.0,
                        0.0,
                    ));
                    ui.with_visual_transform(shift, |ui| {
                        ui.multiply_opacity(p);
                        egui::Frame::popup(ui.style()).show(ui, |ui| {
                            ui.set_max_width(380.0);
                            ui.horizontal(|ui| {
                                let c = match t.kind {
                                    ToastKind::Info => Color32::from_rgb(0x3B, 0x82, 0xF6),
                                    ToastKind::Error => Color32::from_rgb(0xEF, 0x44, 0x44),
                                };
                                let (r, _) = ui.allocate_exact_size(
                                    egui::vec2(4.0, 18.0),
                                    egui::Sense::hover(),
                                );
                                ui.painter().rect_filled(r, CornerRadius::same(2), c);
                                // Long paths wrap instead of running off the window.
                                ui.scope(|ui| {
                                    ui.set_max_width(340.0);
                                    ui.add(egui::Label::new(&t.text).wrap());
                                });
                                if ui.small_button("×").clicked() {
                                    dismiss = Some(i);
                                }
                            });
                        });
                    });
                    ui.add_space(4.0);
                }
            });
        corner_take(ctx, r.response.rect.height());
        if let Some(i) = dismiss {
            self.toasts.remove(i);
        }
    }
}

/// Cards and messages stack up from the window's bottom right corner, above
/// the selection bar. Start again for this frame.
fn corner_reset(ctx: &egui::Context) {
    let bar = ctx
        .data(|d| d.get_temp::<bool>(egui::Id::unique("selbar-shown")))
        .unwrap_or(false);
    let y: f32 = if bar { -92.0 } else { -36.0 };
    ctx.data_mut(|d| d.insert_temp(egui::Id::unique("corner-y"), y));
}

/// Where the next one goes.
fn corner_y(ctx: &egui::Context) -> f32 {
    ctx.data(|d| d.get_temp(egui::Id::unique("corner-y")))
        .unwrap_or(-36.0)
}

/// Something this high was put there.
fn corner_take(ctx: &egui::Context, height: f32) {
    let y = corner_y(ctx) - height - 6.0;
    ctx.data_mut(|d| d.insert_temp(egui::Id::unique("corner-y"), y));
}

/// Swift draws the title bar itself (tabs in it, like File Explorer).
static CUSTOM_FRAME: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub fn set_custom_frame(on: bool) {
    CUSTOM_FRAME.store(on, std::sync::atomic::Ordering::Relaxed);
}

pub(crate) fn custom_frame() -> bool {
    CUSTOM_FRAME.load(std::sync::atomic::Ordering::Relaxed)
}

/// Swift's own title bar: resize from the window's edges and corners.
fn window_edges(ctx: &egui::Context) {
    use egui::{CursorIcon, ResizeDirection as D};
    if ctx.input(|i| i.viewport().maximized.unwrap_or(false)) {
        return;
    }
    let Some(p) = ctx.input(|i| i.pointer.hover_pos()) else {
        return;
    };
    let r = ctx.content_rect();
    let e = 5.0;
    let (l, rt, t, b) = (
        p.x - r.left() < e,
        r.right() - p.x < e,
        p.y - r.top() < e,
        r.bottom() - p.y < e,
    );
    let dir = match (l, rt, t, b) {
        (true, _, true, _) => D::NorthWest,
        (_, true, true, _) => D::NorthEast,
        (true, _, _, true) => D::SouthWest,
        (_, true, _, true) => D::SouthEast,
        (true, ..) => D::West,
        (_, true, ..) => D::East,
        (_, _, true, _) => D::North,
        (_, _, _, true) => D::South,
        _ => return,
    };
    ctx.set_cursor_icon(match dir {
        D::NorthWest | D::SouthEast => CursorIcon::ResizeNwSe,
        D::NorthEast | D::SouthWest => CursorIcon::ResizeNeSw,
        D::West | D::East => CursorIcon::ResizeHorizontal,
        D::North | D::South => CursorIcon::ResizeVertical,
    });
    if ctx.input(|i| i.pointer.primary_pressed()) {
        ctx.send_viewport_cmd(egui::ViewportCommand::BeginResize(dir));
    }
}

/// Thumbnail for image files in Grid view (never for cloud files).
fn draw_thumb(
    thumbs: &mut crate::thumbs::Thumbs,
    ctx: &egui::Context,
    p: &egui::Painter,
    r: Rect,
    pane: &Pane,
    i: u32,
    large: bool,
) -> bool {
    use crate::model::flags;
    if !large {
        return false;
    }
    let Some(e) = pane.list.entries.get(i as usize) else {
        return false;
    };
    if e.flags & (flags::CLOUD | flags::DIR | flags::ERR) != 0
        || !(crate::thumbs::can_thumb(e.ext()) || crate::thumbs::can_shell_thumb(e.ext()))
    {
        return false;
    }
    let Some(path) = pane.list.path_of(i) else {
        return false;
    };
    let fade_id = fx::id(("thumb", &path, e.mtime));
    let Some(t) = thumbs.get(ctx, &path, e.mtime, view::thumb_px(ctx.pixels_per_point())) else {
        // Register "not shown yet" so the thumbnail fades in when ready.
        fx::fade(ctx, fade_id, false, 0.25);
        return false;
    };
    let a = fx::fade(ctx, fade_id, true, 0.25);
    // Texture pixels -> points; never stretched past its real pixels.
    let s = t.resolution_vec2() / ctx.pixels_per_point();
    let scale = (r.width() / s.x).min(r.height() / s.y).min(1.0);
    let rect = Rect::from_center_size(r.center(), s * scale);
    p.add(
        egui::epaint::RectShape::filled(
            rect,
            CornerRadius::same(6),
            Color32::from_white_alpha((a * 255.0) as u8),
        )
        .with_texture(
            t.id(),
            Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
        ),
    );
    true
}

/// Windows system icon for the entry (shared per extension).
fn draw_sysicon(
    icons: &mut sysicons::SysIcons,
    ctx: &egui::Context,
    p: &egui::Painter,
    r: Rect,
    pane: &Pane,
    i: u32,
    large: bool,
) -> bool {
    if !sysicons::SysIcons::ENABLED {
        return false;
    }
    let Some(e) = pane.list.entries.get(i as usize) else {
        return false;
    };
    let Some(path) = pane.list.path_of(i) else {
        return false;
    };
    draw_sysicon_of(icons, ctx, p, r, e, &path, large)
}

fn draw_sysicon_of(
    icons: &mut sysicons::SysIcons,
    ctx: &egui::Context,
    p: &egui::Painter,
    r: Rect,
    e: &crate::model::Entry,
    path: &Path,
    large: bool,
) -> bool {
    // Programs and shortcuts keep the icon they come with.
    if !sysicons::SysIcons::ENABLED || icons.own && !sysicons::unique(e) {
        return false;
    }
    let Some(t) = icons.get(ctx, e, path, large) else {
        return false;
    };
    // Small icons at 16 points; big ones up to 72 points (Grid view), but
    // never stretched much past their real pixels, so an icon that only
    // exists at 48 px stays crisp instead of turning blurry.
    let real = t.resolution_vec2().x / ctx.pixels_per_point();
    let side = if large {
        (real * 1.2).min(72.0).min(r.width())
    } else {
        r.width().min(16.0)
    };
    let rect = Rect::from_center_size(r.center(), egui::vec2(side, side));
    p.image(
        t.id(),
        rect,
        Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
        Color32::WHITE,
    );
    true
}

fn cloud_of(drives: &[DriveInfo], loc: &Location) -> bool {
    let Some(p) = loc.path() else { return false };
    drives
        .iter()
        .filter(|d| d.kind == platform::DriveKind::Cloud && d.root.as_os_str().len() > 1)
        .any(|d| crate::fs::paths::is_within(p, &d.root))
}

pub fn apply_style(ctx: &egui::Context, s: &Settings) {
    theme::apply(ctx, s);
}

/// Background thread: enumerate drives every few seconds and fetch
/// capacities on per-drive threads (a dead network drive can't block the
/// others or the UI).
fn spawn_drive_watcher(out: Outbox<Msg>) {
    let _ = std::thread::Builder::new()
        .name("drives".into())
        .spawn(move || {
            use std::collections::HashMap;
            use std::sync::{Arc, Mutex};
            let in_flight: Arc<Mutex<HashMap<PathBuf, Instant>>> = Arc::default();
            let mut last: Vec<DriveInfo> = Vec::new();
            let mut last_cap = Instant::now() - Duration::from_secs(3600);
            loop {
                let drives = platform::list_drives();
                let changed = drives != last;
                if changed && !out.send(Msg::Drives(drives.clone())) {
                    return;
                }
                if changed || last_cap.elapsed() > Duration::from_secs(20) {
                    last_cap = Instant::now();
                    for d in &drives {
                        let root = d.root.clone();
                        {
                            let Ok(mut f) = in_flight.lock() else { return };
                            if f.get(&root)
                                .is_some_and(|t| t.elapsed() < Duration::from_secs(60))
                            {
                                continue;
                            }
                            f.insert(root.clone(), Instant::now());
                        }
                        let out = out.clone();
                        let in_flight = in_flight.clone();
                        let _ =
                            std::thread::Builder::new()
                                .name("capacity".into())
                                .spawn(move || {
                                    let cap = platform::capacity(&root);
                                    if let Ok(mut f) = in_flight.lock() {
                                        f.remove(&root);
                                    }
                                    if let Some((total, free)) = cap {
                                        out.send(Msg::Capacity { root, total, free });
                                    }
                                });
                    }
                }
                last = drives;
                std::thread::sleep(Duration::from_secs(3));
            }
        });
}

/// Texture size limit we report to egui (font atlas width).
const MAX_TEXTURE: usize = 2048;

impl eframe::App for App {
    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.frames += 1;
        if self.opts.bench_startup && self.frames == 2 {
            // First frame has been presented: report and quit.
            println!(
                "FIRST_FRAME_MS {:.1}",
                self.opts.t0.elapsed().as_secs_f64() * 1000.0
            );
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
        self.pump();
        // Native menus (Show more options) follow Swift's theme.
        #[cfg(windows)]
        crate::platform::windows::titlebar::menu_theme(theme::pal_ctx(&ctx).dark);
        if self.opts.pick.is_some() && self.frames < 3 {
            ctx.request_repaint();
            // Started by a background helper: ask for the keyboard too.
            ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
        }
        if self.opts.pick.is_some() && self.frames == 3 {
            // Shown above the browser at first; now a normal window.
            ctx.send_viewport_cmd(egui::ViewportCommand::WindowLevel(
                egui::WindowLevel::Normal,
            ));
            ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
        }
        self.pick_keys(&ctx);
        self.handle_keys(&ctx);
        self.search_tick(&ctx);
        let pal = theme::pal_ctx(&ctx);
        fx::set_enabled(&ctx, self.settings.animations);
        {
            use std::sync::atomic::Ordering::Relaxed;
            crate::fs::ops::QUEUE_ON.store(self.settings.queue_transfers, Relaxed);
            crate::fs::ops::VERIFY.store(self.settings.verify_copies, Relaxed);
            crate::thumbstore::ON.store(self.settings.save_thumbnails, Relaxed);
            crate::convert::USE_SUBFOLDER.store(self.settings.convert_subfolder, Relaxed);
        }
        #[cfg(windows)]
        {
            let out = self.out.clone();
            platform::windows::hotkey::dialog_jump(self.settings.dialog_jump, move || {
                move || {
                    let (tx, rx) = crossbeam_channel::bounded(1);
                    if !out.send(Msg::Ipc(crate::ipc::Request::Paths(tx))) {
                        return None;
                    }
                    rx.recv_timeout(Duration::from_secs(1)).ok()
                }
            });
        }
        let g = theme::GAP;
        let card = egui::Frame::new()
            .fill(pal.chrome)
            .corner_radius(CornerRadius::same(theme::card_radius()));
        let m = |l: i8, r: i8, t: i8, b: i8| egui::Margin {
            left: l,
            right: r,
            top: t,
            bottom: b,
        };
        // The top bars and status bar sit on the window background; the
        // sidebar, files and Inspector are panels with an even gap (or none,
        // see `design`).
        let d = design::now();
        design::backdrop(ui.painter(), ui.max_rect(), 0.0, d, &pal);
        let pg = d.gap;
        let side = pg.max(6);
        let joined = matches!(d.tabs, design::Tabs::Joined | design::Tabs::Line);
        let (tab_r, tab_t) = if custom_frame() { (0, 0) } else { (side, 6) };
        egui::Panel::top("tabs")
            .frame(egui::Frame::new().fill(d.window_fill(&pal)).inner_margin(m(
                side,
                tab_r,
                tab_t,
                if joined { 0 } else { 2 },
            )))
            .show_separator_line(false)
            .show(ui, |ui| self.tab_bar(ui));
        egui::Panel::top("toolbar")
            .frame(egui::Frame::new().fill(d.bar_fill(&pal)).inner_margin(m(
                side + 2,
                side + 2,
                6,
                side,
            )))
            .show_separator_line(false)
            .show(ui, |ui| {
                self.toolbar(ui);
                if !d.inner_bar {
                    ui.add_space(6.0);
                    if d.tabs == design::Tabs::Joined {
                        // File Explorer's line above the commands.
                        let r = ui
                            .max_rect()
                            .expand2(egui::vec2(f32::from(side) + 2.0, 0.0));
                        let y = ui.cursor().top();
                        ui.painter().hline(r.x_range(), y, d.pane_line(&pal));
                        ui.add_space(5.0);
                    }
                    self.command_row(ui);
                }
            });
        egui::Panel::bottom("status")
            .frame(
                egui::Frame::new()
                    .fill(if d.flat() {
                        d.bar_fill(&pal)
                    } else {
                        d.window_fill(&pal)
                    })
                    .inner_margin(m(14, 14, if d.flat() { 4 } else { 0 }, 4)),
            )
            .show_separator_line(false)
            .show(ui, |ui| self.status_bar(ui));
        if self.transfers_visible() {
            egui::Panel::bottom("transfers")
                .frame(
                    card.inner_margin(egui::Margin::symmetric(12, 6))
                        .outer_margin(m(g, g, g, 0)),
                )
                .show_separator_line(false)
                .show(ui, |ui| self.transfers_ui(ui));
        }
        // Both side panels slide in and out.
        let mut side_open = self.settings.show_sidebar;
        let pane_frame = |fill: Color32, boxed: bool| {
            let line = if boxed && !d.flat() {
                d.pane_line(&pal)
            } else {
                egui::Stroke::NONE
            };
            egui::Frame::new()
                .fill(fill)
                .corner_radius(CornerRadius::same(d.pane))
                .stroke(line)
        };
        egui::Panel::left("sidebar")
            .frame(
                pane_frame(d.side_fill(&pal), d.side_boxed)
                    .inner_margin(m(2, 2, if d.flat() { 4 } else { 8 }, 6))
                    .outer_margin(m(pg, 0, 0, pg)),
            )
            .show_separator_line(false)
            .resizable(true)
            .default_size(self.settings.sidebar_width)
            .size_range(170.0..=480.0)
            .show_collapsible(ui, &mut side_open, |ui| self.sidebar(ui));
        if side_open != self.settings.show_sidebar {
            self.settings.show_sidebar = side_open;
            self.settings_dirty = true;
        }
        let mut open = self.settings.preview_open;
        {
            egui::Panel::right("preview")
                .frame(
                    pane_frame(
                        if d.side_boxed {
                            pal.chrome
                        } else {
                            d.list_fill(&pal)
                        },
                        true,
                    )
                    .outer_margin(m(0, pg, 0, pg)),
                )
                .show_separator_line(false)
                .resizable(true)
                .default_size(300.0)
                .size_range(220.0..=700.0)
                .show_collapsible(ui, &mut open, |ui| {
                    egui::Frame::new()
                        .inner_margin(egui::Margin::same(16))
                        .show(ui, |ui| {
                            ui.set_min_size(ui.available_size());
                            self.preview_ui(ui)
                        });
                });
        }
        if open != self.settings.preview_open {
            self.settings.preview_open = open;
            self.settings_dirty = true;
        }
        // Live updates: watch every folder shown in a pane.
        let shown: Vec<PathBuf> = self
            .tabs
            .iter()
            .flat_map(|t| t.panes.iter())
            .filter(|p| p.search.is_none())
            .flat_map(|p| {
                p.path()
                    .map(Path::to_path_buf)
                    .into_iter()
                    .chain(p.columns.dirs().cloned())
            })
            .chain(self.rule_folders().iter().cloned())
            .collect();
        self.watch.set(shown);
        self.thumbs.pump(&ctx);
        self.meta.pump();
        self.dirsizes.pump();
        self.compare_tick();
        self.git_tick(&ctx);
        self.photos_tick();
        self.columns_tick();
        self.rules_tick();
        self.sysicons.own = self.settings.swift_icons;
        self.sysicons.pump(&ctx);
        #[cfg(windows)]
        if self.hwnd == 0 {
            self.hwnd = platform::windows::shell::main_window();
            if self.hwnd != 0
                && let Some(p) = &self.opts.pick
            {
                platform::windows::place::over(self.hwnd, p.owner);
            }
        }
        // Swift draws the title bar: ask Windows 11 for rounded corners.
        #[cfg(windows)]
        if custom_frame() && self.hwnd != 0 && self.titlebar_dark != Some(pal.dark) {
            self.titlebar_dark = Some(pal.dark);
            platform::windows::titlebar::round_corners(self.hwnd);
        }
        let one = self.tab().panes.len() == 1;
        if d.inner_bar {
            // The commands are the top of the file panel.
            let mut frame = egui::Frame::new()
                .outer_margin(m(pg, pg, 0, if one { 0 } else { pg }))
                .inner_margin(m(8, 6, 4, 4));
            if one {
                frame = frame.corner_radius(CornerRadius {
                    nw: d.pane,
                    ne: d.pane,
                    sw: 0,
                    se: 0,
                });
            } else {
                frame = frame.corner_radius(CornerRadius::same(d.pane));
            }
            egui::Panel::top("commands")
                .frame(frame.fill(d.list_fill(&pal)).stroke(d.pane_line(&pal)))
                .show_separator_line(false)
                .show(ui, |ui| self.command_row(ui));
        }
        egui::CentralPanel::default()
            .frame(
                egui::Frame::new()
                    .fill(d.window_fill(&pal))
                    .inner_margin(m(pg, pg, 0, pg)),
            )
            .show(ui, |ui| self.central(ui));
        self.properties_ui(&ctx);
        self.settings_window(&ctx);
        self.palette_ui(&ctx);
        self.quicklook_ui(&ctx);
        if custom_frame() {
            window_edges(&ctx);
        }
        self.tool_windows(&ctx);
        self.downloads_tick(&ctx);
        self.taskbar_tick();
        corner_reset(&ctx);
        self.dial_ui(&ctx);
        self.toasts_ui(&ctx);
        self.nearby_tick(&ctx);
        self.nearby_ui(&ctx);
        self.handle_actions(&ctx);
        // Last: menus and dialogs are drawn by now.
        design::glaze(&ctx);
        // Remember the open tabs soon after they change, not only on exit:
        // Windows shutting down or a crash would lose them.
        let tabs = self.tabs_hash();
        if *self.saved_tabs.get_or_insert(tabs) != tabs && !self.opts.bench_startup {
            self.settings_dirty = true;
        }
        if self.settings_dirty && self.opts.pick.is_none() {
            const EVERY: Duration = Duration::from_secs(10);
            let since = self.last_save.elapsed();
            if since > EVERY {
                self.save_settings(false);
            } else {
                ctx.request_repaint_after(EVERY - since + Duration::from_millis(50));
            }
        }
        // Keep the slow-drive spinner animating.
        if self.tabs.iter().any(|t| t.panes.iter().any(|p| p.loading)) {
            ctx.request_repaint_after(Duration::from_millis(100));
        }
        self.forward_copies(&ctx);
    }

    /// Text fields still get Cut/Copy/Paste (see `clipboard_shortcuts`).
    fn raw_input_hook(&mut self, ctx: &egui::Context, raw: &mut egui::RawInput) {
        // egui makes its font atlas as wide as the GPU's largest texture
        // (16384 px on many drivers: a 16 MB strip in RAM). 2048 is plenty
        // for UI text and keeps the atlas square and small.
        raw.max_texture_side = Some(raw.max_texture_side.unwrap_or(MAX_TEXTURE).min(MAX_TEXTURE));
        if !ctx.egui_wants_keyboard_input() {
            return;
        }
        let mut clip = None;
        for ev in &mut raw.events {
            let egui::Event::Key {
                key,
                pressed: true,
                modifiers: m,
                ..
            } = *ev
            else {
                continue;
            };
            let ctrl = m.command && !m.alt;
            let shift_only = m.shift && !m.command && !m.alt;
            *ev = match key {
                egui::Key::C if ctrl && !m.shift => egui::Event::Copy,
                egui::Key::Insert if ctrl => egui::Event::Copy,
                egui::Key::X if ctrl && !m.shift => egui::Event::Cut,
                egui::Key::V if ctrl && !m.shift => {
                    let c = clip.get_or_insert_with(|| self.clip());
                    match c.get_text() {
                        Some(t) => egui::Event::Paste(t.replace("\r\n", "\n")),
                        None => continue,
                    }
                }
                egui::Key::Insert if shift_only => {
                    let c = clip.get_or_insert_with(|| self.clip());
                    match c.get_text() {
                        Some(t) => egui::Event::Paste(t.replace("\r\n", "\n")),
                        None => continue,
                    }
                }
                _ => continue,
            };
        }
    }

    fn clear_color(&self, visuals: &egui::Visuals) -> [f32; 4] {
        theme::palette(visuals.dark_mode)
            .gap
            .to_normalized_gamma_f32()
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        // Nothing below may be seen as a frozen window.
        #[cfg(windows)]
        {
            if let Some(p) = &self.opts.pick {
                platform::windows::helpers::give_back(p.owner);
            }
            platform::windows::shell::hide(self.hwnd);
        }
        crate::ipc::set_closing();
        if !self.opts.bench_startup {
            self.save_settings(true);
        }
        // Unmount Google Drive and other remotes. `run_ui` waits for it
        // after the window has closed.
        self.gdrive.handle = None;
        self.remotes = remotes_ui::Remotes::default();
        self.dl.close();
        self.nearby_close();
    }
}

fn home_section(ui: &mut Ui, pal: &theme::Pal, title: &str) {
    ui.label(
        egui::RichText::new(title)
            .font(theme::semibold(15.0))
            .color(pal.text),
    );
    ui.add_space(8.0);
}

/// A recent-item row: icon, name and a dimmed location. True when clicked.
fn home_row(ui: &mut Ui, pal: &theme::Pal, ext: Option<&str>, name: &str, detail: &str) -> bool {
    let (r, resp) = ui.allocate_exact_size(
        egui::vec2(ui.available_width().min(900.0), 36.0),
        egui::Sense::click(),
    );
    if resp.hovered() {
        ui.painter()
            .rect_filled(r, CornerRadius::same(theme::radius()), pal.hover);
    }
    let ir = Rect::from_min_size(
        egui::pos2(r.left() + 10.0, r.center().y - 9.0),
        egui::vec2(18.0, 18.0),
    );
    match ext {
        None => icons::folder(ui.painter(), ir),
        Some(e) => icons::entry(ui.painter(), ir, crate::model::kind_of_ext(e), e),
    }
    let split = r.left() + 40.0 + (r.width() - 40.0) * 0.38;
    view::paint_text(
        ui.painter(),
        Rect::from_min_max(
            egui::pos2(r.left() + 40.0, r.top()),
            egui::pos2(split - 12.0, r.bottom()),
        ),
        name,
        egui::FontId::proportional(14.0),
        pal.text,
        false,
    );
    view::paint_text(
        ui.painter(),
        Rect::from_min_max(
            egui::pos2(split, r.top()),
            egui::pos2(r.right() - 10.0, r.bottom()),
        ),
        detail,
        egui::FontId::proportional(13.0),
        pal.text3,
        false,
    );
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
        .clicked()
}
