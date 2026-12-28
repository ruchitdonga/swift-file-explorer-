//! File operations UI: commands, clipboard, inline rename, context menu,
//! drag and drop, progress panel, conflict / confirm dialogs, undo/redo.
//! All disk work runs in `fs::ops` on worker threads.

use super::pane::{Location, Pane};
use super::{Action, App, Msg, ToastKind};
use crate::fs::ops::{
    self, Asker, Choice, ConflictAsk, Journal, OpHandle, OpKind, OpResult, OsTrash, Progress,
};
use crate::jobs::Cancel;
use crate::platform::clipboard::Clip;
use egui::{Color32, Pos2, Rect, vec2};
use std::collections::{HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

pub enum OpMsg {
    Done {
        op: u64,
        res: OpResult,
        mode: JMode,
        after: After,
    },
    Conflict(ConflictAsk),
    /// App commands for the open context menu (Windows shell).
    #[cfg_attr(not(windows), allow(dead_code))]
    AppCmds {
        frame: u64,
        cmds: Vec<AppCmd>,
    },
}

/// A command another app put in the Windows context menu (WinRAR,
/// 7-Zip, Git…), shown under "More from apps".
#[derive(Clone, Debug)]
pub struct AppCmd {
    pub label: String,
    pub path: Vec<String>,
    pub children: Vec<AppCmd>,
}

#[cfg(windows)]
fn to_app_cmds(v: Vec<crate::platform::windows::shell::ShellCmd>) -> Vec<AppCmd> {
    v.into_iter()
        .map(|c| AppCmd {
            label: c.label,
            path: c.path,
            children: to_app_cmds(c.children),
        })
        .collect()
}

/// Draw app commands (submenus nest). Sets `chosen` to the clicked one.
fn app_cmds_ui(ui: &mut egui::Ui, cmds: &[AppCmd], chosen: &mut Option<Vec<String>>) {
    for c in cmds {
        if c.children.is_empty() {
            if super::toolbar::menu_row(ui, None, &c.label, "", true) {
                *chosen = Some(c.path.clone());
            }
        } else {
            ui.menu_button(c.label.as_str(), |ui| {
                ui.set_min_width(220.0);
                app_cmds_ui(ui, &c.children, chosen);
            });
        }
    }
}

/// How a finished operation goes into the undo journal.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum JMode {
    Record,
    Undo,
    Redo,
    Skip,
}

/// What to do in the UI when an operation finishes.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum After {
    Nothing,
    /// Select the created items in panes showing their folder.
    Select,
    /// Start inline rename of the created item in this pane.
    Rename(u64),
    /// Put the created items on the clipboard (copying out of an archive).
    Clipboard,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum DropMode {
    /// Move on the same volume, copy across volumes (Explorer's rule).
    Auto,
    Copy,
    Move,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Cmd {
    Open,
    OpenNewTab,
    OpenOtherPane,
    Cut,
    Copy,
    Paste,
    PasteInto,
    /// A copy beside each selected item.
    Duplicate,
    CopyPath,
    Rename,
    Trash,
    DeletePermanent,
    NewFolder,
    NewFile,
    Refresh,
    Undo,
    Redo,
    SelectAll,
    SelectNone,
    InvertSelection,
    NewWindow,
    CreateShortcut,
    PinCurrent,
    Share,
    Pin,
    Terminal,
    Properties,
    Extract,
    Compress,
    Restore,
    EmptyBin,
    /// Windows' own context menu ("Show more options").
    MoreOptions,
    MapDrive,
    DisconnectDrive,
    RotateRight,
    RotateLeft,
    SetWallpaper,
    Mount,
    /// Browse a zip/7z/rar like a folder.
    BrowseArchive,
    /// Extract the selection out of the archive being browsed.
    ExtractSelected,
    /// Dual pane: mark differences between the two folders.
    Compare,
    /// Compare mode: copy only-here and newer files to the other side.
    CopyDifferences,
    SyncFolders,
    CompareFiles,
    /// Open the disk usage map for the selected / current folder.
    DiskUsage,
    /// Find duplicate files under the selected / current folder.
    FindDuplicates,
    /// Over Wi-Fi to another PC with Swift.
    SendNearby,
    /// Set up folder rules.
    FolderRules,
    Checksums,
    WhoLocks,
    AddToShelf,
    Compress7z,
}

pub enum Dialog {
    /// `no_bin`: asked because the drive has no Recycle Bin.
    PermanentDelete { paths: Vec<PathBuf>, no_bin: bool },
    /// Delete Recycle Bin items for good (`all` = Empty Recycle Bin).
    Purge {
        items: Vec<trash::TrashItem>,
        all: bool,
    },
    BatchRename {
        items: Vec<(PathBuf, bool)>,
        rule: ops::RenameRule,
        start: String,
    },
}

pub struct Rename {
    pub pane: u64,
    pub name: Box<str>,
    pub idx: u32,
    pub text: String,
    pub init: bool,
    pub is_dir: bool,
}

pub struct Menu {
    pub pane: u64,
    pub pos: Pos2,
    pub on_item: bool,
    pub frame: u64,
    /// `None` while loading (Windows); empty when there are none.
    pub apps: Option<Vec<AppCmd>>,
}

pub struct Drag {
    pub paths: Vec<PathBuf>,
    pub start: Instant,
    /// Up to three dragged entries (pane id, index) for the preview.
    pub preview: Vec<(u64, u32)>,
}

#[derive(Default)]
pub struct OpsState {
    pub journal: Journal,
    pub running: Vec<OpHandle>,
    pub conflicts: VecDeque<ConflictAsk>,
    conflict_all: bool,
    pub dialog: Option<Dialog>,
    pub rename: Option<Rename>,
    pending_rename: Option<(u64, PathBuf)>,
    pub menu: Option<Menu>,
    /// Items cut to the clipboard (drawn dimmed).
    pub cut: HashSet<PathBuf>,
    pub drag: Option<Drag>,
    /// What was last dragged out of the window, and when that ended.
    pub dragged_out: Option<(std::time::Instant, Vec<PathBuf>)>,
    pub drop_zones: Vec<(u64, Rect, Option<u32>)>,
    /// Sidebar "Quick access" area: dropping folders there pins them.
    pub pin_zone: Option<Rect>,
    /// Sidebar shelf: dropping items there collects them.
    pub shelf_zone: Option<Rect>,
    clip: Option<Clip>,
    undo_busy: bool,
    /// Where the custom menu was, for "Show more options".
    native_menu_at: Option<Pos2>,
}

impl OpsState {
    /// A modal dialog owns the keyboard.
    pub fn modal(&self) -> bool {
        self.dialog.is_some() || !self.conflicts.is_empty()
    }
}

fn plural(n: usize) -> String {
    if n == 1 {
        "1 item".into()
    } else {
        format!("{} items", crate::util::fmt_count(n))
    }
}

pub(super) fn file_name(p: &Path) -> String {
    p.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| crate::fs::paths::display(p))
}

impl App {
    pub(super) fn clip(&mut self) -> Clip {
        if let Some(c) = &self.ops.clip {
            return c.clone();
        }
        let out = self.out.clone();
        let c = Clip::spawn(Box::new(move |e| {
            out.send(Msg::Toast(ToastKind::Error, e));
        }));
        self.ops.clip = Some(c.clone());
        c
    }

    /// Folder of the focused pane, if it is a real folder (not search).
    pub(super) fn target_dir(&self) -> Option<PathBuf> {
        let p = self.pane();
        match &p.loc {
            Location::Folder(d) if p.search.is_none() => Some(d.clone()),
            _ => None,
        }
    }

    /// Run `f` on a worker as a tracked operation.
    pub(super) fn spawn_op<F>(&mut self, title: String, mode: JMode, after: After, f: F)
    where
        F: FnOnce(&Progress, &Cancel, &Asker) -> OpResult + Send + 'static,
    {
        let h = OpHandle::new(title);
        let (id, progress, cancel) = (h.id, h.progress.clone(), h.cancel.clone());
        self.ops.running.push(h);
        let out = self.out.clone();
        let spawned = std::thread::Builder::new()
            .name("fileop".into())
            .spawn(move || {
                let o2 = out.clone();
                let ask = move |mut q: ConflictAsk| {
                    q.op = id;
                    o2.send(Msg::Op(OpMsg::Conflict(q)))
                };
                let o3 = out.clone();
                let failed = move || {
                    // It may have been holding the transfer queue.
                    ops::QUEUE_LOST.store(true, Ordering::Relaxed);
                    o3.send(Msg::Op(OpMsg::Done {
                        op: id,
                        res: OpResult {
                            errors: vec![
                                "Something went wrong inside Swift, so this stopped early. \
                                 Check the result before going on."
                                    .into(),
                            ],
                            ..Default::default()
                        },
                        mode,
                        after,
                    }));
                };
                let res = crate::jobs::guard(|| f(&progress, &cancel, &ask), failed);
                out.send(Msg::Op(OpMsg::Done {
                    op: id,
                    res,
                    mode,
                    after,
                }));
            });
        if spawned.is_err() {
            self.ops.running.retain(|o| o.id != id);
            self.toast(ToastKind::Error, "Could not start the operation");
        }
    }

    pub(super) fn on_op_msg(&mut self, m: OpMsg) {
        match m {
            OpMsg::AppCmds { frame, cmds } => {
                if let Some(menu) = &mut self.ops.menu
                    && menu.frame == frame
                {
                    menu.apps = Some(cmds);
                }
            }
            OpMsg::Conflict(q) => {
                if self.ops.running.iter().any(|o| o.id == q.op) {
                    if self.ops.conflicts.is_empty() {
                        self.ops.conflict_all = false;
                    }
                    self.ops.conflicts.push_back(q);
                }
            }
            OpMsg::Done {
                op,
                res,
                mode,
                after,
            } => self.op_done(op, res, mode, after),
        }
    }

    fn op_done(&mut self, op: u64, res: OpResult, mode: JMode, after: After) {
        let title = self
            .ops
            .running
            .iter()
            .find(|o| o.id == op)
            .map(|o| o.title.clone());
        self.ops.running.retain(|o| o.id != op);
        self.ops.conflicts.retain(|c| c.op != op);
        if matches!(mode, JMode::Undo | JMode::Redo) {
            self.ops.undo_busy = false;
        }
        if !res.errors.is_empty() {
            let n = res.errors.len();
            let mut text = res.errors[..n.min(3)].join("\n");
            if n > 3 {
                text.push_str(&format!("\n…and {} more", n - 3));
            }
            let in_use = res.errors.iter().any(|e| {
                let e = e.to_ascii_lowercase();
                e.contains("os error 32")
                    || e.contains("used by another process")
                    || e.contains("file is in use")
                    || e.contains("text file busy")
            });
            if in_use {
                text.push_str(
                    "\nA file is open in another program: right-click it › What's using this?",
                );
            }
            self.toast(ToastKind::Error, text);
        }
        if res.cancelled {
            self.toast(
                ToastKind::Info,
                format!("Cancelled: {}", title.clone().unwrap_or_default()),
            );
        }
        if !res.no_bin.is_empty() && self.ops.dialog.is_none() {
            self.ops.dialog = Some(Dialog::PermanentDelete {
                paths: res.no_bin,
                no_bin: true,
            });
        }
        // What went where, for tags and for lists that aren't one folder.
        let mut moves: std::collections::HashMap<PathBuf, Option<PathBuf>> =
            res.gone.iter().map(|p| (p.clone(), None)).collect();
        let mut restored: Vec<PathBuf> = Vec::new();
        match &res.undo {
            Some(ops::Undo::Rename(v) | ops::Undo::Move(v)) => {
                moves.extend(v.iter().map(|(from, to)| (from.clone(), Some(to.clone()))));
            }
            Some(ops::Undo::Trash { paths, .. }) => {
                moves.extend(paths.iter().map(|p| (p.clone(), None)));
            }
            Some(ops::Undo::Restore(paths)) => restored = paths.clone(),
            _ => {}
        }
        if !res.gone.is_empty() {
            crate::tags::follow(&ops::Undo::Trash {
                paths: res.gone,
                at: 0,
            });
        }
        if let Some(u) = res.undo {
            crate::tags::follow(&u);
            match mode {
                JMode::Record => self.ops.journal.push(u),
                JMode::Undo => {
                    let t = title.clone().unwrap_or_default();
                    self.toast(ToastKind::Info, t.replacen("Undoing", "Undid", 1));
                    self.ops.journal.push_redo(u);
                }
                JMode::Redo => {
                    self.toast(ToastKind::Info, "Redone");
                    self.ops.journal.push_undo_keep_redo(u);
                }
                JMode::Skip => {}
            }
        }
        let out = self.out.clone();
        if !moves.is_empty() {
            for t in &mut self.tabs {
                for p in &mut t.panes {
                    p.follow(&moves, &out);
                }
            }
        }
        self.refresh_dirs(&res.changed, !moves.is_empty());
        // Restored items show up again in searches of their folder.
        for t in &mut self.tabs {
            for p in &mut t.panes {
                if p.search.as_ref().is_some_and(|s| {
                    restored
                        .iter()
                        .any(|r| crate::fs::paths::is_within(r, &s.root))
                }) {
                    p.reload(&out, true);
                }
            }
        }
        for t in &mut self.tabs {
            for p in &mut t.panes {
                if p.loc == Location::RecycleBin {
                    p.reload(&out, false);
                } else if matches!(p.loc, Location::Tagged(_)) {
                    p.reload(&out, true);
                }
            }
        }
        match after {
            After::Nothing => {}
            After::Clipboard => {
                if !res.created.is_empty() && !res.cancelled {
                    self.ops.cut.clear();
                    let n = res.created.len();
                    self.clip().set_files(res.created, false);
                    self.toast(
                        ToastKind::Info,
                        format!(
                            "Copied {} from the archive. Paste where you want.",
                            plural(n)
                        ),
                    );
                }
            }
            After::Select => {
                for t in &mut self.tabs {
                    for p in &mut t.panes {
                        let dir = p.dir();
                        if dir.is_none() && !matches!(p.loc, Location::Tagged(_)) {
                            continue;
                        }
                        let names: Vec<Box<str>> = res
                            .created
                            .iter()
                            .filter(|c| {
                                dir.as_ref().is_none_or(|dir| {
                                    c.parent()
                                        .is_some_and(|d| crate::fs::paths::same_path(d, dir))
                                })
                            })
                            .filter_map(|c| c.file_name().map(|n| n.to_string_lossy().into()))
                            .collect();
                        if !names.is_empty() && p.search.is_none() {
                            p.pending_select = names;
                        }
                    }
                }
            }
            After::Rename(pane) => {
                if let Some(c) = res.created.first() {
                    if let Some(p) = self.pane_by_id(pane)
                        && let Some(n) = c.file_name()
                    {
                        p.pending_select = vec![n.to_string_lossy().into()];
                    }
                    self.ops.pending_rename = Some((pane, c.clone()));
                }
            }
        }
    }

