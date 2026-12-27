//! A pane: one location with its own history, listing, view and selection.

use super::Msg;
use crate::fs::list::{self, ListEvent};
use crate::fs::search::{self, Query, SearchEvent, Stats};
use crate::jobs::JobSlot;
use crate::model::{self, Entry, Group, GroupBy, Row, Selection, SortCtx, SortKey, SortSpec};
use crate::msg::Outbox;
use crate::settings::{Settings, ViewMode};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

/// Folders bigger than this are sorted on a worker thread.
const INLINE_SORT_MAX: usize = 5000;

#[derive(Clone, Debug, PartialEq)]
pub enum Location {
    Folder(PathBuf),
    Home,
    /// Folders, drives and devices (File Explorer's "This PC").
    ThisPc,
    /// Network drives, computers and devices.
    Network,
    /// RAM use and cleaning.
    Memory,
    /// The download manager.
    Downloads,
    Gallery,
    RecycleBin,
    /// Disk usage map of a folder.
    DiskUsage(PathBuf),
    /// Everything with a colour tag.
    Tagged(u8),
    /// Duplicate files under a folder.
    /// Duplicates under the folder; when the list isn't empty, only sets
    /// with one of those items (or something inside those folders).
    Duplicates(PathBuf, Vec<PathBuf>),
    /// Inside an archive: `inner` is the folder path in it ("" = root).
    Archive {
        file: PathBuf,
        inner: String,
    },
}

impl Location {
    pub fn title(&self) -> String {
        match self {
            Location::Folder(p) => p
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| crate::fs::paths::display(p)),
            Location::Home => "Home".into(),
            Location::ThisPc => "This PC".into(),
            Location::Network => "Network".into(),
            Location::Memory => "Memory".into(),
            Location::Downloads => "Download manager".into(),
            Location::Gallery => "Gallery".into(),
            Location::RecycleBin => "Recycle Bin".into(),
            Location::Tagged(t) => format!("{} tag", crate::tags::name(*t)),
            Location::Duplicates(p, _) => format!(
                "Duplicates · {}",
                p.file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| crate::fs::paths::display(p))
            ),
            Location::DiskUsage(p) => format!(
                "Disk usage · {}",
                p.file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| crate::fs::paths::display(p))
            ),
            Location::Archive { file, inner } => match inner.rsplit('/').next() {
                Some(last) if !last.is_empty() => last.to_string(),
                _ => file
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default(),
            },
        }
    }
    pub fn path(&self) -> Option<&Path> {
        match self {
            Location::Folder(p) => Some(p),
            _ => None,
        }
    }
}

/// The entries shown in a pane: a folder listing or search results.
#[derive(Default)]
pub struct Listing {
    pub entries: Arc<Vec<Entry>>,
    /// Directory table; entries refer to it by index. `dirs[0]` is the
    /// listed folder for plain listings.
    pub dirs: Arc<Vec<Box<str>>>,
    /// Fuzzy search scores, parallel to `entries`.
    pub scores: Option<Arc<Vec<u16>>>,
    /// Content search: matching line per entry.
    pub lines: HashMap<u32, Box<str>>,
    /// Sorted order of all entries.
    pub order: Vec<u32>,
}

impl Listing {
    pub fn for_folder(path: &Path) -> Self {
        Self {
            dirs: Arc::new(vec![path.to_string_lossy().into_owned().into_boxed_str()]),
            ..Default::default()
        }
    }

