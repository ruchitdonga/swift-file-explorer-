//! Folder listing on a worker thread, streamed in batches.

use crate::jobs::Cancel;
use crate::model::{Entry, flags};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

#[derive(Debug)]
pub enum ListEvent {
    Batch(Vec<Entry>),
    /// Listing finished. `error` is set when the folder could not be read.
    Done {
        error: Option<String>,
        ms: u64,
    },
}

/// Convert std metadata into the compact flag byte.
pub fn flags_from_meta(name: &str, md: &fs::Metadata, follow_dir: bool) -> u8 {
    let mut f = 0u8;
    let ft = md.file_type();
    if ft.is_dir() || follow_dir {
        f |= flags::DIR;
    }
    if ft.is_symlink() {
        f |= flags::SYMLINK;
    }
    if md.permissions().readonly() {
        f |= flags::READONLY;
    }
    #[cfg(unix)]
    {
        if name.starts_with('.') {
            f |= flags::HIDDEN;
        }
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        let _ = name;
        f |= crate::platform::windows::attr_flags(md.file_attributes());
    }
    #[cfg(not(any(unix, windows)))]
    let _ = name;
    f
}

pub fn mtime_of(md: &fs::Metadata) -> i64 {
    md.modified()
        .ok()
        .map(|t| match t.duration_since(std::time::UNIX_EPOCH) {
            Ok(d) => d.as_secs() as i64,
            Err(e) => -(e.duration().as_secs() as i64),
        })
        .unwrap_or(i64::MIN)
}

/// Build an entry from a path (single stat). Used after renames etc.
pub fn entry_for(path: &Path, dir: u32) -> io::Result<Entry> {
    let md = fs::symlink_metadata(path)?;
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.to_string_lossy().into_owned());
    let follow = md.file_type().is_symlink() && fs::metadata(path).is_ok_and(|m| m.is_dir());
    Ok(Entry {
        flags: flags_from_meta(&name, &md, follow),
        size: if md.is_dir() { 0 } else { md.len() },
        mtime: mtime_of(&md),
        name: name.into_boxed_str(),
        dir,
    })
}

/// List `path`, calling `emit` with batches. Returns an error only if the
/// folder itself cannot be opened. Stops early when cancelled.
/// `\\server` (no share) -> "\\server".
pub fn unc_server(path: &Path) -> Option<String> {
    let s = path.to_string_lossy();
    let rest = s.strip_prefix("\\\\")?.trim_end_matches('\\');
    if rest.is_empty() || rest.contains('\\') || rest.starts_with('?') || rest.starts_with('.') {
        return None;
    }
    Some(format!("\\\\{rest}"))
}

pub fn list_dir(
    path: &Path,
    cloud_volume: bool,
    cancel: &Cancel,
    mut emit: impl FnMut(Vec<Entry>) -> bool,
) -> io::Result<()> {
    // `\\server` alone: list its shares (Windows).
    #[cfg(windows)]
    if let Some(server) = unc_server(path) {
        {
            let shares =
                crate::platform::windows::shell::list_shares(&server).map_err(io::Error::other)?;
            let batch = shares
                .into_iter()
                .map(|n| Entry {
                    name: n.into(),
                    size: 0,
                    mtime: 0,
                    dir: 0,
                    flags: flags::DIR,
                })
                .collect();
            emit(batch);
            return Ok(());
        }
    }
    let rd = fs::read_dir(path)?;
    let mut batch: Vec<Entry> = Vec::with_capacity(512);
    let mut last = Instant::now();
    let mut first = true;
    for de in rd {
        if cancel.is_cancelled() {
            return Ok(());
        }
        let de = match de {
            Ok(d) => d,
            Err(_) => continue,
        };
        let name = de.file_name().to_string_lossy().into_owned();
        let entry = match de.metadata() {
            Ok(md) => {
                let is_link = md.file_type().is_symlink();
                let follow = is_link && fs::metadata(de.path()).is_ok_and(|m| m.is_dir());
                let mut f = flags_from_meta(&name, &md, follow);
                if cloud_volume && f & flags::DIR == 0 {
                    f |= flags::CLOUD;
                }
                Entry {
                    size: if f & flags::DIR != 0 { 0 } else { md.len() },
                    mtime: mtime_of(&md),
                    name: name.into_boxed_str(),
                    dir: 0,
                    flags: f,
                }
            }
            Err(_) => Entry {
                name: name.into_boxed_str(),
                size: 0,
                mtime: i64::MIN,
                dir: 0,
                flags: flags::ERR,
            },
        };
        batch.push(entry);
        // Small first batch so something shows quickly on slow drives,
        // then larger batches to keep channel/UI overhead low.
        let limit = if first { 256 } else { 8192 };
        let due = last.elapsed() >= Duration::from_millis(if first { 30 } else { 100 });
        if batch.len() >= limit || (due && !batch.is_empty()) {
            if !emit(std::mem::take(&mut batch)) {
                return Ok(());
            }
            first = false;
            last = Instant::now();
        }
    }
    if !batch.is_empty() {
        emit(batch);
    }
    Ok(())
}

