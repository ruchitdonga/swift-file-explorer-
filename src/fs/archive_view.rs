//! Browse inside archives like folders: .zip (zip crate), .7z
//! (sevenz-rust), .tar and .tar.gz, and .rar (unrar, optional `rar`
//! feature). ZIP files can also be changed (`zip_edit`). Listing reads
//! only the archive's directory; files are extracted on demand, to a
//! temporary folder to open them or to a chosen folder to keep them.

use crate::fs::ops::{OpResult, Progress, Undo};
use crate::jobs::Cancel;
use crate::model::{Entry, flags};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Zip,
    SevenZ,
    Rar,
    /// Also gzipped.
    Tar,
}

/// Archive type of `path` by extension, if Swift can browse it.
pub fn kind_of(path: &Path) -> Option<Kind> {
    let ext = path.extension()?.to_string_lossy().to_ascii_lowercase();
    match ext.as_str() {
        "zip" => Some(Kind::Zip),
        "7z" => Some(Kind::SevenZ),
        "rar" if cfg!(feature = "rar") => Some(Kind::Rar),
        "tar" => Some(Kind::Tar),
        "gz" | "tgz" if super::tar::is_gz(&path.file_name()?.to_string_lossy()) => Some(Kind::Tar),
        _ => None,
    }
}

/// One item inside an archive.
#[derive(Clone, Debug)]
pub struct Item {
    /// Path inside the archive, '/'-separated, no leading or trailing '/'.
    pub path: String,
    pub size: u64,
    pub mtime: i64,
    pub dir: bool,
}

fn norm(p: &str) -> String {
    p.replace('\\', "/").trim_matches('/').to_string()
}

/// A TAR has no list of its files, so finding them means reading all of
/// it: the last one read is remembered while its folders are opened.
fn read_tar(file: &Path, cancel: &Cancel) -> Result<Vec<Item>, String> {
    type Last = (PathBuf, u64, std::time::SystemTime, Vec<Item>);
    static LAST: std::sync::Mutex<Option<Last>> = std::sync::Mutex::new(None);
    let last = || LAST.lock().unwrap_or_else(|e| e.into_inner());
    let md = std::fs::metadata(crate::fs::paths::long_path(file)).map_err(|e| e.to_string())?;
    let at = md.modified().map_err(|e| e.to_string())?;
    if let Some((f, len, t, items)) = &*last()
        && f == file
        && *len == md.len()
        && *t == at
    {
        return Ok(items.clone());
    }
    let mut out = Vec::new();
    super::tar::walk(file, cancel, &mut |h, _| {
        if !h.other {
            out.push(Item {
                path: h.path.clone(),
                size: h.size,
                mtime: h.mtime,
                dir: h.dir,
            });
        }
        Ok(())
    })?;
    *last() = Some((file.to_path_buf(), md.len(), at, out.clone()));
    Ok(out)
}

/// Every item in the archive (worker only).
pub fn read_items(file: &Path) -> Result<Vec<Item>, String> {
    read_items_until(file, &Cancel::new())
}

/// The same, given up when `cancel` says so.
pub fn read_items_until(file: &Path, cancel: &Cancel) -> Result<Vec<Item>, String> {
    let lp = crate::fs::paths::long_path(file);
    match kind_of(file).ok_or("Not an archive Swift can open")? {
        Kind::Zip => {
            let f = std::fs::File::open(&lp).map_err(|e| e.to_string())?;
            let mut z = zip::ZipArchive::new(f).map_err(|e| e.to_string())?;
            let mut out = Vec::with_capacity(z.len());
            for i in 0..z.len() {
                let Ok(e) = z.by_index_raw(i) else { continue };
                let Some(name) = e.enclosed_name() else {
                    continue;
                };
                let path = norm(&name.to_string_lossy());
                if path.is_empty() {
                    continue;
                }
                let mtime = e
                    .last_modified()
                    .and_then(super::archive::zip_time_to_unix)
                    .unwrap_or(i64::MIN);
                out.push(Item {
                    path,
                    size: e.size(),
                    mtime,
                    dir: e.is_dir(),
                });
            }
            Ok(out)
        }
        Kind::SevenZ => {
            let r = sevenz_rust::SevenZReader::open(&lp, sevenz_rust::Password::empty())
                .map_err(|e| e.to_string())?;
            Ok(r.archive()
                .files
                .iter()
                .filter_map(|e| {
                    let path = norm(e.name());
                    (!path.is_empty()).then(|| Item {
                        path,
                        size: e.size(),
                        mtime: filetime_to_unix(e.last_modified_date().to_raw()),
                        dir: e.is_directory(),
                    })
                })
                .collect())
        }
        Kind::Rar => read_rar(&lp),
        Kind::Tar => read_tar(file, cancel),
    }
}

