//! Changing a ZIP in place: add, rename and delete items inside it.
//!
//! The archive is written anew beside the old one (files that stay are
//! copied as they are, still compressed), and only a complete new file
//! takes the old one's place. Deleting sends the earlier version of the
//! archive to the Recycle Bin, so nothing inside is ever lost for good.

use crate::fs::archive::{Source, add_sources, collect};
use crate::fs::archive_view::{Item, children, read_items};
use crate::fs::ops::{OpResult, Progress, Trasher, Undo};
use crate::fs::paths::{describe_io_error, long_path, same_path};
use crate::jobs::Cancel;
use std::fs::File;
use std::io::{self, BufReader, BufWriter};
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::time::SystemTime;

/// One finished change, kept for undo. Names are full paths inside.
#[derive(Clone, Debug, PartialEq)]
pub enum Step {
    Renamed {
        from: String,
        to: String,
    },
    Added(Vec<String>),
    /// The version before is in the Recycle Bin since `at`; `now` marks the
    /// contents the archive has without these.
    Removed {
        names: Vec<String>,
        at: i64,
        now: u64,
    },
}

type Zip = zip::ZipArchive<BufReader<File>>;

const STOPPED: &str = "stopped";

fn join(inner: &str, name: &str) -> String {
    if inner.is_empty() {
        name.to_string()
    } else {
        format!("{inner}/{name}")
    }
}

fn split(path: &str) -> (&str, &str) {
    path.rsplit_once('/').unwrap_or(("", path))
}

/// Is `path` this item or inside it?
fn covers(item: &str, path: &str) -> bool {
    path.strip_prefix(item)
        .is_some_and(|r| r.is_empty() || r.starts_with('/'))
}

fn open(file: &Path) -> Result<Zip, String> {
    let f = File::open(long_path(file)).map_err(|e| describe_io_error(&e, file))?;
    let z = zip::ZipArchive::new(BufReader::new(f)).map_err(|e| e.to_string())?;
    if z.offset() != 0 {
        return Err("This ZIP has a program in front of it, so it can't be changed here".into());
    }
    Ok(z)
}

/// An entry's path the way the list shows it ("" when it isn't shown).
fn path_at(z: &mut Zip, i: usize) -> Result<(String, bool, bool), String> {
    let e = z.by_index_raw(i).map_err(|e| e.to_string())?;
    let p = e
        .enclosed_name()
        .map(|n| n.to_string_lossy().replace('\\', "/"))
        .unwrap_or_default();
    Ok((p.trim_matches('/').to_string(), e.is_dir(), e.encrypted()))
}

/// A number for what is in the archive: names, sizes and checksums.
fn contents(file: &Path) -> Result<u64, String> {
    use std::hash::{Hash, Hasher};
    let mut z = open(file)?;
    let mut all = Vec::with_capacity(z.len());
    for i in 0..z.len() {
        let e = z.by_index_raw(i).map_err(|e| e.to_string())?;
        all.push((e.name_raw().to_vec(), e.size(), e.crc32()));
    }
    all.sort();
    let mut h = std::collections::hash_map::DefaultHasher::new();
    all.hash(&mut h);
    Ok(h.finish())
}

/// What becomes of an entry that is there now.
enum Fate {
    Keep,
    Drop,
    Name(String),
}