    pub fn path_of(&self, idx: u32) -> Option<PathBuf> {
        let e = self.entries.get(idx as usize)?;
        Some(model::entry_path(&self.dirs, e))
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Items were renamed, moved (`Some(new path)`) or deleted (`None`):
    /// update what is listed. Returns the new index of each old entry, or
    /// `None` when nothing here changed.
    pub fn follow(
        &mut self,
        moves: &HashMap<PathBuf, Option<PathBuf>>,
    ) -> Option<Vec<Option<u32>>> {
        // Where a path went: `None` = unaffected.
        let went = |p: &Path| -> Option<Option<PathBuf>> {
            p.ancestors().find_map(|a| {
                let to = moves.get(a)?;
                Some(to.as_ref().map(|to| match p.strip_prefix(a) {
                    Ok(rest) if !rest.as_os_str().is_empty() => to.join(rest),
                    _ => to.clone(),
                }))
            })
        };
        let old_dirs = Arc::clone(&self.dirs);
        let dir_went: Vec<_> = old_dirs.iter().map(|d| went(Path::new(&**d))).collect();
        // Only folders that hold a changed item need a look at their entries.
        let touched: Vec<bool> = old_dirs
            .iter()
            .map(|d| moves.keys().any(|k| k.parent() == Some(Path::new(&**d))))
            .collect();
        if !touched.contains(&true) && dir_went.iter().all(Option::is_none) {
            return None;
        }
        let mut dirs: Vec<Box<str>> = old_dirs.to_vec();
        for (d, w) in dirs.iter_mut().zip(&dir_went) {
            if let Some(Some(to)) = w {
                *d = to.to_string_lossy().into();
            }
        }
        let mut entries = Vec::with_capacity(self.entries.len());
        let mut scores = Vec::new();
        let mut lines = HashMap::new();
        let mut map = Vec::with_capacity(self.entries.len());
        for (i, e) in self.entries.iter().enumerate() {
            let d = e.dir as usize;
            let mut e = e.clone();
            let own = if touched[d] {
                moves.get(&model::entry_path(&old_dirs, &e))
            } else {
                None
            };
            match own {
                Some(None) => {
                    map.push(None);
                    continue;
                }
                Some(Some(to)) => {
                    if let (Some(dir), Some(name)) = (to.parent(), to.file_name()) {
                        let dir: Box<str> = dir.to_string_lossy().into();
                        e.name = name.to_string_lossy().into();
                        e.dir = match dirs.iter().position(|x| *x == dir) {
                            Some(at) => at as u32,
                            None => {
                                dirs.push(dir);
                                (dirs.len() - 1) as u32
                            }
                        };
                    }
                }
                None if matches!(dir_went[d], Some(None)) => {
                    map.push(None);
                    continue;
                }
                None => {}
            }
            let at = entries.len() as u32;
            map.push(Some(at));
            if let Some(s) = self.scores.as_ref().and_then(|s| s.get(i)) {
                scores.push(*s);
            }
            if let Some(l) = self.lines.remove(&(i as u32)) {
                lines.insert(at, l);
            }
            entries.push(e);
        }
        self.order = self
            .order
            .iter()
            .filter_map(|&i| map.get(i as usize).copied().flatten())
            .collect();
        self.entries = Arc::new(entries);
        self.dirs = Arc::new(dirs);
        if self.scores.is_some() {
            self.scores = Some(Arc::new(scores));
        }
        self.lines = lines;
        Some(map)
    }

    /// Append a batch (only valid while we hold the only reference).
    pub fn push_batch(&mut self, batch: Vec<Entry>) {
        let start = self.entries.len() as u32;
        let n = batch.len() as u32;
        Arc::make_mut(&mut self.entries).extend(batch);
        self.order.extend(start..start + n);
    }
}

/// A running or finished search in a pane.
pub struct SearchState {
    pub query: Query,
    pub root: PathBuf,
    pub job: JobSlot,
    pub stats: Arc<Stats>,
    pub started: Instant,
    pub first_ms: Option<u64>,
    pub done_ms: Option<u64>,
    pub dir_index: HashMap<Box<str>, u32>,
    pub content: bool,
}

impl SearchState {
    pub fn running(&self) -> bool {
        self.job.is_running()
    }
}

pub struct Pane {
    pub id: u64,
    pub loc: Location,
    pub back: Vec<Location>,
    pub fwd: Vec<Location>,
    pub list: Listing,
    pub list_job: JobSlot,
    pub sort_job: JobSlot,
    pub loading: bool,
    pub load_started: Instant,
    pub last_batch: Instant,
    pub load_ms: Option<u64>,
    pub error: Option<String>,
    pub view: ViewMode,
    pub sort: SortSpec,
    pub group: GroupBy,
    pub collapsed: Vec<String>,
    pub rows: Vec<Row>,
    pub groups: Vec<Group>,
    pub rows_dirty: bool,
    pub sel: Selection,
    /// Focused row (index into `rows`).
    pub cursor: Option<usize>,
    pub anchor: Option<usize>,
    pub scroll_to_row: Option<usize>,
    /// Names to select once the listing arrives (after rename, paste...).
    pub pending_select: Vec<Box<str>>,
    /// When the keyboard last moved the cursor (its outline shows briefly).
    pub key_moved: Option<Instant>,
    /// Entry to keep focused after a re-sort.
    pub pending_focus: Option<u32>,
    pub cloud_volume: bool,
    pub typeahead: String,
    pub typeahead_at: Instant,
    /// When this pane last showed a new location (row entrance animation).
    pub shown_at: Instant,
    /// Width of the grid in columns from the last frame (keyboard nav).
    pub grid_cols: usize,
    /// Visible row range from the last frame (lazy metadata).
    pub visible: std::ops::Range<usize>,
    pub vs: super::view::ViewState,
    /// Entries already checked for fallback-font scripts.
    pub scripts_scanned: usize,
    pub search: Option<SearchState>,
    pub search_text: String,
    /// Last edit of the search box (debounce).
    pub search_dirty_at: Option<Instant>,
    /// Recycle Bin items, parallel to `list.entries`.
    pub trash: Option<Arc<Vec<trash::TrashItem>>>,
    /// Duplicate finder results (Location::Duplicates).
    pub dups: Option<Arc<Vec<crate::fs::dupes::DupSet>>>,
    pub dup_checked: std::collections::HashSet<PathBuf>,
    pub dup_stats: Arc<crate::fs::dupes::DupStats>,
    pub git: super::git_ui::PaneGit,
    pub photos: super::photos::PanePhotos,
    pub columns: super::columns::PaneColumns,
    /// Picking for another app: only these files, or only folders.
    pub only: Option<Only>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Only {
    Folders,
    /// Folders and files with these endings (`.png,.jpg`).
    Files(String),
}

impl Only {
    fn shows(&self, e: &Entry) -> bool {
        e.is_dir()
            || match self {
                Only::Folders => false,
                Only::Files(accept) => crate::picker::ends_like(accept, &e.name),
            }
    }
}

impl Pane {
    pub fn new(id: u64, loc: Location, settings: &Settings) -> Self {
        let now = Instant::now();
        Self {
            id,
            loc,
            back: Vec::new(),
            fwd: Vec::new(),
            list: Listing::default(),
            list_job: JobSlot::default(),
            sort_job: JobSlot::default(),
            loading: false,
            load_started: now,
            last_batch: now,
            load_ms: None,
            error: None,
            view: settings.default_view,
            sort: SortSpec::default(),
            group: GroupBy::None,
            collapsed: Vec::new(),
            rows: Vec::new(),
            groups: Vec::new(),
            rows_dirty: true,
            sel: Selection::default(),
            cursor: None,
            anchor: None,
            scroll_to_row: None,
            pending_select: Vec::new(),
            key_moved: None,
            pending_focus: None,
            cloud_volume: false,
            typeahead: String::new(),
            typeahead_at: now,
            shown_at: now,
            grid_cols: 1,
            visible: 0..0,
            vs: Default::default(),
            scripts_scanned: 0,
            search: None,
            search_text: String::new(),
            search_dirty_at: None,
            trash: None,
            dups: None,
            dup_checked: Default::default(),
            git: Default::default(),
            photos: Default::default(),
            columns: Default::default(),
            only: None,
            dup_stats: Default::default(),
        }
    }