#[cfg(feature = "rar")]
fn read_rar(lp: &Path) -> Result<Vec<Item>, String> {
    let list = unrar::Archive::new(lp)
        .open_for_listing()
        .map_err(|e| e.to_string())?;
    let mut out = Vec::new();
    for h in list {
        let h = h.map_err(|e| e.to_string())?;
        let path = norm(&h.filename.to_string_lossy());
        if path.is_empty() {
            continue;
        }
        out.push(Item {
            path,
            size: h.unpacked_size,
            mtime: dos_to_unix(h.file_time),
            dir: h.is_directory(),
        });
    }
    Ok(out)
}

#[cfg(not(feature = "rar"))]
fn read_rar(_lp: &Path) -> Result<Vec<Item>, String> {
    Err("This build of Swift can't read RAR files".into())
}

/// 100 ns ticks since 1601 -> unix seconds.
fn filetime_to_unix(t: u64) -> i64 {
    if t == 0 {
        return i64::MIN;
    }
    (t / 10_000_000) as i64 - 11_644_473_600
}

/// MS-DOS date/time (local) -> unix seconds.
#[cfg_attr(not(feature = "rar"), allow(dead_code))]
fn dos_to_unix(t: u32) -> i64 {
    let date = (t >> 16) as u16;
    let time = t as u16;
    let year = 1980 + (date >> 9) as i64;
    let month = ((date >> 5) & 0xF).max(1) as u32;
    let day = (date & 0x1F).max(1) as u32;
    let secs = crate::util::days_from_civil(year, month, day) * 86400
        + ((time >> 11) as i64) * 3600
        + (((time >> 5) & 0x3F) as i64) * 60
        + ((time & 0x1F) as i64) * 2;
    secs - crate::util::local_offset_secs(secs)
}

/// The direct children of folder `inner` ("" = the root), folders
/// synthesized from deeper paths. Sorted by name.
pub fn children(items: &[Item], inner: &str) -> Vec<Entry> {
    let inner = norm(inner);
    let prefix = if inner.is_empty() {
        String::new()
    } else {
        format!("{inner}/")
    };
    let mut out: BTreeMap<String, Entry> = BTreeMap::new();
    for it in items {
        let Some(rest) = it.path.strip_prefix(&prefix) else {
            continue;
        };
        if rest.is_empty() {
            continue;
        }
        match rest.split_once('/') {
            Some((first, _)) => {
                out.entry(first.to_string()).or_insert_with(|| Entry {
                    name: first.into(),
                    size: 0,
                    mtime: it.mtime,
                    dir: 0,
                    flags: flags::DIR,
                });
            }
            None => {
                let e = out.entry(rest.to_string()).or_insert_with(|| Entry {
                    name: rest.into(),
                    size: 0,
                    mtime: i64::MIN,
                    dir: 0,
                    flags: 0,
                });
                e.size = it.size;
                e.mtime = it.mtime;
                e.flags = if it.dir { flags::DIR } else { 0 };
            }
        }
    }
    out.into_values().collect()
}

/// Which archive paths a selection of `names` in folder `inner` covers
/// (a folder covers everything under it). Returns (path, path relative to
/// `inner`) pairs for files and folders.
fn covered<'a>(items: &'a [Item], inner: &str, names: &[String]) -> Vec<(&'a Item, String)> {
    let inner = norm(inner);
    let base = if inner.is_empty() {
        String::new()
    } else {
        format!("{inner}/")
    };
    items
        .iter()
        .filter_map(|it| {
            let rest = it.path.strip_prefix(&base)?;
            let top = rest.split('/').next()?;
            names
                .iter()
                .any(|n| n == top)
                .then(|| (it, rest.to_string()))
        })
        .collect()
}

/// Safe destination for an archive path under `dest` (refuses `..`).
fn safe_join(dest: &Path, rel: &str) -> Option<PathBuf> {
    let mut p = dest.to_path_buf();
    for part in rel.split('/') {
        if part.is_empty() || part == "." || part == ".." || part.contains(':') {
            return None;
        }
        p.push(part);
    }
    Some(p)
}