    // ------------------------------------------------------------ commands

    pub(super) fn on_key_ops(&mut self, ctx: &egui::Context, key: egui::Key, m: egui::Modifiers) {
        use egui::Key;
        let ctrl = m.command && !m.alt;
        let cmd = match key {
            Key::F2 => Cmd::Rename,
            Key::Delete if m.shift && !ctrl => Cmd::DeletePermanent,
            Key::Delete if !ctrl => Cmd::Trash,
            Key::C if ctrl && m.shift => Cmd::CopyPath,
            Key::C if ctrl => Cmd::Copy,
            Key::X if ctrl => Cmd::Cut,
            Key::V if ctrl => Cmd::Paste,
            Key::D if ctrl && !m.shift => Cmd::Duplicate,
            Key::Insert if ctrl => Cmd::Copy,
            Key::Insert if m.shift => Cmd::Paste,
            Key::Z if ctrl && m.shift => Cmd::Redo,
            Key::Z if ctrl => Cmd::Undo,
            Key::Y if ctrl => Cmd::Redo,
            Key::N if ctrl && m.shift => Cmd::NewFolder,
            Key::F10 if m.shift && cfg!(windows) => Cmd::MoreOptions,
            // The Menu key: the right-click menu, by the focused item.
            Key::Menu | Key::F10 if m.shift || key == Key::Menu => {
                let p = self.pane();
                let b = p.vs.body;
                let row = p.cursor.unwrap_or(0) as f32 * super::view::row_h();
                let y = if p.view == crate::settings::ViewMode::Details {
                    (row - p.vs.scroll_y + super::view::row_h() * 0.7).clamp(0.0, b.height())
                } else {
                    b.height() / 3.0
                };
                let a = Action::ContextMenu {
                    pane: p.id,
                    pos: b.min + egui::vec2(90.0_f32.min(b.width() / 2.0), y),
                    on_item: !p.selected().is_empty(),
                };
                self.actions.push(a);
                return;
            }
            _ => return,
        };
        self.run_cmd(ctx, cmd);
    }

    pub(super) fn run_cmd(&mut self, ctx: &egui::Context, cmd: Cmd) {
        if self.pane().loc == Location::RecycleBin {
            self.recycle_cmd(cmd);
            return;
        }
        if let Location::Archive { file, inner } = self.pane().loc.clone() {
            self.archive_cmd(cmd, file, inner);
            return;
        }
        let sel = self.pane().selected_paths();
        match cmd {
            Cmd::Open => self.open_selection(),
            Cmd::OpenOtherPane => {
                let p = self.pane();
                let dir = p
                    .selected()
                    .into_iter()
                    .filter(|i| p.list.entries.get(*i as usize).is_some_and(|e| e.is_dir()))
                    .find_map(|i| p.list.path_of(i));
                if let Some(d) = dir {
                    self.open_in_other_pane(Location::Folder(d));
                }
            }
            Cmd::OpenNewTab => {
                let p = self.pane();
                let dirs: Vec<PathBuf> = p
                    .selected()
                    .into_iter()
                    .filter(|i| p.list.entries.get(*i as usize).is_some_and(|e| e.is_dir()))
                    .filter_map(|i| p.list.path_of(i))
                    .collect();
                for d in dirs {
                    self.open_tab(Location::Folder(d), false);
                }
            }
            Cmd::Copy | Cmd::Cut if !sel.is_empty() => {
                let cut = cmd == Cmd::Cut;
                self.ops.cut = if cut {
                    sel.iter().cloned().collect()
                } else {
                    HashSet::new()
                };
                self.clip().set_files(sel, cut);
            }
            Cmd::Copy | Cmd::Cut => {}
            Cmd::Paste if self.pane().loc == Location::Downloads => self.paste_links(),
            Cmd::Paste | Cmd::PasteInto => {
                let dest = if cmd == Cmd::PasteInto {
                    sel.first().cloned()
                } else {
                    self.target_dir()
                };
                let Some(dest) = dest else {
                    self.toast(ToastKind::Info, "Open a folder to paste into");
                    return;
                };
                self.ops.cut.clear();
                let clip = self.clip();
                let title = format!("Pasting into {}", file_name(&dest));
                // Onto a cloud drive: the fast direct upload, like dropping.
                let upload = self.upload_route(&dest);
                let as_file = self.settings.paste_as_file;
                self.spawn_op(
                    title,
                    JMode::Record,
                    After::Select,
                    move |p, c, ask| match clip.get_files() {
                        Ok((files, cut)) => {
                            let r = match upload.filter(|u| u.takes(&files)) {
                                Some(u) => upload_direct(&u, &files, &dest, cut, p, c, ask),
                                None => {
                                    let kind = if cut { OpKind::Move } else { OpKind::Copy };
                                    ops::run_transfer(kind, &files, &dest, p, c, ask, &OsTrash)
                                }
                            };
                            if cut && files.iter().all(|f| f.symlink_metadata().is_err()) {
                                clip.forget(files);
                            }
                            r
                        }
                        // No files: a copied picture or text becomes one.
                        Err(e) if as_file => match clip.get_loose() {
                            Some(l) => crate::fs::paste::save(l, &dest),
                            None => OpResult {
                                errors: vec![e],
                                ..Default::default()
                            },
                        },
                        Err(e) => OpResult {
                            errors: vec![e],
                            ..Default::default()
                        },
                    },
                );
            }
            Cmd::CopyPath if !sel.is_empty() => {
                let text = sel
                    .iter()
                    .map(|p| {
                        let s = crate::fs::paths::display(p);
                        if cfg!(windows) { format!("\"{s}\"") } else { s }
                    })
                    .collect::<Vec<_>>()
                    .join(if cfg!(windows) { "\r\n" } else { "\n" });
                self.clip().set_text(text);
            }
            Cmd::CopyPath => {
                if let Some(d) = self.pane().path().map(Path::to_path_buf) {
                    self.clip().set_text(crate::fs::paths::display(&d));
                }
            }
            Cmd::Rename => self.begin_rename(),
            Cmd::Trash if !sel.is_empty() => {
                let title = format!("Moving {} to the Recycle Bin", plural(sel.len()));
                self.spawn_op(title, JMode::Record, After::Nothing, move |_, _, _| {
                    ops::run_trash(&sel, &OsTrash)
                });
            }
            Cmd::DeletePermanent if !sel.is_empty() => {
                self.ops.dialog = Some(Dialog::PermanentDelete {
                    paths: sel,
                    no_bin: false,
                });
            }
            Cmd::Trash | Cmd::DeletePermanent => {}
            Cmd::NewFolder | Cmd::NewFile => {
                let Some(dir) = self.target_dir() else {
                    return;
                };
                let folder = cmd == Cmd::NewFolder;
                let pane = self.pane().id;
                self.spawn_op(
                    "Creating".into(),
                    JMode::Record,
                    After::Rename(pane),
                    move |_, _, _| match ops::create_new(&dir, folder) {
                        Ok((p, u)) => OpResult {
                            undo: Some(u),
                            changed: vec![dir],
                            created: vec![p],
                            ..Default::default()
                        },
                        Err(e) => OpResult {
                            errors: vec![e],
                            ..Default::default()
                        },
                    },
                );
            }
            Cmd::Refresh => self.refresh(),
            Cmd::Undo | Cmd::Redo => self.undo_redo(cmd == Cmd::Undo),
            Cmd::SelectAll => self.pane_mut().select_all(),
            Cmd::SelectNone => self.pane_mut().sel.clear(),
            Cmd::Share => {
                #[cfg(windows)]
                if !sel.is_empty()
                    && let Err(e) = crate::platform::windows::shell::share(sel.clone(), self.hwnd)
                {
                    self.toast(ToastKind::Error, e);
                }
            }
            Cmd::PinCurrent => {
                if let Some(p) = self.pane().path().map(Path::to_path_buf)
                    && !self.settings.pinned.contains(&p)
                {
                    self.settings.pinned.push(p);
                    self.settings_dirty = true;
                }
            }
            Cmd::InvertSelection => self.pane_mut().invert_selection(),
            Cmd::NewWindow => {
                // A folder selected: open it; else this folder.
                let target = sel
                    .iter()
                    .find(|p| p.is_dir())
                    .cloned()
                    .or_else(|| self.pane().path().map(Path::to_path_buf));
                self.spawn_window(target, None);
            }
            Cmd::Duplicate if !sel.is_empty() => {
                let title = format!("Duplicating {}", plural(sel.len()));
                self.spawn_op(title, JMode::Record, After::Select, move |p, c, ask| {
                    ops::run_duplicate(&sel, p, c, ask, &OsTrash)
                });
            }
            Cmd::Duplicate => {}
            Cmd::CreateShortcut => {
                let mut made = 0;
                for p in &sel {
                    if crate::platform::create_shortcut(p).is_ok() {
                        made += 1;
                    }
                }
                if made > 0 {
                    self.refresh();
                } else if !sel.is_empty() {
                    self.toast(ToastKind::Error, "Could not create the shortcut");
                }
            }
            Cmd::Pin => {
                for p in sel {
                    if !self.settings.pinned.contains(&p) {
                        self.settings.pinned.push(p);
                    }
                }
                self.settings_dirty = true;
            }
            Cmd::Terminal => {
                let dir = self
                    .target_dir()
                    .or_else(|| sel.first().and_then(|p| p.parent().map(Path::to_path_buf)));
                if let Some(d) = dir {
                    let out = self.out.clone();
                    let _ = std::thread::Builder::new()
                        .name("terminal".into())
                        .spawn(move || {
                            if let Err(e) = crate::platform::open_terminal(&d) {
                                out.send(Msg::Toast(
                                    ToastKind::Error,
                                    format!("Could not open a terminal: {e}"),
                                ));
                            }
                        });
                }
            }
            Cmd::Properties => self.show_properties(),
            Cmd::Extract => {
                for z in sel
                    .into_iter()
                    .filter(|p| crate::fs::archive_view::kind_of(p).is_some() && !p.is_dir())
                {
                    let title = format!("Extracting {}", file_name(&z));
                    self.spawn_op(title, JMode::Record, After::Select, move |p, c, _| {
                        super::dial_ui::extract_any(&z, p, c)
                    });
                }
            }
            Cmd::Compress if !sel.is_empty() => {
                let title = format!("Compressing {}", plural(sel.len()));
                self.spawn_op(
                    title,
                    JMode::Record,
                    After::Rename(self.pane().id),
                    move |p, c, _| crate::fs::archive::compress(&sel, p, c),
                );
            }
            Cmd::Compress7z if !sel.is_empty() => {
                let title = format!("Compressing {} to 7z", plural(sel.len()));
                self.spawn_op(
                    title,
                    JMode::Record,
                    After::Rename(self.pane().id),
                    move |p, c, _| {
                        crate::fs::archive::compress_as(
                            &sel,
                            crate::fs::archive::Format::SevenZ,
                            p,
                            c,
                        )
                    },
                );
            }
            Cmd::Compress | Cmd::Compress7z | Cmd::Restore | Cmd::EmptyBin => {}
            Cmd::RotateRight | Cmd::RotateLeft => {
                let cw = matches!(cmd, Cmd::RotateRight);
                let imgs: Vec<PathBuf> = sel
                    .into_iter()
                    .filter(|p| {
                        p.extension()
                            .is_some_and(|e| crate::fs::image_ops::can_rotate(&e.to_string_lossy()))
                    })
                    .collect();
                if !imgs.is_empty() {
                    let title = format!("Rotating {}", plural(imgs.len()));
                    self.spawn_op(title, JMode::Record, After::Nothing, move |p, c, _| {
                        crate::fs::ops::run_rotate(&imgs, cw, p, c)
                    });
                }
            }
            Cmd::SetWallpaper => {
                if let Some(img) = sel.into_iter().next() {
                    let out = self.out.clone();
                    let _ = std::thread::Builder::new()
                        .name("wallpaper".into())
                        .spawn(move || {
                            let (k, m) = match crate::platform::set_wallpaper(&img) {
                                Ok(()) => (ToastKind::Info, "Desktop background set".to_string()),
                                Err(e) => (
                                    ToastKind::Error,
                                    format!("Could not set the desktop background: {e}"),
                                ),
                            };
                            out.send(Msg::Toast(k, m));
                        });
                }
            }
            Cmd::BrowseArchive => {
                if let Some(file) = sel.into_iter().next() {
                    self.actions.push(Action::Navigate(Location::Archive {
                        file,
                        inner: String::new(),
                    }));
                }
            }
            Cmd::ExtractSelected => {}
            Cmd::Compare => self.toggle_compare(),
            Cmd::CopyDifferences => self.copy_differences(),
            Cmd::SyncFolders => self.sync_folders(),
            Cmd::CompareFiles => {
                if let Some((a, b)) = self.compare_pair() {
                    self.open_diff(a, b);
                }
            }
            Cmd::Checksums => {
                if let [one] = sel.as_slice()
                    && one.is_file()
                {
                    self.open_checksums(one.clone());
                } else {
                    self.toast(ToastKind::Info, "Select one file for its checksums");
                }
            }
            Cmd::WhoLocks => self.open_locks(sel.clone()),
            Cmd::AddToShelf => {
                let n = self.shelf_add(sel.clone());
                if n > 0 {
                    self.toast(
                        ToastKind::Info,
                        format!("Added {} to the shelf (sidebar)", plural(n)),
                    );
                }
            }
            Cmd::FolderRules => self.open_rules(),
            Cmd::SendNearby => self.open_nearby(sel),
            Cmd::FindDuplicates => {
                // One folder (or nothing) selected: everything in it.
                // Otherwise: copies of the selected files and folders,
                // anywhere under the current folder.
                let p = self.pane();
                let sel: Vec<PathBuf> = p
                    .selected()
                    .iter()
                    .filter_map(|i| p.list.path_of(*i))
                    .collect();
                let here = p.path().map(Path::to_path_buf);
                let target = match sel.as_slice() {
                    [one] if one.is_dir() => Some(Location::Duplicates(one.clone(), Vec::new())),
                    [] => here.map(|h| Location::Duplicates(h, Vec::new())),
                    _ => here.map(|h| Location::Duplicates(h, sel)),
                };
                if let Some(t) = target {
                    self.actions.push(Action::Navigate(t));
                }
            }
            Cmd::DiskUsage => {
                let p = self.pane();
                let target = p
                    .selected()
                    .first()
                    .and_then(|i| {
                        p.list
                            .entries
                            .get(*i as usize)
                            .filter(|e| e.is_dir())
                            .and_then(|_| p.list.path_of(*i))
                    })
                    .or_else(|| p.path().map(Path::to_path_buf));
                if let Some(t) = target {
                    self.actions.push(Action::Navigate(Location::DiskUsage(t)));
                }
            }
            Cmd::Mount => {
                if let Some(img) = sel.into_iter().next() {
                    let out = self.out.clone();
                    let _ = std::thread::Builder::new()
                        .name("mount".into())
                        .spawn(move || {
                            let m = match crate::platform::mount_image(&img) {
                                Ok(Some(at)) => (
                                    ToastKind::Info,
                                    format!("Mounted {} at {}", file_name(&img), at.display()),
                                ),
                                Ok(None) => {
                                    (ToastKind::Info, format!("Mounted {}", file_name(&img)))
                                }
                                Err(e) => (
                                    ToastKind::Error,
                                    format!("Could not mount {}: {e}", file_name(&img)),
                                ),
                            };
                            out.send(Msg::Toast(m.0, m.1));
                        });
                }
            }
            Cmd::MoreOptions => {
                let items = if sel.is_empty() {
                    self.target_dir().into_iter().collect()
                } else {
                    sel
                };
                let pos = self
                    .ops
                    .native_menu_at
                    .take()
                    .or_else(|| ctx.input(|i| i.pointer.latest_pos()))
                    .unwrap_or_default();
                self.native_menu(ctx, items, pos);
            }
            Cmd::MapDrive | Cmd::DisconnectDrive => self.network_drive_dialog(cmd == Cmd::MapDrive),
        }
    }

