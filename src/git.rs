//! Git status of a folder: which files are changed, new or in conflict, and
//! the branch. Read straight from the repository (`.git/index` and `HEAD`),
//! without running git: a repository's own settings can name programs for
//! git to start, and looking at a downloaded folder must never run anything.
//!
//! It answers "is this file as git last saw it": changed since it was added
//! or committed, or not known to git at all. A change that is already added
//! (staged) but not committed counts as unchanged. Worker threads only.

use crate::jobs::Cancel;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, UNIX_EPOCH};

/// How an item differs, the most important last.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum State {
    New,
    Changed,
    Conflict,
}

/// What one folder shows.
#[derive(Debug, Default, PartialEq)]
pub struct Info {
    /// The branch, or the start of the commit's number.
    pub branch: String,
    /// The folder's own files and folders that differ.
    /// Look them up with `state`.
    items: HashMap<Box<str>, State>,
    /// Files in it and below that are changed (or gone), and new ones.
    pub changed: usize,
    pub new: usize,
    /// Not everything was looked at (a huge folder).
    pub partial: bool,
}

impl Info {
    pub fn state(&self, name: &str) -> Option<State> {
        if cfg!(windows) {
            return self.items.get(name.to_lowercase().as_str()).copied();
        }
        self.items.get(name).copied()
    }
}

/// Bounds the work for huge folders.
const MAX_ITEMS: usize = 100_000;
const MAX_TIME: Duration = Duration::from_secs(8);
/// A changed date alone is checked against the content up to this size.
const MAX_HASH: u64 = 16 * 1024 * 1024;
const MAX_INDEX: u64 = 256 * 1024 * 1024;

struct Known {
    secs: u32,
    nanos: u32,
    mode: u32,
    size: u32,
    id: [u8; 20],
    conflict: bool,
    seen: bool,
}

/// The repository `dir` is in: its top folder and its git folder.
fn find(dir: &Path) -> Option<(PathBuf, PathBuf)> {
    for top in dir.ancestors() {
        let g = top.join(".git");
        let Ok(md) = std::fs::metadata(&g) else {
            continue;
        };
        if md.is_dir() {
            return g
                .join("HEAD")
                .is_file()
                .then(|| (top.to_path_buf(), g.clone()));
        }
        // A worktree or submodule: a file naming the real folder.
        let text = read_small(&g)?;
        let to = text.strip_prefix("gitdir:")?.trim();
        return Some((top.to_path_buf(), top.join(to)));
    }
    None
}

fn read_small(p: &Path) -> Option<String> {
    let md = std::fs::metadata(p).ok()?;
    if md.len() > 1024 * 1024 {
        return None;
    }
    std::fs::read_to_string(p).ok()
}

fn branch(git: &Path) -> Option<String> {
    let head = read_small(&git.join("HEAD"))?;
    let head = head.trim();
    Some(match head.strip_prefix("ref:") {
        Some(r) => {
            let r = r.trim();
            r.strip_prefix("refs/heads/").unwrap_or(r).to_string()
        }
        None => head.chars().take(8).collect(),
    })
}

/// Windows spells the same file in any case.
fn fold(s: &str) -> String {
    if cfg!(windows) {
        s.to_lowercase()
    } else {
        s.to_string()
    }
}