/// Spawn a listing job. `send` receives events; it returns false when the
/// receiver is gone.
pub fn spawn_list(
    path: PathBuf,
    cloud_volume: bool,
    cancel: Cancel,
    send: impl Fn(ListEvent) -> bool + Send + 'static,
) {
    let r = std::thread::Builder::new()
        .name("list".into())
        .spawn(move || {
            let t0 = Instant::now();
            let res = list_dir(&path, cloud_volume, &cancel, |b| {
                !cancel.is_cancelled() && send(ListEvent::Batch(b))
            });
            if cancel.is_cancelled() {
                return;
            }
            send(ListEvent::Done {
                error: res
                    .err()
                    .map(|e| crate::fs::paths::describe_io_error(&e, &path)),
                ms: t0.elapsed().as_millis() as u64,
            });
        });
    if let Err(e) = r {
        eprintln!("swift: cannot spawn listing thread: {e}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_bare_unc_servers() {
        assert_eq!(unc_server(Path::new(r"\\nas")).as_deref(), Some(r"\\nas"));
        assert_eq!(unc_server(Path::new(r"\\nas\")).as_deref(), Some(r"\\nas"));
        assert_eq!(unc_server(Path::new(r"\\nas\share")), None);
        assert_eq!(unc_server(Path::new(r"\\?\C:\x")), None);
        assert_eq!(unc_server(Path::new("/home")), None);
    }

    #[test]
    fn lists_temp_dir_and_cancels() {
        let dir = crate::fs::paths::test_dir("list");
        for i in 0..1000 {
            fs::write(dir.join(format!("f{i}.txt")), b"x").unwrap();
        }
        fs::create_dir(dir.join("sub")).unwrap();
        fs::write(dir.join("emoji 😀 ünï.txt"), b"hello").unwrap();
        let c = Cancel::new();
        let mut all = Vec::new();
        list_dir(&dir, false, &c, |b| {
            all.extend(b);
            true
        })
        .unwrap();
        assert_eq!(all.len(), 1002);
        assert!(all.iter().any(|e| &*e.name == "sub" && e.is_dir()));
        let emoji = all.iter().find(|e| e.name.contains('😀')).unwrap();
        assert_eq!(emoji.size, 5);

        // A cancelled job stops without emitting everything.
        let c = Cancel::new();
        c.cancel();
        let mut n = 0;
        list_dir(&dir, false, &c, |b| {
            n += b.len();
            true
        })
        .unwrap();
        assert_eq!(n, 0);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn missing_folder_is_an_error() {
        let c = Cancel::new();
        assert!(list_dir(Path::new("/definitely/not/here"), false, &c, |_| true).is_err());
    }
}