    /// Commands inside the Recycle Bin view.
    /// Move paths to the Recycle Bin as an undoable operation.
    pub(super) fn trash_paths(&mut self, paths: Vec<PathBuf>) {
        if paths.is_empty() {
            return;
        }
        let title = format!("Moving {} to the Recycle Bin", plural(paths.len()));
        self.spawn_op(title, JMode::Record, After::Nothing, move |_, _, _| {
            ops::run_trash(&paths, &OsTrash)
        });
    }

    /// Where "Extract to" puts files: the other pane's folder in dual-pane
    /// mode, else the archive's own folder.
    fn extract_dest(&self) -> Option<PathBuf> {
        let t = self.tab();
        let Location::Archive { file, .. } = &t.pane().loc else {
            return None;
        };
        t.panes
            .iter()
            .enumerate()
            .find(|(i, p)| *i != t.focus && matches!(p.loc, Location::Folder(_)))
            .and_then(|(_, p)| p.path().map(Path::to_path_buf))
            .or_else(|| file.parent().map(Path::to_path_buf))
    }

    /// Commands while browsing inside an archive. Only ZIPs can change.
    fn archive_cmd(&mut self, cmd: Cmd, file: PathBuf, inner: String) {
        let p = self.pane();
        let names: Vec<String> = p
            .selected()
            .iter()
            .filter_map(|i| p.list.entries.get(*i as usize).map(|e| e.name.to_string()))
            .collect();
        match cmd {
            Cmd::Open => self.open_selection(),
            Cmd::SelectAll => self.pane_mut().select_all(),
            Cmd::Refresh => self.refresh(),
            Cmd::ExtractSelected | Cmd::Extract if !names.is_empty() => {
                let Some(dest) = self.extract_dest() else {
                    return;
                };
                let title = format!("Extracting {}", plural(names.len()));
                self.spawn_op(title, JMode::Record, After::Select, move |p, c, _| {
                    crate::fs::archive_view::extract(&file, &inner, &names, &dest, p, c)
                });
            }
            Cmd::Copy if !names.is_empty() => {
                let title = format!("Copying {} from the archive", plural(names.len()));
                self.spawn_op(title, JMode::Skip, After::Clipboard, move |p, c, _| {
                    crate::fs::archive_view::extract_for_copy(&file, &inner, &names, p, c)
                });
            }
            Cmd::Undo | Cmd::Redo => self.undo_redo(cmd == Cmd::Undo),
            Cmd::Copy | Cmd::ExtractSelected | Cmd::Extract => {}
            Cmd::CopyPath => {
                let at: Vec<String> = names
                    .iter()
                    .map(|n| crate::fs::paths::display(&file.join(&inner).join(n)))
                    .collect();
                self.clip().set_text(at.join("\n"));
            }
            _ if self.pane().zip().is_none() => self.toast(
                ToastKind::Info,
                "Only ZIP files can be changed in here. Extract the files to change them.",
            ),
            Cmd::Paste => {
                self.ops.cut.clear();
                let clip = self.clip();
                let title = format!("Adding to {}", file_name(&file));
                self.spawn_op(
                    title,
                    JMode::Record,
                    After::Select,
                    move |p, c, _| match clip.get_files() {
                        Ok((files, _)) => crate::fs::zip_edit::add(&file, &inner, &files, p, c),
                        Err(e) => OpResult {
                            errors: vec![e],
                            ..Default::default()
                        },
                    },
                );
            }
            Cmd::Rename if names.len() > 1 => {
                self.toast(ToastKind::Info, "Inside a ZIP, rename one item at a time")
            }
            Cmd::Rename => self.begin_rename(),
            Cmd::Trash | Cmd::DeletePermanent if !names.is_empty() => {
                let title = format!("Deleting {} from {}", plural(names.len()), file_name(&file));
                self.spawn_op(title, JMode::Record, After::Nothing, move |p, c, _| {
                    crate::fs::zip_edit::remove(&file, &inner, &names, p, c, &OsTrash)
                });
            }
            Cmd::Trash | Cmd::DeletePermanent => {}
            Cmd::NewFolder | Cmd::NewFile => {
                let after = After::Rename(self.pane().id);
                self.spawn_op("Creating".into(), JMode::Record, after, move |p, c, _| {
                    crate::fs::zip_edit::create(&file, &inner, cmd == Cmd::NewFolder, p, c)
                });
            }
            _ => self.toast(
                ToastKind::Info,
                "That doesn't work inside a ZIP. Extract the files first.",
            ),
        }
    }

    fn recycle_cmd(&mut self, cmd: Cmd) {
        let p = self.pane();
        let items = p.selected_trash();
        let all: Vec<trash::TrashItem> = p.trash.as_ref().map(|t| t.to_vec()).unwrap_or_default();
        match cmd {
            Cmd::Restore | Cmd::Open if !items.is_empty() => {
                let paths: Vec<PathBuf> = items
                    .iter()
                    .map(|i| i.original_parent.join(&i.name))
                    .collect();
                let title = format!("Restoring {}", plural(items.len()));
                self.spawn_op(title, JMode::Record, After::Select, move |_, _, _| {
                    let changed = paths
                        .iter()
                        .filter_map(|p| p.parent().map(Path::to_path_buf))
                        .collect();
                    match crate::fs::recycle::restore(items) {
                        Ok(()) => OpResult {
                            created: paths.clone(),
                            undo: Some(ops::Undo::Restore(paths)),
                            changed,
                            ..Default::default()
                        },
                        Err(e) => OpResult {
                            errors: vec![e],
                            changed,
                            ..Default::default()
                        },
                    }
                });
            }
            Cmd::Trash | Cmd::DeletePermanent if !items.is_empty() => {
                self.ops.dialog = Some(Dialog::Purge { items, all: false });
            }
            Cmd::EmptyBin if !all.is_empty() => {
                self.ops.dialog = Some(Dialog::Purge {
                    items: all,
                    all: true,
                });
            }
            Cmd::Refresh => self.refresh(),
            Cmd::SelectAll => self.pane_mut().select_all(),
            Cmd::Undo | Cmd::Redo => self.undo_redo(cmd == Cmd::Undo),
            _ => {}
        }
    }

    /// Windows' own shell context menu, on its own thread (it is modal).
    pub(super) fn native_menu(&mut self, ctx: &egui::Context, items: Vec<PathBuf>, pos: Pos2) {
        #[cfg(windows)]
        {
            if items.is_empty() {
                return;
            }
            let ppp = ctx.pixels_per_point();
            let origin = ctx
                .input(|i| i.viewport().inner_rect)
                .map_or(Pos2::ZERO, |r| r.min);
            let x = ((origin.x + pos.x) * ppp) as i32;
            let y = ((origin.y + pos.y) * ppp) as i32;
            let extended = ctx.input(|i| i.modifiers.shift);
            crate::platform::windows::titlebar::menu_theme(super::theme::pal_ctx(ctx).dark);
            let out = self.out.clone();
            let dirs: Vec<PathBuf> = items
                .iter()
                .filter_map(|p| p.parent().map(Path::to_path_buf))
                .collect();
            let _ = std::thread::Builder::new()
                .name("shellmenu".into())
                .spawn(move || {
                    if let Err(e) =
                        crate::platform::windows::shell::native_context_menu(items, x, y, extended)
                    {
                        out.send(Msg::Toast(ToastKind::Error, e));
                    }
                    // The command may have changed things (delete, rename...).
                    out.send(Msg::Changed(dirs));
                });
        }
        #[cfg(not(windows))]
        {
            let _ = (ctx, items, pos);
        }
    }