    pub fn path(&self) -> Option<&Path> {
        self.loc.path()
    }

    /// The ZIP this pane shows the inside of, and the folder in it. Other
    /// archives can only be read.
    pub fn zip(&self) -> Option<(&Path, &str)> {
        match &self.loc {
            Location::Archive { file, inner }
                if crate::fs::archive_view::kind_of(file)
                    == Some(crate::fs::archive_view::Kind::Zip) =>
            {
                Some((file, inner))
            }
            _ => None,
        }
    }

    /// Where new items go: the open folder, or "file.zip/folder".
    pub fn dir(&self) -> Option<PathBuf> {
        match self.zip() {
            Some((file, inner)) => Some(file.join(inner)),
            None => self.path().map(Path::to_path_buf),
        }
    }

    /// Go somewhere. `push` records the current location in history.
    pub fn navigate(
        &mut self,
        loc: Location,
        push: bool,
        out: &Outbox<Msg>,
        settings: &Settings,
        cloud: bool,
    ) {
        if self.loc != loc {
            self.leave_search();
        }
        if push && self.loc != loc {
            let prev = std::mem::replace(&mut self.loc, loc);
            self.back.push(prev);
            if self.back.len() > 100 {
                self.back.remove(0);
            }
            self.fwd.clear();
        } else {
            self.loc = loc;
        }
        self.cloud_volume = cloud;
        self.apply_folder_view(settings);
        self.reload(out, false);
    }

    fn apply_folder_view(&mut self, settings: &Settings) {
        self.collapsed.clear();
        if self.loc == Location::Gallery {
            self.view = ViewMode::Grid;
            self.group = GroupBy::Modified;
            return;
        }
        if let Some(p) = self.loc.path() {
            // Going through columns stays in columns.
            let columns = self.view == ViewMode::Columns;
            (self.view, self.sort, self.group) =
                settings.view_of(p, crate::platform::downloads_folder());
            if columns {
                self.view = ViewMode::Columns;
            }
        } else {
            // Recycle Bin, tags, duplicates…: don't inherit the last
            // place's view (e.g. Gallery's grid grouped by month).
            self.view = ViewMode::Details;
            self.sort = SortSpec::default();
            self.group = GroupBy::None;
        }
    }

    pub fn go_back(
        &mut self,
        out: &Outbox<Msg>,
        settings: &Settings,
        cloud: impl Fn(&Location) -> bool,
    ) {
        if let Some(prev) = self.back.pop() {
            self.leave_search();
            let cur = std::mem::replace(&mut self.loc, prev);
            // Select the folder we came from, like Explorer.
            self.select_after_nav(&cur);
            self.fwd.push(cur);
            self.cloud_volume = cloud(&self.loc);
            self.apply_folder_view(settings);
            self.reload(out, true);
        }
    }

    pub fn go_forward(
        &mut self,
        out: &Outbox<Msg>,
        settings: &Settings,
        cloud: impl Fn(&Location) -> bool,
    ) {
        if let Some(next) = self.fwd.pop() {
            self.leave_search();
            let cur = std::mem::replace(&mut self.loc, next);
            self.back.push(cur);
            self.cloud_volume = cloud(&self.loc);
            self.apply_folder_view(settings);
            self.reload(out, false);
        }
    }

    pub fn go_up(
        &mut self,
        out: &Outbox<Msg>,
        settings: &Settings,
        cloud: impl Fn(&Location) -> bool,
    ) {
        if let Location::DiskUsage(p) = &self.loc {
            if let Some(parent) = p.parent() {
                let loc = Location::DiskUsage(parent.to_path_buf());
                self.navigate(loc, true, out, settings, false);
            }
            return;
        }
        if let Location::Archive { file, inner } = &self.loc {
            let (file, inner) = (file.clone(), inner.clone());
            let loc = match inner.rsplit_once('/') {
                Some((up, _)) => Location::Archive {
                    file: file.clone(),
                    inner: up.to_string(),
                },
                None if !inner.is_empty() => Location::Archive {
                    file: file.clone(),
                    inner: String::new(),
                },
                None => match file.parent() {
                    Some(d) => Location::Folder(d.to_path_buf()),
                    None => return,
                },
            };
            let last = if inner.is_empty() {
                file.file_name().map(|n| n.to_string_lossy().into_owned())
            } else {
                inner.rsplit('/').next().map(str::to_owned)
            };
            self.navigate(loc, true, out, settings, false);
            if let Some(n) = last {
                self.pending_select = vec![n.into()];
            }
            return;
        }
        let Some(p) = self.path().map(Path::to_path_buf) else {
            return;
        };
        if let Some(parent) = p.parent() {
            let loc = Location::Folder(parent.to_path_buf());
            let c = cloud(&loc);
            self.navigate(loc, true, out, settings, c);
            if let Some(n) = p.file_name() {
                self.pending_select = vec![n.to_string_lossy().into()];
            }
        }
    }