/// Write the new version beside `file`; the caller puts it in place.
fn rewrite(
    file: &Path,
    fate: impl Fn(&str) -> Fate,
    folders: &[String],
    empty_files: &[String],
    sources: Vec<Source>,
    p: &Progress,
    cancel: &Cancel,
) -> Result<Part, String> {
    let stamp = stamp(file)?;
    let mut z = open(file)?;
    let part = Part {
        path: file.with_file_name(format!(".{}.tmp", crate::convert::scratch("zip"))),
        stamp,
        done: false,
    };
    p.total_bytes.fetch_add(stamp.0, Ordering::Relaxed);
    let out =
        File::create_new(long_path(&part.path)).map_err(|e| describe_io_error(&e, &part.path))?;
    let mut w = zip::ZipWriter::new(BufWriter::with_capacity(256 * 1024, out));
    let said = |e: zip::result::ZipError| match e {
        zip::result::ZipError::Io(e) => describe_io_error(&e, file),
        e => e.to_string(),
    };
    w.set_raw_comment(z.comment().into()).map_err(said)?;
    for i in 0..z.len() {
        if cancel.is_cancelled() {
            return Err(STOPPED.into());
        }
        let (path, dir, _) = path_at(&mut z, i)?;
        let e = z.by_index_raw(i).map_err(said)?;
        let n = e.compressed_size();
        match if path.is_empty() {
            Fate::Keep
        } else {
            fate(&path)
        } {
            Fate::Keep => w.raw_copy_file(e).map_err(said)?,
            Fate::Drop => {}
            Fate::Name(to) => w
                .raw_copy_file_rename(e, if dir { format!("{to}/") } else { to })
                .map_err(said)?,
        }
        p.done_bytes.fetch_add(n, Ordering::Relaxed);
    }
    let opts = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated)
        .last_modified_time(
            crate::fs::archive::unix_to_zip_time(crate::util::now_secs()).unwrap_or_default(),
        );
    for f in folders {
        w.add_directory(format!("{f}/"), opts).map_err(said)?;
    }
    for f in empty_files {
        w.start_file(f.as_str(), opts).map_err(said)?;
    }
    add_sources(&mut w, sources, p, cancel).map_err(|e| {
        if e.kind() == io::ErrorKind::Interrupted {
            STOPPED.into()
        } else {
            e.to_string()
        }
    })?;
    let f = w
        .finish()
        .map_err(said)?
        .into_inner()
        .map_err(|e| describe_io_error(e.error(), file))?;
    f.sync_all().map_err(|e| describe_io_error(&e, file))?;
    if let Ok(md) = std::fs::metadata(long_path(file)) {
        let _ = std::fs::set_permissions(long_path(&part.path), md.permissions());
    }
    Ok(part)
}

/// The new version while it isn't in place; removed when that fails.
struct Part {
    path: PathBuf,
    stamp: (u64, Option<SystemTime>),
    done: bool,
}

impl Drop for Part {
    fn drop(&mut self) {
        if !self.done {
            let _ = std::fs::remove_file(long_path(&self.path));
        }
    }
}

fn stamp(file: &Path) -> Result<(u64, Option<SystemTime>), String> {
    let md = std::fs::metadata(long_path(file)).map_err(|e| describe_io_error(&e, file))?;
    Ok((md.len(), md.modified().ok()))
}

impl Part {
    fn unchanged(&self, file: &Path) -> Result<(), String> {
        if stamp(file)? != self.stamp {
            return Err("Another program changed the ZIP meanwhile, so it was left alone".into());
        }
        Ok(())
    }

    fn replace(mut self, file: &Path) -> Result<(), String> {
        self.unchanged(file)?;
        std::fs::rename(long_path(&self.path), long_path(file))
            .map_err(|e| describe_io_error(&e, file))?;
        self.done = true;
        Ok(())
    }

    /// Like `replace`, with the old version in the Recycle Bin.
    fn replace_to_bin(mut self, file: &Path, trasher: &dyn Trasher) -> Result<(), String> {
        self.unchanged(file)?;
        if !trasher.has_bin(file) {
            return Err(
                "This drive has no Recycle Bin, so deleting inside the ZIP could not be undone. \
                 Copy the ZIP to another drive first."
                    .into(),
            );
        }
        trasher.trash(&[file.to_path_buf()])?;
        if let Err(e) = std::fs::rename(long_path(&self.path), long_path(file)) {
            // The new version stays, whatever happens to the old one.
            self.done = true;
            let at = crate::util::now_secs();
            if trasher.restore(&[file.to_path_buf()], at - 60).is_ok() {
                self.done = false;
            }
            return Err(describe_io_error(&e, file));
        }
        self.done = true;
        Ok(())
    }
}

/// One change at a time, or the second would start from the old version.
fn lock() -> std::sync::MutexGuard<'static, ()> {
    static ONE: std::sync::Mutex<()> = std::sync::Mutex::new(());
    ONE.lock().unwrap_or_else(|e| e.into_inner())
}

/// A link to an archive: change the archive, not the link.
fn real(file: &Path) -> PathBuf {
    match file.symlink_metadata() {
        Ok(md) if md.file_type().is_symlink() => {
            std::fs::canonicalize(file).unwrap_or_else(|_| file.to_path_buf())
        }
        _ => file.to_path_buf(),
    }
}

fn finish(file: &Path, inner: &str, r: Result<(Step, Vec<String>), String>) -> OpResult {
    let mut res = OpResult::default();
    match r {
        Ok((step, select)) => {
            res.created = select.iter().map(|n| file.join(inner).join(n)).collect();
            res.changed = vec![file.to_path_buf()];
            res.changed.extend(file.parent().map(Path::to_path_buf));
            res.undo = Some(Undo::Zip {
                file: file.to_path_buf(),
                step,
            });
        }
        Err(e) if e == STOPPED => res.cancelled = true,
        Err(e) => res.errors.push(e),
    }
    res
}

