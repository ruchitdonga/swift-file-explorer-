//! Settings persisted as a small TOML file in the config directory.
//! Loaded once at startup; saved from a worker thread.

use crate::fs::search::{DateFilter, KindFilter};
use crate::model::{GroupBy, SortKey, SortSpec};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

pub const MAX_FOLDER_VIEWS: usize = 500;
pub const MAX_RECENT_FILES: usize = 50;
pub const MAX_RECENT_FOLDERS: usize = 20;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum Theme {
    Dark,
    Light,
    #[default]
    System,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
pub enum ViewMode {
    #[default]
    Details,
    List,
    Grid,
    /// Explorer's Tiles: icon + name, type, size.
    Tiles,
    /// Explorer's Content: tall rows with details and date.
    Content,
    /// Pictures in their own shapes, filling the width.
    Photos,
    /// Finder's columns: the folders above, this one, and the selection.
    Columns,
}

/// Icon size for the icon (grid) layout, like Explorer's icon views.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum IconSize {
    Small,
    #[default]
    Medium,
    Large,
    ExtraLarge,
}

impl IconSize {
    /// Icon edge in points.
    pub fn px(self) -> f32 {
        match self {
            IconSize::Small => 48.0,
            IconSize::Medium => 92.0,
            IconSize::Large => 150.0,
            IconSize::ExtraLarge => 240.0,
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            IconSize::Small => "Small icons",
            IconSize::Medium => "Medium icons",
            IconSize::Large => "Large icons",
            IconSize::ExtraLarge => "Extra large icons",
        }
    }
    pub const ALL: [IconSize; 4] = [
        IconSize::ExtraLarge,
        IconSize::Large,
        IconSize::Medium,
        IconSize::Small,
    ];
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Column {
    Name,
    Modified,
    Type,
    Size,
    Created,
    /// Search results: containing folder.
    Path,
    Dimensions,
    Duration,
    Author,
    Tags,
    DateTaken,
}

impl Column {
    pub const PICKABLE: [Column; 10] = [
        Column::Name,
        Column::Modified,
        Column::Type,
        Column::Size,
        Column::Created,
        Column::Dimensions,
        Column::Duration,
        Column::Author,
        Column::Tags,
        Column::DateTaken,
    ];
    pub fn title(self) -> &'static str {
        match self {
            Column::Name => "Name",
            Column::Modified => "Date modified",
            Column::Type => "Type",
            Column::Size => "Size",
            Column::Created => "Date created",
            Column::Path => "Folder",
            Column::Dimensions => "Dimensions",
            Column::Duration => "Length",
            Column::Author => "Authors",
            Column::Tags => "Tags",
            Column::DateTaken => "Date taken",
        }
    }
    /// Narrowest width that fits typical contents in the UI font.
    pub fn min_width(self) -> f32 {
        match self {
            Column::Size => 140.0,
            Column::Modified | Column::Created | Column::DateTaken => 140.0,
            _ => 40.0,
        }
    }