    fn select_after_nav(&mut self, from: &Location) {
        if let (Some(from), Some(to)) = (from.path(), self.loc.path())
            && from.parent() == Some(to)
            && let Some(n) = from.file_name()
        {
            self.pending_select = vec![n.to_string_lossy().into()];
        }
    }

    /// (Re)load the current location. `keep_selection` remembers selected
    /// names and re-selects them after the reload.
    pub fn reload(&mut self, out: &Outbox<Msg>, keep_selection: bool) {
        if let Some(s) = &self.search {
            // Refreshing search results re-runs the search.
            let (q, root, content) = (s.query.clone(), s.root.clone(), s.content);
            self.start_search(q, root, content, out);
            return;
        }
        if keep_selection {
            let names: Vec<Box<str>> = self
                .sel
                .iter()
                .filter_map(|i| self.list.entries.get(i as usize).map(|e| e.name.clone()))
                .collect();
            if !names.is_empty() {
                self.pending_select = names;
            }
        }
        self.sort_job.stop();
        if !keep_selection {
            self.shown_at = Instant::now();
        }
        self.sel = Selection::default();
        self.cursor = None;
        self.anchor = None;
        self.error = None;
        self.load_ms = None;
        self.rows.clear();
        self.groups.clear();
        self.trash = None;
        if self.loc == Location::Gallery {
            // Every picture under the Pictures folder, newest first.
            let root = directories::UserDirs::new()
                .and_then(|u| {
                    u.picture_dir()
                        .map(Path::to_path_buf)
                        .or_else(|| Some(u.home_dir().join("Pictures")))
                })
                .unwrap_or_else(|| PathBuf::from("Pictures"));
            let mut q = Query::new("");
            q.kind = search::KindFilter::Image;
            self.start_search(q, root, false, out);
            self.sort = SortSpec::by(SortKey::Modified, false);
            return;
        }
        if self.loc == Location::RecycleBin {
            self.list = Listing::default();
            let (generation, cancel) = self.list_job.start();
            self.loading = true;
            self.load_started = Instant::now();
            self.last_batch = self.load_started;
            let pane = self.id;
            let out = out.clone();
            let _ = std::thread::Builder::new()
                .name("recycle".into())
                .spawn(move || {
                    let result = crate::fs::recycle::list();
                    if !cancel.is_cancelled() {
                        out.send(Msg::Recycle {
                            pane,
                            generation,
                            result,
                        });
                    }
                });
            return;
        }
        if let Location::Duplicates(root, focus) = &self.loc {
            let (root, focus) = (root.clone(), focus.clone());
            self.list = Listing::default();
            self.dups = None;
            self.dup_checked.clear();
            self.dup_stats = Arc::default();
            let stats = self.dup_stats.clone();
            let (generation, cancel) = self.list_job.start();
            self.loading = true;
            let pane = self.id;
            let out = out.clone();
            let _ = std::thread::Builder::new()
                .name("dupes".into())
                .spawn(move || {
                    let sets = crate::fs::dupes::find(&root, &focus, &cancel, &stats);
                    if !cancel.is_cancelled() {
                        out.send(Msg::Dups {
                            pane,
                            generation,
                            sets,
                        });
                    }
                });
            return;
        }
        if let Location::Tagged(tag) = self.loc {
            self.list = Listing::default();
            let (generation, cancel) = self.list_job.start();
            self.loading = true;
            self.load_started = Instant::now();
            self.last_batch = self.load_started;
            let pane = self.id;
            let out = out.clone();
            let _ = std::thread::Builder::new()
                .name("tagged".into())
                .spawn(move || {
                    let mut dirs: Vec<Box<str>> = Vec::new();
                    let mut index: HashMap<Box<str>, u32> = HashMap::new();
                    let mut entries = Vec::new();
                    for p in crate::tags::tagged(tag) {
                        if cancel.is_cancelled() {
                            return;
                        }
                        let (Some(parent), Some(name)) = (p.parent(), p.file_name()) else {
                            continue;
                        };
                        let Ok(md) = std::fs::symlink_metadata(crate::fs::paths::long_path(&p))
                        else {
                            continue;
                        };
                        let pd: Box<str> = parent.to_string_lossy().into();
                        let d = *index.entry(pd.clone()).or_insert_with(|| {
                            dirs.push(pd);
                            (dirs.len() - 1) as u32
                        });
                        let name = name.to_string_lossy().into_owned();
                        entries.push(Entry {
                            flags: crate::fs::list::flags_from_meta(&name, &md, false),
                            size: md.len(),
                            mtime: crate::fs::list::mtime_of(&md),
                            name: name.into_boxed_str(),
                            dir: d,
                        });
                    }
                    if !cancel.is_cancelled() {
                        out.send(Msg::Tagged {
                            pane,
                            generation,
                            entries,
                            dirs,
                        });
                    }
                });
            return;
        }
        if let Location::DiskUsage(dir) = &self.loc {
            let dir = dir.clone();
            self.list = Listing::for_folder(&dir);
            let (generation, cancel) = self.list_job.start();
            self.loading = true;
            self.load_started = Instant::now();
            self.last_batch = self.load_started;
            let pane = self.id;
            let out = out.clone();
            let _ = std::thread::Builder::new()
                .name("disk-usage".into())
                .spawn(move || {
                    let t0 = Instant::now();
                    let stop = std::sync::atomic::AtomicBool::new(false);
                    let mut entries = Vec::new();
                    let mut err = None;
                    match std::fs::read_dir(crate::fs::paths::long_path(&dir)) {
                        Ok(rd) => {
                            for de in rd.flatten() {
                                if cancel.is_cancelled() {
                                    return;
                                }
                                let Ok(md) = de.metadata() else { continue };
                                let name = de.file_name().to_string_lossy().into_owned();
                                let size = if md.is_dir() {
                                    crate::dirsize::measure(&de.path(), &stop)
                                        .map_or(0, |s| s.bytes)
                                } else {
                                    md.len()
                                };
                                entries.push(Entry {
                                    flags: crate::fs::list::flags_from_meta(&name, &md, false),
                                    name: name.into_boxed_str(),
                                    size,
                                    mtime: crate::fs::list::mtime_of(&md),
                                    dir: 0,
                                });
                            }
                        }
                        Err(e) => err = Some(crate::fs::paths::describe_io_error(&e, &dir)),
                    }
                    if !cancel.is_cancelled() {
                        out.send(Msg::List {
                            pane,
                            generation,
                            ev: ListEvent::Batch(entries),
                        });
                        out.send(Msg::List {
                            pane,
                            generation,
                            ev: ListEvent::Done {
                                error: err,
                                ms: t0.elapsed().as_millis() as u64,
                            },
                        });
                    }
                });
            return;
        }
        if let Location::Archive { file, inner } = &self.loc {
            let (file, inner) = (file.clone(), inner.clone());
            self.list = Listing::for_folder(&file.join(&inner));
            let (generation, cancel) = self.list_job.start();
            self.loading = true;
            self.load_started = Instant::now();
            self.last_batch = self.load_started;
            let pane = self.id;
            let out = out.clone();
            let _ = std::thread::Builder::new()
                .name("archive-list".into())
                .spawn(move || {
                    let t0 = Instant::now();
                    let (o2, c2) = (out.clone(), cancel.clone());
                    let failed = move || {
                        if !c2.is_cancelled() {
                            o2.send(Msg::List {
                                pane,
                                generation,
                                ev: ListEvent::Done {
                                    error: Some(
                                        "Could not open the archive: the file is damaged".into(),
                                    ),
                                    ms: 0,
                                },
                            });
                        }
                    };
                    let items = crate::jobs::guard(
                        || crate::fs::archive_view::read_items_until(&file, &cancel),
                        failed,
                    );
                    let ev = match items {
                        Ok(items) => {
                            let kids = crate::fs::archive_view::children(&items, &inner);
                            if !cancel.is_cancelled() {
                                out.send(Msg::List {
                                    pane,
                                    generation,
                                    ev: ListEvent::Batch(kids),
                                });
                            }
                            ListEvent::Done {
                                error: None,
                                ms: t0.elapsed().as_millis() as u64,
                            }
                        }
                        Err(e) => ListEvent::Done {
                            error: Some(format!("Could not open the archive: {e}")),
                            ms: 0,
                        },
                    };
                    if !cancel.is_cancelled() {
                        out.send(Msg::List {
                            pane,
                            generation,
                            ev,
                        });
                    }
                });
            return;
        }
        let Location::Folder(path) = &self.loc else {
            self.list_job.stop();
            self.list = Listing::default();
            self.loading = false;
            return;
        };
        self.list = Listing::for_folder(path);
        self.scripts_scanned = 0;
        let (generation, cancel) = self.list_job.start();
        self.loading = true;
        self.load_started = Instant::now();
        self.last_batch = self.load_started;
        let pane = self.id;
        let out = out.clone();
        list::spawn_list(path.clone(), self.cloud_volume, cancel, move |ev| {
            out.send(Msg::List {
                pane,
                generation,
                ev,
            })
        });
    }

