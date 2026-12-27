//! Zip extract / compress on worker threads, with progress and cancel.
//! Entries that would land outside the target folder ("zip slip") are
//! refused.

use crate::fs::ops::{OpResult, Progress, Undo};
use crate::fs::paths::{describe_io_error, unique_path};
use crate::jobs::Cancel;
use std::fs;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;

fn cancelled() -> io::Error {
    io::Error::new(io::ErrorKind::Interrupted, "cancelled")
}

pub(super) fn copy_with_progress(
    r: &mut dyn Read,
    w: &mut dyn Write,
    p: &Progress,
    cancel: &Cancel,
) -> io::Result<()> {
    let mut buf = vec![0u8; 256 * 1024];
    loop {
        if cancel.is_cancelled() {
            return Err(cancelled());
        }
        while p.paused.load(Ordering::Relaxed) && !cancel.is_cancelled() {
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        let n = r.read(&mut buf)?;
        if n == 0 {
            return Ok(());
        }
        w.write_all(&buf[..n])?;
        p.done_bytes.fetch_add(n as u64, Ordering::Relaxed);
    }
}

/// Extract `zip` into a new folder next to it named after the archive
/// ("photos.zip" -> "photos/", or "photos (2)/" if taken).
pub fn extract(zip: &Path, progress: &Progress, cancel: &Cancel) -> OpResult {
    let mut res = OpResult::default();
    let Some(parent) = zip.parent() else {
        return res;
    };
    let stem = zip
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "Extracted".into());
    // An archive holding one top folder extracts as that folder (no
    // "photos/photos" nesting).
    let root = single_root(zip);
    let dest = parent.join(crate::fs::paths::unique_folder_name(
        root.as_deref().unwrap_or(&stem),
        |n| parent.join(n).symlink_metadata().is_ok(),
    ));
    res.changed = vec![parent.to_path_buf()];
    match extract_into(zip, &dest, root.is_some(), progress, cancel) {
        Ok(()) => {
            res.undo = Some(Undo::Copy(vec![dest.clone()]));
            res.created = vec![dest];
        }
        Err(e) => {
            let _ = fs::remove_dir_all(&dest);
            if e.kind() == io::ErrorKind::Interrupted {
                res.cancelled = true;
            } else {
                res.errors.push(format!(
                    "Could not extract {}: {}",
                    crate::fs::paths::display(zip),
                    e
                ));
            }
        }
    }
    res
}

/// The one top-level folder all entries live in, if there is one.
fn single_root(zip: &Path) -> Option<String> {
    let f = fs::File::open(crate::fs::paths::long_path(zip)).ok()?;
    let mut ar = zip::ZipArchive::new(io::BufReader::new(f)).ok()?;
    let mut root: Option<String> = None;
    for i in 0..ar.len() {
        let e = ar.by_index_raw(i).ok()?;
        let path = e.enclosed_name()?;
        let mut comps = path.components();
        let first = comps.next()?.as_os_str().to_string_lossy().into_owned();
        // A file at the top level means there is no single root folder.
        if comps.next().is_none() && !e.is_dir() {
            return None;
        }
        match &root {
            Some(r) if *r != first => return None,
            Some(_) => {}
            None => root = Some(first),
        }
    }
    root
}

pub fn extract_into(
    zip: &Path,
    dest: &Path,
    strip_root: bool,
    p: &Progress,
    cancel: &Cancel,
) -> io::Result<()> {
    let f = fs::File::open(crate::fs::paths::long_path(zip))?;
    let mut ar = zip::ZipArchive::new(io::BufReader::new(f)).map_err(io::Error::other)?;
    let mut total = 0u64;
    for i in 0..ar.len() {
        if let Ok(e) = ar.by_index_raw(i) {
            total += e.size();
        }
    }
    p.total_bytes.store(total, Ordering::Relaxed);
    p.total_files.store(ar.len() as u64, Ordering::Relaxed);
    fs::create_dir_all(dest)?;
    for i in 0..ar.len() {
        if cancel.is_cancelled() {
            return Err(cancelled());
        }
        let mut e = ar.by_index(i).map_err(io::Error::other)?;
        let Some(rel) = e.enclosed_name() else {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("unsafe path in archive: {}", e.name().unwrap_or_default()),
            ));
        };
        let rel = if strip_root {
            rel.components().skip(1).collect::<PathBuf>()
        } else {
            rel
        };
        let out = dest.join(rel);
        if let Ok(mut c) = p.current.lock() {
            *c = e.name().map(|n| n.into_owned()).unwrap_or_default();
        }
        if e.is_dir() {
            fs::create_dir_all(crate::fs::paths::long_path(&out))?;
        } else {
            if let Some(d) = out.parent() {
                fs::create_dir_all(crate::fs::paths::long_path(d))?;
            }
            let mut w = fs::File::create(crate::fs::paths::long_path(&out))?;
            copy_with_progress(&mut e, &mut w, p, cancel)?;
            if let Some(t) = e.last_modified().and_then(zip_time_to_system) {
                let _ = w.set_modified(t);
            }
        }
        p.done_files.fetch_add(1, Ordering::Relaxed);
    }
    Ok(())
}