    pub fn default_width(self) -> f32 {
        match self {
            Column::Name => 300.0,
            Column::Modified | Column::Created | Column::DateTaken => 150.0,
            Column::Type => 140.0,
            Column::Size => 150.0,
            Column::Path => 260.0,
            Column::Dimensions => 95.0,
            Column::Duration => 75.0,
            Column::Author | Column::Tags => 130.0,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ColumnSpec {
    pub col: Column,
    pub width: f32,
}

pub fn default_columns() -> Vec<ColumnSpec> {
    [Column::Name, Column::Modified, Column::Type, Column::Size]
        .into_iter()
        .map(|col| ColumnSpec {
            col,
            width: col.default_width(),
        })
        .collect()
}

/// A saved set of tabs ("Work", "Photos").
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct Workspace {
    pub name: String,
    pub tabs: Vec<PathBuf>,
    pub active: usize,
}

/// A search kept in the sidebar: where, and what was typed (filter words
/// such as ext:pdf included).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct SavedSearch {
    pub name: String,
    pub folder: PathBuf,
    pub text: String,
    /// The choices from the search menu.
    pub filters: SearchOpts,
}

/// Search options shared by all panes.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct SearchOpts {
    pub kind: KindFilter,
    pub date: DateFilter,
    pub min_mb: String,
    pub max_mb: String,
    pub whole_drive: bool,
    pub contents: bool,
}

/// View settings remembered per folder.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FolderView {
    pub path: String,
    pub view: ViewMode,
    pub sort: SortSpec,
    pub group: GroupBy,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct GDriveSettings {
    /// rclone remote name.
    pub remote: String,
    /// Windows drive letter, e.g. "G".
    pub letter: String,
    /// Linux mount point.
    pub mount_point: String,
    /// --vfs-cache-max-size value, e.g. "2G".
    pub cache_max: String,
    pub mount_at_startup: bool,
    /// User completed the connect flow (remote exists).
    pub configured: bool,
    /// rclone remote-control port used for status queries.
    pub rc_port: u16,
    /// Windows volume name; empty = "GoogleDrive".
    pub volname: String,
}

impl Default for GDriveSettings {
    fn default() -> Self {
        Self {
            remote: "gdrive".into(),
            letter: "G".into(),
            mount_point: "~/GoogleDrive".into(),
            cache_max: "2G".into(),
            mount_at_startup: false,
            configured: false,
            rc_port: 5572,
            volname: String::new(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub theme: Theme,
    pub show_hidden: bool,
    pub show_extensions: bool,
    pub default_view: ViewMode,
    pub pinned: Vec<PathBuf>,
    pub favorites: Vec<PathBuf>,
    pub recent_files: Vec<PathBuf>,
    pub rules: Vec<crate::fs::rules::Rule>,
    pub recent_folders: Vec<PathBuf>,
    pub folder_views: Vec<FolderView>,
    pub columns: Vec<ColumnSpec>,
    pub window_size: [f32; 2],
    pub last_folder: Option<PathBuf>,
    pub tabs: Vec<PathBuf>,
    pub pinned_tabs: Vec<PathBuf>,
    pub active_tab: usize,
    pub sidebar_width: f32,
    pub preview_open: bool,
    pub fuzzy_search: bool,
    pub ui_scale: f32,
    pub gdrive: GDriveSettings,
    /// Other rclone remotes (more Google Drives, OneDrive…) to mount when
    /// Swift starts.
    pub cloud_auto_mount: Vec<String>,
    /// Swift is registered as the default folder handler (HKCU).
    pub default_file_manager: bool,
    /// UI motion (fades, slides). Off = everything snaps.
    pub animations: bool,
    /// Floating bar with actions for the selection.
    pub selection_bar: bool,
    /// Whole-drive search through the NTFS index (Windows, administrator).
    pub instant_search: bool,
    /// Copies and moves run one at a time.
    pub queue_transfers: bool,
    /// Re-read copied files and compare hashes.
    pub verify_copies: bool,
    /// Look for new versions (git fetch) when Swift starts.
    pub check_updates: bool,
    /// Windows: Ctrl+G in a standard Open/Save dialog jumps to Swift's
    /// folder (and types the selected file names).
    pub dialog_jump: bool,
    /// Colour theme: "" = Swift's own, a built-in one, or "file:" and the
    /// name of one in the themes folder.
    pub colors: String,
    /// How Swift is laid out and shaped (see `app::design`). "" is Swift's own.
    pub design: String,
    /// Windows: Swift's own file and folder icons instead of the system's.
    pub swift_icons: bool,
    /// Custom accent colour; `None` = the theme's.
    pub accent: Option<[u8; 3]>,
    /// Row height in Details and List views.
    pub density: Density,
    /// Rebound keys: action id -> "Ctrl+Shift+N" ("" = no key).
    pub shortcuts: std::collections::BTreeMap<String, String>,
    /// Before 0.13; now in workspaces.toml (see `app::workspaces`).
    pub workspaces: Vec<Workspace>,
    pub saved_searches: Vec<SavedSearch>,
    /// Double Commander keys: F3 view … F8 delete, Tab switches panes.
    pub commander_keys: bool,
    /// Dual pane: one above the other instead of side by side.
    pub dual_stacked: bool,
    /// Dual pane: share of the first pane (0.15–0.85).
    pub dual_ratio: f32,
    /// Shift (formats) and Ctrl+Shift (tools) open the dial while dragging
    /// files in Swift. F8 / F9 always do.
    pub dial_shift: bool,
    /// How often each dial item was chosen (most-used first).
    pub dial_usage: std::collections::BTreeMap<String, u32>,
    /// Converted files go to a "Converted" subfolder.
    pub convert_subfolder: bool,
    /// Dual pane: the second pane's folder when it was last open (it opens
    /// there again instead of copying the first pane's folder).
    pub dual_other: Option<PathBuf>,
    /// Dual pane: show the F3…F8 bar.
    pub fkey_bar: bool,
    /// New windows open in dual pane.
    pub dual_at_start: bool,
    /// Dual pane: opening or leaving a folder in one pane does the same
    /// in the other when it has a folder of that name.
    pub sync_nav: bool,
    /// Drag unselected files from anywhere on their row. Off (default) is
    /// Explorer's way: blank space on a row starts a selection box.
    pub drag_whole_row: bool,
    /// Marks on changed and new files in Git repositories.
    pub git_status: bool,
    /// Keep thumbnails on disk (see `thumbstore`).
    pub save_thumbnails: bool,
    /// Sending to other PCs: can they find this one, the name they see
    /// ("" = the computer's), and no question for remembered ones.
    pub nearby_receive: bool,
    pub nearby_name: String,
    pub nearby_auto: bool,
    /// Videos in the Space preview.
    pub video_volume: f32,
    pub video_muted: bool,
    /// Pasting a copied picture or text into a folder saves it as a file.
    pub paste_as_file: bool,
    /// Off (default): one view, sort and grouping for every folder.
    /// On: each folder remembers its own, like Explorer's per-folder views.
    pub per_folder_view: bool,
    /// Sort and grouping used everywhere when views are shared.
    pub default_sort: SortSpec,
    pub default_group: GroupBy,
    pub icon_size: IconSize,
    /// Sidebar (Explorer's "Navigation pane").
    pub show_sidebar: bool,
    /// A tick box on every item for selecting with the mouse.
    pub check_boxes: bool,
    /// Open items with a single click (Explorer folder option).
    pub single_click: bool,
    /// Show protected operating system files (Windows hidden + system).
    pub show_system: bool,
    /// Memory page: areas to clean (bits of `memory::AREAS`), apps never to
    /// touch, and automatic cleaning (0 = off).
    pub memory_areas: u32,
    pub memory_keep: Vec<String>,
    pub memory_auto_below: u32,
    pub memory_auto_hours: u32,
    /// The download manager (off by default); an empty folder means the
    /// user's Downloads folder, a limit of 0 means none.
    pub downloads: bool,
    pub downloads_dir: Option<PathBuf>,
    pub downloads_connections: usize,
    pub downloads_at_once: usize,
    pub downloads_limit_kb: u64,
    /// Take over big downloads from the browser (needs the extension).
    pub downloads_from_browser: bool,
    /// Torrents: upload limit (0 = none), and go on uploading when finished.
    pub torrents_upload_kb: u64,
    pub torrents_share: bool,
    /// Stop sharing after this percentage of its size was sent (0 = never).
    pub torrents_ratio: u32,
    /// Choose files and folder before a torrent starts.
    pub torrents_ask: bool,
    /// Torrents' own download limit (0 = none).
    pub torrents_limit_kb: u64,
    /// Connections per torrent.
    pub torrents_peers: usize,
    /// Let others connect to us (the firewall asks).
    pub torrents_incoming: bool,
    /// Extra trackers, as typed.
    pub torrents_trackers: String,
}

/// How tightly rows are packed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum Density {
    Compact,
    #[default]
    Comfortable,
    Roomy,
}

impl Density {
    pub fn row_height(self) -> f32 {
        match self {
            Density::Compact => 26.0,
            Density::Comfortable => 34.0,
            Density::Roomy => 40.0,
        }
    }
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            theme: Theme::Dark,
            show_hidden: false,
            show_extensions: true,
            default_view: ViewMode::Details,
            pinned: Vec::new(),
            favorites: Vec::new(),
            recent_files: Vec::new(),
            rules: Vec::new(),
            recent_folders: Vec::new(),
            folder_views: Vec::new(),
            columns: default_columns(),
            window_size: [1200.0, 760.0],
            last_folder: None,
            tabs: Vec::new(),
            pinned_tabs: Vec::new(),
            active_tab: 0,
            sidebar_width: 220.0,
            preview_open: false,
            fuzzy_search: false,
            ui_scale: 1.0,
            gdrive: GDriveSettings::default(),
            cloud_auto_mount: Vec::new(),
            default_file_manager: false,
            animations: true,
            nearby_receive: false,
            nearby_name: String::new(),
            nearby_auto: false,
            video_volume: 0.8,
            video_muted: false,
            selection_bar: true,
            instant_search: false,
            queue_transfers: true,
            verify_copies: false,
            check_updates: true,
            dialog_jump: false,
            colors: String::new(),
            design: String::new(),
            swift_icons: false,
            accent: None,
            density: Density::Comfortable,
            shortcuts: Default::default(),
            workspaces: Vec::new(),
            saved_searches: Vec::new(),
            commander_keys: false,
            dual_stacked: false,
            dual_ratio: 0.5,
            dual_other: None,
            dial_shift: true,
            dial_usage: Default::default(),
            convert_subfolder: false,
            fkey_bar: true,
            dual_at_start: false,
            sync_nav: false,
            drag_whole_row: false,
            git_status: true,
            save_thumbnails: true,
            paste_as_file: true,
            per_folder_view: false,
            default_sort: SortSpec::default(),
            default_group: GroupBy::None,
            icon_size: IconSize::Medium,
            show_sidebar: true,
            check_boxes: false,
            single_click: false,
            show_system: false,
            memory_areas: crate::memory::DEFAULT_AREAS,
            memory_keep: Vec::new(),
            memory_auto_below: 0,
            memory_auto_hours: 0,
            downloads: false,
            downloads_dir: None,
            downloads_connections: 8,
            downloads_at_once: 3,
            downloads_limit_kb: 0,
            downloads_from_browser: false,
            torrents_upload_kb: 512,
            torrents_share: false,
            torrents_ratio: 0,
            torrents_ask: true,
            torrents_limit_kb: 0,
            torrents_peers: 128,
            torrents_incoming: false,
            torrents_trackers: String::new(),
        }
    }
}

/// Portable mode: a `portable.txt` next to the executable keeps settings
/// in a `SwiftData` folder beside it (USB sticks, no installation).
pub fn portable_dir() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let dir = exe.parent()?;
    dir.join("portable.txt")
        .is_file()
        .then(|| dir.join("SwiftData"))
}