/// Add files and folders from the disk to folder `inner`. A taken name
/// gets a number; nothing in the archive is overwritten.
pub fn add(file: &Path, inner: &str, paths: &[PathBuf], p: &Progress, cancel: &Cancel) -> OpResult {
    let _one = lock();
    finish(file, inner, add_now(&real(file), inner, paths, p, cancel))
}

fn add_now(
    file: &Path,
    inner: &str,
    paths: &[PathBuf],
    p: &Progress,
    cancel: &Cancel,
) -> Result<(Step, Vec<String>), String> {
    if paths
        .iter()
        .any(|x| same_path(x, file) || crate::fs::paths::is_within(file, x))
    {
        return Err("A ZIP can't be put inside itself".into());
    }
    let mut z = open(file)?;
    for i in 0..z.len() {
        if path_at(&mut z, i)?.2 {
            return Err(
                "This ZIP has a password. Files added here would not be protected, so nothing was added."
                    .into(),
            );
        }
    }
    drop(z);
    let items = read_items(file)?;
    let mut taken = names_in(&items, inner);
    let mut tops = Vec::new();
    let mut sources = Vec::new();
    for path in paths {
        let name = path
            .file_name()
            .ok_or("A whole drive can't be added to a ZIP")?
            .to_string_lossy()
            .into_owned();
        let free = |n: &str| taken.contains(&n.to_lowercase());
        let to = if path.is_dir() {
            crate::fs::paths::unique_folder_name(&name, free)
        } else {
            crate::fs::paths::unique_name(&name, free)
        };
        taken.insert(to.to_lowercase());
        let found = collect(std::slice::from_ref(path), p, cancel).map_err(|e| match e.kind() {
            io::ErrorKind::Interrupted => STOPPED.to_string(),
            _ => describe_io_error(&e, path),
        })?;
        if found.is_empty() {
            return Err(format!("{name} is a link, which can't be put in a ZIP"));
        }
        for (src, rel, dir) in found {
            let rest = rel.strip_prefix(name.as_str()).unwrap_or(&rel);
            sources.push((src, join(inner, &format!("{to}{rest}")), dir));
        }
        tops.push(to);
    }
    rewrite(file, |_| Fate::Keep, &[], &[], sources, p, cancel)?.replace(file)?;
    let full = tops.iter().map(|t| join(inner, t)).collect();
    Ok((Step::Added(full), tops))
}

fn names_in(items: &[Item], inner: &str) -> std::collections::HashSet<String> {
    children(items, inner)
        .iter()
        .map(|e| e.name.to_lowercase())
        .collect()
}

/// A new empty folder or text file in `inner`.
pub fn create(file: &Path, inner: &str, folder: bool, p: &Progress, cancel: &Cancel) -> OpResult {
    let _one = lock();
    let go = |file: &Path| {
        let taken = names_in(&read_items(file)?, inner);
        let base = if folder {
            "New folder"
        } else {
            "New Text Document.txt"
        };
        let name = crate::fs::paths::unique_name(base, |n| taken.contains(&n.to_lowercase()));
        let full = vec![join(inner, &name)];
        let (dirs, files) = if folder {
            (&full[..], &[][..])
        } else {
            (&[][..], &full[..])
        };
        rewrite(file, |_| Fate::Keep, dirs, files, Vec::new(), p, cancel)?.replace(file)?;
        Ok((Step::Added(full), vec![name]))
    };
    finish(file, inner, go(&real(file)))
}

/// Give `name` in folder `inner` another name.
pub fn rename(
    file: &Path,
    inner: &str,
    name: &str,
    to: &str,
    p: &Progress,
    cancel: &Cancel,
) -> OpResult {
    let _one = lock();
    let r = crate::fs::ops::validate_name(to)
        .and_then(|()| rename_now(&real(file), &join(inner, name), &join(inner, to), p, cancel));
    finish(file, inner, r)
}

