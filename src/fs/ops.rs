//! File operations (copy / move / trash / delete / rename / new) on worker
//! threads with shared progress, conflict prompts and an undo journal.
//!
//! Deleting only ever goes to the Recycle Bin / Trash, except
//! `permanent_delete`, which the UI calls only after a confirmation dialog.
//! "Replace" on a conflict sends the old file to the Recycle Bin too.

use crate::fs::paths::{describe_io_error, unique_name, unique_path};
use crate::jobs::Cancel;
use crossbeam_channel::{Sender, bounded};
use std::collections::VecDeque;
use std::fs;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub const JOURNAL_LIMIT: usize = 50;

// ---------------------------------------------------------------- trash

/// Where "deleted" things go. The real implementation uses the OS
/// Recycle Bin; tests use a temp folder so they never touch it.
pub trait Trasher: Send + Sync {
    fn trash(&self, paths: &[PathBuf]) -> Result<(), String>;
    /// Restore items previously trashed from these original paths.
    fn restore(&self, originals: &[PathBuf], since: i64) -> Result<(), String>;
    /// Can this item go to the Recycle Bin? If not, deleting is permanent,
    /// so it needs the user's confirmation first.
    fn has_bin(&self, _path: &Path) -> bool {
        true
    }
}

pub struct OsTrash;

/// A Recycle Bin problem in plain words (the crate's own text is a dump of
/// its internals).
pub fn trash_error(e: &trash::Error) -> String {
    let missing = |p: &Path| {
        format!(
            "{} is no longer there. It was moved, renamed or deleted.",
            p.file_name().unwrap_or(p.as_os_str()).to_string_lossy()
        )
    };
    match e {
        trash::Error::Unknown { description } | trash::Error::Os { description, .. } => {
            description.clone()
        }
        #[cfg(all(
            unix,
            not(target_os = "macos"),
            not(target_os = "ios"),
            not(target_os = "android")
        ))]
        trash::Error::FileSystem { path, source } => {
            if source.kind() == io::ErrorKind::NotFound {
                missing(path)
            } else {
                describe_io_error(source, path)
            }
        }
        trash::Error::TargetedRoot => "a whole drive can't be deleted".into(),
        trash::Error::CouldNotAccess { target } => missing(Path::new(target)),
        trash::Error::CanonicalizePath { original } => missing(original),
        other => other.to_string(),
    }
}

impl Trasher for OsTrash {
    fn trash(&self, paths: &[PathBuf]) -> Result<(), String> {
        if paths.is_empty() {
            return Ok(());
        }
        if let Some(p) = paths.iter().find(|p| !self.has_bin(p)) {
            return Err(format!(
                "this drive has no Recycle Bin: {}",
                crate::fs::paths::display(p)
            ));
        }
        trash::delete_all(paths).map_err(|e| trash_error(&e))
    }

    fn has_bin(&self, path: &Path) -> bool {
        crate::fs::paths::has_recycle_bin(path)
    }

    fn restore(&self, originals: &[PathBuf], since: i64) -> Result<(), String> {
        #[cfg(any(
            windows,
            all(
                unix,
                not(target_os = "macos"),
                not(target_os = "ios"),
                not(target_os = "android")
            )
        ))]
        {
            let items = trash::os_limited::list().map_err(|e| e.to_string())?;
            let mut chosen = Vec::new();
            for o in originals {
                // Newest matching item deleted after the operation started.
                let best = items
                    .iter()
                    .filter(|it| {
                        it.time_deleted >= since - 5 && it.original_parent.join(&it.name) == *o
                    })
                    .max_by_key(|it| it.time_deleted);
                if let Some(it) = best {
                    chosen.push(it.clone());
                }
            }
            if chosen.is_empty() {
                return Err("the items are no longer in the Recycle Bin".into());
            }
            trash::os_limited::restore_all(chosen).map_err(|e| trash_error(&e))
        }
        #[cfg(not(any(
            windows,
            all(
                unix,
                not(target_os = "macos"),
                not(target_os = "ios"),
                not(target_os = "android")
            )
        )))]
        {
            let _ = (originals, since);
            Err("restore is not supported on this platform".into())
        }
    }
}

// ---------------------------------------------------------------- journal

/// One undoable operation. Paths are top-level items.
#[derive(Clone, Debug, PartialEq)]
pub enum Undo {
    /// (from, to) renames.
    Rename(Vec<(PathBuf, PathBuf)>),
    /// (from, to) moves.
    Move(Vec<(PathBuf, PathBuf)>),
    /// Created copies.
    Copy(Vec<PathBuf>),
    /// New empty folder / file.
    New(PathBuf),
    /// Items sent to the trash at unix time `at`.
    Trash { paths: Vec<PathBuf>, at: i64 },
    /// Restored from trash (redo of Trash undo).
    Restore(Vec<PathBuf>),
    /// Images turned a quarter turn (undone by turning back).
    Rotate {
        paths: Vec<PathBuf>,
        clockwise: bool,
    },
    /// A change inside a ZIP file.
    Zip {
        file: PathBuf,
        step: super::zip_edit::Step,
    },
}

impl Undo {
    pub fn describe(&self) -> String {
        let n = |v: usize| {
            if v == 1 {
                "1 item".to_string()
            } else {
                format!("{v} items")
            }
        };
        match self {
            Undo::Rename(v) => format!("rename of {}", n(v.len())),
            Undo::Move(v) => format!("move of {}", n(v.len())),
            Undo::Copy(v) => format!("copy of {}", n(v.len())),
            Undo::New(_) => "new item".into(),
            Undo::Trash { paths, .. } => format!("delete of {}", n(paths.len())),
            Undo::Restore(v) => format!("restore of {}", n(v.len())),
            Undo::Rotate { paths, .. } => format!("rotate of {}", n(paths.len())),
            Undo::Zip { file, step } => {
                use super::zip_edit::Step;
                let what = match step {
                    Step::Renamed { .. } => "rename".into(),
                    Step::Added(v) => format!("adding {}", n(v.len())),
                    Step::Removed { names, .. } => format!("delete of {}", n(names.len())),
                };
                let name = file.file_name().unwrap_or_default().to_string_lossy();
                format!("{what} in {name}")
            }
        }
    }

    /// Folders whose listing changes when this is undone / redone.
    pub fn dirs(&self) -> Vec<PathBuf> {
        let mut v: Vec<PathBuf> = Vec::new();
        let mut add = |p: &Path| {
            if let Some(d) = p.parent()
                && !v.iter().any(|x| x == d)
            {
                v.push(d.to_path_buf());
            }
        };
        match self {
            Undo::Rename(p) | Undo::Move(p) => p.iter().for_each(|(a, b)| {
                add(a);
                add(b);
            }),
            Undo::Copy(p) | Undo::Restore(p) | Undo::Rotate { paths: p, .. } => {
                p.iter().for_each(|x| add(x))
            }
            Undo::Trash { paths, .. } => paths.iter().for_each(|x| add(x)),
            Undo::New(p) => add(p),
            Undo::Zip { file, .. } => {
                add(file);
                v.push(file.clone());
            }
        }
        v
    }
}

/// In-memory undo/redo stacks, capped at 50 entries.
#[derive(Default, Debug)]
pub struct Journal {
    undo: VecDeque<Undo>,
    redo: Vec<Undo>,
}

impl Journal {
    pub fn push(&mut self, u: Undo) {
        self.undo.push_back(u);
        if self.undo.len() > JOURNAL_LIMIT {
            self.undo.pop_front();
        }
        self.redo.clear();
    }
    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    pub fn take_undo(&mut self) -> Option<Undo> {
        self.undo.pop_back()
    }
    pub fn take_redo(&mut self) -> Option<Undo> {
        self.redo.pop()
    }
    /// Record the result of an undo so it can be redone.
    pub fn push_redo(&mut self, u: Undo) {
        self.redo.push(u);
        if self.redo.len() > JOURNAL_LIMIT {
            self.redo.remove(0);
        }
    }
    /// Record the result of a redo (keeps the redo stack).
    pub fn push_undo_keep_redo(&mut self, u: Undo) {
        self.undo.push_back(u);
        if self.undo.len() > JOURNAL_LIMIT {
            self.undo.pop_front();
        }
    }
    #[cfg(test)]
    pub fn len(&self) -> (usize, usize) {
        (self.undo.len(), self.redo.len())
    }
    pub fn peek_undo(&self) -> Option<&Undo> {
        self.undo.back()
    }
    pub fn peek_redo(&self) -> Option<&Undo> {
        self.redo.last()
    }
}