/// The index's entries below `prefix` ("" or "src/"), by path under it.
fn parse_index(data: &[u8], prefix: &str) -> Option<HashMap<String, Known>> {
    let be32 = |at: usize| -> Option<u32> {
        let b = data.get(at..at.checked_add(4)?)?;
        Some(u32::from_be_bytes(b.try_into().ok()?))
    };
    if data.get(..4)? != b"DIRC" {
        return None;
    }
    let version = be32(4)?;
    if !(2..=4).contains(&version) {
        return None;
    }
    let count = be32(8)?;
    let mut out = HashMap::new();
    let mut at = 12;
    let mut path: Vec<u8> = Vec::new();
    for _ in 0..count {
        let start = at;
        let (secs, nanos) = (be32(at + 8)?, be32(at + 12)?);
        let (mode, size) = (be32(at + 24)?, be32(at + 36)?);
        let id: [u8; 20] = data.get(at + 40..at + 60)?.try_into().ok()?;
        let flags = u16::from_be_bytes(data.get(at + 60..at + 62)?.try_into().ok()?);
        at += 62;
        if version >= 3 && flags & 0x4000 != 0 {
            at += 2;
        }
        if version == 4 {
            // How much of the previous path to drop, then the rest.
            let mut n = 0usize;
            let mut first = true;
            loop {
                let b = *data.get(at)?;
                at += 1;
                if !first {
                    n = n.checked_add(1)?;
                }
                first = false;
                n = n.checked_mul(128)?.checked_add(usize::from(b & 0x7f))?;
                if b & 0x80 == 0 {
                    break;
                }
            }
            path.truncate(path.len().checked_sub(n)?);
        } else {
            path.clear();
        }
        let len = data.get(at..)?.iter().position(|&b| b == 0)?;
        path.extend_from_slice(&data[at..at + len]);
        at += len + 1;
        if version < 4 {
            // Padded to a multiple of eight.
            at = start + (at - start).div_ceil(8) * 8;
        }
        let Ok(p) = std::str::from_utf8(&path) else {
            continue;
        };
        let p = fold(p);
        if let Some(rest) = p.strip_prefix(prefix) {
            let conflict = flags & 0x3000 != 0;
            let k = Known {
                secs,
                nanos,
                mode,
                size,
                id,
                conflict,
                seen: false,
            };
            out.insert(rest.to_string(), k);
        }
    }
    // "link": the rest of the entries are in another file.
    while at + 28 <= data.len() {
        if &data[at..at + 4] == b"link" {
            return None;
        }
        at = at.checked_add(8)?.checked_add(be32(at + 4)? as usize)?;
    }
    Some(out)
}

/// Is the file on disk what git knows?
fn same(path: &Path, md: &std::fs::Metadata, k: &Known, index_at: (u32, u32)) -> bool {
    let at = md
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| (d.as_secs() as u32, d.subsec_nanos()));
    let known = (k.secs, k.nanos);
    // Changed in the very moment the index was written: the date says
    // nothing (git calls these "racy").
    let racy = known >= index_at;
    if at.is_some_and(|a| a.0 == known.0 && (a.1 == known.1 || known.1 == 0))
        && md.len() as u32 == k.size
        && !racy
    {
        return true;
    }
    if md.file_type().is_symlink() || k.mode & 0o170000 == 0o120000 {
        return md.len() as u32 == k.size;
    }
    if md.len() > MAX_HASH {
        return false;
    }
    let Ok(data) = std::fs::read(crate::fs::paths::long_path(path)) else {
        return true; // can't tell
    };
    if blob_id(&data) == k.id {
        return true;
    }
    // Windows line ends on disk, plain ones in the repository.
    if data.contains(&b'\r') && !data[..data.len().min(8000)].contains(&0) {
        let mut lf = Vec::with_capacity(data.len());
        for (i, &b) in data.iter().enumerate() {
            if !(b == b'\r' && data.get(i + 1) == Some(&b'\n')) {
                lf.push(b);
            }
        }
        return blob_id(&lf) == k.id;
    }
    false
}

