//! What is sent, and putting down what arrives. Everything the other PC
//! says about names and sizes is checked here before it touches the disk.

use std::collections::HashMap;
use std::fs::File;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

pub const MAX_ENTRIES: usize = 100_000;
const MAX_DEPTH: usize = 40;

/// A file or folder on offer: its path with `/`, its size (`None` for a
/// folder), and when it was changed (seconds since 1970).
pub type Item = (String, Option<u64>, i64);

/// The offer for `paths`, and where each entry lies on this PC. Links are
/// left out: what they lead to may be anywhere.
pub fn list(
    paths: &[PathBuf],
    stop: &dyn Fn() -> bool,
) -> Result<(Vec<Item>, Vec<PathBuf>), String> {
    let mut items: Vec<Item> = Vec::new();
    let mut from = Vec::new();
    let mut names: Vec<String> = Vec::new();
    for p in paths {
        let name = p
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .ok_or("A whole drive can't be sent")?;
        // Two things of one name, from different folders (search results).
        let name = crate::fs::paths::unique_name(&name, |n| names.iter().any(|o| o == n));
        names.push(name.clone());
        let mut todo = vec![(p.clone(), name, 1)];
        while let Some((p, rel, depth)) = todo.pop() {
            if stop() {
                return Err("Cancelled".into());
            }
            let long = crate::fs::paths::long_path(&p);
            let m = std::fs::symlink_metadata(&long)
                .map_err(|e| crate::fs::paths::describe_io_error(&e, &p))?;
            if m.is_symlink() {
                continue;
            }
            if items.len() >= MAX_ENTRIES || depth > MAX_DEPTH {
                return Err("Too many files for one go: pack them into an archive".into());
            }
            let time = m
                .modified()
                .ok()
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map_or(0, |d| d.as_secs() as i64);
            if m.is_dir() {
                items.push((rel.clone(), None, time));
                from.push(p.clone());
                let dir = std::fs::read_dir(&long)
                    .map_err(|e| crate::fs::paths::describe_io_error(&e, &p))?;
                for e in dir.flatten() {
                    let n = e.file_name();
                    let r = format!("{rel}/{}", n.to_string_lossy());
                    todo.push((p.join(n), r, depth + 1));
                }
            } else if m.is_file() {
                items.push((rel, Some(m.len()), time));
                from.push(p);
            }
        }
    }
    if items.is_empty() {
        return Err("There is nothing to send".into());
    }
    Ok((items, from))
}

/// One part of a path from another PC as a name for this one. `None` for
/// what no honest sender says.
fn clean_part(s: &str) -> Option<String> {
    if s.is_empty() || s == "." || s == ".." || s.len() > 1000 {
        return None;
    }
    let mut n: String = s
        .chars()
        .map(|c| match c {
            '/' | '\\' | '\0' => '_',
            // A colon would write to a hidden stream of a file.
            ':' | '*' | '?' | '"' | '<' | '>' | '|' if cfg!(windows) => '_',
            c if c.is_control() => '_',
            c => c,
        })
        .collect();
    if cfg!(windows) {
        // Windows drops these, and "a.txt." would become another file.
        n.truncate(n.trim_end_matches(['.', ' ']).len());
    }
    // Too long for a file system: keep the ending.
    if n.len() > 240 {
        let stem = crate::model::stem_of(&n);
        let ext: String = n[stem.len()..].chars().take(20).collect();
        let cut = (0..=200)
            .rev()
            .find(|i| stem.is_char_boundary(*i))
            .unwrap_or(0);
        n = format!("{}{ext}", &stem[..cut.min(stem.len())]);
    }
    if n.is_empty() {
        n.push('_');
    }
    // CON, NUL and the like.
    if crate::fs::ops::validate_name(&n).is_err() {
        n.insert(0, '_');
    }
    crate::fs::ops::validate_name(&n).is_ok().then_some(n)
}

/// An offered path as parts that are safe here.
pub fn clean_path(s: &str) -> Option<Vec<String>> {
    let v: Vec<String> = s.split('/').map(clean_part).collect::<Option<_>>()?;
    (v.len() <= MAX_DEPTH).then_some(v)
}

/// Checks a whole offer; the total size.
pub fn check(items: &[Item]) -> Option<u64> {
    if items.is_empty() || items.len() > MAX_ENTRIES {
        return None;
    }
    let mut total = 0u64;
    for (p, size, _) in items {
        clean_path(p)?;
        total = total.checked_add(size.unwrap_or(0))?;
    }
    Some(total)
}

/// Files being put down: everything goes into a fresh folder first, and to
/// its place when all of it has come. Nothing that exists is touched.
pub struct Incoming {
    /// Where the files will be.
    to: PathBuf,
    /// The folder of our own, removed with whatever is left in it.
    tmp: PathBuf,
    /// Offered top-level names and folders → what they are called here.
    made: HashMap<String, PathBuf>,
    tops: Vec<PathBuf>,
    open: Option<(File, PathBuf, u64, i64)>,
}