/// Are `a` and `b` one existing item, spelled differently ("A.txt" and
/// "a.txt" on Windows)? On a case-sensitive disk they are two files.
fn same_item(a: &Path, b: &Path) -> bool {
    if !a
        .to_string_lossy()
        .to_lowercase()
        .eq(&b.to_string_lossy().to_lowercase())
    {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        match (a.symlink_metadata(), b.symlink_metadata()) {
            (Ok(x), Ok(y)) => x.dev() == y.dev() && x.ino() == y.ino(),
            _ => false,
        }
    }
    #[cfg(not(unix))]
    true
}

/// Apply the inverse of `u`. Returns the entry that re-applies it.
pub fn invert(u: &Undo, trasher: &dyn Trasher) -> Result<Undo, String> {
    match u {
        Undo::Rename(pairs) | Undo::Move(pairs) => {
            // Check everything first, so a problem with one item doesn't
            // leave the others half undone.
            for (from, to) in pairs {
                if to.symlink_metadata().is_err() {
                    return Err(format!("{} is no longer there", to.display()));
                }
                if from.symlink_metadata().is_ok()
                    && !same_item(from, to)
                    && !pairs.iter().any(|(_, t)| t == from)
                {
                    return Err(format!("{} already exists", from.display()));
                }
            }
            for (from, to) in pairs.iter().rev() {
                if from.symlink_metadata().is_ok() && !same_item(from, to) {
                    return Err(format!("{} already exists", from.display()));
                }
                // A merged move may have removed the emptied source folder.
                if let Some(parent) = from.parent()
                    && !parent.exists()
                {
                    fs::create_dir_all(parent).map_err(|e| describe_io_error(&e, parent))?;
                }
                move_path(to, from).map_err(|e| describe_io_error(&e, to))?;
            }
            Ok(if matches!(u, Undo::Rename(_)) {
                Undo::Rename(swap(pairs))
            } else {
                Undo::Move(swap(pairs))
            })
        }
        Undo::Copy(created) => {
            let at = crate::util::now_secs();
            trasher.trash(created)?;
            Ok(Undo::Trash {
                paths: created.clone(),
                at,
            })
        }
        Undo::New(p) => {
            let at = crate::util::now_secs();
            trasher.trash(std::slice::from_ref(p))?;
            Ok(Undo::Trash {
                paths: vec![p.clone()],
                at,
            })
        }
        Undo::Trash { paths, at } => {
            trasher.restore(paths, *at)?;
            Ok(Undo::Restore(paths.clone()))
        }
        Undo::Restore(paths) => {
            let at = crate::util::now_secs();
            trasher.trash(paths)?;
            Ok(Undo::Trash {
                paths: paths.clone(),
                at,
            })
        }
        Undo::Zip { file, step } => Ok(Undo::Zip {
            file: file.clone(),
            step: super::zip_edit::invert(file, step, trasher)?,
        }),
        Undo::Rotate { paths, clockwise } => {
            for p in paths {
                crate::fs::image_ops::rotate(p, !clockwise)
                    .map_err(|e| describe_io_error(&e, p))?;
            }
            Ok(Undo::Rotate {
                paths: paths.clone(),
                clockwise: !clockwise,
            })
        }
    }
}

/// Rotate images a quarter turn; the ones that worked go in the journal.
pub fn run_rotate(paths: &[PathBuf], clockwise: bool, p: &Progress, cancel: &Cancel) -> OpResult {
    let mut res = OpResult::default();
    p.total_files.store(paths.len() as u64, Ordering::Relaxed);
    let mut done = Vec::new();
    for path in paths {
        if cancel.is_cancelled() {
            res.cancelled = true;
            break;
        }
        if let Ok(mut c) = p.current.lock() {
            *c = path.display().to_string();
        }
        match crate::fs::image_ops::rotate(path, clockwise) {
            Ok(()) => done.push(path.clone()),
            Err(e) => res.errors.push(describe_io_error(&e, path)),
        }
        p.done_files.fetch_add(1, Ordering::Relaxed);
    }
    res.changed = done
        .iter()
        .filter_map(|x| x.parent().map(Path::to_path_buf))
        .collect();
    res.changed.dedup();
    if !done.is_empty() {
        res.undo = Some(Undo::Rotate {
            paths: done,
            clockwise,
        });
    }
    res
}

fn swap(pairs: &[(PathBuf, PathBuf)]) -> Vec<(PathBuf, PathBuf)> {
    pairs.iter().map(|(a, b)| (b.clone(), a.clone())).collect()
}

/// Rename, falling back to copy+delete across volumes.
pub fn move_path(from: &Path, to: &Path) -> io::Result<()> {
    match fs::rename(from, to) {
        Ok(()) => Ok(()),
        Err(e) if is_cross_device(&e) => {
            let p = Progress::default();
            if let Err(e) = copy_tree(from, to, &p, &Cancel::new()) {
                // `to` didn't exist before: drop the partial copy.
                let _ = remove_tree(to);
                return Err(e);
            }
            remove_tree(from)
        }
        Err(e) => Err(e),
    }
}

/// Are both paths on the same volume (a move is a cheap rename)?
pub fn same_volume(a: &Path, b: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        match (a.symlink_metadata(), b.metadata()) {
            (Ok(x), Ok(y)) => x.dev() == y.dev(),
            _ => false,
        }
    }
    #[cfg(not(unix))]
    {
        let (x, y) = (
            crate::fs::paths::volume_root(a),
            crate::fs::paths::volume_root(b),
        );
        x.to_string_lossy()
            .eq_ignore_ascii_case(&y.to_string_lossy())
    }
}

fn is_cross_device(e: &io::Error) -> bool {
    matches!(e.raw_os_error(), Some(18) if cfg!(unix))
        || matches!(e.raw_os_error(), Some(17) if cfg!(windows))
        || e.kind() == io::ErrorKind::CrossesDevices
}

pub fn remove_tree(p: &Path) -> io::Result<()> {
    let md = p.symlink_metadata()?;
    if md.is_dir() {
        fs::remove_dir_all(p)
    } else if md.file_type().is_symlink() {
        // Links to folders need remove_dir on Windows (only the link goes).
        fs::remove_file(p).or_else(|_| fs::remove_dir(p))
    } else {
        fs::remove_file(p)
    }
}

// ---------------------------------------------------------------- progress

/// Settings › Verify copies: re-read every copied file and compare its
/// BLAKE3 hash with the source's.
pub static VERIFY: AtomicBool = AtomicBool::new(false);
/// Settings › Queue transfers: copies and moves run one at a time.
pub static QUEUE_ON: AtomicBool = AtomicBool::new(true);
static QUEUE: Mutex<()> = Mutex::new(());
/// A transfer died holding the queue: later ones no longer wait for it.
pub static QUEUE_LOST: AtomicBool = AtomicBool::new(false);

/// Wait for our turn in the transfer queue (cancellable).
fn queue_turn(p: &Progress, cancel: &Cancel) -> Option<std::sync::MutexGuard<'static, ()>> {
    if !QUEUE_ON.load(Ordering::Relaxed) {
        return None;
    }
    p.queued.store(true, Ordering::Relaxed);
    let g = loop {
        if cancel.is_cancelled() || QUEUE_LOST.load(Ordering::Relaxed) {
            break None;
        }
        match QUEUE.try_lock() {
            Ok(g) => break Some(g),
            Err(std::sync::TryLockError::Poisoned(e)) => break Some(e.into_inner()),
            Err(std::sync::TryLockError::WouldBlock) => {
                std::thread::sleep(Duration::from_millis(100))
            }
        }
    };
    p.queued.store(false, Ordering::Relaxed);
    g
}

/// BLAKE3 of a whole file.
pub fn hash_file(path: &Path) -> io::Result<blake3::Hash> {
    let mut f = fs::File::open(crate::fs::paths::long_path(path))?;
    let mut h = blake3::Hasher::new();
    let mut buf = vec![0u8; BUF];
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    Ok(h.finalize())
}

#[derive(Default, Debug)]
pub struct Progress {
    /// Waiting for an earlier transfer to finish.
    pub queued: AtomicBool,
    pub total_bytes: AtomicU64,
    pub done_bytes: AtomicU64,
    pub total_files: AtomicU64,
    pub done_files: AtomicU64,
    pub scanning: AtomicBool,
    pub paused: AtomicBool,
    /// rclone is uploading it: Pause can't stop that midway.
    pub no_pause: AtomicBool,
    pub current: Mutex<String>,
}