/// The status of `dir`; `None` when it isn't in a repository we can read.
pub fn status(dir: &Path, cancel: &Cancel) -> Option<Info> {
    let started = Instant::now();
    let (top, git) = find(dir)?;
    // Inside the git folder itself there is nothing to say.
    let sub = dir.strip_prefix(&top).ok()?;
    if sub.components().any(|c| c.as_os_str() == ".git") {
        return None;
    }
    let mut info = Info {
        branch: branch(&git)?,
        ..Default::default()
    };
    // The newer kind with longer numbers isn't read.
    let config = read_small(&git.join("config")).unwrap_or_default();
    if config
        .to_ascii_lowercase()
        .replace(' ', "")
        .contains("objectformat=sha256")
    {
        return None;
    }
    let mut prefix = sub.to_string_lossy().replace('\\', "/");
    if !prefix.is_empty() {
        prefix.push('/');
    }
    let index = git.join("index");
    let (mut known, index_at) = match std::fs::metadata(&index) {
        Ok(md) if md.len() <= MAX_INDEX => {
            let at = md.modified().ok()?.duration_since(UNIX_EPOCH).ok()?;
            let data = std::fs::read(&index).ok()?;
            (
                parse_index(&data, &fold(&prefix))?,
                (at.as_secs() as u32, at.subsec_nanos()),
            )
        }
        Ok(_) => return None,
        Err(_) => (HashMap::new(), (0, 0)), // nothing added yet
    };
    let root = dir.to_path_buf();
    let walk = ignore::WalkBuilder::new(dir)
        .hidden(false)
        .ignore(false) // .ignore files are ripgrep's, not git's
        .filter_entry(move |e| {
            if e.file_name() == ".git" {
                return false;
            }
            // Another repository inside this one has its own status.
            e.path() == root
                || !e.file_type().is_some_and(|t| t.is_dir())
                || !e.path().join(".git").exists()
        })
        .build();
    let mark = |info: &mut Info, rel: &str, s: State| {
        match s {
            State::New => info.new += 1,
            _ => info.changed += 1,
        }
        let child = rel.split('/').next().unwrap_or(rel);
        let slot = info.items.entry(fold(child).into()).or_insert(s);
        *slot = (*slot).max(s);
    };
    for (n, e) in walk.enumerate() {
        if cancel.is_cancelled() {
            return None;
        }
        if n > MAX_ITEMS || started.elapsed() > MAX_TIME {
            info.partial = true;
            break;
        }
        let Ok(e) = e else { continue };
        if e.file_type().is_none_or(|t| t.is_dir()) {
            continue;
        }
        let Ok(rel) = e.path().strip_prefix(dir) else {
            continue;
        };
        let rel = rel.to_string_lossy().replace('\\', "/");
        match known.get_mut(&fold(&rel)) {
            None => mark(&mut info, &rel, State::New),
            Some(k) => {
                k.seen = true;
                if k.conflict {
                    mark(&mut info, &rel, State::Conflict);
                } else if let Ok(md) = e.path().symlink_metadata()
                    && !same(e.path(), &md, k, index_at)
                {
                    mark(&mut info, &rel, State::Changed);
                }
            }
        }
    }
    if info.partial {
        return Some(info);
    }
    // Known to git but not met: gone, or kept although it is ignored.
    for (rel, k) in known.iter().filter(|(_, k)| !k.seen) {
        if cancel.is_cancelled() {
            return None;
        }
        if k.mode & 0o170000 == 0o160000 {
            continue; // a submodule
        }
        let p = dir.join(rel);
        let gone = match p.symlink_metadata() {
            Ok(md) if md.is_dir() => continue,
            Ok(md) => {
                if !same(&p, &md, k, index_at) {
                    mark(&mut info, rel, State::Changed);
                }
                continue;
            }
            Err(_) => rel.contains('/'),
        };
        info.changed += 1;
        // A file gone from a folder below marks that folder.
        if gone && let Some(child) = rel.split('/').next() {
            let slot = info.items.entry(child.into()).or_insert(State::Changed);
            *slot = (*slot).max(State::Changed);
        }
    }
    Some(info)
}

/// Git's number for a file's content: SHA-1 of "blob <size>\0" and the data.
fn blob_id(data: &[u8]) -> [u8; 20] {
    let mut msg = format!("blob {}\0", data.len()).into_bytes();
    msg.extend_from_slice(data);
    sha1(msg)
}