    pub fn on_dups(&mut self, generation: u64, sets: Vec<crate::fs::dupes::DupSet>) {
        if !self.list_job.is_current(generation) {
            return;
        }
        self.list_job.finish(generation);
        self.loading = false;
        self.dups = Some(Arc::new(sets));
    }

    /// A multi-folder listing (tagged items) arrived.
    pub fn on_tagged(
        &mut self,
        generation: u64,
        entries: Vec<Entry>,
        dirs: Vec<Box<str>>,
        out: &Outbox<Msg>,
    ) {
        if !self.list_job.is_current(generation) {
            return;
        }
        self.list_job.finish(generation);
        self.list.entries = Arc::new(entries);
        self.list.dirs = Arc::new(dirs);
        self.loading = false;
        self.resort(out);
    }

    pub fn on_list(&mut self, generation: u64, ev: ListEvent, out: &Outbox<Msg>) {
        if !self.list_job.is_current(generation) {
            return;
        }
        self.last_batch = Instant::now();
        match ev {
            ListEvent::Batch(b) => {
                self.list.push_batch(b);
                self.sel.resize(self.list.len());
                self.rows_dirty = true;
            }
            ListEvent::Done { error, ms } => {
                self.list_job.finish(generation);
                self.loading = false;
                self.load_ms = Some(ms);
                self.error = error;
                self.resort(out);
            }
        }
    }