fn rename_now(
    file: &Path,
    from: &str,
    to: &str,
    p: &Progress,
    cancel: &Cancel,
) -> Result<(Step, Vec<String>), String> {
    let items = read_items(file)?;
    if !items.iter().any(|i| covers(from, &i.path)) {
        return Err(format!("{} is no longer in the ZIP", split(from).1));
    }
    if from.to_lowercase() != to.to_lowercase()
        && names_in(&items, split(to).0).contains(&split(to).1.to_lowercase())
    {
        return Err(format!("There is already a “{}” here", split(to).1));
    }
    let fate = |path: &str| match path.strip_prefix(from) {
        Some(rest) if covers(from, path) => Fate::Name(format!("{to}{rest}")),
        _ => Fate::Keep,
    };
    rewrite(file, fate, &[], &[], Vec::new(), p, cancel)?.replace(file)?;
    let step = Step::Renamed {
        from: from.into(),
        to: to.into(),
    };
    Ok((step, vec![split(to).1.to_string()]))
}

/// Take `names` out of folder `inner`.
pub fn remove(
    file: &Path,
    inner: &str,
    names: &[String],
    p: &Progress,
    cancel: &Cancel,
    trasher: &dyn Trasher,
) -> OpResult {
    let _one = lock();
    let full: Vec<String> = names.iter().map(|n| join(inner, n)).collect();
    let r = remove_now(&real(file), &full, p, cancel, trasher).map(|s| (s, Vec::new()));
    finish(file, inner, r)
}

fn remove_now(
    file: &Path,
    names: &[String],
    p: &Progress,
    cancel: &Cancel,
    trasher: &dyn Trasher,
) -> Result<Step, String> {
    let gone = |path: &str| names.iter().any(|n| covers(n, path));
    let items = read_items(file)?;
    if !items.iter().any(|i| gone(&i.path)) {
        return Err("These items are no longer in the ZIP".into());
    }
    // A folder whose last item goes stays, empty, as on a disk.
    let mut parents: Vec<String> = names
        .iter()
        .map(|n| split(n).0.to_string())
        .filter(|d| !d.is_empty() && !items.iter().any(|i| covers(d, &i.path) && !gone(&i.path)))
        .collect();
    parents.sort();
    parents.dedup();
    let fate = |path: &str| if gone(path) { Fate::Drop } else { Fate::Keep };
    let part = rewrite(file, fate, &parents, &[], Vec::new(), p, cancel)?;
    let now = contents(&part.path)?;
    let at = crate::util::now_secs();
    part.replace_to_bin(file, trasher)?;
    Ok(Step::Removed {
        names: names.to_vec(),
        at,
        now,
    })
}