impl Progress {
    fn set_current(&self, p: &Path) {
        if let Ok(mut c) = self.current.lock() {
            *c = p
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
        }
    }
    fn wait_if_paused(&self, cancel: &Cancel) {
        while self.paused.load(Ordering::Relaxed) && !cancel.is_cancelled() {
            std::thread::sleep(Duration::from_millis(50));
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Choice {
    Replace,
    Skip,
    KeepBoth,
}

/// Question sent to the UI when a target already exists.
pub struct ConflictAsk {
    pub dst: PathBuf,
    pub is_dir: bool,
    /// (size, mtime) of both sides, read on the worker.
    pub src_meta: (u64, i64),
    pub dst_meta: (u64, i64),
    /// The existing item can't go to a Recycle Bin: Replace deletes it.
    pub no_bin: bool,
    /// Operation id, filled in by the UI's asker.
    pub op: u64,
    pub reply: Sender<(Choice, bool)>,
}

fn size_mtime(p: &Path) -> (u64, i64) {
    match p.symlink_metadata() {
        Ok(m) => (
            if m.is_dir() { 0 } else { m.len() },
            crate::fs::list::mtime_of(&m),
        ),
        Err(_) => (0, 0),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OpKind {
    Copy,
    Move,
}

/// Result of a finished operation.
#[derive(Debug, Default)]
pub struct OpResult {
    pub undo: Option<Undo>,
    pub errors: Vec<String>,
    pub changed: Vec<PathBuf>,
    pub cancelled: bool,
    /// Top-level names created in the destination (to select them).
    pub created: Vec<PathBuf>,
    /// Not deleted: their drive has no Recycle Bin, so ask the user first.
    pub no_bin: Vec<PathBuf>,
    /// Deleted for good.
    pub gone: Vec<PathBuf>,
}

/// Ask the UI, blocking this worker until it answers (or cancel).
pub type Asker = dyn Fn(ConflictAsk) -> bool + Send + Sync;

struct Ctx<'a> {
    progress: &'a Progress,
    cancel: &'a Cancel,
    ask: &'a Asker,
    trasher: &'a dyn Trasher,
    apply_all: Option<Choice>,
    errors: Vec<String>,
    /// The disk is full: don't start on the remaining items.
    stop: bool,
}

impl Ctx<'_> {
    fn resolve(&mut self, src: &Path, dst: &Path, is_dir: bool) -> Choice {
        if let Some(c) = self.apply_all {
            return c;
        }
        let (tx, rx) = bounded(1);
        if !(self.ask)(ConflictAsk {
            dst: dst.to_path_buf(),
            is_dir,
            src_meta: size_mtime(src),
            dst_meta: size_mtime(dst),
            no_bin: !self.trasher.has_bin(dst),
            op: 0,
            reply: tx,
        }) {
            self.cancel.cancel();
            return Choice::Skip;
        }
        loop {
            match rx.recv_timeout(Duration::from_millis(200)) {
                Ok((c, all)) => {
                    if all {
                        self.apply_all = Some(c);
                    }
                    return c;
                }
                Err(crossbeam_channel::RecvTimeoutError::Timeout)
                    if !self.cancel.is_cancelled() =>
                {
                    continue;
                }
                Err(_) => {
                    self.cancel.cancel();
                    return Choice::Skip;
                }
            }
        }
    }
}

/// Count bytes and files under the sources (for the progress bar).
fn scan(sources: &[PathBuf], p: &Progress, cancel: &Cancel) {
    p.scanning.store(true, Ordering::Relaxed);
    let mut stack: Vec<PathBuf> = sources.to_vec();
    while let Some(s) = stack.pop() {
        if cancel.is_cancelled() {
            break;
        }
        let Ok(md) = s.symlink_metadata() else {
            continue;
        };
        if md.is_dir() {
            if let Ok(rd) = fs::read_dir(&s) {
                stack.extend(rd.flatten().map(|d| d.path()));
            }
        } else {
            p.total_bytes.fetch_add(md.len(), Ordering::Relaxed);
            p.total_files.fetch_add(1, Ordering::Relaxed);
        }
    }
    p.scanning.store(false, Ordering::Relaxed);
}

const BUF: usize = 4 * 1024 * 1024;

/// Copy one file with progress, pause and cancel. Preserves mtime and
/// permissions. A cancelled copy removes the partial file.
pub fn copy_file(src: &Path, dst: &Path, p: &Progress, cancel: &Cancel) -> io::Result<()> {
    let md = fs::symlink_metadata(src)?;
    #[cfg(unix)]
    if md.file_type().is_symlink() {
        let target = fs::read_link(src)?;
        std::os::unix::fs::symlink(target, dst)?;
        p.done_files.fetch_add(1, Ordering::Relaxed);
        return Ok(());
    }
    let long_dst = crate::fs::paths::long_path(dst);
    let mut r = fs::File::open(crate::fs::paths::long_path(src))?;
    let mut w = fs::File::create(&long_dst)?;
    let mut buf = vec![0u8; BUF.min(md.len().max(4096) as usize)];
    let verify = VERIFY.load(Ordering::Relaxed);
    let mut hasher = verify.then(blake3::Hasher::new);
    let res = (|| -> io::Result<()> {
        loop {
            if cancel.is_cancelled() {
                return Err(io::Error::new(io::ErrorKind::Interrupted, "cancelled"));
            }
            p.wait_if_paused(cancel);
            let n = match r.read(&mut buf) {
                Ok(n) => n,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(e),
            };
            if n == 0 {
                break;
            }
            w.write_all(&buf[..n])?;
            if let Some(h) = &mut hasher {
                h.update(&buf[..n]);
            }
            p.done_bytes.fetch_add(n as u64, Ordering::Relaxed);
        }
        w.flush()?;
        if let Some(h) = &hasher {
            w.sync_all()?;
            if hash_file(dst)? != h.finalize() {
                return Err(io::Error::other(format!(
                    "Verification failed: the copy of {} differs from the original",
                    src.display()
                )));
            }
        }
        Ok(())
    })();
    if let Err(e) = res {
        drop(w);
        let _ = fs::remove_file(&long_dst);
        return Err(e);
    }
    if let Ok(t) = md.modified() {
        let _ = w.set_modified(t);
    }
    drop(w);
    let _ = fs::set_permissions(&long_dst, md.permissions());
    copy_attributes(&md, &long_dst);
    p.done_files.fetch_add(1, Ordering::Relaxed);
    Ok(())
}

/// Windows: hidden, system and archive flags go along with a copy (they
/// aren't part of `permissions()`). Elsewhere nothing to do.
fn copy_attributes(md: &fs::Metadata, dst: &Path) {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        // READONLY | HIDDEN | SYSTEM | ARCHIVE
        let a = md.file_attributes() & 0x27;
        if a & !0x20 != 0 {
            crate::platform::windows::set_attributes(dst, a);
        }
    }
    #[cfg(not(windows))]
    let _ = (md, dst);
}

/// Copy a file or folder (target must not exist), going on after items
/// that can't be copied: those are described in `errors`. `Err` only when
/// the copy must stop: cancelled, or the disk is full.
fn copy_all(
    src: &Path,
    dst: &Path,
    p: &Progress,
    cancel: &Cancel,
    errors: &mut Vec<String>,
) -> io::Result<()> {
    if cancel.is_cancelled() {
        return Err(io::Error::new(io::ErrorKind::Interrupted, "cancelled"));
    }
    let mut check = |r: io::Result<()>, at: &Path| match r {
        Ok(()) => Ok(true),
        Err(e) if cancel.is_cancelled() || e.kind() == io::ErrorKind::StorageFull => Err(e),
        Err(e) => {
            errors.push(describe_io_error(&e, at));
            Ok(false)
        }
    };
    let md = match src.symlink_metadata() {
        Ok(m) => m,
        Err(e) => return check(Err(e), src).map(|_| ()),
    };
    if !md.is_dir() {
        p.set_current(src);
        return check(copy_file(src, dst, p, cancel), src).map(|_| ());
    }
    if !check(fs::create_dir(dst), dst)? {
        return Ok(());
    }
    let list = match fs::read_dir(src) {
        Ok(rd) => rd,
        Err(e) => return check(Err(e), src).map(|_| ()),
    };
    for e in list {
        match e {
            Ok(e) => copy_all(&e.path(), &dst.join(e.file_name()), p, cancel, errors)?,
            Err(e) => {
                errors.push(describe_io_error(&e, src));
            }
        }
    }
    copy_attributes(&md, dst);
    Ok(())
}

/// Recursive copy without conflict handling (target must not exist).
pub fn copy_tree(src: &Path, dst: &Path, p: &Progress, cancel: &Cancel) -> io::Result<()> {
    let md = src.symlink_metadata()?;
    if md.is_dir() {
        fs::create_dir(dst)?;
        for e in fs::read_dir(src)? {
            if cancel.is_cancelled() {
                return Err(io::Error::new(io::ErrorKind::Interrupted, "cancelled"));
            }
            let e = e?;
            copy_tree(&e.path(), &dst.join(e.file_name()), p, cancel)?;
        }
        Ok(())
    } else {
        p.set_current(src);
        copy_file(src, dst, p, cancel)
    }
}

/// Copy/move `src` into directory `dest_dir`, resolving conflicts.
/// Returns the final top-level path when something was created.
fn transfer(
    kind: OpKind,
    src: &Path,
    dest_dir: &Path,
    cx: &mut Ctx,
    moved: &mut Vec<(PathBuf, PathBuf)>,
) -> Option<PathBuf> {
    if cx.cancel.is_cancelled() || cx.stop {
        return None;
    }
    let name = src.file_name()?.to_string_lossy().into_owned();
    let md = match src.symlink_metadata() {
        Ok(m) => m,
        Err(e) => {
            cx.errors.push(describe_io_error(&e, src));
            return None;
        }
    };
    let is_dir = md.is_dir();
    if is_dir && crate::fs::paths::is_within(dest_dir, src) {
        cx.errors.push(format!(
            "Cannot put a folder inside itself: {}",
            src.display()
        ));
        return None;
    }
    let mut target = dest_dir.join(&name);
    let same = crate::fs::paths::same_path(&target, src);
    if same && kind == OpKind::Move {
        return None; // moving onto itself: nothing to do
    }
    if same {
        // Copy into the same folder: always keep both.
        target = unique_item(dest_dir, &name, is_dir);
    } else if target.symlink_metadata().is_ok() {
        let target_is_dir = target.is_dir();
        match cx.resolve(src, &target, is_dir && target_is_dir) {
            Choice::Skip => {
                let size = if is_dir { 0 } else { md.len() };
                cx.progress.done_bytes.fetch_add(size, Ordering::Relaxed);
                return None;
            }
            Choice::KeepBoth => target = unique_item(dest_dir, &name, is_dir),
            Choice::Replace => {
                if is_dir && target_is_dir {
                    // Merge folders: recurse with per-item conflicts.
                    let entries = match fs::read_dir(src) {
                        Ok(rd) => rd.flatten().map(|e| e.path()).collect::<Vec<_>>(),
                        Err(e) => {
                            cx.errors.push(describe_io_error(&e, src));
                            return None;
                        }
                    };
                    for child in entries {
                        transfer(kind, &child, &target, cx, moved);
                    }
                    if kind == OpKind::Move && !cx.cancel.is_cancelled() {
                        let _ = fs::remove_dir(src); // only if now empty
                    }
                    return None;
                }
                // Replacing a folder that holds the item itself would take
                // the item away with it.
                if crate::fs::paths::is_within(src, &target) {
                    cx.errors.push(format!(
                        "Can't replace {}: it contains the item being {}",
                        target.display(),
                        if kind == OpKind::Move {
                            "moved"
                        } else {
                            "copied"
                        }
                    ));
                    return None;
                }
                // Old file goes to the Recycle Bin, never deleted outright.
                // On a drive without one, the question said it's permanent.
                let r = if cx.trasher.has_bin(&target) {
                    cx.trasher.trash(std::slice::from_ref(&target))
                } else {
                    remove_tree(&target).map_err(|e| e.to_string())
                };
                if let Err(e) = r {
                    cx.errors
                        .push(format!("Could not replace {}: {e}", target.display()));
                    return None;
                }
            }
        }
    }
    cx.progress.set_current(src);
    if kind == OpKind::Move {
        match fs::rename(src, &target) {
            Ok(()) => {
                if !is_dir {
                    cx.progress
                        .done_bytes
                        .fetch_add(md.len(), Ordering::Relaxed);
                    cx.progress.done_files.fetch_add(1, Ordering::Relaxed);
                }
                moved.push((src.to_path_buf(), target.clone()));
                return Some(target);
            }
            Err(e) if is_cross_device(&e) => {}
            Err(e) => {
                cx.errors.push(describe_io_error(&e, src));
                return None;
            }
        }
    }
    // A copy, or a move to another drive: copy, then delete the original.
    let mut failed = Vec::new();
    let res = copy_all(src, &target, cx.progress, cx.cancel, &mut failed);
    let complete = res.is_ok() && failed.is_empty();
    if let Err(e) = res {
        if cx.cancel.is_cancelled() {
            // The original is untouched: remove the partial copy.
            let _ = remove_tree(&target);
            return None;
        }
        cx.stop = true;
        failed.push(describe_io_error(&e, &target));
    }
    cx.errors.append(&mut failed);
    if kind == OpKind::Move {
        if complete {
            match remove_tree(src) {
                Ok(()) => moved.push((src.to_path_buf(), target.clone())),
                Err(e) => cx.errors.push(format!(
                    "Copied, but the original could not be removed. {}",
                    describe_io_error(&e, src)
                )),
            }
        } else if is_dir {
            cx.errors.push(format!(
                "Not everything could be copied, so the original folder was kept: {}",
                src.display()
            ));
        }
    }
    target.symlink_metadata().is_ok().then_some(target)
}

/// A free name for a copy of `name` in `dir`. A folder's dots aren't an
/// extension: "v1.2" becomes "v1.2 (2)".
fn unique_item(dir: &Path, name: &str, is_dir: bool) -> PathBuf {
    if is_dir {
        dir.join(crate::fs::paths::unique_folder_name(name, |n| {
            dir.join(n).symlink_metadata().is_ok()
        }))
    } else {
        unique_path(dir, name)
    }
}

/// Copy or move `sources` into `dest`. Blocking: call from a worker.
pub fn run_transfer(
    kind: OpKind,
    sources: &[PathBuf],
    dest: &Path,
    progress: &Progress,
    cancel: &Cancel,
    ask: &Asker,
    trasher: &dyn Trasher,
) -> OpResult {
    let _turn = queue_turn(progress, cancel);
    if cancel.is_cancelled() {
        return OpResult {
            cancelled: true,
            ..Default::default()
        };
    }
    // Moving within one drive is instant: nothing to count.
    if kind == OpKind::Copy || !sources.iter().all(|s| same_volume(s, dest)) {
        scan(sources, progress, cancel);
    }
    let mut cx = Ctx {
        progress,
        cancel,
        ask,
        trasher,
        apply_all: None,
        errors: Vec::new(),
        stop: false,
    };
    let mut created = Vec::new();
    let mut moved = Vec::new();
    for s in sources {
        if let Some(t) = transfer(kind, s, dest, &mut cx, &mut moved) {
            created.push(t);
        }
    }
    let mut changed = vec![dest.to_path_buf()];
    if kind == OpKind::Move {
        for s in sources {
            if let Some(p) = s.parent()
                && !changed.iter().any(|c| c == p)
            {
                changed.push(p.to_path_buf());
            }
        }
    }
    let undo = match kind {
        OpKind::Copy if !created.is_empty() => Some(Undo::Copy(created.clone())),
        OpKind::Move if !moved.is_empty() => Some(Undo::Move(moved)),
        _ => None,
    };
    OpResult {
        undo,
        errors: cx.errors,
        changed,
        cancelled: cancel.is_cancelled(),
        created,
        ..Default::default()
    }
}

/// Copy every item beside itself ("notes (2).txt"). Undoable.
pub fn run_duplicate(
    sources: &[PathBuf],
    progress: &Progress,
    cancel: &Cancel,
    ask: &Asker,
    trasher: &dyn Trasher,
) -> OpResult {
    let mut all = OpResult::default();
    let mut made = Vec::new();
    // Search results can come from several folders.
    for dir in parents(sources) {
        let here: Vec<PathBuf> = sources
            .iter()
            .filter(|s| s.parent() == Some(&dir))
            .cloned()
            .collect();
        let r = run_transfer(OpKind::Copy, &here, &dir, progress, cancel, ask, trasher);
        made.extend(r.created.iter().cloned());
        all.errors.extend(r.errors);
        all.changed.extend(r.changed);
        all.cancelled |= r.cancelled;
        if r.cancelled {
            break;
        }
    }
    all.undo = (!made.is_empty()).then(|| Undo::Copy(made.clone()));
    all.created = made;
    all
}

/// Send to the Recycle Bin. Undoable.
pub fn run_trash(paths: &[PathBuf], trasher: &dyn Trasher) -> OpResult {
    let at = crate::util::now_secs();
    let (paths, no_bin): (Vec<PathBuf>, Vec<PathBuf>) =
        paths.iter().cloned().partition(|p| trasher.has_bin(p));
    let paths = paths.as_slice();
    let mut r = OpResult {
        no_bin,
        ..Default::default()
    };
    if paths.is_empty() {
        return r;
    }
    match trasher.trash(paths) {
        Ok(()) => {
            r.undo = Some(Undo::Trash {
                paths: paths.to_vec(),
                at,
            })
        }
        Err(e) => {
            r.errors.push(format!("Could not move to Recycle Bin: {e}"));
            // Some may have gone before the problem: keep those undoable.
            let gone: Vec<PathBuf> = paths
                .iter()
                .filter(|p| p.symlink_metadata().is_err())
                .cloned()
                .collect();
            if !gone.is_empty() {
                r.undo = Some(Undo::Trash { paths: gone, at });
            }
        }
    }
    r.changed = parents(paths);
    r
}

/// Permanent delete. Only called after the user confirms in a dialog.
pub fn permanent_delete(paths: &[PathBuf], progress: &Progress, cancel: &Cancel) -> OpResult {
    let mut r = OpResult::default();
    progress
        .total_files
        .store(paths.len() as u64, Ordering::Relaxed);
    for p in paths {
        if cancel.is_cancelled() {
            r.cancelled = true;
            break;
        }
        progress.set_current(p);
        match remove_tree(p) {
            Ok(()) => r.gone.push(p.clone()),
            Err(e) => r.errors.push(describe_io_error(&e, p)),
        }
        progress.done_files.fetch_add(1, Ordering::Relaxed);
    }
    r.changed = parents(paths);
    r
}

pub fn parents(paths: &[PathBuf]) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = Vec::new();
    for p in paths {
        if let Some(d) = p.parent()
            && !v.iter().any(|x| x == d)
        {
            v.push(d.to_path_buf());
        }
    }
    v
}

/// Validate a new name typed by the user.
pub fn validate_name(name: &str) -> Result<(), String> {
    let n = name.trim();
    if n.is_empty() {
        return Err("The name can't be empty".into());
    }
    if n == "." || n == ".." {
        return Err("That name is reserved".into());
    }
    let bad: &[char] = if cfg!(windows) {
        &['\\', '/', ':', '*', '?', '"', '<', '>', '|']
    } else {
        &['/', '\0']
    };
    if let Some(c) = n.chars().find(|c| bad.contains(c)) {
        return Err(format!("A file name can't contain '{c}'"));
    }
    #[cfg(windows)]
    {
        let stem = crate::model::stem_of(n).to_ascii_uppercase();
        const RESERVED: [&str; 22] = [
            "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7",
            "COM8", "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
        ];
        if RESERVED.contains(&stem.as_str()) {
            return Err(format!("'{n}' is a reserved device name"));
        }
        if n.ends_with('.') || n.ends_with(' ') {
            return Err("A name can't end with a dot or space".into());
        }
    }
    Ok(())
}

/// Rename (single). Undoable.
pub fn rename(from: &Path, new_name: &str) -> Result<Undo, String> {
    validate_name(new_name)?;
    let to = from.with_file_name(new_name.trim());
    if crate::fs::paths::same_path(from, &to)
        && from
            .file_name()
            .map(|n| n.to_string_lossy() == new_name.trim())
            == Some(true)
    {
        return Err(String::new()); // unchanged
    }
    // Changing only upper/lower case is fine where that's the same file.
    if !same_item(from, &to) && to.symlink_metadata().is_ok() {
        return Err(format!("\"{}\" already exists", new_name.trim()));
    }
    fs::rename(from, &to).map_err(|e| describe_io_error(&e, from))?;
    Ok(Undo::Rename(vec![(from.to_path_buf(), to)]))
}

/// Expand a batch-rename pattern for item `n` (1-based).
/// Tokens: `{n}` number, `{n:3}` zero-padded, `{name}` original stem,
/// `{ext}` original extension. Without `{ext}` the extension is kept.
pub fn apply_pattern(pattern: &str, original: &str, n: usize, is_dir: bool) -> String {
    let stem = if is_dir {
        original
    } else {
        crate::model::stem_of(original)
    };
    let ext = if is_dir {
        ""
    } else {
        crate::model::ext_of(original)
    };
    let mut out = String::new();
    let mut rest = pattern;
    let mut used_ext = false;
    while let Some(i) = rest.find('{') {
        out.push_str(&rest[..i]);
        let tail = &rest[i + 1..];
        let Some(j) = tail.find('}') else {
            out.push_str(&rest[i..]);
            rest = "";
            break;
        };
        let tok = &tail[..j];
        match tok {
            "n" => out.push_str(&n.to_string()),
            "name" => out.push_str(stem),
            "ext" => {
                out.push_str(ext);
                used_ext = true;
            }
            t if t.starts_with("n:") => {
                let w: usize = t[2..].parse().unwrap_or(1).min(12);
                out.push_str(&format!("{n:0w$}"));
            }
            other => {
                out.push('{');
                out.push_str(other);
                out.push('}');
            }
        }
        rest = &tail[j + 1..];
    }
    out.push_str(rest);
    if !used_ext && !ext.is_empty() {
        out.push('.');
        out.push_str(ext);
    }
    out
}

/// Batch rename `paths` with a pattern, numbering from `start`.
/// Two-phase (via temporary names) so swaps like a→b, b→a work.
/// Letter case applied to the name (the extension keeps its case).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CaseMode {
    #[default]
    Keep,
    Lower,
    Upper,
    Title,
}