    fn network_drive_dialog(&mut self, map: bool) {
        #[cfg(windows)]
        {
            let owner = self.hwnd;
            let out = self.out.clone();
            let _ = std::thread::Builder::new()
                .name("netdrive".into())
                .spawn(move || {
                    use crate::platform::windows::shell;
                    let r = if map {
                        shell::map_drive_dialog(owner)
                    } else {
                        shell::disconnect_drive_dialog(owner)
                    };
                    if let Err(e) = r {
                        out.send(Msg::Toast(ToastKind::Error, e));
                    }
                });
        }
        #[cfg(not(windows))]
        {
            let _ = map;
            self.toast(
                ToastKind::Info,
                "Network drives are mapped with your system's file manager or fstab on Linux",
            );
        }
    }

    fn undo_redo(&mut self, undo: bool) {
        if self.ops.undo_busy {
            return;
        }
        let entry = if undo {
            self.ops.journal.take_undo()
        } else {
            self.ops.journal.take_redo()
        };
        let Some(u) = entry else {
            self.toast(
                ToastKind::Info,
                if undo {
                    "Nothing to undo"
                } else {
                    "Nothing to redo"
                },
            );
            return;
        };
        self.ops.undo_busy = true;
        let title = if undo {
            format!("Undoing {}", u.describe())
        } else {
            "Redoing".to_string()
        };
        let mode = if undo { JMode::Undo } else { JMode::Redo };
        self.spawn_op(title, mode, After::Select, move |_, _, _| {
            let changed = u.dirs();
            match ops::invert(&u, &OsTrash) {
                Ok(inv) => OpResult {
                    created: created_by(&inv),
                    undo: Some(inv),
                    changed,
                    ..Default::default()
                },
                Err(e) => OpResult {
                    errors: vec![format!("Could not undo the {}: {e}", u.describe())],
                    changed,
                    ..Default::default()
                },
            }
        });
    }

    /// Does dropping move the items (true) or copy them? Without a key
    /// held: move within a drive, copy to another one, like Explorer.
    /// The open ZIP and the folder in it that `dest` ("a.zip/docs") means.
    fn zip_at(&self, dest: &Path) -> Option<(PathBuf, String)> {
        self.tabs.iter().flat_map(|t| &t.panes).find_map(|p| {
            let (file, _) = p.zip()?;
            let inner = dest.strip_prefix(file).ok()?;
            let inner = inner.to_string_lossy().replace('\\', "/");
            Some((file.to_path_buf(), inner))
        })
    }

    fn drop_moves(&self, mode: DropMode, paths: &[PathBuf], dest: &Path) -> bool {
        match mode {
            _ if self.zip_at(dest).is_some() => false,
            DropMode::Copy => false,
            DropMode::Move => true,
            DropMode::Auto => paths.iter().take(8).all(|p| ops::same_volume(p, dest)),
        }
    }

    /// Copy or move `paths` into `dest` (drag and drop, OS drops).
    pub(super) fn transfer(&mut self, paths: Vec<PathBuf>, dest: PathBuf, mode: DropMode) {
        if paths.is_empty() {
            return;
        }
        // Always a copy: the files on the disk stay.
        if let Some((file, inner)) = self.zip_at(&dest) {
            let title = format!("Adding {} to {}", plural(paths.len()), file_name(&file));
            self.spawn_op(title, JMode::Record, After::Select, move |p, c, _| {
                crate::fs::zip_edit::add(&file, &inner, &paths, p, c)
            });
            return;
        }
        let verb = if self.drop_moves(mode, &paths, &dest) {
            "Moving"
        } else {
            "Copying"
        };
        let title = format!("{verb} {} to {}", plural(paths.len()), file_name(&dest));
        // Onto one of Swift's rclone drives: upload straight to the account
        // (writing through the mounted drive can crawl at a few KB/s).
        if let Some(u) = self.upload_route(&dest).filter(|u| u.takes(&paths)) {
            let mv = mode == DropMode::Move;
            let title = format!(
                "{} {} to {}",
                if mv { "Moving" } else { "Uploading" },
                plural(paths.len()),
                file_name(&dest)
            );
            self.spawn_op(title, JMode::Record, After::Select, move |p, c, ask| {
                upload_direct(&u, &paths, &dest, mv, p, c, ask)
            });
            return;
        }
        self.spawn_op(title, JMode::Record, After::Select, move |p, c, ask| {
            let kind = match mode {
                DropMode::Copy => OpKind::Copy,
                DropMode::Move => OpKind::Move,
                DropMode::Auto => {
                    if paths.iter().all(|s| ops::same_volume(s, &dest)) {
                        OpKind::Move
                    } else {
                        OpKind::Copy
                    }
                }
            };
            ops::run_transfer(kind, &paths, &dest, p, c, ask, &OsTrash)
        });
    }

    // ------------------------------------------------------------ rename

    fn begin_rename(&mut self) {
        let p = self.pane();
        let sel = p.selected();
        if sel.len() > 1 {
            let items = sel
                .iter()
                .filter_map(|i| {
                    let e = p.list.entries.get(*i as usize)?;
                    Some((p.list.path_of(*i)?, e.is_dir()))
                })
                .collect();
            self.ops.dialog = Some(Dialog::BatchRename {
                items,
                rule: ops::RenameRule::default(),
                start: "1".into(),
            });
            return;
        }
        let Some(i) = sel.first().copied().or_else(|| p.focused_entry()) else {
            return;
        };
        let Some(e) = p.list.entries.get(i as usize) else {
            return;
        };
        let name = e.name.clone();
        let is_dir = e.is_dir();
        let id = p.id;
        let row = p.rows.iter().position(|r| *r == crate::model::Row::Item(i));
        let pm = self.pane_mut();
        pm.scroll_to_row = row;
        self.ops.rename = Some(Rename {
            pane: id,
            text: name.to_string(),
            name,
            idx: i,
            init: true,
            is_dir,
        });
    }

    /// Start a pending rename (after "New folder") once the item is listed.
    pub(super) fn rename_tick(&mut self) {
        let Some((pane, path)) = self.ops.pending_rename.clone() else {
            return;
        };
        let Some(name) = path.file_name().map(|n| n.to_string_lossy().into_owned()) else {
            self.ops.pending_rename = None;
            return;
        };
        let Some(p) = self.pane_by_id(pane) else {
            self.ops.pending_rename = None;
            return;
        };
        if p.loading || p.dir().as_deref() != path.parent() {
            return;
        }
        if let Some(i) = p.list.entries.iter().position(|e| *e.name == *name) {
            let is_dir = p.list.entries[i].is_dir();
            let row = p
                .rows
                .iter()
                .position(|r| *r == crate::model::Row::Item(i as u32));
            p.scroll_to_row = row.or(p.scroll_to_row);
            self.ops.rename = Some(Rename {
                pane,
                name: name.clone().into(),
                idx: i as u32,
                text: name,
                init: true,
                is_dir,
            });
        }
        self.ops.pending_rename = None;
    }

    fn rename_editor(&mut self, ctx: &egui::Context, rect: Rect) {
        let Some(r) = self.ops.rename.as_mut() else {
            return;
        };
        let id = egui::Id::unique(("rename-edit", r.pane));
        let mut commit = None;
        egui::Area::new(id.with("area"))
            .fixed_pos(rect.min - vec2(3.0, -1.0))
            .order(egui::Order::Foreground)
            .show(ctx, |ui| {
                // It covers the old name.
                let fill = super::theme::pal(ui).field;
                ui.visuals_mut().text_edit_bg_color = Some(fill);
                let te = egui::TextEdit::singleline(&mut r.text)
                    .id(id)
                    .desired_width((rect.width() + 6.0).max(180.0))
                    .margin(vec2(3.0, 2.0));
                let out = te.show(ui);
                // Select the name without its extension (as Explorer does).
                let select_stem = |r: &Rename, ui: &egui::Ui| {
                    let mut st = out.state.clone();
                    let stem = if r.is_dir || r.text.starts_with('.') {
                        r.text.chars().count()
                    } else {
                        crate::model::stem_of(&r.text).chars().count()
                    };
                    st.cursor.set_char_range(Some(egui::text::CCursorRange::two(
                        egui::text::CCursor::new(0),
                        egui::text::CCursor::new(stem),
                    )));
                    st.store(ui.ctx(), id);
                };
                if r.init {
                    r.init = false;
                    out.response.request_focus();
                    select_stem(r, ui);
                } else if !out.response.has_focus() {
                    // Finish only on something the user did. Focus also goes
                    // when the list refreshes for a frame (the folder watcher
                    // sees the new folder just made): then take it back,
                    // or "New folder" would close its name box by itself.
                    let (esc, done, clicked) = ui.input(|i| {
                        (
                            i.key_pressed(egui::Key::Escape),
                            i.key_pressed(egui::Key::Enter) || i.key_pressed(egui::Key::Tab),
                            i.pointer.any_pressed(),
                        )
                    });
                    if esc {
                        commit = Some(false);
                    } else if done || (clicked && !out.response.hovered()) {
                        commit = Some(true);
                    } else {
                        out.response.request_focus();
                        if r.text == *r.name {
                            select_stem(r, ui);
                        }
                    }
                }
            });
        match commit {
            Some(true) => self.commit_rename(),
            Some(false) => self.ops.rename = None,
            None => {}
        }
    }

    fn commit_rename(&mut self) {
        let Some(r) = self.ops.rename.take() else {
            return;
        };
        let text = r.text.trim().to_string();
        if text == *r.name {
            return;
        }
        let Some(from) = self.pane_by_id(r.pane).and_then(|p| p.list.path_of(r.idx)) else {
            return;
        };
        if let Err(e) = ops::validate_name(&text) {
            self.toast(ToastKind::Error, e);
            return;
        }
        let zip = self
            .pane_by_id(r.pane)
            .and_then(|p| p.zip().map(|(f, i)| (f.to_path_buf(), i.to_string())));
        if let Some((file, inner)) = zip {
            self.spawn_op(
                "Renaming".into(),
                JMode::Record,
                After::Select,
                move |p, c, _| crate::fs::zip_edit::rename(&file, &inner, &r.name, &text, p, c),
            );
            return;
        }
        self.spawn_op(
            "Renaming".into(),
            JMode::Record,
            After::Select,
            move |_, _, _| {
                let dir = from.parent().map(Path::to_path_buf).unwrap_or_default();
                match ops::rename(&from, &text) {
                    Ok(u) => OpResult {
                        undo: Some(u),
                        created: vec![dir.join(&text)],
                        changed: vec![dir],
                        ..Default::default()
                    },
                    Err(e) if e.is_empty() => OpResult::default(),
                    Err(e) => OpResult {
                        errors: vec![e],
                        ..Default::default()
                    },
                }
            },
        );
    }

    // ------------------------------------------------------------ actions

    /// Handle the ops-related actions the views emitted this frame.
    pub(super) fn ops_action(&mut self, ctx: &egui::Context, a: Action) {
        match a {
            Action::ContextMenu { pane, pos, on_item } => {
                self.ops.rename = None;
                // Shift+right-click: straight to Windows' own menu.
                if cfg!(windows)
                    && ctx.input(|i| i.modifiers.shift)
                    && !matches!(
                        self.pane().loc,
                        Location::RecycleBin | Location::Archive { .. }
                    )
                {
                    let a = self.active;
                    if let Some(i) = self.tabs[a].panes.iter().position(|p| p.id == pane) {
                        self.tabs[a].focus = i;
                    }
                    let mut items = self.pane().selected_paths();
                    if !on_item || items.is_empty() {
                        items = self.target_dir().into_iter().collect();
                    }
                    self.native_menu(ctx, items, pos);
                    return;
                }
                let frame = self.frames;
                #[cfg_attr(not(windows), allow(unused_mut))]
                let mut apps = Some(Vec::new());
                #[cfg(windows)]
                if on_item {
                    let paths = self
                        .pane_by_id(pane)
                        .map(|p| p.selected_paths())
                        .unwrap_or_default();
                    if !paths.is_empty() && paths.len() <= 64 {
                        apps = None;
                        let out = self.out.clone();
                        let _ =
                            std::thread::Builder::new()
                                .name("app-cmds".into())
                                .spawn(move || {
                                    let cmds = crate::platform::windows::shell::app_commands(paths)
                                        .map(to_app_cmds)
                                        .unwrap_or_default();
                                    out.send(Msg::Op(OpMsg::AppCmds { frame, cmds }));
                                });
                    }
                }
                self.ops.menu = Some(Menu {
                    pane,
                    pos,
                    on_item,
                    frame,
                    apps,
                });
            }
            Action::StartDrag { pane } => {
                // Items in an archive or the bin aren't files on disk.
                if self
                    .pane_by_id(pane)
                    .is_some_and(|p| matches!(p.loc, Location::Archive { .. }))
                {
                    self.toast(
                        ToastKind::Info,
                        "To take files out of an archive, copy and paste them, or right-click › Extract",
                    );
                    return;
                }
                if let Some(p) = self.pane_by_id(pane) {
                    let paths = p.selected_paths();
                    if !paths.is_empty() {
                        // Focused item first, like Explorer's drag image.
                        let mut preview: Vec<(u64, u32)> = Vec::new();
                        if let Some(f) = p.focused_entry().filter(|f| p.sel.contains(*f)) {
                            preview.push((pane, f));
                        }
                        for i in p.selected() {
                            if preview.len() >= 3 {
                                break;
                            }
                            if !preview.contains(&(pane, i)) {
                                preview.push((pane, i));
                            }
                        }
                        self.ops.drag = Some(Drag {
                            paths,
                            start: Instant::now(),
                            preview,
                        });
                    }
                }
            }
            Action::DropZone { pane, rect, idx } => self.ops.drop_zones.push((pane, rect, idx)),
            Action::RenameEditor { rect, .. } => self.rename_editor(ctx, rect),
            _ => {}
        }
    }