impl Incoming {
    pub fn new(to: &Path, need: u64) -> Result<Self, String> {
        let say = |e: std::io::Error| crate::fs::paths::describe_io_error(&e, to);
        std::fs::create_dir_all(to).map_err(say)?;
        let root = crate::fs::paths::volume_root(to);
        if let Some((_, free)) = crate::platform::capacity(&root)
            && need.saturating_add(64 << 20) > free
        {
            return Err(format!(
                "Not enough room: {} needed, {} free",
                crate::util::fmt_size(need),
                crate::util::fmt_size(free)
            ));
        }
        let id = super::crypto::random::<6>().ok_or("No random numbers")?;
        let tmp = to.join(format!(".swift-receiving-{}", super::store::hex(&id)));
        std::fs::create_dir(&tmp).map_err(say)?;
        Ok(Self {
            to: to.to_path_buf(),
            tmp,
            made: HashMap::new(),
            tops: Vec::new(),
            open: None,
        })
    }

    /// The place for an offered path; its folders are made on the way.
    fn place(&mut self, offered: &str, folder: bool) -> Result<PathBuf, String> {
        if let Some(p) = self.made.get(offered) {
            // A folder is mentioned once as itself and then by its files.
            return if folder {
                Ok(p.clone())
            } else {
                Err("The other device sent a file twice".into())
            };
        }
        let (parent, last) = match offered.rsplit_once('/') {
            Some((up, last)) => (self.place(up, true)?, last),
            None => (self.tmp.clone(), offered),
        };
        if !std::fs::symlink_metadata(crate::fs::paths::long_path(&parent))
            .is_ok_and(|m| m.is_dir())
        {
            return Err("The other device sent a file inside a file".into());
        }
        let name = clean_part(last).ok_or("The other device sent a bad name")?;
        // "a:b" and "a?b" may have become the same name.
        let p = crate::fs::paths::unique_path(&parent, &name);
        if folder {
            std::fs::create_dir(crate::fs::paths::long_path(&p))
                .map_err(|e| crate::fs::paths::describe_io_error(&e, &p))?;
        }
        if parent == self.tmp {
            self.tops.push(p.clone());
        }
        self.made.insert(offered.to_string(), p.clone());
        Ok(p)
    }

    pub fn folder(&mut self, offered: &str) -> Result<(), String> {
        self.place(offered, true).map(|_| ())
    }

    pub fn begin(&mut self, item: &Item) -> Result<(), String> {
        let size = item.1.ok_or("The other device sent a folder as a file")?;
        if self.open.is_some() {
            return Err("The other device mixed up its files".into());
        }
        let p = self.place(&item.0, false)?;
        let f = File::options()
            .write(true)
            .create_new(true)
            .open(crate::fs::paths::long_path(&p))
            .map_err(|e| crate::fs::paths::describe_io_error(&e, &p))?;
        self.open = Some((f, p, size, item.2));
        Ok(())
    }

    pub fn data(&mut self, b: &[u8]) -> Result<(), String> {
        let (f, p, left, _) = self
            .open
            .as_mut()
            .ok_or("The other device mixed up its files")?;
        *left = left
            .checked_sub(b.len() as u64)
            .ok_or("The other device sent more than it said")?;
        f.write_all(b)
            .map_err(|e| crate::fs::paths::describe_io_error(&e, p))
    }

    /// The file is over; `good` = the sender could read all of it. Returns
    /// whether it was kept.
    pub fn end(&mut self, good: bool) -> Result<bool, String> {
        let (f, p, left, time) = self
            .open
            .take()
            .ok_or("The other device mixed up its files")?;
        let long = crate::fs::paths::long_path(&p);
        if !good {
            drop(f);
            let _ = std::fs::remove_file(long);
            self.tops.retain(|t| *t != p);
            return Ok(false);
        }
        if left != 0 {
            return Err("A file came incomplete".into());
        }
        // Before the date: the mark counts as a change of the file.
        #[cfg(windows)]
        crate::platform::windows::mark_from_internet(&long);
        if let Ok(s) = u64::try_from(time)
            && let Some(t) = UNIX_EPOCH.checked_add(Duration::from_secs(s))
            && t <= SystemTime::now()
        {
            let _ = f.set_modified(t);
        }
        Ok(true)
    }

    /// Everything has come: move it to its place, under free names.
    pub fn finish(mut self) -> Result<Vec<PathBuf>, String> {
        let mut out = Vec::new();
        for t in std::mem::take(&mut self.tops) {
            let name = t
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            let p = crate::fs::paths::unique_path(&self.to, &name);
            std::fs::rename(&t, &p).map_err(|e| crate::fs::paths::describe_io_error(&e, &p))?;
            out.push(p);
        }
        Ok(out)
    }
}