/// A batch-rename rule: pattern, then find & replace, then case.
#[derive(Clone, Debug, PartialEq)]
pub struct RenameRule {
    pub pattern: String,
    pub start: usize,
    pub find: String,
    pub replace: String,
    pub match_case: bool,
    pub case: CaseMode,
}

impl Default for RenameRule {
    fn default() -> Self {
        Self {
            pattern: "{name}".into(),
            start: 1,
            find: String::new(),
            replace: String::new(),
            match_case: false,
            case: CaseMode::Keep,
        }
    }
}

fn replace_text(s: &str, find: &str, with: &str, match_case: bool) -> String {
    if find.is_empty() {
        return s.to_string();
    }
    if match_case {
        return s.replace(find, with);
    }
    let lower = s.to_lowercase();
    let f = find.to_lowercase();
    // Lower-casing may change byte lengths for some scripts: fall back.
    if lower.len() != s.len() || f.len() != find.len() {
        return s.replace(find, with);
    }
    let mut out = String::new();
    let mut i = 0;
    if s.char_indices().any(|(k, _)| !lower.is_char_boundary(k)) {
        return s.replace(find, with);
    }
    while let Some(pos) = lower[i..].find(&f) {
        if !s.is_char_boundary(i + pos) || !s.is_char_boundary(i + pos + f.len()) {
            return out + &s[i..];
        }
        out.push_str(&s[i..i + pos]);
        out.push_str(with);
        i += pos + f.len();
    }
    out.push_str(&s[i..]);
    out
}