    pub fn on_recycle(
        &mut self,
        generation: u64,
        result: Result<crate::fs::recycle::Listing, String>,
        out: &Outbox<Msg>,
    ) {
        if !self.list_job.is_current(generation) {
            return;
        }
        self.list_job.finish(generation);
        self.loading = false;
        self.load_ms = Some(self.load_started.elapsed().as_millis() as u64);
        match result {
            Ok(l) => {
                let n = l.entries.len() as u32;
                self.list = Listing {
                    entries: Arc::new(l.entries),
                    dirs: Arc::new(l.dirs),
                    order: (0..n).collect(),
                    ..Default::default()
                };
                self.trash = Some(Arc::new(l.items));
                self.sel.resize(self.list.len());
            }
            Err(e) => self.error = Some(e),
        }
        self.rows_dirty = true;
        self.resort(out);
    }

    /// Selected Recycle Bin items.
    pub fn selected_trash(&self) -> Vec<trash::TrashItem> {
        let Some(t) = &self.trash else {
            return Vec::new();
        };
        self.selected()
            .into_iter()
            .filter_map(|i| t.get(i as usize).cloned())
            .collect()
    }

    /// Sort the listing with the current spec (inline when small).
    pub fn resort(&mut self, out: &Outbox<Msg>) {
        let n = self.list.len();
        if n <= INLINE_SORT_MAX && !self.sort.uses(SortKey::Created) {
            let cx = SortCtx {
                dirs: &self.list.dirs,
                scores: self.list.scores.as_deref().map(|v| v.as_slice()),
            };
            self.list.order = model::sort_order(&self.list.entries, self.sort, &cx);
            self.sort_job.stop();
            self.after_sort();
            return;
        }
        let (generation, cancel) = self.sort_job.start();
        let entries = Arc::clone(&self.list.entries);
        let dirs = Arc::clone(&self.list.dirs);
        let scores = self.list.scores.clone();
        let spec = self.sort;
        let pane = self.id;
        let out = out.clone();
        let _ = std::thread::Builder::new()
            .name("sort".into())
            .spawn(move || {
                let cx = SortCtx {
                    dirs: &dirs,
                    scores: scores.as_deref().map(|v| v.as_slice()),
                };
                let order = model::sort_order(&entries, spec, &cx);
                if !cancel.is_cancelled() {
                    out.send(Msg::Sorted {
                        pane,
                        generation,
                        order,
                    });
                }
            });
    }

    pub fn on_sorted(&mut self, generation: u64, order: Vec<u32>) {
        if !self.sort_job.is_current(generation) || order.len() != self.list.len() {
            return;
        }
        self.sort_job.finish(generation);
        self.list.order = order;
        self.after_sort();
    }

    fn after_sort(&mut self) {
        // Keep the focused entry focused across re-sorts.
        let focused = self.focused_entry();
        self.rows_dirty = true;
        self.pending_focus = focused;
    }

    /// Rebuild visible rows (filtering + grouping). Cheap, O(n).
    /// `show_system`: also show protected operating system files (hidden
    /// and system, like desktop.ini), which "hidden items" alone keeps out.
    pub fn rebuild_rows(&mut self, show_hidden: bool, show_system: bool) {
        if !self.rows_dirty {
            return;
        }
        self.rows_dirty = false;
        let entries = &self.list.entries;
        let filtered: Vec<u32>;
        let order: &[u32] = if show_hidden && show_system && self.only.is_none() {
            &self.list.order
        } else {
            filtered = self
                .list
                .order
                .iter()
                .copied()
                .filter(|&i| {
                    let e = &entries[i as usize];
                    let system = e.flags & model::flags::SYSTEM != 0;
                    (show_hidden || !e.is_hidden())
                        && (show_system || !system)
                        && self.only.as_ref().is_none_or(|o| o.shows(e))
                })
                .collect();
            &filtered
        };
        let (rows, groups) = model::build_rows(
            entries,
            order,
            self.group,
            &self.collapsed,
            crate::util::now_secs(),
        );
        self.rows = rows;
        self.groups = groups;
        // Apply pending selection by name.
        if !self.pending_select.is_empty() && !self.loading {
            let want = std::mem::take(&mut self.pending_select);
            self.sel.clear();
            let mut first_row = None;
            for (ri, r) in self.rows.iter().enumerate() {
                if let Row::Item(i) = r
                    && want
                        .iter()
                        .any(|w| **w == *self.list.entries[*i as usize].name)
                {
                    self.sel.set(*i, true);
                    first_row.get_or_insert(ri);
                }
            }
            if let Some(r) = first_row {
                self.cursor = Some(r);
                self.anchor = Some(r);
                self.scroll_to_row = Some(r);
            }
        } else if let Some(f) = self.pending_focus.take() {
            self.cursor = self.rows.iter().position(|r| *r == Row::Item(f));
            self.anchor = self.cursor;
        }
        if let Some(c) = self.cursor
            && c >= self.rows.len()
        {
            self.cursor = self.rows.len().checked_sub(1);
        }
    }