/// Extract the selected `names` of folder `inner` into `dest`, keeping
/// their structure. Existing files get a unique name. Undo trashes what
/// was created.
pub fn extract(
    file: &Path,
    inner: &str,
    names: &[String],
    dest: &Path,
    p: &Progress,
    cancel: &Cancel,
) -> OpResult {
    let mut res = OpResult::default();
    let items = match read_items(file) {
        Ok(i) => i,
        Err(e) => {
            res.errors.push(e);
            return res;
        }
    };
    let todo = covered(&items, inner, names);
    let total: u64 = todo.iter().map(|(it, _)| it.size).sum();
    p.total_bytes.store(total, Ordering::Relaxed);
    p.total_files.store(todo.len() as u64, Ordering::Relaxed);
    // Top-level names may clash with existing files: rename those.
    let mut tops: BTreeMap<String, String> = BTreeMap::new();
    for n in names {
        let target = crate::fs::paths::unique_path(dest, n);
        let unique = target
            .file_name()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_else(|| n.clone());
        tops.insert(n.clone(), unique);
    }
    let map_rel = |rel: &str| -> String {
        let (top, rest) = rel.split_once('/').unwrap_or((rel, ""));
        let top = tops.get(top).cloned().unwrap_or_else(|| top.to_string());
        if rest.is_empty() {
            top
        } else {
            format!("{top}/{rest}")
        }
    };
    let wanted: BTreeMap<&str, PathBuf> = todo
        .iter()
        .filter_map(|(it, rel)| Some((it.path.as_str(), safe_join(dest, &map_rel(rel))?)))
        .collect();
    let write = |path: &str, is_dir: bool, r: &mut dyn std::io::Read| -> Result<(), String> {
        let Some(target) = wanted.get(path) else {
            return Ok(());
        };
        let long = crate::fs::paths::long_path(target);
        let failed = |e: std::io::Error| crate::fs::paths::describe_io_error(&e, target);
        if is_dir {
            std::fs::create_dir_all(&long).map_err(failed)?;
        } else {
            if let Some(parent) = long.parent() {
                std::fs::create_dir_all(parent).map_err(failed)?;
            }
            let mut f = std::fs::File::create(&long).map_err(failed)?;
            if let Err(e) = super::archive::copy_with_progress(r, &mut f, p, cancel) {
                // Never leave half a file that looks like a whole one.
                drop(f);
                let _ = std::fs::remove_file(&long);
                return Err(failed(e));
            }
        }
        p.done_files.fetch_add(1, Ordering::Relaxed);
        Ok(())
    };
    let r: Result<(), String> = (|| match kind_of(file).ok_or("Not an archive")? {
        Kind::Zip => {
            let f = std::fs::File::open(crate::fs::paths::long_path(file))
                .map_err(|e| e.to_string())?;
            let mut z = zip::ZipArchive::new(f).map_err(|e| e.to_string())?;
            for i in 0..z.len() {
                if cancel.is_cancelled() {
                    return Ok(());
                }
                let mut e = z.by_index(i).map_err(|e| e.to_string())?;
                let Some(name) = e.enclosed_name() else {
                    continue;
                };
                let path = norm(&name.to_string_lossy());
                let is_dir = e.is_dir();
                write(&path, is_dir, &mut e)?;
            }
            Ok(())
        }
        Kind::SevenZ => {
            let mut rd = sevenz_rust::SevenZReader::open(
                crate::fs::paths::long_path(file),
                sevenz_rust::Password::empty(),
            )
            .map_err(|e| e.to_string())?;
            let mut err = None;
            // An `Err` stops everything; `Ok(false)` would only stop the
            // current block of files.
            let stop = || sevenz_rust::Error::other("stopped");
            let done = rd.for_each_entries(|e, r| {
                if cancel.is_cancelled() {
                    return Err(stop());
                }
                let path = norm(e.name());
                if !wanted.contains_key(path.as_str()) {
                    // Files share one compressed stream: read past this
                    // one, or the next would start in the wrong place.
                    std::io::copy(r, &mut std::io::sink())?;
                } else if let Err(x) = write(&path, e.is_directory(), r) {
                    err = Some(x);
                    return Err(stop());
                }
                Ok(true)
            });
            match (err, done) {
                (Some(x), _) => Err(x),
                (None, Err(e)) => Err(e.to_string()),
                (None, Ok(())) => Ok(()),
            }
        }
        Kind::Rar => extract_rar(file, &wanted, cancel, p),
        Kind::Tar => {
            let base = norm(inner);
            let mut links = 0;
            let r = super::tar::walk(file, cancel, &mut |h, r| {
                if h.other {
                    let rest = h.path.strip_prefix(&base).unwrap_or("");
                    let top = rest.trim_start_matches('/').split('/').next();
                    links += usize::from(names.iter().any(|n| Some(n.as_str()) == top));
                    return Ok(());
                }
                write(&h.path, h.dir, r)
            });
            if r.is_ok() && links > 0 {
                return Err(format!(
                    "Extracted, but without {links} link{} the archive holds",
                    if links == 1 { "" } else { "s" }
                ));
            }
            r
        }
    })();
    res.cancelled = cancel.is_cancelled();
    if res.cancelled {
        // All of these names were free before: drop what was written.
        for u in tops.values() {
            let _ = crate::fs::ops::remove_tree(&dest.join(u));
        }
    } else if let Err(e) = r {
        res.errors.push(e);
    }
    let created: Vec<PathBuf> = names
        .iter()
        .filter_map(|n| tops.get(n).map(|u| dest.join(u)))
        .filter(|p| p.exists())
        .collect();
    res.changed = vec![dest.to_path_buf()];
    if !created.is_empty() {
        res.undo = Some(Undo::Copy(created.clone()));
    }
    res.created = created;
    res
}