fn apply_case(s: &str, c: CaseMode) -> String {
    match c {
        CaseMode::Keep => s.to_string(),
        CaseMode::Lower => s.to_lowercase(),
        CaseMode::Upper => s.to_uppercase(),
        CaseMode::Title => {
            let mut out = String::with_capacity(s.len());
            let mut start = true;
            for ch in s.chars() {
                if start {
                    out.extend(ch.to_uppercase());
                } else {
                    out.extend(ch.to_lowercase());
                }
                start = !ch.is_alphanumeric();
            }
            out
        }
    }
}

/// The new name for item number `n` under `rule`.
pub fn rule_name(rule: &RenameRule, original: &str, n: usize, is_dir: bool) -> String {
    let base = if rule.pattern.trim().is_empty() {
        original.to_string()
    } else {
        apply_pattern(&rule.pattern, original, n, is_dir)
    };
    // Find & replace and case act on the name, not the extension.
    let (stem, ext) = if is_dir {
        (base.as_str(), "")
    } else {
        match base.rfind('.') {
            Some(i) if i > 0 => (&base[..i], &base[i..]),
            _ => (base.as_str(), ""),
        }
    };
    let stem = replace_text(stem, &rule.find, &rule.replace, rule.match_case);
    format!("{}{ext}", apply_case(&stem, rule.case))
}