    pub fn focused_entry(&self) -> Option<u32> {
        match self.rows.get(self.cursor?)? {
            Row::Item(i) => Some(*i),
            Row::Header(_) => None,
        }
    }

    /// Selected entry indices in display order.
    pub fn selected(&self) -> Vec<u32> {
        if self.sel.is_empty() {
            return Vec::new();
        }
        self.rows
            .iter()
            .filter_map(|r| match r {
                Row::Item(i) if self.sel.contains(*i) => Some(*i),
                _ => None,
            })
            .collect()
    }

    pub fn selected_paths(&self) -> Vec<PathBuf> {
        self.selected()
            .into_iter()
            .filter_map(|i| self.list.path_of(i))
            .collect()
    }

    pub fn selected_size(&self) -> (u64, usize) {
        let mut total = 0;
        let mut files = 0;
        for i in self.sel.iter() {
            if let Some(e) = self.list.entries.get(i as usize)
                && !e.is_dir()
            {
                total += e.size;
                files += 1;
            }
        }
        (total, files)
    }

    pub fn select_only_row(&mut self, row: usize) {
        self.sel.clear();
        if let Some(Row::Item(i)) = self.rows.get(row) {
            self.sel.set(*i, true);
        }
        self.cursor = Some(row);
        self.anchor = Some(row);
    }

    pub fn select_range(&mut self, a: usize, b: usize, additive: bool) {
        if !additive {
            self.sel.clear();
        }
        let (lo, hi) = if a <= b { (a, b) } else { (b, a) };
        for r in lo..=hi.min(self.rows.len().saturating_sub(1)) {
            if let Row::Item(i) = self.rows[r] {
                self.sel.set(i, true);
            }
        }
    }

    /// Select what isn't selected and the other way round.
    pub fn invert_selection(&mut self) {
        for r in &self.rows {
            if let Row::Item(i) = r {
                self.sel.toggle(*i);
            }
        }
    }

    pub fn select_all(&mut self) {
        for r in &self.rows {
            if let Row::Item(i) = r {
                self.sel.set(*i, true);
            }
        }
    }

    pub fn toggle_group(&mut self, g: u16) {
        if let Some(group) = self.groups.get(g as usize) {
            let label = group.label.clone();
            if let Some(p) = self.collapsed.iter().position(|c| *c == label) {
                self.collapsed.remove(p);
            } else {
                self.collapsed.push(label);
            }
            self.rows_dirty = true;
        }
    }

    /// Stop and forget the current place's search when moving elsewhere
    /// (otherwise the next place would re-run it, e.g. Gallery's picture
    /// scan showing up in the Recycle Bin).
    fn leave_search(&mut self) {
        if let Some(s) = &mut self.search {
            s.job.stop();
        }
        self.clear_search_state();
    }

    fn clear_search_state(&mut self) {
        self.search = None;
        self.search_text.clear();
        self.search_dirty_at = None;
    }

    /// Start (or restart) a search; results replace the listing.
    pub fn start_search(&mut self, query: Query, root: PathBuf, content: bool, out: &Outbox<Msg>) {
        self.list_job.stop();
        self.sort_job.stop();
        let mut job = self.search.take().map(|s| s.job).unwrap_or_default();
        let (generation, cancel) = job.start();
        let stats = Arc::new(Stats::default());
        self.list = Listing {
            scores: Some(Arc::new(Vec::new())),
            ..Default::default()
        };
        self.scripts_scanned = 0;
        self.sel = Selection::default();
        self.cursor = None;
        self.anchor = None;
        self.error = None;
        self.loading = false;
        self.rows_dirty = true;
        if query.fuzzy {
            self.sort = SortSpec::by(SortKey::Relevance, true);
        } else if self.sort.key == SortKey::Relevance {
            self.sort = SortSpec::default();
        }
        let pane = self.id;
        let send = {
            let out = out.clone();
            move |ev| {
                out.send(Msg::Search {
                    pane,
                    generation,
                    ev,
                })
            }
        };
        if content {
            crate::fs::content_search::spawn(
                root.clone(),
                query.clone(),
                cancel,
                Arc::clone(&stats),
                send,
            );
        } else {
            search::spawn(
                root.clone(),
                query.clone(),
                cancel,
                Arc::clone(&stats),
                send,
            );
        }
        self.search = Some(SearchState {
            query,
            root,
            job,
            stats,
            started: Instant::now(),
            first_ms: None,
            done_ms: None,
            dir_index: HashMap::new(),
            content,
        });
    }

