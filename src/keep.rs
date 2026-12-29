//! Swift's own small files (settings, tags, lists): read and written so that
//! nothing in them gets lost. Several Swift windows may be open, and each
//! writes only what it changed itself.

use std::io::{Error, ErrorKind, Result};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard};
use std::time::Duration;
use toml::Table;

/// The file's text, `None` when there is no file. A virus scanner or backup
/// can hold a file for a moment: then try again.
pub fn read(path: &Path) -> Result<Option<String>> {
    let mut tries = 0;
    loop {
        match std::fs::read_to_string(path) {
            // Some editors start a file with this mark.
            Ok(t) => return Ok(Some(t.trim_start_matches('\u{feff}').to_string())),
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
            // Not text: waiting doesn't help.
            Err(e) if e.kind() == ErrorKind::InvalidData || tries >= 5 => return Err(e),
            Err(_) => {
                tries += 1;
                std::thread::sleep(Duration::from_millis(40));
            }
        }
    }
}

/// Write the whole file, or leave the old one as it is.
pub fn write(path: &Path, text: &str) -> Result<()> {
    static N: AtomicU64 = AtomicU64::new(0);
    if let Some(d) = path.parent() {
        std::fs::create_dir_all(d)?;
    }
    // A name of its own: two windows may be at it.
    let mut tmp = path.as_os_str().to_owned();
    let n = N.fetch_add(1, Ordering::Relaxed);
    tmp.push(format!(".{}-{n}.tmp", std::process::id()));
    let done = std::fs::write(&tmp, text).and_then(|()| std::fs::rename(&tmp, path));
    if done.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    done
}

/// Put a file nobody can read aside (`x.toml` becomes `x.damaged.toml`), so
/// a new one doesn't replace what was in it.
pub fn set_aside(path: &Path) -> Result<()> {
    let ext = path.extension().unwrap_or_default().to_string_lossy();
    std::fs::rename(path, path.with_extension(format!("damaged.{ext}")))
}

/// A TOML file that all Swift windows share.
pub struct Shared(Mutex<State>);

struct State {
    /// What this window last read or wrote.
    seen: Option<Table>,
    /// What it has that the file didn't: values nobody ever wrote down.
    missing: Vec<String>,
    /// The number of the newest text written.
    turn: u64,
}

impl Shared {
    pub const fn new() -> Self {
        Self(Mutex::new(State {
            seen: None,
            missing: Vec::new(),
            turn: 0,
        }))
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// What this window now has, and what was in the file.
    pub fn saw(&self, now: Table, file: &Table) {
        let new = now.keys().filter(|k| !file.contains_key(*k)).cloned();
        let mut s = self.state();
        s.missing = new.collect();
        s.seen = Some(now);
    }

    /// Write what changed in `ours` since `saw` or the last `save`; the rest
    /// stays as another window left it. Returns what is in the file now.
    /// `turn` counts up: a late save never undoes a newer one.
    pub fn save(&self, path: &Path, ours: Table, turn: u64) -> Result<Table> {
        let mut s = self.state();
        if turn < s.turn {
            return Ok(ours);
        }
        let disk = match read(path) {
            Ok(None) => None,
            Ok(Some(t)) => match t.parse::<Table>() {
                Ok(t) => Some(t),
                Err(_) => {
                    set_aside(path)?;
                    None
                }
            },
            Err(e) if e.kind() == ErrorKind::InvalidData => {
                set_aside(path)?;
                None
            }
            Err(e) => return Err(e),
        };
        let new = match (&disk, &s.seen) {
            (Some(d), Some(seen)) => {
                let mut t = merge(d, seen, &ours);
                for k in &s.missing {
                    if let Some(v) = ours.get(k)
                        && !t.contains_key(k)
                    {
                        t.insert(k.clone(), v.clone());
                    }
                }
                t
            }
            _ => ours.clone(),
        };
        if disk.as_ref() != Some(&new) {
            write(path, &toml::to_string(&new).map_err(Error::other)?)?;
        }
        *s = State {
            seen: Some(ours),
            missing: Vec::new(),
            turn,
        };
        Ok(new)
    }
}

/// `disk` with the changes from `seen` to `ours`.
fn merge(disk: &Table, seen: &Table, ours: &Table) -> Table {
    let mut out = disk.clone();
    for (k, v) in ours {
        if seen.get(k) != Some(v) {
            out.insert(k.clone(), v.clone());
        }
    }
    for k in seen.keys().filter(|k| !ours.contains_key(*k)) {
        out.remove(k);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn t(s: &str) -> Table {
        s.parse().unwrap()
    }

    #[test]
    fn windows_keep_each_others_changes() {
        let d = std::env::temp_dir().join(format!("swift-keep-{}", std::process::id()));
        let f = d.join("x.toml");
        let (a, b) = (Shared::new(), Shared::new());
        let first = t("one = 1\ntwo = 2\nthree = 3");
        // No file yet: all of it is written.
        a.save(&f, first.clone(), 1).unwrap();
        b.saw(first.clone(), &first);
        b.save(&f, t("one = 1\ntwo = 22\nnew = 4"), 1).unwrap();
        // This window knows nothing of that, and changes something else.
        let now = a.save(&f, t("one = 11\ntwo = 2\nthree = 3"), 2).unwrap();
        assert_eq!(now, t("one = 11\ntwo = 22\nnew = 4"));
        assert_eq!(t(&read(&f).unwrap().unwrap()), now);
        // A save that comes too late does nothing.
        a.save(&f, t("one = 5"), 1).unwrap();
        assert_eq!(t(&read(&f).unwrap().unwrap()), now);
        // A damaged file is kept.
        std::fs::write(&f, "one = [").unwrap();
        a.save(&f, t("one = 6"), 3).unwrap();
        assert_eq!(read(&f).unwrap().unwrap().trim(), "one = 6");
        let kept = d.join("x.damaged.toml");
        assert_eq!(std::fs::read_to_string(kept).unwrap(), "one = [");
        // Values the file never had are written down, unless another window
        // did that in the meantime.
        let c = Shared::new();
        c.saw(t("one = 6\ntwo = 2\nthree = 3"), &t("one = 6"));
        std::fs::write(&f, "one = 6\ntwo = 7").unwrap();
        let now = c.save(&f, t("one = 6\ntwo = 2\nthree = 3"), 1).unwrap();
        assert_eq!(now, t("one = 6\ntwo = 7\nthree = 3"));
        // Nothing else stays behind.
        assert_eq!(std::fs::read_dir(&d).unwrap().count(), 2);
        std::fs::write(&f, "\u{feff}one = 1").unwrap();
        assert_eq!(read(&f).unwrap().unwrap(), "one = 1");
        let _ = std::fs::remove_dir_all(&d);
    }
}