#[cfg(test)]
pub fn batch_rename(paths: &[PathBuf], pattern: &str, start: usize) -> (Option<Undo>, Vec<String>) {
    let rule = RenameRule {
        pattern: pattern.into(),
        start,
        ..Default::default()
    };
    batch_rename_rule(paths, &rule)
}

pub fn batch_rename_rule(paths: &[PathBuf], rule: &RenameRule) -> (Option<Undo>, Vec<String>) {
    let mut plan: Vec<(PathBuf, PathBuf)> = Vec::new();
    let mut errors = Vec::new();
    for (k, p) in paths.iter().enumerate() {
        let name = p
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let new = rule_name(rule, &name, rule.start + k, p.is_dir());
        if let Err(e) = validate_name(&new) {
            errors.push(format!("{new}: {e}"));
            continue;
        }
        let to = p.with_file_name(&new);
        if plan.iter().any(|(_, t)| t == &to) {
            errors.push(format!("Two items would be named \"{new}\""));
            continue;
        }
        let collides = to.symlink_metadata().is_ok() && !paths.iter().any(|s| s == &to);
        if collides {
            errors.push(format!("\"{new}\" already exists"));
            continue;
        }
        if to != *p {
            plan.push((p.clone(), to));
        }
    }
    let mut temps = Vec::new();
    for (from, _) in &plan {
        let tmp = from.with_file_name(format!(
            ".swift-rename-{}-{}",
            std::process::id(),
            temps.len()
        ));
        match fs::rename(from, &tmp) {
            Ok(()) => temps.push(Some(tmp)),
            Err(e) => {
                errors.push(describe_io_error(&e, from));
                temps.push(None);
            }
        }
    }
    let mut done = Vec::new();
    for ((from, to), tmp) in plan.iter().zip(temps) {
        let Some(tmp) = tmp else { continue };
        // Never over an existing file: the target can be another selected
        // item that kept its name.
        let r = if to.symlink_metadata().is_ok() {
            Err(io::Error::from(io::ErrorKind::AlreadyExists))
        } else {
            fs::rename(&tmp, to)
        };
        if let Err(e) = r {
            errors.push(describe_io_error(&e, to));
            if fs::rename(&tmp, from).is_err() {
                errors.push(format!("{} is now named {}", from.display(), tmp.display()));
            }
        } else {
            done.push((from.clone(), to.clone()));
        }
    }
    ((!done.is_empty()).then_some(Undo::Rename(done)), errors)
}

/// Create "New folder" / "New Text Document.txt" (unique). Undoable.
pub fn create_new(dir: &Path, folder: bool) -> Result<(PathBuf, Undo), String> {
    let base = if folder {
        "New folder"
    } else {
        "New Text Document.txt"
    };
    let name = unique_name(base, |n| dir.join(n).symlink_metadata().is_ok());
    let p = dir.join(&name);
    let r = if folder {
        fs::create_dir(&p)
    } else {
        fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&p)
            .map(|_| ())
    };
    r.map_err(|e| describe_io_error(&e, &p))?;
    Ok((p.clone(), Undo::New(p)))
}

// ---------------------------------------------------------------- running ops

/// Transfer speed over the last few seconds of real copying (not since
/// the start: counting files, waiting in the queue and pauses would drag
/// the average down and make the time left absurd). Smoothed so the
/// number doesn't jump around.
#[derive(Default)]
pub struct Rate {
    samples: std::collections::VecDeque<(f64, u64)>,
    smooth: Option<f64>,
}

impl Rate {
    /// Window the speed is measured over, in seconds.
    const WINDOW: f64 = 10.0;

    /// Feeds (seconds since start, bytes done). Returns bytes/s once there
    /// are 1.5 s of active copying to measure; `None` before that or while
    /// not copying (counting, queued, paused).
    pub fn sample(&mut self, t: f64, done: u64, active: bool) -> Option<f64> {
        if !active {
            self.samples.clear();
            self.smooth = None;
            return None;
        }
        if self.samples.back().is_none_or(|(lt, _)| t - lt >= 0.2) {
            self.samples.push_back((t, done));
        }
        while self.samples.len() > 2
            && self
                .samples
                .front()
                .is_some_and(|(ft, _)| t - ft > Self::WINDOW)
        {
            self.samples.pop_front();
        }
        let (&(t0, b0), &(t1, b1)) = (self.samples.front()?, self.samples.back()?);
        let span = t1 - t0;
        if span < 1.5 {
            return self.smooth;
        }
        let now = b1.saturating_sub(b0) as f64 / span;
        let s = match self.smooth {
            Some(prev) => prev * 0.8 + now * 0.2,
            None => now,
        };
        self.smooth = Some(s);
        Some(s)
    }
}

/// A running operation, shown in the progress panel.
pub struct OpHandle {
    pub id: u64,
    pub title: String,
    pub progress: Arc<Progress>,
    pub cancel: Cancel,
    pub started: Instant,
    rate: Mutex<Rate>,
}

impl OpHandle {
    pub fn new(title: String) -> Self {
        Self {
            id: crate::jobs::next_gen(),
            title,
            progress: Arc::default(),
            cancel: Cancel::new(),
            started: Instant::now(),
            rate: Mutex::default(),
        }
    }

    /// Recent bytes/s and seconds left; `None` while it can't be measured
    /// yet (just started, counting, queued or paused).
    pub fn speed_eta(&self) -> Option<(f64, Option<f64>)> {
        let p = &self.progress;
        let done = p.done_bytes.load(Ordering::Relaxed);
        let total = p.total_bytes.load(Ordering::Relaxed);
        let active = !p.queued.load(Ordering::Relaxed)
            && !p.scanning.load(Ordering::Relaxed)
            && !p.paused.load(Ordering::Relaxed);
        let t = self.started.elapsed().as_secs_f64();
        let speed = self.rate.lock().ok()?.sample(t, done, active)?;
        let eta = (speed > 1.0 && total > done).then(|| (total - done) as f64 / speed);
        Some((speed, eta))
    }