#[cfg(feature = "rar")]
fn extract_rar(
    file: &Path,
    wanted: &BTreeMap<&str, PathBuf>,
    cancel: &Cancel,
    p: &Progress,
) -> Result<(), String> {
    let mut a = unrar::Archive::new(&crate::fs::paths::long_path(file))
        .open_for_processing()
        .map_err(|e| e.to_string())?;
    while let Some(h) = a.read_header().map_err(|e| e.to_string())? {
        if cancel.is_cancelled() {
            return Ok(());
        }
        let path = norm(&h.entry().filename.to_string_lossy());
        let is_dir = h.entry().is_directory();
        let size = h.entry().unpacked_size;
        a = match wanted.get(path.as_str()) {
            Some(t) if is_dir => {
                std::fs::create_dir_all(crate::fs::paths::long_path(t))
                    .map_err(|e| e.to_string())?;
                h.skip().map_err(|e| e.to_string())?
            }
            Some(t) => {
                if let Some(parent) = t.parent() {
                    std::fs::create_dir_all(crate::fs::paths::long_path(parent))
                        .map_err(|e| e.to_string())?;
                }
                let next = h.extract_to(t).map_err(|e| e.to_string())?;
                p.done_bytes.fetch_add(size, Ordering::Relaxed);
                p.done_files.fetch_add(1, Ordering::Relaxed);
                next
            }
            None => h.skip().map_err(|e| e.to_string())?,
        };
    }
    Ok(())
}

#[cfg(not(feature = "rar"))]
fn extract_rar(
    _file: &Path,
    _wanted: &BTreeMap<&str, PathBuf>,
    _cancel: &Cancel,
    _p: &Progress,
) -> Result<(), String> {
    Err("This build of Swift can't read RAR files".into())
}

/// Extract the named items to a fresh temporary folder, for the clipboard.
/// `created` holds them; there is nothing to undo.
pub fn extract_for_copy(
    file: &Path,
    inner: &str,
    names: &[String],
    p: &Progress,
    cancel: &Cancel,
) -> OpResult {
    let dir = temp_root().join(crate::convert::scratch("copy"));
    if let Err(e) = std::fs::create_dir_all(&dir) {
        return OpResult {
            errors: vec![e.to_string()],
            ..Default::default()
        };
    }
    let mut res = extract(file, inner, names, &dir, p, cancel);
    res.undo = None;
    res.changed = Vec::new();
    res.created = std::fs::read_dir(&dir)
        .map(|rd| rd.flatten().map(|e| e.path()).collect())
        .unwrap_or_default();
    res
}

/// Where files taken out of archives wait while they are open or copied.
fn temp_root() -> PathBuf {
    std::env::temp_dir().join("swift-archive")
}

/// Remove what earlier sessions left there (worker only). Kept for three
/// days: a program may still have a file open, or it's on the clipboard.
pub fn clean_temp() {
    let Ok(rd) = std::fs::read_dir(temp_root()) else {
        return;
    };
    for e in rd.flatten() {
        let old = e
            .metadata()
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| t.elapsed().ok())
            .is_some_and(|a| a.as_secs() > 3 * 24 * 3600);
        if old && e.file_type().is_ok_and(|t| t.is_dir()) {
            let _ = std::fs::remove_dir_all(e.path());
        }
    }
}