    /// Folder a drop at `pos` would go into, with a label for it.
    fn drop_target(&self, pos: Pos2, dragged: &[PathBuf]) -> Option<PathBuf> {
        // A folder in the sidebar.
        if let Some(dir) = self.side_tree.zone_at(pos) {
            return (!dragged.contains(dir)).then(|| dir.clone());
        }
        for (pane, rect, idx) in self.ops.drop_zones.iter().rev() {
            if !rect.contains(pos) {
                continue;
            }
            let p = self
                .tabs
                .iter()
                .flat_map(|t| &t.panes)
                .find(|p| p.id == *pane)?;
            let dir = match idx {
                Some(_) if matches!(p.loc, Location::Archive { .. }) && p.zip().is_none() => {
                    return None;
                }
                Some(i) => p.list.path_of(*i)?,
                None if p.zip().is_some() => p.dir()?,
                None => match &p.loc {
                    Location::Folder(d) if p.search.is_none() => d.clone(),
                    _ => return None,
                },
            };
            if dragged.contains(&dir) {
                // Dropping onto one of the dragged folders: use the pane folder.
                continue;
            }
            return Some(dir);
        }
        None
    }

    fn drop_mode(m: &egui::Modifiers) -> DropMode {
        if m.command {
            DropMode::Copy
        } else if m.shift {
            DropMode::Move
        } else {
            DropMode::Auto
        }
    }

    /// Internal drag and drop plus files dropped from other apps.
    fn dnd_ui(&mut self, ctx: &egui::Context) {
        let (pos, released, mods, dropped) = ctx.input(|i| {
            (
                i.pointer.latest_pos(),
                i.pointer.any_released(),
                i.modifiers,
                i.raw
                    .dropped_files
                    .iter()
                    .map(|f| f.path().to_path_buf())
                    .filter(|p| !p.as_os_str().is_empty())
                    .collect::<Vec<_>>(),
            )
        });
        if !dropped.is_empty() && self.pane().loc == Location::Downloads {
            self.add_torrent_files(&dropped);
        } else if !dropped.is_empty() {
            // The last position egui saw is from before the drag came in, so
            // ask Windows. Elsewhere the open folder takes the files.
            #[cfg(windows)]
            let at = crate::platform::windows::shell::pointer_in_window(self.hwnd).map(|(x, y)| {
                let s = ctx.pixels_per_point();
                egui::pos2(x as f32 / s, y as f32 / s)
            });
            #[cfg(not(windows))]
            let at: Option<egui::Pos2> = None;
            let target = at
                .and_then(|p| self.drop_target(p, &[]))
                .or_else(|| self.target_dir())
                .or_else(|| self.pane().zip().and_then(|_| self.pane().dir()));
            // Another app's files are copied, as the pointer says, unless
            // Shift asks for a move. Swift's own drag that went out and came
            // back acts like any drag inside the window.
            let own = self.ops.dragged_out.take().is_some_and(|(at, paths)| {
                at.elapsed().as_secs() < 2 && dropped.iter().all(|d| paths.contains(d))
            });
            let mode = match Self::drop_mode(&mods) {
                DropMode::Auto if !own => DropMode::Copy,
                m => m,
            };
            match target {
                Some(t) => self.transfer(dropped, t, mode),
                None => self.toast(ToastKind::Info, "Open a folder to drop files into"),
            }
        }
        let Some(drag_paths) = self.ops.drag.as_ref().map(|d| d.paths.clone()) else {
            return;
        };
        // Leaving the window hands the drag to Windows (drop into Explorer,
        // the desktop, mail...). Blocks in OLE's modal loop until dropped.
        #[cfg(windows)]
        {
            use crate::platform::windows::shell;
            // Keep checking even when egui gets no more mouse events.
            ctx.request_repaint_after(std::time::Duration::from_millis(30));
            let left = shell::pointer_left_window(self.hwnd).unwrap_or_else(|| {
                !released && !pos.is_some_and(|p| ctx.content_rect().shrink(2.0).contains(p))
            });
            if left {
                let paths = drag_paths.clone();
                self.ops.drag = None;
                let dirs = paths
                    .iter()
                    .filter_map(|p| p.parent().map(Path::to_path_buf))
                    .collect::<Vec<_>>();
                if let Err(e) = shell::drag_out(self.hwnd, &paths) {
                    self.toast(ToastKind::Error, e);
                }
                self.ops.dragged_out = Some((std::time::Instant::now(), paths));
                // A move out removes the files here.
                self.refresh_dirs(&dirs, false);
                return;
            }
        }
        // The dial (Shift / Ctrl+Shift / F8 / F9 while dragging).
        let _ = &drag_paths;
        if self.dial_drag(ctx, pos, released) {
            return;
        }
        let Some(drag) = &self.ops.drag else { return };
        let Some(pos) = pos else { return };
        if self.ops.shelf_zone.is_some_and(|z| z.contains(pos)) {
            let paths = drag.paths.clone();
            if released {
                self.ops.drag = None;
                let n = self.shelf_add(paths);
                if n > 0 {
                    self.toast(ToastKind::Info, format!("Added {} to the shelf", plural(n)));
                }
                return;
            }
            ctx.set_cursor_icon(egui::CursorIcon::Grabbing);
            egui::Area::new(egui::Id::unique("drag-label"))
                .fixed_pos(pos + vec2(14.0, 16.0))
                .order(egui::Order::Tooltip)
                .interactable(false)
                .show(ctx, |ui| {
                    egui::Frame::popup(ui.style()).show(ui, |ui| {
                        ui.add(
                            egui::Label::new(format!("Put {} on the shelf", plural(paths.len())))
                                .extend(),
                        );
                    });
                });
            return;
        }
        if self.ops.pin_zone.is_some_and(|z| z.contains(pos)) {
            let dirs: Vec<PathBuf> = drag.paths.iter().filter(|p| p.is_dir()).cloned().collect();
            if released {
                self.ops.drag = None;
                let mut added = 0;
                for d in dirs {
                    if !self.settings.pinned.contains(&d) {
                        self.settings.pinned.push(d);
                        added += 1;
                    }
                }
                if added > 0 {
                    self.settings_dirty = true;
                    self.toast(
                        ToastKind::Info,
                        format!("Pinned {} to Quick access", plural(added)),
                    );
                }
                return;
            }
            ctx.set_cursor_icon(if dirs.is_empty() {
                egui::CursorIcon::NoDrop
            } else {
                egui::CursorIcon::Grabbing
            });
            let label = if dirs.is_empty() {
                "Only folders can be pinned".to_string()
            } else {
                format!("Pin {} to Quick access", plural(dirs.len()))
            };
            egui::Area::new(egui::Id::unique("drag-label"))
                .fixed_pos(pos + vec2(14.0, 16.0))
                .order(egui::Order::Tooltip)
                .interactable(false)
                .show(ctx, |ui| {
                    egui::Frame::popup(ui.style()).show(ui, |ui| {
                        ui.add(egui::Label::new(label).extend());
                    });
                });
            return;
        }
        let target = self.drop_target(pos, &drag.paths);
        let src_dir = drag.paths[0].parent().map(Path::to_path_buf);
        let same_dir = target
            .as_ref()
            .zip(src_dir.as_ref())
            .is_some_and(|(t, s)| crate::fs::paths::same_path(t, s));
        let mode = Self::drop_mode(&mods);
        if released {
            let drag = self.ops.drag.take();
            if let (Some(d), Some(t)) = (drag, target)
                && (!same_dir || mode == DropMode::Copy)
                && d.start.elapsed() > Duration::from_millis(120)
            {
                self.transfer(d.paths, t, mode);
            }
            return;
        }
        ctx.set_cursor_icon(egui::CursorIcon::Grabbing);
        let n = drag.paths.len();
        let label = match (&target, same_dir && mode != DropMode::Copy) {
            (Some(t), false) => {
                let verb = if self.drop_moves(mode, &drag.paths, t) {
                    "Move"
                } else {
                    "Copy"
                };
                format!("{verb} {} to {}", plural(n), file_name(t))
            }
            _ if n == 1 => file_name(&drag.paths[0]),
            _ => plural(n),
        };
        if let Some(t) = &target
            && let Some((_, r, _)) = self
                .ops
                .drop_zones
                .iter()
                .rev()
                .find(|(_, r, idx)| r.contains(pos) && idx.is_some())
            && !same_dir
        {
            let _ = t;
            ctx.layer_painter(egui::LayerId::new(
                egui::Order::Foreground,
                egui::Id::unique("drop-hl"),
            ))
            .rect_stroke(
                *r,
                egui::CornerRadius::same(3),
                egui::Stroke::new(1.5, ctx.global_style().visuals.selection.bg_fill),
                egui::StrokeKind::Inside,
            );
        }
        let preview = drag.preview.clone();
        self.drag_preview(ctx, pos, &preview, n, &label);
    }

    /// Explorer-style drag image: the item's icon (or thumbnail), a stack
    /// with a count badge for several items, and what the drop will do.
    fn drag_preview(
        &mut self,
        ctx: &egui::Context,
        pos: Pos2,
        items: &[(u64, u32)],
        n: usize,
        caption: &str,
    ) {
        let pal = super::theme::pal_ctx(ctx);
        let size = 64.0;
        egui::Area::new(egui::Id::unique("drag-label"))
            .fixed_pos(pos + vec2(10.0, 12.0))
            .order(egui::Order::Tooltip)
            .interactable(false)
            .show(ctx, |ui| {
                ui.multiply_opacity(0.9);
                let stack = items.len().max(1);
                let (r, _) = ui.allocate_exact_size(
                    vec2(size + 8.0 * (stack - 1) as f32 + 8.0, size + 8.0),
                    egui::Sense::hover(),
                );
                // Back to front: later items peek out behind the first.
                for (k, &(pid, i)) in items.iter().enumerate().rev() {
                    let off = vec2(8.0 * k as f32, 8.0 * k as f32 * 0.5);
                    let cell = egui::Rect::from_min_size(r.min + off, vec2(size, size));
                    ui.painter().rect(
                        cell,
                        egui::CornerRadius::same(super::theme::radius()),
                        super::design::now().float_fill(&pal),
                        super::design::now().float_line(&pal),
                        egui::StrokeKind::Inside,
                    );
                    let icon = cell.shrink(6.0);
                    let p = ui.painter();
                    let drawn = self
                        .tabs
                        .iter()
                        .flat_map(|t| &t.panes)
                        .find(|pp| pp.id == pid)
                        .map(|pane| {
                            let ok =
                                super::draw_thumb(&mut self.thumbs, ctx, p, icon, pane, i, true)
                                    || super::draw_sysicon(
                                        &mut self.sysicons,
                                        ctx,
                                        p,
                                        icon,
                                        pane,
                                        i,
                                        true,
                                    );
                            if !ok && let Some(e) = pane.list.entries.get(i as usize) {
                                super::icons::entry(
                                    p,
                                    super::icons::icon_rect(icon, 44.0),
                                    e.kind(),
                                    e.ext(),
                                );
                            }
                        })
                        .is_some();
                    if !drawn {
                        super::icons::glyph(
                            p,
                            icon.shrink(10.0),
                            super::icons::Glyph::Copy,
                            pal.text2,
                        );
                    }
                }
                if n > 1 {
                    let c = egui::pos2(r.right() - 10.0, r.top() + 10.0);
                    ui.painter().circle_filled(c, 11.0, pal.accent);
                    ui.painter().text(
                        c,
                        egui::Align2::CENTER_CENTER,
                        if n > 99 {
                            "99+".to_string()
                        } else {
                            n.to_string()
                        },
                        egui::FontId::proportional(11.5),
                        pal.on_accent,
                    );
                }
                egui::Frame::popup(ui.style()).show(ui, |ui| {
                    ui.add(egui::Label::new(caption).extend());
                });
            });
    }

    // ------------------------------------------------------------ overlays