/// Zip local time -> unix seconds.
pub(super) fn zip_time_to_unix(t: zip::DateTime) -> Option<i64> {
    zip_time_to_system(t)
        .and_then(|s| s.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_secs() as i64)
}

fn zip_time_to_system(t: zip::DateTime) -> Option<std::time::SystemTime> {
    let days = crate::util::days_from_civil(t.year() as i64, t.month() as u32, t.day() as u32);
    let secs = days * 86400 + t.hour() as i64 * 3600 + t.minute() as i64 * 60 + t.second() as i64;
    // Zip times are local time.
    let secs = secs - crate::util::local_offset_secs(secs);
    (secs >= 0).then(|| std::time::UNIX_EPOCH + std::time::Duration::from_secs(secs as u64))
}

fn system_to_zip_time(md: &fs::Metadata) -> Option<zip::DateTime> {
    unix_to_zip_time(crate::fs::list::mtime_of(md))
}

pub(super) fn unix_to_zip_time(secs: i64) -> Option<zip::DateTime> {
    let t = crate::util::to_local(secs);
    zip::DateTime::from_date_and_time(
        u16::try_from(t.year).ok()?,
        t.month as u8,
        t.day as u8,
        t.hour as u8,
        t.minute as u8,
        t.second as u8,
    )
    .ok()
}

/// Compress `paths` into `<first name>.zip` (or "Archive.zip" for several)
/// in their parent folder.
/// Archive format to create.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    Zip,
    SevenZ,
}

pub fn compress(paths: &[PathBuf], progress: &Progress, cancel: &Cancel) -> OpResult {
    compress_as(paths, Format::Zip, progress, cancel)
}

pub fn compress_as(
    paths: &[PathBuf],
    format: Format,
    progress: &Progress,
    cancel: &Cancel,
) -> OpResult {
    let ext = match format {
        Format::Zip => "zip",
        Format::SevenZ => "7z",
    };
    let mut res = OpResult::default();
    let Some(parent) = paths.first().and_then(|p| p.parent()) else {
        return res;
    };
    let name = if paths.len() == 1 {
        let n = paths[0]
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let base = if paths[0].is_dir() {
            n
        } else {
            crate::model::stem_of(&n).to_string()
        };
        format!("{base}.{ext}")
    } else {
        format!("Archive.{ext}")
    };
    let dest = unique_path(parent, &name);
    res.changed = vec![parent.to_path_buf()];
    let r = match format {
        Format::Zip => compress_into(paths, &dest, progress, cancel),
        Format::SevenZ => compress_7z_into(paths, &dest, progress, cancel),
    };
    match r {
        Ok(()) => {
            res.undo = Some(Undo::Copy(vec![dest.clone()]));
            res.created = vec![dest];
        }
        Err(e) => {
            let _ = fs::remove_file(&dest);
            if e.kind() == io::ErrorKind::Interrupted {
                res.cancelled = true;
            } else {
                res.errors.push(describe_io_error(&e, &dest));
            }
        }
    }
    res
}

/// On disk, name in the archive, is it a folder.
pub(super) type Source = (PathBuf, String, bool);