/// Extract one file to a private temporary folder so it can be opened.
pub fn extract_for_open(file: &Path, inner: &str, name: &str) -> Result<PathBuf, String> {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    file.hash(&mut h);
    inner.hash(&mut h);
    let dir = temp_root().join(format!("{:016x}", h.finish()));
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let target = dir.join(name);
    let _ = std::fs::remove_file(&target);
    let p = Progress::default();
    let res = extract(file, inner, &[name.to_string()], &dir, &p, &Cancel::new());
    if let Some(e) = res.errors.into_iter().next() {
        return Err(e);
    }
    if target.exists() {
        Ok(target)
    } else {
        Err("Could not extract the file".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn items(paths: &[&str]) -> Vec<Item> {
        paths
            .iter()
            .map(|p| Item {
                path: norm(p),
                size: 10,
                mtime: 0,
                dir: p.ends_with('/'),
            })
            .collect()
    }

    #[test]
    fn children_synthesize_folders() {
        let it = items(&["a/b/c.txt", "a/d.txt", "e.txt", "f/"]);
        let root: Vec<_> = children(&it, "")
            .iter()
            .map(|e| (e.name.to_string(), e.is_dir()))
            .collect();
        assert_eq!(
            root,
            [
                ("a".into(), true),
                ("e.txt".into(), false),
                ("f".into(), true)
            ]
        );
        let a: Vec<_> = children(&it, "a")
            .iter()
            .map(|e| e.name.to_string())
            .collect();
        assert_eq!(a, ["b", "d.txt"]);
    }

    #[test]
    fn zip_browse_and_extract() {
        let d = crate::fs::paths::test_dir("zipview");
        let src = d.join("src");
        std::fs::create_dir_all(src.join("inner")).unwrap();
        std::fs::write(src.join("inner/x.txt"), "hello").unwrap();
        std::fs::write(src.join("top.txt"), "top").unwrap();
        let p = Progress::default();
        let z = super::super::archive::compress(std::slice::from_ref(&src), &p, &Cancel::new());
        assert!(z.errors.is_empty(), "{:?}", z.errors);
        let zip = z.created[0].clone();
        let it = read_items(&zip).unwrap();
        let root = children(&it, "src");
        assert!(root.iter().any(|e| &*e.name == "inner" && e.is_dir()));
        let out = d.join("out");
        std::fs::create_dir_all(&out).unwrap();
        let r = extract(&zip, "src", &["inner".into()], &out, &p, &Cancel::new());
        assert!(r.errors.is_empty(), "{:?}", r.errors);
        assert_eq!(
            std::fs::read_to_string(out.join("inner/x.txt")).unwrap(),
            "hello"
        );
        let opened = extract_for_open(&zip, "src", "top.txt").unwrap();
        assert_eq!(std::fs::read_to_string(opened).unwrap(), "top");
        assert!(safe_join(&out, "../evil").is_none());
        let _ = std::fs::remove_dir_all(&d);
    }

    /// 7-Zip packs many files as one stream ("solid"): taking only the
    /// last one must still give its own contents.
    #[test]
    fn solid_7z_extracts_one_file() {
        let d = crate::fs::paths::test_dir("solid7z");
        let z = d.join("s.7z");
        let mut w = sevenz_rust::SevenZWriter::create(&z).unwrap();
        let names = ["one.txt", "two.txt", "three.txt"];
        let mut entries = Vec::new();
        let mut readers = Vec::new();
        for n in names {
            let f = d.join(n);
            std::fs::write(&f, n.repeat(5000)).unwrap();
            entries.push(sevenz_rust::SevenZArchiveEntry::from_path(&f, n.into()));
            readers.push(sevenz_rust::SourceReader::new(
                std::fs::File::open(&f).unwrap(),
            ));
        }
        w.push_archive_entries(entries, sevenz_rust::SeqReader::new(readers))
            .unwrap();
        w.finish().unwrap();
        let out = d.join("out");
        std::fs::create_dir(&out).unwrap();
        let p = Progress::default();
        let r = extract(&z, "", &["three.txt".into()], &out, &p, &Cancel::new());
        assert!(r.errors.is_empty(), "{:?}", r.errors);
        assert_eq!(
            std::fs::read_to_string(out.join("three.txt")).unwrap(),
            "three.txt".repeat(5000)
        );
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn dos_time_decodes() {
        // 2020-06-15 12:30:10 local
        let t: u32 = ((40 << 9 | 6 << 5 | 15) << 16) | (12 << 11 | 30 << 5 | 5);
        let secs = dos_to_unix(t);
        assert!(secs > 1_592_000_000 && secs < 1_592_400_000);
    }
}