/// Where settings live. `SWIFT_CONFIG_DIR` overrides it (tests, benchmarks),
/// then portable mode, then the usual per-user folder.
pub fn config_dir() -> Option<PathBuf> {
    if let Some(d) = std::env::var_os("SWIFT_CONFIG_DIR") {
        return Some(PathBuf::from(d));
    }
    if let Some(d) = portable_dir() {
        return Some(d);
    }
    directories::ProjectDirs::from("", "", "Swift").map(|p| p.config_dir().to_path_buf())
}

pub fn settings_path() -> Option<PathBuf> {
    config_dir().map(|d| d.join("settings.toml"))
}

impl Settings {
    /// Load from disk (startup only). Falls back to defaults on any error.
    pub fn load() -> Self {
        let text = settings_path().and_then(|p| crate::keep::read(&p).ok().flatten());
        let file: toml::Table = text.and_then(|t| t.parse().ok()).unwrap_or_default();
        let mut s = Self::from_table(file.clone());
        s.sanitize();
        FILE.saw(s.to_toml().parse().unwrap_or_default(), &file);
        s
    }

    /// A value that can't be read (typed wrong, or from a newer Swift) is
    /// the default; the others stay.
    fn from_table(t: toml::Table) -> Self {
        if let Ok(s) = t.clone().try_into() {
            return s;
        }
        let good = t.into_iter().filter(|(k, v)| {
            let one = toml::Table::from_iter([(k.clone(), v.clone())]);
            one.try_into::<Settings>().is_ok()
        });
        toml::Table::from_iter(good).try_into().unwrap_or_default()
    }