/// Undo `step`; returns the one that undoes the undoing.
pub fn invert(file: &Path, step: &Step, trasher: &dyn Trasher) -> Result<Step, String> {
    let _one = lock();
    let file = &real(file);
    let (p, c) = (Progress::default(), Cancel::new());
    match step {
        Step::Renamed { from, to } => rename_now(file, to, from, &p, &c).map(|(s, _)| s),
        Step::Added(names) => remove_now(file, names, &p, &c, trasher),
        Step::Removed { names, at, now } => {
            if contents(file)? != *now {
                return Err(
                    "The ZIP was changed since. Its earlier version is in the Recycle Bin.".into(),
                );
            }
            // Out of the way until the earlier version, which has all of
            // this one's files too, is back.
            let aside = file.with_file_name(format!(".{}.tmp", crate::convert::scratch("zip")));
            let fail = |e: io::Error| describe_io_error(&e, file);
            std::fs::rename(long_path(file), long_path(&aside)).map_err(fail)?;
            let back = trasher.restore(std::slice::from_ref(file), *at);
            if back.is_err() || !file.exists() {
                std::fs::rename(long_path(&aside), long_path(file)).map_err(fail)?;
                back?;
                return Err("The earlier version is no longer in the Recycle Bin".into());
            }
            let _ = std::fs::remove_file(long_path(&aside));
            Ok(Step::Added(names.clone()))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fs::paths::test_dir;
    use std::io::Read;

    /// A bin that is a folder.
    struct Bin(PathBuf);
    impl Trasher for Bin {
        fn trash(&self, paths: &[PathBuf]) -> Result<(), String> {
            for p in paths {
                let n = std::fs::read_dir(&self.0).unwrap().count();
                let to = self.0.join(format!("{n:03}"));
                std::fs::rename(p, to).map_err(|e| e.to_string())?;
            }
            Ok(())
        }
        fn restore(&self, originals: &[PathBuf], _: i64) -> Result<(), String> {
            let mut all: Vec<_> = std::fs::read_dir(&self.0)
                .unwrap()
                .map(|e| e.unwrap().path())
                .collect();
            all.sort();
            let last = all.pop().ok_or("empty")?;
            assert!(!originals[0].exists(), "nothing is overwritten");
            std::fs::rename(last, &originals[0]).map_err(|e| e.to_string())
        }
    }

    fn list(z: &Path) -> Vec<String> {
        let mut v: Vec<String> = read_items(z)
            .unwrap()
            .into_iter()
            .map(|i| i.path + if i.dir { "/" } else { "" })
            .collect();
        v.sort();
        v
    }

    fn text(z: &Path, name: &str) -> String {
        let mut z = open(z).unwrap();
        let mut s = String::new();
        z.by_name(name).unwrap().read_to_string(&mut s).unwrap();
        s
    }

    #[test]
    fn add_rename_remove_and_undo() {
        let d = test_dir("zipedit");
        let bin = Bin(d.join("bin"));
        let src = d.join("in");
        std::fs::create_dir_all(&bin.0).unwrap();
        std::fs::create_dir_all(src.join("sub")).unwrap();
        std::fs::write(src.join("a.txt"), "first").unwrap();
        std::fs::write(src.join("sub/b.txt"), "b".repeat(5000)).unwrap();
        let (p, c) = (Progress::default(), Cancel::new());
        let z = d.join("t.zip");
        crate::fs::archive::compress_into(&[src.join("a.txt"), src.join("sub")], &z, &p, &c)
            .unwrap();
        let before = contents(&z).unwrap();
        let ok = |r: OpResult| {
            assert!(r.errors.is_empty(), "{:?}", r.errors);
            match r.undo.unwrap() {
                Undo::Zip { step, .. } => step,
                u => panic!("{u:?}"),
            }
        };

        // Adding never overwrites.
        std::fs::write(src.join("a.txt"), "second").unwrap();
        let add1 = ok(add(&z, "", &[src.join("a.txt"), src.join("sub")], &p, &c));
        assert_eq!(
            list(&z),
            [
                "a (2).txt",
                "a.txt",
                "sub (2)/",
                "sub (2)/b.txt",
                "sub/",
                "sub/b.txt"
            ]
        );
        assert_eq!(text(&z, "a.txt"), "first");
        assert_eq!(text(&z, "a (2).txt"), "second");
        let redo = invert(&z, &add1, &bin).unwrap();
        assert_eq!(contents(&z).unwrap(), before);
        let again = invert(&z, &redo, &bin).unwrap();
        assert_eq!(list(&z).len(), 6);
        invert(&z, &again, &bin).unwrap();

        // A folder with what is in it.
        let r = ok(rename(&z, "", "sub", "Other", &p, &c));
        assert_eq!(list(&z), ["Other/", "Other/b.txt", "a.txt"]);
        assert_eq!(text(&z, "Other/b.txt").len(), 5000);
        assert!(!rename(&z, "", "Other", "A.TXT", &p, &c).errors.is_empty());
        assert!(!rename(&z, "", "Other", "x/y", &p, &c).errors.is_empty());
        invert(&z, &r, &bin).unwrap();
        assert_eq!(contents(&z).unwrap(), before);

        // The folder stays when its last file goes; undo after an edit that
        // was itself undone still works.
        let gone = ok(remove(&z, "sub", &["b.txt".into()], &p, &c, &bin));
        assert_eq!(list(&z), ["a.txt", "sub/"]);
        let r = ok(rename(&z, "", "a.txt", "c.txt", &p, &c));
        assert!(invert(&z, &gone, &bin).is_err(), "changed since");
        invert(&z, &r, &bin).unwrap();
        invert(&z, &gone, &bin).unwrap();
        assert_eq!(contents(&z).unwrap(), before);
        assert_eq!(text(&z, "sub/b.txt").len(), 5000);

        let n = ok(create(&z, "sub", true, &p, &c));
        assert_eq!(n, Step::Added(vec!["sub/New folder".into()]));
        assert!(
            !add(&z, "", std::slice::from_ref(&z), &p, &c)
                .errors
                .is_empty()
        );
        assert!(
            !add(&z, "", std::slice::from_ref(&d), &p, &c)
                .errors
                .is_empty()
        );

        // Stopped: the archive is as it was, nothing is left behind.
        let now = std::fs::read(&z).unwrap();
        c.cancel();
        assert!(add(&z, "", &[src.join("a.txt")], &p, &c).cancelled);
        assert_eq!(std::fs::read(&z).unwrap(), now);
        let left = std::fs::read_dir(&d).unwrap().count();
        assert_eq!(left, 3, "bin, in, t.zip");
        std::fs::remove_dir_all(&d).unwrap();
    }
}