    /// Context menu, dialogs, progress panel, drag feedback.
    pub(super) fn ops_overlays(&mut self, ctx: &egui::Context) {
        self.rename_tick();
        self.dnd_ui(ctx);
        self.ops.drop_zones.clear();
        self.side_tree.zones.clear();
        self.context_menu(ctx);
        self.conflict_dialog(ctx);
        self.dialogs(ctx);
        self.progress_ui(ctx);
    }

    fn context_menu(&mut self, ctx: &egui::Context) {
        let Some(menu) = &self.ops.menu else { return };
        let (pane, pos, on_item, opened) = (menu.pane, menu.pos, menu.on_item, menu.frame);
        let apps = menu.apps.clone();
        let mut app_choice: Option<Vec<String>> = None;
        let mut tag_choice: Option<Option<u8>> = None;
        // Make the menu's pane the focused one.
        let a = self.active;
        if let Some(i) = self.tabs[a].panes.iter().position(|p| p.id == pane) {
            self.tabs[a].focus = i;
        }
        let p = self.pane();
        let sel = p.selected();
        let n = sel.len();
        let single_dir = n == 1
            && p.list
                .entries
                .get(sel[0] as usize)
                .is_some_and(|e| e.is_dir());
        let any_dir = sel
            .iter()
            .any(|i| p.list.entries.get(*i as usize).is_some_and(|e| e.is_dir()));
        let any_zip = sel.iter().any(|i| {
            p.list.entries.get(*i as usize).is_some_and(|e| {
                !e.is_dir() && crate::fs::archive_view::kind_of(Path::new(&*e.name)).is_some()
            })
        });
        let ent = |i: &u32| p.list.entries.get(*i as usize);
        let local_file = |e: &crate::model::Entry| {
            e.flags & (crate::model::flags::DIR | crate::model::flags::CLOUD) == 0
        };
        let all_rotatable = n > 0
            && sel.iter().all(|i| {
                ent(i).is_some_and(|e| local_file(e) && crate::fs::image_ops::can_rotate(e.ext()))
            });
        let single_image = n == 1
            && ent(&sel[0]).is_some_and(|e| local_file(e) && crate::thumbs::can_thumb(e.ext()));
        let single_disk = n == 1
            && ent(&sel[0])
                .is_some_and(|e| local_file(e) && crate::platform::is_disk_image(e.ext()));
        let in_folder = self.target_dir().is_some();
        let recycle = p.loc == Location::RecycleBin;
        let in_archive = matches!(p.loc, Location::Archive { .. });
        let zip = p.zip().is_some();
        let single_archive = n == 1
            && p.list.path_of(sel[0]).is_some_and(|x| {
                crate::fs::archive_view::kind_of(&x).is_some()
                    && !p.list.entries[sel[0] as usize].is_dir()
            });
        let extract_dest = self.extract_dest();
        let (can_undo, can_redo) = (
            self.ops.journal.peek_undo().map(|u| u.describe()),
            self.ops.journal.peek_redo().map(|u| u.describe()),
        );
        // Convert to / Tools (the dial's items) for the selection.
        let conv_paths = p.selected_paths();
        let (conv_formats, conv_tools) = if on_item && n > 0 && !in_archive && !recycle {
            let u = &self.settings.dial_usage;
            (
                crate::convert::dial_items(&conv_paths, false, u),
                crate::convert::dial_items(&conv_paths, true, u),
            )
        } else {
            (Vec::new(), Vec::new())
        };
        let mut conv_choice: Option<&'static str> = None;
        let mut cmd = None;
        let resp = egui::Area::new(egui::Id::unique("ctx-menu"))
            .fixed_pos(pos)
            .order(egui::Order::Foreground)
            .constrain(true)
            .show(ctx, |ui| {
                egui::Frame::menu(ui.style()).show(ui, |ui| {
                    ui.set_width(270.0);
                    ui.spacing_mut().item_spacing.y = 0.0;
                    let mut item =
                        |ui: &mut egui::Ui, label: &str, short: &str, c: Cmd, on: bool| {
                            if super::toolbar::menu_row(ui, cmd_glyph(c), label, short, on) {
                                cmd = Some(c);
                            }
                        };
                    if in_archive {
                        item(ui, "Open", "Enter", Cmd::Open, n == 1);
                        item(
                            ui,
                            &format!(
                                "Extract to “{}”",
                                extract_dest
                                    .as_ref()
                                    .map(|d| file_name(d))
                                    .unwrap_or_default()
                            ),
                            "",
                            Cmd::ExtractSelected,
                            n > 0 && extract_dest.is_some(),
                        );
                        item(ui, "Copy", "Ctrl+C", Cmd::Copy, n > 0);
                        if zip {
                            item(ui, "Paste", "Ctrl+V", Cmd::Paste, true);
                            item(ui, "Rename", "F2", Cmd::Rename, n == 1);
                            item(ui, "Delete", "Del", Cmd::Trash, n > 0);
                            ui.separator();
                            item(ui, "New folder", "Ctrl+Shift+N", Cmd::NewFolder, true);
                        }
                        ui.separator();
                        item(ui, "Select all", "Ctrl+A", Cmd::SelectAll, true);
                    } else if recycle {
                        item(ui, "Restore", "Enter", Cmd::Restore, n > 0);
                        item(
                            ui,
                            "Delete permanently…",
                            "Del",
                            Cmd::DeletePermanent,
                            n > 0,
                        );
                        ui.separator();
                        item(ui, "Empty Recycle Bin…", "", Cmd::EmptyBin, true);
                        item(ui, "Refresh", "F5", Cmd::Refresh, true);
                    } else if on_item && n > 0 {
                        item(ui, "Open", "Enter", Cmd::Open, true);
                        if any_dir {
                            item(ui, "Open in new tab", "", Cmd::OpenNewTab, true);
                            item(ui, "Open in other pane", "", Cmd::OpenOtherPane, true);
                        }
                        ui.separator();
                        item(ui, "Cut", "Ctrl+X", Cmd::Cut, true);
                        item(ui, "Copy", "Ctrl+C", Cmd::Copy, true);
                        if single_dir {
                            item(ui, "Paste into folder", "", Cmd::PasteInto, true);
                        }
                        item(ui, "Duplicate", "Ctrl+D", Cmd::Duplicate, true);
                        item(ui, "Copy as path", "Ctrl+Shift+C", Cmd::CopyPath, true);
                        if single_archive {
                            item(ui, "Open as folder", "", Cmd::BrowseArchive, true);
                        }
                        if any_zip {
                            item(ui, "Extract all", "", Cmd::Extract, true);
                        }
                        item(ui, "Compress to ZIP", "", Cmd::Compress, true);
                        item(ui, "Compress to 7z", "", Cmd::Compress7z, true);
                        if single_disk {
                            item(ui, "Mount", "", Cmd::Mount, true);
                        }
                        if all_rotatable || single_image {
                            ui.separator();
                        }
                        if all_rotatable {
                            item(ui, "Rotate right", "", Cmd::RotateRight, true);
                            item(ui, "Rotate left", "", Cmd::RotateLeft, true);
                        }
                        if single_image {
                            item(ui, "Set as desktop background", "", Cmd::SetWallpaper, true);
                        }
                        ui.separator();
                        item(
                            ui,
                            if n > 1 { "Rename all…" } else { "Rename" },
                            "F2",
                            Cmd::Rename,
                            true,
                        );
                        item(ui, "Delete", "Del", Cmd::Trash, true);
                        item(
                            ui,
                            "Delete permanently…",
                            "Shift+Del",
                            Cmd::DeletePermanent,
                            true,
                        );
                        ui.separator();
                        if any_dir {
                            item(ui, "Pin to Quick access", "", Cmd::Pin, true);
                        }
                        if n == 1 && !single_dir {
                            item(ui, "Checksums…", "", Cmd::Checksums, true);
                        }
                        if self.compare_pair().is_some() {
                            item(ui, "Compare contents", "", Cmd::CompareFiles, true);
                        }
                        if n > 0 {
                            if cfg!(windows) {
                                item(ui, "Share", "", Cmd::Share, true);
                            }
                            item(ui, "Create shortcut", "", Cmd::CreateShortcut, true);
                            item(ui, "What's using this?", "", Cmd::WhoLocks, true);
                            item(ui, "Add to shelf", "", Cmd::AddToShelf, true);
                            item(ui, "Send to another PC…", "", Cmd::SendNearby, true);
                        }
                        if single_dir {
                            item(ui, "Disk usage map", "", Cmd::DiskUsage, true);
                        }
                        item(ui, "Find duplicates", "", Cmd::FindDuplicates, true);
                        for (title, items) in
                            [("Convert to", &conv_formats), ("Tools", &conv_tools)]
                        {
                            if !items.is_empty() {
                                super::toolbar::submenu_row(ui, None, title, 170.0, |ui| {
                                    for it in items.iter() {
                                        let label = crate::convert::label_for(it);
                                        if super::toolbar::menu_row(ui, None, &label, "", true) {
                                            conv_choice = Some(*it);
                                        }
                                    }
                                });
                            }
                        }
                        super::toolbar::submenu_row(ui, None, "Tag", 180.0, |ui| {
                            for t in 0..crate::tags::COLORS.len() as u8 {
                                if tag_row(ui, t) {
                                    tag_choice = Some(Some(t));
                                }
                            }
                            ui.separator();
                            if super::toolbar::menu_row(ui, None, "Remove tag", "", true) {
                                tag_choice = Some(None);
                            }
                        });
                        item(ui, "Open terminal here", "", Cmd::Terminal, true);
                        item(ui, "Properties", "Alt+Enter", Cmd::Properties, true);
                        if cfg!(windows) {
                            ui.separator();
                            match &apps {
                                None => {
                                    ui.add_enabled(
                                        false,
                                        egui::Button::new("More from apps…").frame(false),
                                    );
                                }
                                Some(list) if !list.is_empty() => {
                                    super::toolbar::submenu_row(
                                        ui,
                                        None,
                                        "More from apps",
                                        260.0,
                                        |ui| {
                                            app_cmds_ui(ui, list, &mut app_choice);
                                        },
                                    );
                                }
                                _ => {}
                            }
                            item(ui, "Show more options", "Shift+F10", Cmd::MoreOptions, true);
                        }
                    } else {
                        item(ui, "Paste", "Ctrl+V", Cmd::Paste, in_folder);
                        ui.separator();
                        let u = can_undo.as_deref().map(|d| format!("Undo {d}"));
                        item(
                            ui,
                            u.as_deref().unwrap_or("Undo"),
                            "Ctrl+Z",
                            Cmd::Undo,
                            can_undo.is_some(),
                        );
                        item(ui, "Redo", "Ctrl+Y", Cmd::Redo, can_redo.is_some());
                        ui.separator();
                        item(ui, "New folder", "Ctrl+Shift+N", Cmd::NewFolder, in_folder);
                        item(ui, "New text document", "", Cmd::NewFile, in_folder);
                        ui.separator();
                        item(ui, "Select all", "Ctrl+A", Cmd::SelectAll, true);
                        item(ui, "Refresh", "F5", Cmd::Refresh, true);
                        item(ui, "Copy folder path", "", Cmd::CopyPath, true);
                        item(ui, "Open terminal here", "", Cmd::Terminal, in_folder);
                        item(
                            ui,
                            "Find duplicates here",
                            "",
                            Cmd::FindDuplicates,
                            in_folder,
                        );
                        item(ui, "Folder rules…", "", Cmd::FolderRules, in_folder);
                        if cfg!(windows) {
                            ui.separator();
                            item(
                                ui,
                                "Show more options",
                                "Shift+F10",
                                Cmd::MoreOptions,
                                in_folder,
                            );
                        }
                    }
                });
            });
        let esc = ctx.input(|i| i.key_pressed(egui::Key::Escape));
        let away = self.frames > opened && resp.response.clicked_elsewhere();
        if cmd.is_some()
            || esc
            || app_choice.is_some()
            || tag_choice.is_some()
            || conv_choice.is_some()
        {
            self.ops.menu = None;
        }
        if let Some(item) = conv_choice {
            *self
                .settings
                .dial_usage
                .entry(item.to_string())
                .or_default() += 1;
            self.settings_dirty = true;
            if let Some(job) = self.start_item(ctx, conv_paths, item) {
                self.dial.cards.push(job);
            }
        }
        if let Some(tag) = tag_choice {
            let paths = self.pane().selected_paths();
            crate::tags::set_tag(&paths, tag);
            // Views of tags change with it.
            let out = self.out.clone();
            for t in &mut self.tabs {
                for p in &mut t.panes {
                    if matches!(p.loc, Location::Tagged(_)) {
                        p.reload(&out, true);
                    }
                }
            }
        }
        // Clicks inside an open submenu land outside the menu's own area.
        let in_submenu = ctx.any_popup_open();
        if away && !in_submenu {
            self.ops.menu = None;
        }
        #[cfg(windows)]
        if let Some(label_path) = app_choice {
            let paths = self.pane().selected_paths();
            let dirs: Vec<PathBuf> = paths
                .iter()
                .filter_map(|p| p.parent().map(Path::to_path_buf))
                .collect();
            let out = self.out.clone();
            let _ = std::thread::Builder::new()
                .name("app-cmd".into())
                .spawn(move || {
                    match crate::platform::windows::shell::run_app_command(paths, label_path) {
                        Ok(()) => {}
                        Err(e) => {
                            out.send(Msg::Toast(ToastKind::Error, e));
                        }
                    }
                    // The app may have changed the folder (extracted files…).
                    out.send(Msg::Changed(dirs));
                });
        }
        #[cfg(not(windows))]
        let _ = app_choice;
        if cmd == Some(Cmd::MoreOptions) {
            self.ops.native_menu_at = Some(pos);
        }
        if let Some(c) = cmd {
            self.run_cmd(ctx, c);
        }
    }