    fn sanitize(&mut self) {
        if self.columns.is_empty() || !self.columns.iter().any(|c| c.col == Column::Name) {
            self.columns = default_columns();
        }
        for c in &mut self.columns {
            c.width = c.width.clamp(40.0, 2000.0);
        }
        self.window_size[0] = self.window_size[0].clamp(400.0, 10_000.0);
        self.window_size[1] = self.window_size[1].clamp(300.0, 10_000.0);
        self.sidebar_width = self.sidebar_width.clamp(120.0, 600.0);
        if !(0.5..=3.0).contains(&self.ui_scale) {
            self.ui_scale = 1.0;
        }
        self.folder_views.truncate(MAX_FOLDER_VIEWS);
        self.recent_files.truncate(MAX_RECENT_FILES);
        self.recent_folders.truncate(MAX_RECENT_FOLDERS);
    }

    pub fn to_toml(&self) -> String {
        toml::to_string(self).unwrap_or_default()
    }

    /// The view of a folder. One view for all, unless each keeps its own;
    /// the Downloads folder always does, and starts with the newest first.
    pub fn view_of(&self, path: &Path, downloads: Option<&Path>) -> (ViewMode, SortSpec, GroupBy) {
        let is_downloads = downloads.is_some_and(|d| folder_key(d) == folder_key(path));
        let own = self
            .folder_view(path)
            .filter(|_| is_downloads || self.per_folder_view);
        match own {
            Some(v) => (v.view, v.sort, v.group),
            None if is_downloads => (
                ViewMode::Details,
                SortSpec::by(SortKey::Modified, false),
                GroupBy::Modified,
            ),
            None => (self.default_view, self.default_sort, self.default_group),
        }
    }