/// Files and folders under `paths` with archive-relative names ("a/b.txt",
/// folders end in "/"); adds file sizes to the progress total.
pub(super) fn collect(paths: &[PathBuf], p: &Progress, cancel: &Cancel) -> io::Result<Vec<Source>> {
    let mut files: Vec<Source> = Vec::new();
    for top in paths {
        let Some(base) = top.parent() else { continue };
        let mut stack = vec![top.clone()];
        while let Some(cur) = stack.pop() {
            if cancel.is_cancelled() {
                return Err(cancelled());
            }
            let md = cur.symlink_metadata()?;
            let rel = cur
                .strip_prefix(base)
                .unwrap_or(&cur)
                .components()
                .map(|c| c.as_os_str().to_string_lossy())
                .collect::<Vec<_>>()
                .join("/");
            if md.is_dir() {
                files.push((cur.clone(), format!("{rel}/"), true));
                for e in fs::read_dir(&cur)?.flatten() {
                    stack.push(e.path());
                }
            } else if md.is_file() {
                p.total_bytes.fetch_add(md.len(), Ordering::Relaxed);
                p.total_files.fetch_add(1, Ordering::Relaxed);
                files.push((cur, rel, false));
            }
        }
    }
    Ok(files)
}

pub fn compress_into(
    paths: &[PathBuf],
    dest: &Path,
    p: &Progress,
    cancel: &Cancel,
) -> io::Result<()> {
    let files = collect(paths, p, cancel)?;
    let out = fs::File::create(crate::fs::paths::long_path(dest))?;
    let mut zw = zip::ZipWriter::new(io::BufWriter::new(out));
    add_sources(&mut zw, files, p, cancel)?;
    zw.finish().map_err(io::Error::other)?.flush()?;
    Ok(())
}

/// Compress `files` into an open archive.
pub(super) fn add_sources<W: Write + io::Seek>(
    zw: &mut zip::ZipWriter<W>,
    files: Vec<Source>,
    p: &Progress,
    cancel: &Cancel,
) -> io::Result<()> {
    let opts = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated)
        .large_file(true);
    for (path, rel, is_dir) in files {
        if cancel.is_cancelled() {
            return Err(cancelled());
        }
        let opts = match path
            .symlink_metadata()
            .ok()
            .and_then(|m| system_to_zip_time(&m))
        {
            Some(t) => opts.last_modified_time(t),
            None => opts,
        };
        if is_dir {
            zw.add_directory(rel, opts).map_err(io::Error::other)?;
            continue;
        }
        if let Ok(mut c) = p.current.lock() {
            *c = rel.clone();
        }
        zw.start_file(rel, opts).map_err(io::Error::other)?;
        let mut r = fs::File::open(crate::fs::paths::long_path(&path))?;
        copy_with_progress(&mut r, zw, p, cancel)?;
        p.done_files.fetch_add(1, Ordering::Relaxed);
    }
    Ok(())
}

/// Counts bytes into the progress and stops on cancel (for writers that
/// pull from a reader, like the 7z encoder).
struct ProgressReader<'a, R> {
    inner: R,
    p: &'a Progress,
    cancel: &'a Cancel,
}

impl<R: Read> Read for ProgressReader<'_, R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.cancel.is_cancelled() {
            return Err(cancelled());
        }
        while self.p.paused.load(Ordering::Relaxed) && !self.cancel.is_cancelled() {
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        let n = self.inner.read(buf)?;
        self.p.done_bytes.fetch_add(n as u64, Ordering::Relaxed);
        Ok(n)
    }
}

/// Create a .7z (LZMA2) that 7-Zip, WinRAR and Windows 11 can open.
pub fn compress_7z_into(
    paths: &[PathBuf],
    dest: &Path,
    p: &Progress,
    cancel: &Cancel,
) -> io::Result<()> {
    let files = collect(paths, p, cancel)?;
    let mut w = sevenz_rust::SevenZWriter::create(crate::fs::paths::long_path(dest))
        .map_err(io::Error::other)?;
    for (path, rel, is_dir) in files {
        if cancel.is_cancelled() {
            return Err(cancelled());
        }
        let name = rel.trim_end_matches('/').to_string();
        let entry = sevenz_rust::SevenZArchiveEntry::from_path(&path, name);
        if is_dir {
            w.push_archive_entry::<fs::File>(entry, None)
                .map_err(io::Error::other)?;
            continue;
        }
        if let Ok(mut c) = p.current.lock() {
            *c = rel.clone();
        }
        let f = fs::File::open(crate::fs::paths::long_path(&path))?;
        let r = ProgressReader {
            inner: io::BufReader::new(f),
            p,
            cancel,
        };
        w.push_archive_entry(entry, Some(r)).map_err(|e| {
            if cancel.is_cancelled() {
                cancelled()
            } else {
                io::Error::other(e)
            }
        })?;
        p.done_files.fetch_add(1, Ordering::Relaxed);
    }
    w.finish()?;
    Ok(())
}