fn sha1(mut m: Vec<u8>) -> [u8; 20] {
    let bits = (m.len() as u64) * 8;
    m.push(0x80);
    while m.len() % 64 != 56 {
        m.push(0);
    }
    m.extend_from_slice(&bits.to_be_bytes());
    let mut h: [u32; 5] = [0x67452301, 0xEFCDAB89, 0x98BADCFE, 0x10325476, 0xC3D2E1F0];
    let mut w = [0u32; 80];
    for block in m.as_chunks::<64>().0 {
        for (i, c) in block.as_chunks::<4>().0.iter().enumerate() {
            w[i] = u32::from_be_bytes(*c);
        }
        for i in 16..80 {
            w[i] = (w[i - 3] ^ w[i - 8] ^ w[i - 14] ^ w[i - 16]).rotate_left(1);
        }
        let [mut a, mut b, mut c, mut d, mut e] = h;
        for (i, &x) in w.iter().enumerate() {
            let (f, k) = match i {
                0..20 => ((b & c) | (!b & d), 0x5A827999),
                20..40 => (b ^ c ^ d, 0x6ED9EBA1),
                40..60 => ((b & c) | (b & d) | (c & d), 0x8F1BBCDC),
                _ => (b ^ c ^ d, 0xCA62C1D6u32),
            };
            let t = a
                .rotate_left(5)
                .wrapping_add(f)
                .wrapping_add(e)
                .wrapping_add(k)
                .wrapping_add(x);
            (e, d, c, b, a) = (d, c, b.rotate_left(30), a, t);
        }
        for (s, v) in h.iter_mut().zip([a, b, c, d, e]) {
            *s = s.wrapping_add(v);
        }
    }
    let mut out = [0; 20];
    for (o, v) in out.as_chunks_mut::<4>().0.iter_mut().zip(h) {
        *o = v.to_be_bytes();
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex(b: &[u8]) -> String {
        b.iter().map(|x| format!("{x:02x}")).collect()
    }

    #[test]
    fn numbers_like_git() {
        assert_eq!(
            hex(&sha1(b"abc".to_vec())),
            "a9993e364706816aba3e25717850c26c9cd0d89d"
        );
        assert_eq!(
            hex(&blob_id(b"")),
            "e69de29bb2d1d6434b8b29ae775ad8c2e48c5391"
        );
        assert_eq!(
            hex(&blob_id(b"hello\n")),
            "ce013625030ba8dba906f756967f9e9ca394464a"
        );
    }

    #[test]
    fn damaged_index_is_no_status() {
        assert!(parse_index(b"", "").is_none());
        assert!(parse_index(b"DIRC\0\0\0\x02\xff\xff\xff\xff", "").is_none());
        assert!(parse_index(b"DIRC\0\0\0\x09\0\0\0\0", "").is_none());
        let d = crate::fs::paths::test_dir("nogit");
        assert!(status(&d, &Cancel::new()).is_none());
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// Against the real git, where there is one.
    #[test]
    fn same_answer_as_git() {
        let d = crate::fs::paths::test_dir("gitstatus");
        let git = |args: &[&str]| {
            std::process::Command::new("git")
                .args(["-c", "user.name=t", "-c", "user.email=t@example.com"])
                .args(["-c", "commit.gpgsign=false", "-c", "core.autocrlf=false"])
                .args(args)
                .current_dir(&d)
                .output()
                .is_ok_and(|o| o.status.success())
        };
        if !git(&["init", "-q", "-b", "trunk"]) {
            eprintln!("skipped: no git here");
            let _ = std::fs::remove_dir_all(&d);
            return;
        }
        let w = |p: &str, t: &str| {
            let p = d.join(p);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, t).unwrap();
        };
        for (p, t) in [
            ("same.txt", "one\n"),
            ("edited.txt", "two\n"),
            ("gone.txt", "three\n"),
            ("src/deep/a.rs", "a"),
            ("src/b.rs", "b"),
            ("clean/c.rs", "c"),
            ("Big/In.txt", "i"),
            (".gitignore", "*.log\nout/\n"),
        ] {
            w(p, t);
        }
        for version in ["2", "4"] {
            assert!(git(&["add", "-A"]) && git(&["commit", "-qm", "x", "--allow-empty"]));
            assert!(git(&["update-index", "--index-version", version]));
            let clean = status(&d, &Cancel::new()).unwrap();
            assert_eq!(
                (clean.branch.as_str(), clean.changed, clean.new),
                ("trunk", 0, 0),
                "v{version}: {clean:?}"
            );
            // Same size, other content; written again but the same.
            w("edited.txt", if version == "2" { "owt\n" } else { "tow\n" });
            w("same.txt", "one\n");
            w("src/deep/a.rs", &format!("changed{version}"));
            w("fresh/new.txt", "n");
            w("note.log", "ignored");
            w("out/x.txt", "ignored");
            std::fs::remove_file(d.join("gone.txt")).unwrap();
            std::fs::remove_file(d.join("Big/In.txt")).unwrap();
            std::fs::write(d.join("Big/keep.log"), "").unwrap();
            let s = status(&d, &Cancel::new()).unwrap();
            assert_eq!(s.state("Big"), Some(State::Changed));
            let mut names: Vec<_> = s.items.iter().map(|(n, s)| (&**n, *s)).collect();
            names.sort();
            assert_eq!(
                names,
                [
                    (fold("Big").as_str(), State::Changed),
                    ("edited.txt", State::Changed),
                    ("fresh", State::New),
                    ("src", State::Changed)
                ]
            );
            assert_eq!((s.changed, s.new), (4, 1));
            let sub = status(&d.join("src"), &Cancel::new()).unwrap();
            assert_eq!(sub.items.len(), 1);
            assert_eq!(sub.items.get("deep"), Some(&State::Changed));
            w("gone.txt", "three\n");
            w("Big/In.txt", "i");
            std::fs::remove_dir_all(d.join("fresh")).unwrap();
        }
        std::fs::remove_dir_all(&d).unwrap();
    }
}