    fn conflict_dialog(&mut self, ctx: &egui::Context) {
        let Some(q) = self.ops.conflicts.front() else {
            return;
        };
        let name = file_name(&q.dst);
        let folder = q.dst.parent().map(file_name).unwrap_or_default();
        let (is_dir, sm, dm, no_bin) = (q.is_dir, q.src_meta, q.dst_meta, q.no_bin);
        let more = self.ops.conflicts.len() - 1;
        let mut choice = None;
        let mut cancel = false;
        let mut all = self.ops.conflict_all;
        let m = egui::Modal::new(egui::Id::unique("conflict"))
            .frame(super::theme::dialog(ctx))
            .show(ctx, |ui| {
                ui.set_width(440.0);
                ui.heading(if is_dir {
                    "Merge folders?"
                } else {
                    "Replace or skip?"
                });
                ui.add_space(6.0);
                ui.label(format!(
                    "“{folder}” already has {} named “{name}”.",
                    if is_dir { "a folder" } else { "a file" }
                ));
                ui.add_space(6.0);
                let info = |ui: &mut egui::Ui, t: &str, (s, m): (u64, i64)| {
                    ui.horizontal(|ui| {
                        ui.strong(t);
                        if !is_dir {
                            ui.label(crate::util::fmt_size(s));
                        }
                        ui.weak(crate::util::fmt_time(m));
                    });
                };
                info(ui, "Incoming:", sm);
                info(ui, "Existing:", dm);
                if !is_dir {
                    ui.weak(if no_bin {
                        "This drive has no Recycle Bin: Replace deletes the existing file."
                    } else {
                        "Replace sends the existing file to the Recycle Bin."
                    });
                }
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    if ui
                        .button(if is_dir { "Merge" } else { "Replace" })
                        .clicked()
                    {
                        choice = Some(Choice::Replace);
                    }
                    if ui.button("Skip").clicked() {
                        choice = Some(Choice::Skip);
                    }
                    if ui.button("Keep both").clicked() {
                        choice = Some(Choice::KeepBoth);
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.button("Cancel").clicked() {
                            cancel = true;
                        }
                    });
                });
                ui.checkbox(
                    &mut all,
                    if more > 0 {
                        format!("Do this for all conflicts ({more} more waiting)")
                    } else {
                        "Do this for all conflicts".to_string()
                    },
                );
            });
        self.ops.conflict_all = all;
        if m.should_close() {
            cancel = true;
        }
        if cancel {
            if let Some(q) = self.ops.conflicts.pop_front() {
                if let Some(o) = self.ops.running.iter().find(|o| o.id == q.op) {
                    o.cancel.cancel();
                }
                let op = q.op;
                self.ops.conflicts.retain(|c| c.op != op);
            }
        } else if let Some(c) = choice
            && let Some(q) = self.ops.conflicts.pop_front()
        {
            let _ = q.reply.send((c, all));
            if all {
                // Answer the other questions of the same operation too.
                let op = q.op;
                let mut rest = VecDeque::new();
                for o in self.ops.conflicts.drain(..) {
                    if o.op == op {
                        let _ = o.reply.send((c, true));
                    } else {
                        rest.push_back(o);
                    }
                }
                self.ops.conflicts = rest;
            }
        }
    }

    fn dialogs(&mut self, ctx: &egui::Context) {
        let Some(d) = &mut self.ops.dialog else {
            return;
        };
        let mut close = false;
        let mut confirm = false;
        match d {
            Dialog::PermanentDelete { paths, no_bin } => {
                let no_bin = *no_bin;
                let n = paths.len();
                let names: Vec<String> = paths.iter().take(5).map(|p| file_name(p)).collect();
                let m = egui::Modal::new(egui::Id::unique("perm-delete")).frame(super::theme::dialog(ctx)).show(ctx, |ui| {
                    ui.set_width(420.0);
                    ui.heading("Delete permanently?");
                    ui.add_space(6.0);
                    ui.label(if no_bin {
                        format!(
                            "This drive has no Recycle Bin, so {} will be deleted permanently. This can't be undone. (A cloud service may still keep a copy in its own bin.)",
                            plural(n)
                        )
                    } else {
                        format!(
                            "{} will be deleted permanently. This skips the Recycle Bin and can't be undone.",
                            plural(n)
                        )
                    });
                    for nm in &names {
                        ui.weak(format!("• {nm}"));
                    }
                    if n > names.len() {
                        ui.weak(format!("…and {} more", n - names.len()));
                    }
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        let del = egui::Button::new(
                            egui::RichText::new("Delete permanently").color(Color32::WHITE),
                        )
                        .fill(Color32::from_rgb(0xC5, 0x30, 0x30));
                        if ui.add(del).clicked() {
                            confirm = true;
                        }
                        let c = ui.button("Cancel");
                        if c.clicked() {
                            close = true;
                        }
                        if ui.memory(|m| m.focused().is_none()) {
                            c.request_focus();
                        }
                    });
                });
                if m.should_close() {
                    close = true;
                }
            }
            Dialog::Purge { items, all } => {
                let n = items.len();
                let all = *all;
                let m = egui::Modal::new(egui::Id::unique("purge"))
                    .frame(super::theme::dialog(ctx))
                    .show(ctx, |ui| {
                        ui.set_width(420.0);
                        ui.heading(if all {
                            "Empty the Recycle Bin?"
                        } else {
                            "Delete permanently?"
                        });
                        ui.add_space(6.0);
                        ui.label(format!(
                            "{} will be deleted permanently. This can't be undone.",
                            plural(n)
                        ));
                        ui.add_space(8.0);
                        ui.horizontal(|ui| {
                            let del = egui::Button::new(
                                egui::RichText::new(if all {
                                    "Empty Recycle Bin"
                                } else {
                                    "Delete permanently"
                                })
                                .color(Color32::WHITE),
                            )
                            .fill(Color32::from_rgb(0xC5, 0x30, 0x30));
                            if ui.add(del).clicked() {
                                confirm = true;
                            }
                            let c = ui.button("Cancel");
                            if c.clicked() {
                                close = true;
                            }
                            if ui.memory(|m| m.focused().is_none()) {
                                c.request_focus();
                            }
                        });
                    });
                if m.should_close() {
                    close = true;
                }
            }
            Dialog::BatchRename { items, rule, start } => {
                let first = start.trim().parse::<usize>().ok();
                let m = egui::Modal::new(egui::Id::unique("batch-rename")).frame(super::theme::dialog(ctx)).show(ctx, |ui| {
                    ui.set_width(620.0);
                    ui.heading(format!("Rename {}", plural(items.len())));
                    ui.add_space(8.0);
                    egui::Grid::new("br-grid")
                        .num_columns(2)
                        .spacing(vec2(12.0, 8.0))
                        .show(ui, |ui| {
                            ui.label("Pattern");
                            ui.horizontal(|ui| {
                                let r = ui.add(egui::TextEdit::singleline(&mut rule.pattern).desired_width(300.0));
                                if ui.memory(|m| m.focused().is_none()) {
                                    r.request_focus();
                                }
                                ui.label("start at");
                                ui.add(egui::TextEdit::singleline(start).desired_width(50.0));
                            });
                            ui.end_row();
                            ui.label("");
                            ui.weak("{name} original name   {n} number   {n:3} padded   {ext} extension");
                            ui.end_row();
                            ui.label("Find");
                            ui.horizontal(|ui| {
                                ui.add(egui::TextEdit::singleline(&mut rule.find).desired_width(170.0));
                                ui.label("replace with");
                                ui.add(egui::TextEdit::singleline(&mut rule.replace).desired_width(170.0));
                            });
                            ui.end_row();
                            ui.label("");
                            ui.checkbox(&mut rule.match_case, "Match case");
                            ui.end_row();
                            ui.label("Case");
                            ui.horizontal(|ui| {
                                for (c, l) in [
                                    (ops::CaseMode::Keep, "Keep"),
                                    (ops::CaseMode::Lower, "lower"),
                                    (ops::CaseMode::Upper, "UPPER"),
                                    (ops::CaseMode::Title, "Title Case"),
                                ] {
                                    ui.radio_value(&mut rule.case, c, l);
                                }
                            });
                            ui.end_row();
                        });
                    ui.add_space(8.0);
                    let pal = super::theme::pal(ui);
                    let mut changes = 0;
                    let mut problems = 0;
                    if let Some(s) = first {
                        rule.start = s;
                        // Live preview: old -> new, conflicts in red.
                        let news: Vec<String> = items
                            .iter()
                            .enumerate()
                            .map(|(k, (p, d))| ops::rule_name(rule, &file_name(p), s + k, *d))
                            .collect();
                        // The same name in two folders is no clash.
                        let key = |k: usize| {
                            (items[k].0.parent(), news[k].to_lowercase())
                        };
                        let mut uses = std::collections::HashMap::new();
                        for k in 0..items.len() {
                            *uses.entry(key(k)).or_insert(0u32) += 1;
                        }
                        egui::Frame::new()
                            .fill(ui.visuals().text_edit_bg_color())
                            .corner_radius(super::theme::radius())
                            .inner_margin(8)
                            .show(ui, |ui| {
                                egui::ScrollArea::vertical().max_height(260.0).show(ui, |ui| {
                                    egui::Grid::new("br-preview").num_columns(3).spacing(vec2(10.0, 4.0)).striped(false).show(ui, |ui| {
                                        for (k, (p, _)) in items.iter().enumerate() {
                                            let old = file_name(p);
                                            let new = &news[k];
                                            let dup = uses.get(&key(k)).is_some_and(|n| *n > 1);
                                            let bad = ops::validate_name(new).is_err();
                                            let changed = *new != old;
                                            if changed {
                                                changes += 1;
                                            }
                                            if dup || bad {
                                                problems += 1;
                                            }
                                            // Counted above; only so many are drawn.
                                            if k >= 500 {
                                                continue;
                                            }
                                            ui.label(egui::RichText::new(&old).color(pal.text2));
                                            ui.label(egui::RichText::new("→").color(pal.text3));
                                            let c = if dup || bad {
                                                pal.danger
                                            } else if changed {
                                                pal.accent
                                            } else {
                                                pal.text3
                                            };
                                            ui.label(egui::RichText::new(new.as_str()).color(c));
                                            ui.end_row();
                                        }
                                    });
                                });
                            });
                        ui.add_space(4.0);
                        ui.label(
                            egui::RichText::new(if problems > 0 {
                                format!("{changes} will change · {} will be skipped", crate::util::count_of(problems, "conflict"))
                            } else {
                                format!("{changes} will change")
                            })
                            .color(if problems > 0 { pal.danger } else { pal.text2 }),
                        );
                    } else {
                        ui.colored_label(pal.danger, "Start must be a number");
                    }
                    ui.add_space(8.0);
                    let can = first.is_some() && changes > 0;
                    ui.horizontal(|ui| {
                        if ui.add_enabled(can, egui::Button::new("Rename")).clicked()
                            || (can && ui.input(|i| i.key_pressed(egui::Key::Enter)))
                        {
                            confirm = true;
                        }
                        if ui.button("Cancel").clicked() {
                            close = true;
                        }
                    });
                });
                if m.should_close() {
                    close = true;
                }
            }
        }
        if confirm {
            match self.ops.dialog.take() {
                Some(Dialog::PermanentDelete { paths, .. }) => {
                    let title = format!("Deleting {} permanently", plural(paths.len()));
                    self.spawn_op(title, JMode::Skip, After::Nothing, move |p, c, _| {
                        ops::permanent_delete(&paths, p, c)
                    });
                }
                Some(Dialog::Purge { items, .. }) => {
                    let title = format!("Deleting {} permanently", plural(items.len()));
                    self.spawn_op(title, JMode::Skip, After::Nothing, move |_, _, _| {
                        match crate::fs::recycle::purge(items) {
                            Ok(()) => OpResult::default(),
                            Err(e) => OpResult {
                                errors: vec![e],
                                ..Default::default()
                            },
                        }
                    });
                }
                Some(Dialog::BatchRename {
                    items,
                    mut rule,
                    start,
                }) => {
                    rule.start = start.trim().parse().unwrap_or(1);
                    let paths: Vec<PathBuf> = items.into_iter().map(|(p, _)| p).collect();
                    self.spawn_op(
                        format!("Renaming {}", plural(paths.len())),
                        JMode::Record,
                        After::Select,
                        move |_, _, _| {
                            let (undo, errors) = ops::batch_rename_rule(&paths, &rule);
                            let created = match &undo {
                                Some(ops::Undo::Rename(v)) => {
                                    v.iter().map(|(_, t)| t.clone()).collect()
                                }
                                _ => Vec::new(),
                            };
                            // Search results can sit in several folders.
                            let changed = ops::parents(&paths);
                            OpResult {
                                undo,
                                errors,
                                changed,
                                created,
                                ..Default::default()
                            }
                        },
                    );
                }
                None => {}
            }
        } else if close {
            self.ops.dialog = None;
        }
    }

    fn progress_ui(&mut self, ctx: &egui::Context) {
        // Drawn by the docked transfers panel; keep it ticking.
        if !self.ops.running.is_empty() {
            ctx.request_repaint_after(Duration::from_millis(100));
        }
    }

    /// Show the transfers panel once an operation has run for 250 ms.
    pub(super) fn transfers_visible(&self) -> bool {
        self.ops
            .running
            .iter()
            .any(|h| h.started.elapsed() > Duration::from_millis(250))
    }

    /// Docked TRANSFERS strip: one line per running operation.
    pub(super) fn transfers_ui(&mut self, ui: &mut egui::Ui) {
        use super::theme;
        let pal = theme::pal(ui);
        for h in self
            .ops
            .running
            .iter()
            .filter(|h| h.started.elapsed() > Duration::from_millis(250))
        {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 12.0;
                ui.label(
                    egui::RichText::new("TRANSFERS")
                        .font(theme::semibold(11.0))
                        .color(pal.text3),
                );
                ui.label(egui::RichText::new(&h.title).color(pal.text));
                let pr = &h.progress;
                let total = pr.total_bytes.load(Ordering::Relaxed);
                let done = pr.done_bytes.load(Ordering::Relaxed);
                let scanning = pr.scanning.load(Ordering::Relaxed);
                let paused = pr.paused.load(Ordering::Relaxed);
                let queued = pr.queued.load(Ordering::Relaxed);
                let text = if queued {
                    "queued: waiting for the transfer before it".to_string()
                } else if scanning {
                    "counting files…".to_string()
                } else if total > 0 {
                    let mut s = format!(
                        "{:.0}% · {} of {}",
                        h.fraction() * 100.0,
                        crate::util::fmt_size(done),
                        crate::util::fmt_size(total),
                    );
                    match h.speed_eta() {
                        Some((speed, eta)) => {
                            s.push_str(&format!(" · {}/s", crate::util::fmt_size(speed as u64)));
                            if let Some(e) = eta {
                                s.push_str(&format!(" · {} left", fmt_eta(e)));
                            }
                        }
                        None if !paused => s.push_str(" · working out the time left…"),
                        None => {}
                    }
                    if paused {
                        s.push_str(" · paused");
                    }
                    s
                } else {
                    String::new()
                };
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    if ui.button("Cancel").clicked() {
                        h.cancel.cancel();
                        pr.paused.store(false, Ordering::Relaxed);
                    }
                    if !pr.no_pause.load(Ordering::Relaxed)
                        && ui.button(if paused { "Resume" } else { "Pause" }).clicked()
                    {
                        pr.paused.store(!paused, Ordering::Relaxed);
                    }
                    ui.label(
                        egui::RichText::new(text)
                            .font(theme::mono(11.5))
                            .color(pal.text2),
                    );
                    // Progress bar fills what's left.
                    let w = ui.available_width().max(60.0);
                    let (r, _) = ui.allocate_exact_size(vec2(w, 10.0), egui::Sense::hover());
                    ui.painter().rect(
                        r,
                        egui::CornerRadius::ZERO,
                        pal.field,
                        egui::Stroke::new(1.0, pal.field_stroke),
                        egui::StrokeKind::Inside,
                    );
                    let frac = super::fx::glide(
                        ui.ctx(),
                        super::fx::id(("xfer", h.id)),
                        h.fraction(),
                        0.3,
                    );
                    let f = if scanning || total == 0 {
                        // Indeterminate: a moving block.
                        let t = ui.input(|i| i.time) as f32;
                        let x = (t * 0.6).fract();
                        egui::Rect::from_min_size(
                            egui::pos2(r.left() + (r.width() - r.width() * 0.2) * x, r.top() + 1.0),
                            vec2(r.width() * 0.2, r.height() - 2.0),
                        )
                    } else {
                        egui::Rect::from_min_size(
                            r.min + vec2(1.0, 1.0),
                            vec2((r.width() - 2.0) * frac, r.height() - 2.0),
                        )
                    };
                    ui.painter()
                        .rect_filled(f, egui::CornerRadius::ZERO, pal.accent);
                });
            });
        }
    }
}