impl Drop for Incoming {
    fn drop(&mut self) {
        self.open = None;
        // Our own folder, made in `new`; links in it can't exist, and
        // remove_dir_all wouldn't follow them.
        let _ = std::fs::remove_dir_all(crate::fs::paths::long_path(&self.tmp));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir(n: &str) -> PathBuf {
        crate::fs::paths::test_dir(&format!("nearby-{n}"))
    }

    #[test]
    fn bad_paths() {
        for p in [
            "",
            "/",
            "/etc/passwd",
            "..",
            "../x",
            "a/../b",
            "a//b",
            "a/",
            ".",
            "./a",
        ] {
            assert!(clean_path(p).is_none(), "{p}");
        }
        assert!(clean_path(&vec!["a"; 50].join("/")).is_none());
        for p in [
            "..\\..\\x",
            "C:\\Windows\\x",
            "\\\\host\\x",
            "a\0b",
            "x\r\ny",
        ] {
            let v = clean_path(p).unwrap();
            assert_eq!(v.len(), 1);
            assert!(!v[0].contains(['\\', '\0', '\n']), "{v:?}");
        }
        let long = clean_path(&format!("{}.jpeg", "ü".repeat(300))).unwrap();
        assert!(long[0].len() <= 240 && long[0].ends_with(".jpeg"));
        #[cfg(windows)]
        for (a, b) in [
            ("C:evil", "C_evil"),
            ("f.txt:stream", "f.txt_stream"),
            ("nul", "_nul"),
            ("com1.txt", "_com1.txt"),
            ("a.txt. .", "a.txt"),
            ("...", "_"),
            ("a?b*", "a_b_"),
        ] {
            assert_eq!(clean_path(a).unwrap(), [b], "{a}");
        }
        assert!(check(&[("a".into(), Some(u64::MAX), 0), ("b".into(), Some(1), 0)]).is_none());
    }

    #[test]
    fn put_down_and_never_overwrite() {
        let d = dir("in");
        std::fs::write(d.join("a.txt"), "mine").unwrap();
        let mut i = Incoming::new(&d, 10).unwrap();
        let f = |p: &str, n| (p.to_string(), Some(n), 1_000_000_000);
        i.folder("Pics").unwrap();
        for (p, s) in [
            ("a.txt", "new"),
            ("Pics/x/y.txt", "deep"),
            ("a:b", "1"),
            ("a?b", "2"),
        ] {
            i.begin(&f(p, s.len() as u64)).unwrap();
            i.data(s.as_bytes()).unwrap();
            assert!(i.end(true).unwrap());
        }
        i.begin(&f("unreadable", 5)).unwrap();
        i.data(b"ab").unwrap();
        assert!(!i.end(false).unwrap());
        assert_eq!(std::fs::read_dir(&d).unwrap().count(), 2, "not there yet");
        let got = i.finish().unwrap();
        assert_eq!(got.len(), 4);
        assert_eq!(std::fs::read(d.join("a.txt")).unwrap(), b"mine");
        assert_eq!(std::fs::read(&got[1]).unwrap(), b"new");
        assert_ne!(got[2], got[3]);
        let y = d.join("Pics/x/y.txt");
        assert_eq!(std::fs::read(&y).unwrap(), b"deep");
        let t = std::fs::metadata(&y).unwrap().modified().unwrap();
        assert_eq!(
            t.duration_since(UNIX_EPOCH).unwrap().as_secs(),
            1_000_000_000
        );
        assert_eq!(std::fs::read_dir(&d).unwrap().count(), 5, "no rest");
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn liars() {
        let d = dir("liars");
        let f = |p: &str, n| (p.to_string(), Some(n), 0);
        let mut i = Incoming::new(&d, 0).unwrap();
        assert!(i.data(b"x").is_err() && i.end(true).is_err());
        assert!(i.begin(&("dir".into(), None, 0)).is_err());
        i.begin(&f("a", 2)).unwrap();
        assert!(i.begin(&f("b", 2)).is_err(), "two at once");
        assert!(i.data(b"123").is_err(), "more than it said");
        assert!(i.end(true).is_err(), "less than it said");
        i.begin(&f("c", 0)).unwrap();
        i.end(true).unwrap();
        assert!(i.begin(&f("c", 0)).is_err(), "twice");
        assert!(i.begin(&f("c/inside", 0)).is_err(), "inside a file");
        assert!(i.begin(&f("../out", 0)).is_err());
        drop(i);
        assert_eq!(std::fs::read_dir(&d).unwrap().count(), 0, "cleaned up");
        assert!(Incoming::new(&d, u64::MAX - 1).is_err(), "no room");
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn offers() {
        let d = dir("out");
        std::fs::create_dir_all(d.join("P/q")).unwrap();
        std::fs::write(d.join("P/q/z"), "12345").unwrap();
        std::fs::write(d.join("one"), "1").unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink("/etc", d.join("P/link")).unwrap();
        let (i, from) = list(&[d.join("P"), d.join("one"), d.join("P/q")], &|| false).unwrap();
        let names: Vec<_> = i.iter().map(|i| (i.0.as_str(), i.1)).collect();
        assert_eq!(
            names,
            [
                ("P", None),
                ("P/q", None),
                ("P/q/z", Some(5)),
                ("one", Some(1)),
                ("q", None),
                ("q/z", Some(5))
            ]
        );
        assert_eq!(from[2], d.join("P/q/z"));
        assert_eq!(check(&i), Some(11));
        assert!(list(&[d.join("gone")], &|| false).is_err());
        let _ = std::fs::remove_dir_all(d);
    }
}