pub fn is_zip(name: &str) -> bool {
    crate::model::ext_of(name).eq_ignore_ascii_case("zip")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn seven_z_roundtrip() {
        let base = std::env::temp_dir().join(format!("swift-7z-{}", std::process::id()));
        let src = base.join("src");
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(src.join("sub")).unwrap();
        fs::write(src.join("a.txt"), "hello 7z").unwrap();
        let big: Vec<u8> = (0..300_000u32).map(|i| (i % 251) as u8).collect();
        fs::write(src.join("sub").join("b.bin"), &big).unwrap();
        let p = Progress::default();
        let res = compress_as(
            std::slice::from_ref(&src),
            Format::SevenZ,
            &p,
            &Cancel::new(),
        );
        assert!(res.errors.is_empty(), "{:?}", res.errors);
        let archive = base.join("src.7z");
        assert!(archive.is_file());
        assert_eq!(p.done_bytes.load(Ordering::Relaxed), 8 + 300_000);
        let out = base.join("out");
        sevenz_rust::decompress_file(&archive, &out).unwrap();
        assert_eq!(
            fs::read_to_string(out.join("src").join("a.txt")).unwrap(),
            "hello 7z"
        );
        assert_eq!(
            fs::read(out.join("src").join("sub").join("b.bin")).unwrap(),
            big
        );
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn compress_then_extract_roundtrip() {
        let d = crate::fs::paths::test_dir("zip");
        fs::create_dir_all(d.join("photos/sub")).unwrap();
        fs::write(d.join("photos/a.txt"), "alpha").unwrap();
        fs::write(d.join("photos/sub/😀.txt"), vec![42u8; 50_000]).unwrap();
        let p = Progress::default();
        let r = compress(&[d.join("photos")], &p, &Cancel::new());
        assert!(r.errors.is_empty(), "{:?}", r.errors);
        assert_eq!(r.created, vec![d.join("photos.zip")]);
        assert_eq!(p.done_bytes.load(Ordering::Relaxed), 50_005);
        fs::rename(d.join("photos"), d.join("orig")).unwrap();
        let r = extract(&d.join("photos.zip"), &Progress::default(), &Cancel::new());
        assert!(r.errors.is_empty(), "{:?}", r.errors);
        // The archive holds one "photos/" folder: no photos/photos nesting.
        assert_eq!(fs::read_to_string(d.join("photos/a.txt")).unwrap(), "alpha");
        // Timestamps survive the round trip (zip has 2 s resolution).
        let m = |p: &Path| crate::fs::list::mtime_of(&fs::metadata(p).unwrap());
        assert!((m(&d.join("photos/a.txt")) - m(&d.join("orig/a.txt"))).abs() <= 2);
        assert_eq!(fs::read(d.join("photos/sub/😀.txt")).unwrap().len(), 50_000);
        // Extracting again picks a fresh folder name.
        let r = extract(&d.join("photos.zip"), &Progress::default(), &Cancel::new());
        assert_eq!(r.created, vec![d.join("photos (2)")]);
        fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn refuses_zip_slip() {
        let d = crate::fs::paths::test_dir("zipslip");
        let zp = d.join("evil.zip");
        {
            let mut zw = zip::ZipWriter::new(fs::File::create(&zp).unwrap());
            zw.start_file("../escaped.txt", zip::write::SimpleFileOptions::default())
                .unwrap();
            zw.write_all(b"x").unwrap();
            zw.finish().unwrap();
        }
        let r = extract(&zp, &Progress::default(), &Cancel::new());
        assert_eq!(r.errors.len(), 1);
        assert!(!d.join("escaped.txt").exists());
        assert!(!d.parent().unwrap().join("escaped.txt").exists());
        assert!(!d.join("evil").exists(), "partial folder removed");
        fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn cancel_stops_extract() {
        let d = crate::fs::paths::test_dir("zipcancel");
        fs::write(d.join("f.txt"), "x").unwrap();
        compress(&[d.join("f.txt")], &Progress::default(), &Cancel::new());
        let c = Cancel::new();
        c.cancel();
        let r = extract(&d.join("f.zip"), &Progress::default(), &c);
        assert!(r.cancelled);
        assert!(!d.join("f").exists());
        fs::remove_dir_all(&d).unwrap();
    }
}