    pub fn fraction(&self) -> f32 {
        let total = self.progress.total_bytes.load(Ordering::Relaxed);
        if total == 0 {
            let tf = self.progress.total_files.load(Ordering::Relaxed);
            if tf == 0 {
                return 0.0;
            }
            return self.progress.done_files.load(Ordering::Relaxed) as f32 / tf as f32;
        }
        (self.progress.done_bytes.load(Ordering::Relaxed) as f64 / total as f64) as f32
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;

    /// Paths past 260 characters and read-only files: copy, rename, new
    /// folder and delete must all manage them (Windows is the hard one).
    #[test]
    fn long_paths_and_read_only_files() {
        let d = crate::fs::paths::test_dir("longpath");
        let mut deep = d.join("src");
        for _ in 0..6 {
            deep.push("a folder with quite a long name, sixty characters or so long");
        }
        assert!(deep.as_os_str().len() > 300);
        fs::create_dir_all(&deep).unwrap();
        fs::write(deep.join("f.txt"), "x").unwrap();
        let ro = deep.join("ro.txt");
        fs::write(&ro, "read only").unwrap();
        let mut perm = fs::metadata(&ro).unwrap().permissions();
        perm.set_readonly(true);
        fs::set_permissions(&ro, perm).unwrap();

        let none = &Cancel::new();
        copy_tree(&d.join("src"), &d.join("dst"), &Progress::default(), none).unwrap();
        let copy = d
            .join("dst")
            .join(deep.strip_prefix(d.join("src")).unwrap());
        assert_eq!(fs::read(copy.join("ro.txt")).unwrap(), b"read only");
        assert!(rename(&copy.join("f.txt"), "g.txt").is_ok());
        assert!(copy.join("g.txt").exists());
        assert!(create_new(&copy, true).is_ok());
        assert!(create_new(&copy, false).is_ok());
        // What a move to another drive does last.
        remove_tree(&copy.join("ro.txt")).unwrap();
        remove_tree(&d.join("src")).unwrap();
        assert!(!d.join("src").exists());
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn verified_copy() {
        let d = crate::fs::paths::test_dir("verify");
        let src = d.join("a.bin");
        std::fs::write(&src, vec![7u8; 300_000]).unwrap();
        VERIFY.store(true, Ordering::Relaxed);
        let r = copy_file(&src, &d.join("b.bin"), &Progress::default(), &Cancel::new());
        VERIFY.store(false, Ordering::Relaxed);
        assert!(r.is_ok());
        assert_eq!(
            hash_file(&src).unwrap(),
            hash_file(&d.join("b.bin")).unwrap()
        );
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn rename_rules() {
        let r = RenameRule {
            find: "img".into(),
            replace: "Photo".into(),
            case: CaseMode::Keep,
            ..Default::default()
        };
        assert_eq!(rule_name(&r, "IMG_001.JPG", 1, false), "Photo_001.JPG");
        let r = RenameRule {
            case: CaseMode::Title,
            ..Default::default()
        };
        assert_eq!(
            rule_name(&r, "my holiday pics.png", 1, false),
            "My Holiday Pics.png"
        );
        let r = RenameRule {
            pattern: "Trip_{n:2}".into(),
            case: CaseMode::Lower,
            ..Default::default()
        };
        assert_eq!(rule_name(&r, "A.JPG", 3, false), "trip_03.JPG");
        let r = RenameRule {
            find: "a".into(),
            replace: "b".into(),
            match_case: true,
            ..Default::default()
        };
        assert_eq!(rule_name(&r, "Aa.txt", 1, false), "Ab.txt");
    }

    /// Test trash: moves into a temp folder, never the real Recycle Bin.
    pub struct TempTrash {
        pub dir: PathBuf,
        pub log: Mutex<Vec<(PathBuf, PathBuf)>>,
    }

    impl TempTrash {
        pub fn new() -> Self {
            Self {
                dir: crate::fs::paths::test_dir("trash"),
                log: Mutex::new(Vec::new()),
            }
        }
    }

    impl Trasher for TempTrash {
        fn trash(&self, paths: &[PathBuf]) -> Result<(), String> {
            for p in paths {
                let n = self.log.lock().unwrap().len();
                let dst = self.dir.join(format!("{n}"));
                fs::rename(p, &dst).map_err(|e| e.to_string())?;
                self.log.lock().unwrap().push((p.clone(), dst));
            }
            Ok(())
        }
        fn restore(&self, originals: &[PathBuf], _since: i64) -> Result<(), String> {
            let mut log = self.log.lock().unwrap();
            for o in originals {
                let i = log
                    .iter()
                    .rposition(|(orig, _)| orig == o)
                    .ok_or("not in trash")?;
                let (orig, dst) = log.remove(i);
                fs::rename(dst, orig).map_err(|e| e.to_string())?;
            }
            Ok(())
        }
    }

    fn never_ask() -> Box<Asker> {
        Box::new(|_| panic!("unexpected conflict"))
    }

    fn answer(c: Choice, all: bool) -> Box<Asker> {
        Box::new(move |q: ConflictAsk| {
            q.reply.send((c, all)).unwrap();
            true
        })
    }

    #[test]
    fn journal_caps_and_redo() {
        let mut j = Journal::default();
        for i in 0..60 {
            j.push(Undo::New(PathBuf::from(format!("/x{i}"))));
        }
        assert_eq!(j.len(), (JOURNAL_LIMIT, 0));
        let u = j.take_undo().unwrap();
        assert_eq!(u, Undo::New(PathBuf::from("/x59")));
        j.push_redo(u.clone());
        assert_eq!(j.len(), (49, 1));
        assert_eq!(j.take_redo(), Some(u));
        // A new action clears redo.
        j.push_redo(Undo::New(PathBuf::from("/r")));
        j.push(Undo::New(PathBuf::from("/y")));
        assert_eq!(j.len().1, 0);
    }

    #[test]
    fn copy_with_conflicts_and_undo() {
        let d = crate::fs::paths::test_dir("copy");
        let (src, dst) = (d.join("src"), d.join("dst"));
        fs::create_dir_all(src.join("sub")).unwrap();
        fs::create_dir_all(&dst).unwrap();
        fs::write(src.join("a.txt"), "new a").unwrap();
        fs::write(src.join("sub/b.txt"), vec![7u8; 100_000]).unwrap();
        fs::write(dst.join("a.txt"), "old a").unwrap();
        let t = TempTrash::new();
        let p = Progress::default();
        // Keep both.
        let r = run_transfer(
            OpKind::Copy,
            &[src.join("a.txt"), src.join("sub")],
            &dst,
            &p,
            &Cancel::new(),
            &*answer(Choice::KeepBoth, true),
            &t,
        );
        assert!(r.errors.is_empty(), "{:?}", r.errors);
        assert_eq!(fs::read_to_string(dst.join("a (2).txt")).unwrap(), "new a");
        assert_eq!(fs::read(dst.join("sub/b.txt")).unwrap().len(), 100_000);
        assert_eq!(
            p.done_bytes.load(Ordering::Relaxed),
            p.total_bytes.load(Ordering::Relaxed)
        );
        // Undo the copy: created items go to the (test) trash.
        let redo = invert(r.undo.as_ref().unwrap(), &t).unwrap();
        assert!(!dst.join("a (2).txt").exists() && !dst.join("sub").exists());
        assert!(dst.join("a.txt").exists(), "pre-existing file untouched");
        // Redo restores them.
        invert(&redo, &t).unwrap();
        assert!(dst.join("a (2).txt").exists());
        // Replace sends the old file to the trash first.
        let r = run_transfer(
            OpKind::Copy,
            &[src.join("a.txt")],
            &dst,
            &Progress::default(),
            &Cancel::new(),
            &*answer(Choice::Replace, false),
            &t,
        );
        assert!(r.errors.is_empty());
        assert_eq!(fs::read_to_string(dst.join("a.txt")).unwrap(), "new a");
        assert!(
            t.log
                .lock()
                .unwrap()
                .iter()
                .any(|(o, _)| *o == dst.join("a.txt"))
        );
        // Skip leaves things alone.
        fs::write(src.join("a.txt"), "newer").unwrap();
        run_transfer(
            OpKind::Copy,
            &[src.join("a.txt")],
            &dst,
            &Progress::default(),
            &Cancel::new(),
            &*answer(Choice::Skip, false),
            &t,
        );
        assert_eq!(fs::read_to_string(dst.join("a.txt")).unwrap(), "new a");
        fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn copy_into_same_folder_and_into_itself() {
        let d = crate::fs::paths::test_dir("same");
        fs::write(d.join("x.txt"), "x").unwrap();
        fs::create_dir(d.join("f")).unwrap();
        let t = TempTrash::new();
        let r = run_transfer(
            OpKind::Copy,
            &[d.join("x.txt")],
            &d,
            &Progress::default(),
            &Cancel::new(),
            &*never_ask(),
            &t,
        );
        assert_eq!(r.created, vec![d.join("x (2).txt")]);
        let r = run_transfer(
            OpKind::Copy,
            &[d.join("f")],
            &d.join("f"),
            &Progress::default(),
            &Cancel::new(),
            &*never_ask(),
            &t,
        );
        assert_eq!(r.errors.len(), 1, "folder into itself is refused");
        fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn move_merge_and_undo() {
        let d = crate::fs::paths::test_dir("move");
        let (a, b) = (d.join("a"), d.join("b"));
        fs::create_dir_all(a.join("docs")).unwrap();
        fs::create_dir_all(b.join("docs")).unwrap();
        fs::write(a.join("docs/1.txt"), "1").unwrap();
        fs::write(a.join("top.txt"), "t").unwrap();
        let t = TempTrash::new();
        let r = run_transfer(
            OpKind::Move,
            &[a.join("docs"), a.join("top.txt")],
            &b,
            &Progress::default(),
            &Cancel::new(),
            &*answer(Choice::Replace, true),
            &t,
        );
        assert!(r.errors.is_empty(), "{:?}", r.errors);
        assert!(b.join("docs/1.txt").exists() && b.join("top.txt").exists());
        assert!(!a.join("docs").exists(), "emptied source folder removed");
        invert(r.undo.as_ref().unwrap(), &t).unwrap();
        assert!(a.join("docs/1.txt").exists() && a.join("top.txt").exists());
        assert!(!b.join("top.txt").exists());
        fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn cancel_removes_partial_copy() {
        let d = crate::fs::paths::test_dir("cancel");
        fs::write(d.join("big.bin"), vec![1u8; 9 * 1024 * 1024]).unwrap();
        fs::create_dir(d.join("out")).unwrap();
        let c = Cancel::new();
        c.cancel();
        let r = run_transfer(
            OpKind::Copy,
            &[d.join("big.bin")],
            &d.join("out"),
            &Progress::default(),
            &c,
            &*never_ask(),
            &TempTrash::new(),
        );
        assert!(r.cancelled);
        assert!(!d.join("out/big.bin").exists());
        fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn trash_and_restore_via_undo() {
        let d = crate::fs::paths::test_dir("trashundo");
        fs::write(d.join("gone.txt"), "x").unwrap();
        let t = TempTrash::new();
        let r = run_trash(&[d.join("gone.txt")], &t);
        assert!(!d.join("gone.txt").exists());
        let redo = invert(r.undo.as_ref().unwrap(), &t).unwrap();
        assert!(d.join("gone.txt").exists());
        assert_eq!(redo, Undo::Restore(vec![d.join("gone.txt")]));
        fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn rename_new_and_undo() {
        let d = crate::fs::paths::test_dir("rename");
        let t = TempTrash::new();
        let (p, u) = create_new(&d, true).unwrap();
        assert_eq!(p, d.join("New folder"));
        let (p2, _) = create_new(&d, true).unwrap();
        assert_eq!(p2, d.join("New folder (2)"));
        let (f, _) = create_new(&d, false).unwrap();
        assert_eq!(f, d.join("New Text Document.txt"));
        let r = rename(&p, "Renamed 😀").unwrap();
        assert!(d.join("Renamed 😀").is_dir());
        assert!(rename(&p2, "Renamed 😀").is_err(), "existing name refused");
        assert!(rename(&p2, "").is_err());
        invert(&r, &t).unwrap();
        assert!(p.is_dir());
        invert(&u, &t).unwrap(); // undo "new folder" -> trash
        assert!(!p.exists());
        fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn batch_rename_patterns() {
        assert_eq!(
            apply_pattern("Photo_{n}", "IMG_001.JPG", 1, false),
            "Photo_1.JPG"
        );
        assert_eq!(
            apply_pattern("Photo_{n:3}", "a.png", 7, false),
            "Photo_007.png"
        );
        assert_eq!(
            apply_pattern("{name}-v{n}", "report.pdf", 2, false),
            "report-v2.pdf"
        );
        assert_eq!(
            apply_pattern("{name}.{ext}.bak", "x.txt", 1, false),
            "x.txt.bak"
        );
        assert_eq!(apply_pattern("Folder {n}", "dir.d", 3, true), "Folder 3");
        assert_eq!(apply_pattern("odd {x} {", "a.b", 1, false), "odd {x} {.b");

        let d = crate::fs::paths::test_dir("batch");
        for n in ["b.jpg", "a.jpg", "Photo_1.jpg"] {
            fs::write(d.join(n), n).unwrap();
        }
        // Photo_1.jpg is part of the selection, so renaming onto it is fine.
        let sel = vec![d.join("Photo_1.jpg"), d.join("a.jpg"), d.join("b.jpg")];
        let (u, errs) = batch_rename(&sel, "Photo_{n}", 1);
        assert!(errs.is_empty(), "{errs:?}");
        assert_eq!(fs::read_to_string(d.join("Photo_2.jpg")).unwrap(), "a.jpg");
        assert_eq!(fs::read_to_string(d.join("Photo_3.jpg")).unwrap(), "b.jpg");
        invert(&u.unwrap(), &TempTrash::new()).unwrap();
        assert_eq!(fs::read_to_string(d.join("a.jpg")).unwrap(), "a.jpg");
        fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn names_are_validated() {
        assert!(validate_name("ok name.txt").is_ok());
        assert!(validate_name("a/b").is_err());
        assert!(validate_name("  ").is_err());
        #[cfg(windows)]
        assert!(validate_name("CON.txt").is_err());
    }

    #[test]
    fn rate_ignores_waiting_and_uses_recent_speed() {
        let mut r = Rate::default();
        // Queued for a minute: nothing measured.
        assert_eq!(r.sample(60.0, 0, false), None);
        // Then 10 MB/s.
        let mut last = None;
        for i in 0..=30 {
            let t = 60.0 + i as f64 * 0.25;
            last = r.sample(t, (i as u64) * 2_500_000, true);
        }
        let v = last.unwrap();
        assert!((v - 10_000_000.0).abs() < 100_000.0, "{v}");
        // Pausing resets it.
        assert_eq!(r.sample(70.0, 75_000_000, false), None);
    }

    fn no_ask(_: ConflictAsk) -> bool {
        panic!("no conflict expected")
    }

    /// a.txt -> b.txt while b.txt is selected too but keeps its name.
    #[test]
    fn batch_rename_never_overwrites() {
        let d = crate::fs::paths::test_dir("batch-overwrite");
        for n in ["a.txt", "b.txt"] {
            fs::write(d.join(n), n).unwrap();
        }
        let rule = RenameRule {
            find: "a".into(),
            replace: "b".into(),
            match_case: true,
            ..Default::default()
        };
        for order in [["a.txt", "b.txt"], ["b.txt", "a.txt"]] {
            let paths: Vec<PathBuf> = order.iter().map(|n| d.join(n)).collect();
            let (_, errors) = batch_rename_rule(&paths, &rule);
            assert!(!errors.is_empty(), "{order:?}");
            assert_eq!(fs::read_to_string(d.join("a.txt")).unwrap(), "a.txt");
            assert_eq!(fs::read_to_string(d.join("b.txt")).unwrap(), "b.txt");
        }
        let _ = fs::remove_dir_all(&d);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn case_only_rename_never_overwrites() {
        let d = crate::fs::paths::test_dir("case-overwrite");
        fs::write(d.join("a.txt"), "small").unwrap();
        fs::write(d.join("A.txt"), "BIG").unwrap();
        assert!(rename(&d.join("a.txt"), "A.txt").is_err());
        assert_eq!(fs::read_to_string(d.join("A.txt")).unwrap(), "BIG");
        let _ = fs::remove_dir_all(&d);
    }

    /// Replacing a folder that holds the very file being moved up.
    #[test]
    fn replace_never_removes_the_source() {
        let d = crate::fs::paths::test_dir("replace-self");
        fs::create_dir(d.join("foo")).unwrap();
        fs::write(d.join("foo/foo"), "data").unwrap();
        let tr = TempTrash::new();
        let replace = |q: ConflictAsk| {
            let _ = q.reply.send((Choice::Replace, false));
            true
        };
        let r = run_transfer(
            OpKind::Move,
            &[d.join("foo/foo")],
            &d,
            &Progress::default(),
            &Cancel::new(),
            &replace,
            &tr,
        );
        assert!(!r.errors.is_empty());
        assert_eq!(fs::read_to_string(d.join("foo/foo")).unwrap(), "data");
        let _ = fs::remove_dir_all(&d);
    }

    /// One unreadable file must not stop the rest of the folder.
    #[cfg(unix)]
    #[test]
    fn copy_goes_on_after_a_bad_file() {
        let d = crate::fs::paths::test_dir("bad-file");
        fs::create_dir_all(d.join("src/sub")).unwrap();
        fs::create_dir(d.join("dst")).unwrap();
        for n in ["a", "sub/b", "z"] {
            fs::write(d.join("src").join(n), n).unwrap();
        }
        // A socket can't be opened as a file, even by root.
        let _s = std::os::unix::net::UnixListener::bind(d.join("src/sub/bad")).unwrap();
        let r = run_transfer(
            OpKind::Copy,
            &[d.join("src")],
            &d.join("dst"),
            &Progress::default(),
            &Cancel::new(),
            &no_ask,
            &TempTrash::new(),
        );
        assert_eq!(r.errors.len(), 1, "{:?}", r.errors);
        assert!(r.errors[0].contains("bad"), "{:?}", r.errors);
        for n in ["a", "sub/b", "z"] {
            assert!(d.join("dst/src").join(n).is_file(), "{n}");
        }
        assert!(r.undo.is_some());
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn folder_copies_keep_dots_in_the_name() {
        let d = crate::fs::paths::test_dir("dot-folder");
        fs::create_dir(d.join("v1.2")).unwrap();
        let r = run_transfer(
            OpKind::Copy,
            &[d.join("v1.2")],
            &d,
            &Progress::default(),
            &Cancel::new(),
            &no_ask,
            &TempTrash::new(),
        );
        assert_eq!(r.created, vec![d.join("v1.2 (2)")]);
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn undo_checks_everything_before_moving_anything() {
        let d = crate::fs::paths::test_dir("undo-check");
        for n in ["a2", "b2", "a"] {
            fs::write(d.join(n), n).unwrap();
        }
        let u = Undo::Rename(vec![
            (d.join("a"), d.join("a2")),
            (d.join("b"), d.join("b2")),
        ]);
        assert!(invert(&u, &TempTrash::new()).is_err());
        assert!(d.join("b2").exists() && !d.join("b").exists());
        let _ = fs::remove_dir_all(&d);
    }
}