    /// Does this folder keep its own view?
    pub fn has_own_view(&self, path: &Path, downloads: Option<&Path>) -> bool {
        self.per_folder_view || downloads.is_some_and(|d| folder_key(d) == folder_key(path))
    }

    /// Remembered view for a folder, if any.
    pub fn folder_view(&self, path: &Path) -> Option<&FolderView> {
        let key = folder_key(path);
        self.folder_views.iter().rev().find(|v| v.path == key)
    }

    /// Remember a folder's view. Most recently used last; capped at 500.
    pub fn remember_folder_view(
        &mut self,
        path: &Path,
        view: ViewMode,
        sort: SortSpec,
        group: GroupBy,
    ) {
        let key = folder_key(path);
        self.folder_views.retain(|v| v.path != key);
        self.folder_views.push(FolderView {
            path: key,
            view,
            sort,
            group,
        });
        if self.folder_views.len() > MAX_FOLDER_VIEWS {
            let excess = self.folder_views.len() - MAX_FOLDER_VIEWS;
            self.folder_views.drain(..excess);
        }
    }

    pub fn push_recent_file(&mut self, p: PathBuf) {
        self.recent_files.retain(|x| x != &p);
        self.recent_files.insert(0, p);
        self.recent_files.truncate(MAX_RECENT_FILES);
    }

    pub fn push_recent_folder(&mut self, p: PathBuf) {
        self.recent_folders.retain(|x| x != &p);
        self.recent_folders.insert(0, p);
        self.recent_folders.truncate(MAX_RECENT_FOLDERS);
    }
}