/// Index of the entry being renamed in `pane`, if any.
pub(super) fn renaming_in(ops: &mut OpsState, pane: &Pane) -> Option<u32> {
    let r = ops.rename.as_mut()?;
    if r.pane != pane.id {
        return None;
    }
    if pane.list.entries.get(r.idx as usize).map(|e| &e.name) != Some(&r.name) {
        r.idx = pane.list.entries.iter().position(|e| e.name == r.name)? as u32;
    }
    Some(r.idx)
}

/// Total size of a file or folder (links not followed). Never fails.
fn tree_size(p: &Path) -> u64 {
    let Ok(md) = p.symlink_metadata() else {
        return 0;
    };
    if !md.is_dir() {
        return md.len();
    }
    let mut total = 0;
    let mut stack = vec![p.to_path_buf()];
    while let Some(d) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&d) else {
            continue;
        };
        for e in rd.flatten() {
            match e.file_type() {
                Ok(t) if t.is_dir() => stack.push(e.path()),
                Ok(t) if t.is_file() => total += e.metadata().map_or(0, |m| m.len()),
                _ => {}
            }
        }
    }
    total
}

/// Uploads local items straight into a Swift rclone drive with `rclone
/// copyto/moveto`. An item whose name already exists there goes through
/// the normal copy instead, which asks before replacing anything.
#[allow(clippy::too_many_arguments)]
fn upload_direct(
    route: &super::remotes_ui::UploadRoute,
    paths: &[PathBuf],
    dest: &Path,
    mv: bool,
    p: &ops::Progress,
    c: &crate::jobs::Cancel,
    ask: &ops::Asker,
) -> ops::OpResult {
    let (exe, remote_dir) = (route.exe.as_path(), route.remote_dir.as_str());
    let mut res = ops::OpResult::default();
    p.no_pause.store(true, Ordering::Relaxed);
    p.scanning.store(true, Ordering::Relaxed);
    let sizes: Vec<u64> = paths.iter().map(|s| tree_size(s)).collect();
    p.total_bytes.store(sizes.iter().sum(), Ordering::Relaxed);
    p.total_files.store(paths.len() as u64, Ordering::Relaxed);
    p.scanning.store(false, Ordering::Relaxed);
    // The mount may not know yet about files added elsewhere: look afresh,
    // so a name that is taken gets the usual question.
    route.refresh_mount();
    let mut fallback = Vec::new();
    let mut base = 0u64;
    for (src, size) in paths.iter().zip(sizes) {
        let Some(name) = src.file_name().map(|n| n.to_string_lossy().into_owned()) else {
            continue;
        };
        let target = dest.join(&name);
        if target.symlink_metadata().is_ok() {
            p.total_bytes.fetch_sub(size, Ordering::Relaxed);
            fallback.push(src.clone());
            continue;
        }
        if let Ok(mut cur) = p.current.lock() {
            *cur = name.clone();
        }
        let args = crate::gdrive::upload_args(src, src.is_dir(), remote_dir, &name, mv);
        let r = crate::gdrive::run_upload(
            exe,
            &args,
            |done, _| p.done_bytes.store(base + done.min(size), Ordering::Relaxed),
            || c.is_cancelled(),
        );
        match r {
            Ok(()) => {
                base += size;
                p.done_bytes.store(base, Ordering::Relaxed);
                p.done_files.fetch_add(1, Ordering::Relaxed);
                res.created.push(target);
                if mv && let Some(parent) = src.parent() {
                    res.changed.push(parent.to_path_buf());
                }
            }
            Err(e) if e == crate::gdrive::CANCELLED => {
                res.cancelled = true;
                break;
            }
            Err(e) => res.errors.push(format!("Uploading {name} failed: {e}")),
        }
    }
    route.refresh_mount();
    res.changed.push(dest.to_path_buf());
    if !fallback.is_empty() && !res.cancelled {
        p.no_pause.store(false, Ordering::Relaxed);
        let kind = if mv { OpKind::Move } else { OpKind::Copy };
        let r = ops::run_transfer(kind, &fallback, dest, p, c, ask, &OsTrash);
        res.errors.extend(r.errors);
        res.changed.extend(r.changed);
        res.created.extend(r.created);
        res.cancelled |= r.cancelled;
        res.undo = r.undo;
    }
    res
}

/// Time left in words, rounded like Explorer: "4 s", "3 min 20 s",
/// "12 min", "3 h 20 min", "2 days 4 h", "more than a month".
pub fn fmt_eta(secs: f64) -> String {
    let s = secs.round().max(0.0) as u64;
    let (m, h, d) = (s / 60, s / 3600, s / 86400);
    if s < 60 {
        format!("{s} s")
    } else if s < 600 {
        format!("{m} min {} s", s % 60)
    } else if s < 3600 {
        format!("{m} min")
    } else if s < 86400 {
        format!("{h} h {} min", m % 60)
    } else if d < 31 {
        let unit = if d == 1 { "day" } else { "days" };
        format!("{d} {unit} {} h", h % 24)
    } else {
        "more than a month".to_string()
    }
}

/// Paths the inverse operation recreated (to select them after undo).
fn created_by(u: &ops::Undo) -> Vec<PathBuf> {
    match u {
        ops::Undo::Rename(v) | ops::Undo::Move(v) => v.iter().map(|(_, t)| t.clone()).collect(),
        ops::Undo::Restore(v) => v.clone(),
        _ => Vec::new(),
    }
}

/// A "Tag" submenu row: coloured dot + colour name.
fn tag_row(ui: &mut egui::Ui, t: u8) -> bool {
    let pal = super::theme::pal(ui);
    let (r, resp) = ui.allocate_exact_size(
        vec2(ui.available_width().clamp(160.0, 220.0), 28.0),
        egui::Sense::click(),
    );
    if resp.hovered() {
        ui.painter()
            .rect_filled(r, egui::CornerRadius::same(5), pal.hover);
    }
    ui.painter().circle_filled(
        egui::pos2(r.left() + 16.0, r.center().y),
        5.5,
        crate::tags::color(t),
    );
    ui.painter().text(
        egui::pos2(r.left() + 34.0, r.center().y),
        egui::Align2::LEFT_CENTER,
        crate::tags::name(t),
        egui::FontId::proportional(14.0),
        pal.text,
    );
    resp.clicked()
}

/// Icon shown next to a command in menus.
fn cmd_glyph(c: Cmd) -> Option<super::icons::Glyph> {
    use super::icons::Glyph as G;
    Some(match c {
        Cmd::Cut => G::Cut,
        Cmd::Copy | Cmd::CopyPath => G::Copy,
        Cmd::Paste | Cmd::PasteInto => G::Paste,
        Cmd::Rename => G::Rename,
        Cmd::Trash | Cmd::DeletePermanent | Cmd::EmptyBin => G::Delete,
        Cmd::NewFolder => G::NewFolder,
        Cmd::NewFile => G::Plus,
        Cmd::Refresh | Cmd::RotateRight => G::Refresh,
        Cmd::Undo | Cmd::RotateLeft => G::Back,
        Cmd::Redo => G::Forward,
        Cmd::SelectAll => G::Grid,
        Cmd::Properties | Cmd::MoreOptions => G::Settings,
        Cmd::Restore => G::Up,
        Cmd::OpenNewTab => G::Plus,
        Cmd::OpenOtherPane => G::Dual,
        Cmd::Extract | Cmd::Compress | Cmd::Compress7z => G::Group,
        Cmd::SetWallpaper => G::Preview,
        Cmd::Open => G::ChevronRight,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn eta_format() {
        assert_eq!(fmt_eta(4.2), "4 s");
        assert_eq!(fmt_eta(65.0), "1 min 5 s");
        assert_eq!(fmt_eta(1500.0), "25 min");
        assert_eq!(fmt_eta(3723.0), "1 h 2 min");
        assert_eq!(fmt_eta(883_246.0), "10 days 5 h");
        assert_eq!(fmt_eta(90_000.0), "1 day 1 h");
        assert_eq!(fmt_eta(9e6), "more than a month");
    }
}