    pub fn on_search(&mut self, generation: u64, ev: SearchEvent, out: &Outbox<Msg>) {
        let Some(s) = &mut self.search else { return };
        if !s.job.is_current(generation) {
            return;
        }
        match ev {
            SearchEvent::Batch(hits) => {
                s.first_ms
                    .get_or_insert(s.started.elapsed().as_millis() as u64);
                let dirs = Arc::make_mut(&mut self.list.dirs);
                let scores = Arc::make_mut(self.list.scores.get_or_insert_with(Default::default));
                let entries = Arc::make_mut(&mut self.list.entries);
                for mut h in hits {
                    let d = match s.dir_index.get(&h.parent) {
                        Some(&d) => d,
                        None => {
                            let d = dirs.len() as u32;
                            dirs.push(h.parent.clone());
                            s.dir_index.insert(h.parent, d);
                            d
                        }
                    };
                    h.entry.dir = d;
                    let idx = entries.len() as u32;
                    if let Some(line) = h.line {
                        self.list.lines.insert(idx, line);
                    }
                    entries.push(h.entry);
                    scores.push(h.score);
                    self.list.order.push(idx);
                }
                self.sel.resize(entries.len());
                self.rows_dirty = true;
            }
            SearchEvent::Done { ms, error } => {
                s.job.finish(generation);
                // Measure on the UI clock so it is comparable with first_ms.
                let _ = ms;
                s.done_ms = Some(s.started.elapsed().as_millis() as u64);
                if let Some(e) = error {
                    self.error = Some(e);
                }
                self.resort(out);
            }
        }
    }

    /// Keep search results true after a rename, move or delete, without
    /// searching again.
    pub fn follow(&mut self, moves: &HashMap<PathBuf, Option<PathBuf>>, out: &Outbox<Msg>) {
        if self.search.is_none() {
            return;
        }
        let Some(map) = self.list.follow(moves) else {
            return;
        };
        if let Some(s) = &mut self.search {
            s.dir_index = (0u32..)
                .zip(self.list.dirs.iter())
                .map(|(i, d)| (d.clone(), i))
                .collect();
        }
        let mut sel = Selection::default();
        sel.resize(self.list.len());
        for i in self.sel.iter() {
            if let Some(Some(n)) = map.get(i as usize) {
                sel.set(*n, true);
            }
        }
        self.sel = sel;
        // The rows still hold the old numbers until they are rebuilt.
        for r in &mut self.rows {
            if let Row::Item(i) = r {
                *i = map.get(*i as usize).copied().flatten().unwrap_or(u32::MAX);
            }
        }
        self.rows.retain(|r| *r != Row::Item(u32::MAX));
        self.cursor = self.cursor.filter(|c| *c < self.rows.len());
        self.anchor = None;
        self.rows_dirty = true;
        self.resort(out);
    }

    /// Stop a running search, keeping its results. True if one was running.
    pub fn stop_search(&mut self) -> bool {
        match &mut self.search {
            Some(s) if s.running() => {
                s.job.stop();
                s.done_ms = Some(s.started.elapsed().as_millis() as u64);
                true
            }
            _ => false,
        }
    }

    /// Leave search mode and show the folder again.
    pub fn end_search(&mut self, out: &Outbox<Msg>) {
        if self.search.is_none() {
            return;
        }
        self.clear_search_state();
        self.sort = SortSpec::default();
        self.reload(out, false);
    }

    /// Free memory held by this pane (closing a tab/pane).
    pub fn release(&mut self) {
        self.search = None;
        self.list_job.stop();
        self.sort_job.stop();
        self.list = Listing::default();
        self.trash = None;
        self.rows = Vec::new();
        self.groups = Vec::new();
        self.sel = Selection::default();
    }

    pub fn is_slow(&self) -> bool {
        self.loading && self.last_batch.elapsed().as_secs_f32() > 2.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn results_follow_renames_and_deletes() {
        let e = |name: &str, dir| Entry {
            name: name.into(),
            dir,
            size: 0,
            mtime: 0,
            flags: 0,
        };
        let mut l = Listing {
            entries: Arc::new(vec![e("a", 0), e("b", 1), e("c", 1), e("d", 2)]),
            dirs: Arc::new(vec!["/r".into(), "/r/x".into(), "/r/x/y".into()]),
            order: vec![3, 2, 1, 0],
            ..Default::default()
        };
        l.lines.insert(3, "hit".into());
        let mv = |v: &[(&str, Option<&str>)]| -> HashMap<PathBuf, Option<PathBuf>> {
            v.iter()
                .map(|(a, b)| (PathBuf::from(a), b.map(PathBuf::from)))
                .collect()
        };
        assert!(l.follow(&mv(&[("/other/a", None)])).is_none());
        let map = l
            .follow(&mv(&[("/r/x/b", None), ("/r/a", Some("/r/n/a2"))]))
            .unwrap();
        assert_eq!(map, [Some(0), None, Some(1), Some(2)]);
        assert_eq!(l.order, [2, 1, 0]);
        assert_eq!(l.path_of(0), Some("/r/n/a2".into()));
        assert_eq!(l.lines.get(&2).map(|s| &**s), Some("hit"));
        // A folder takes what is inside along.
        l.follow(&mv(&[("/r/x", Some("/r/z"))])).unwrap();
        assert_eq!(l.path_of(1), Some("/r/z/c".into()));
        assert_eq!(l.path_of(2), Some("/r/z/y/d".into()));
        l.follow(&mv(&[("/r/z", None)])).unwrap();
        assert_eq!(l.len(), 1);
    }
}