fn folder_key(path: &Path) -> String {
    let s = path.to_string_lossy();
    if cfg!(windows) {
        s.to_lowercase()
    } else {
        s.into_owned()
    }
}

static FILE: crate::keep::Shared = crate::keep::Shared::new();

/// A number for `save_blocking`: take it together with the text.
pub fn turn() -> u64 {
    static N: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    N.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}

/// Write what this window changed. Worker thread only.
pub fn save_blocking(text: &str, turn: u64) -> std::io::Result<()> {
    let Some(path) = settings_path() else {
        return Ok(());
    };
    let ours = text.parse().map_err(std::io::Error::other)?;
    FILE.save(&path, ours, turn).map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip_toml() {
        let mut s = Settings::default();
        s.pinned.push(PathBuf::from("/tmp/x ü 😀"));
        s.gdrive.letter = "H".into();
        let t = s.to_toml();
        let back: Settings = toml::from_str(&t).unwrap();
        assert_eq!(back, s);
        // Unknown / missing fields fall back to defaults.
        let partial: Settings = toml::from_str("show_hidden = true").unwrap();
        assert!(partial.show_hidden);
        assert_eq!(partial.columns, default_columns());
        // One bad value doesn't take the others with it.
        let t = "show_hidden = true\ndensity = \"Huge\"\nfavorites = [\"/usr\"]";
        let s = Settings::from_table(t.parse().unwrap());
        assert!(s.show_hidden && s.density == Density::default());
        assert_eq!(s.favorites, [PathBuf::from("/usr")]);
    }

    #[test]
    fn downloads_keeps_its_own_view() {
        let mut s = Settings::default();
        let (d, other) = (Path::new("/home/x/Downloads"), Path::new("/home/x/Music"));
        let (_, sort, group) = s.view_of(d, Some(d));
        assert_eq!(
            (sort.key, sort.ascending, group),
            (SortKey::Modified, false, GroupBy::Modified)
        );
        // Another view everywhere else doesn't touch it…
        s.default_view = ViewMode::Grid;
        assert_eq!(s.view_of(other, Some(d)).0, ViewMode::Grid);
        assert_eq!(s.view_of(d, Some(d)).0, ViewMode::Details);
        assert!(s.has_own_view(d, Some(d)) && !s.has_own_view(other, Some(d)));
        // …and its own change is remembered.
        s.remember_folder_view(d, ViewMode::List, SortSpec::default(), GroupBy::None);
        let own = s.view_of(d, Some(d));
        assert_eq!(own, (ViewMode::List, SortSpec::default(), GroupBy::None));
        assert_eq!(s.view_of(other, Some(d)).0, ViewMode::Grid);
    }

    #[test]
    fn folder_views_are_capped_lru() {
        let mut s = Settings::default();
        for i in 0..(MAX_FOLDER_VIEWS + 20) {
            s.remember_folder_view(
                Path::new(&format!("/f{i}")),
                ViewMode::Grid,
                SortSpec::default(),
                GroupBy::None,
            );
        }
        assert_eq!(s.folder_views.len(), MAX_FOLDER_VIEWS);
        assert!(s.folder_view(Path::new("/f0")).is_none(), "oldest evicted");
        assert!(s.folder_view(Path::new("/f519")).is_some());
        // Re-remembering moves to most recent.
        s.remember_folder_view(
            Path::new("/f20"),
            ViewMode::List,
            SortSpec::default(),
            GroupBy::Type,
        );
        assert_eq!(s.folder_views.last().unwrap().path, "/f20");
        assert_eq!(
            s.folder_view(Path::new("/f20")).unwrap().view,
            ViewMode::List
        );
    }

    #[test]
    fn recents_capped() {
        let mut s = Settings::default();
        for i in 0..60 {
            s.push_recent_file(PathBuf::from(format!("/r{i}")));
        }
        s.push_recent_file(PathBuf::from("/r10"));
        assert_eq!(s.recent_files.len(), MAX_RECENT_FILES);
        assert_eq!(s.recent_files[0], PathBuf::from("/r10"));
    }
}
