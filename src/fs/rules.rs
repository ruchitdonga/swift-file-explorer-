//! Folder rules: "PDFs in Downloads go to Documents". `plan` only looks and
//! says what would happen; `run` does it. Nothing is ever overwritten (a
//! taken name gets a number) or deleted for good, and it can all be undone.
//!
//! Only files right in the folder are looked at. Left alone: hidden files,
//! links, files that are online only, and downloads that aren't finished.

use super::ops::{self, Choice, ConflictAsk, OpKind, OpResult, Progress, Trasher, Undo};
use super::search::KindFilter;
use crate::jobs::Cancel;
use crate::model::Entry;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::path::{Component, Path, PathBuf};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Act {
    #[default]
    Move,
    Rename,
    Bin,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Rule {
    pub folder: PathBuf,
    pub off: bool,
    /// Words the name must contain ("" = any).
    pub name: String,
    /// "pdf, docx" ("" = any).
    pub exts: String,
    pub kind: KindFilter,
    /// Larger than this many MB (0 = any size).
    pub min_mb: u32,
    /// Not changed for this many days (0 = any age).
    pub days: u32,
    pub act: Act,
    /// The folder to move to, or the pattern for the new name.
    pub to: String,
    /// Runs by itself while Swift is open.
    pub auto: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub enum What {
    /// Into this folder, under this name.
    Move(PathBuf, String),
    Rename(String),
    Bin,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Step {
    pub from: PathBuf,
    pub size: u64,
    pub mtime: i64,
    pub what: What,
}

/// Browsers and others write to these until a download is finished.
const UNFINISHED: [&str; 7] = [
    "crdownload",
    "part",
    "partial",
    "download",
    "opdownload",
    "tmp",
    "aria2",
];

impl Rule {
    /// At least one condition: a rule that takes every file is a mistake.
    pub fn has_condition(&self) -> bool {
        !self.name.trim().is_empty()
            || self.wanted_exts().next().is_some()
            || self.kind != KindFilter::Any
            || self.min_mb > 0
            || self.days > 0
    }

    fn wanted_exts(&self) -> impl Iterator<Item = &str> {
        self.exts
            .split([',', ' ', ';'])
            .map(|e| e.trim().trim_start_matches(['*', '.']))
            .filter(|e| !e.is_empty())
    }

    /// Why it can't run, in words for the user.
    pub fn problem(&self) -> Option<String> {
        if self.folder.as_os_str().is_empty() {
            return Some("Choose the folder this is for".into());
        }
        if !self.folder.is_absolute() {
            return Some("Type the whole path of the folder".into());
        }
        if !self.has_condition() {
            return Some("Say which files: a type, an ending, part of the name…".into());
        }
        let to = self.to.trim();
        match self.act {
            Act::Bin => None,
            Act::Move if to.is_empty() => Some("Choose where the files go".into()),
            Act::Move
                if Path::new(to)
                    .components()
                    .any(|c| matches!(c, Component::ParentDir)) =>
            {
                Some("The folder can't contain \"..\"".into())
            }
            Act::Rename if to.is_empty() => Some("Type a pattern for the new name".into()),
            // Without the old name every file would want the same one.
            Act::Rename if !to.contains("{name}") && !to.contains("{n") => {
                Some("Use {name} or {n} in the new name".into())
            }
            _ => None,
        }
    }

    pub fn accepts(&self, e: &Entry, now: i64) -> bool {
        if e.is_dir() || !self.kind.accepts(e.kind()) {
            return false;
        }
        let mut exts = self.wanted_exts().peekable();
        if exts.peek().is_some() && !exts.any(|x| x.eq_ignore_ascii_case(e.ext())) {
            return false;
        }
        let name = e.name.to_lowercase();
        if !self
            .name
            .to_lowercase()
            .split_whitespace()
            .all(|w| name.contains(w))
        {
            return false;
        }
        if self.min_mb > 0 && e.size < self.min_mb as u64 * 1024 * 1024 {
            return false;
        }
        // An unknown date is never old.
        self.days == 0 || e.mtime > 0 && e.mtime < now - self.days as i64 * 86_400
    }
}

/// Swift doesn't touch these for a rule.
fn left_alone(e: &Entry) -> bool {
    use crate::model::flags;
    e.is_dir()
        || e.is_hidden()
        || e.flags & (flags::CLOUD | flags::SYSTEM | flags::ERR) != 0
        || UNFINISHED.contains(&e.ext().to_ascii_lowercase().as_str())
}

/// The day a file was changed, in local time.
fn civil(e: &Entry) -> (i64, u32, u32) {
    let t = e.mtime.max(0);
    crate::util::civil_from_days((t + crate::util::local_offset_secs(t)) / 86_400)
}

fn day(e: &Entry) -> String {
    let (y, m, d) = civil(e);
    format!("{y:04}-{m:02}-{d:02}")
}

/// `Papers/{year}/{ext}` for one file.
fn fill(template: &str, e: &Entry) -> String {
    let (y, m, _) = civil(e);
    let ext = e.ext().to_ascii_lowercase();
    template
        .trim()
        .replace("{year}", &format!("{y:04}"))
        .replace("{month}", &format!("{m:02}"))
        .replace("{ext}", if ext.is_empty() { "no ending" } else { &ext })
        .replace("{type}", type_name(e))
}

fn type_name(e: &Entry) -> &'static str {
    use crate::model::Kind;
    match e.kind() {
        Kind::Image => "Images",
        Kind::Video => "Videos",
        Kind::Audio => "Audio",
        Kind::Document => "Documents",
        Kind::Code => "Code",
        Kind::Executable => "Programs",
        k if KindFilter::Archive.accepts(k) => "Archives",
        _ => "Other",
    }
}

/// What the rules would do to the files in `folder` now. The first rule
/// that fits a file is the one used. Only looks. Worker only.
pub fn plan(
    folder: &Path,
    rules: &[Rule],
    skip: &HashSet<PathBuf>,
    cloud: bool,
) -> Result<Vec<Step>, String> {
    let rules: Vec<&Rule> = rules
        .iter()
        .filter(|r| r.folder == folder && !r.off && r.problem().is_none())
        .collect();
    if rules.is_empty() {
        return Ok(Vec::new());
    }
    let mut files = Vec::new();
    super::list::list_dir(folder, cloud, &Cancel::new(), |b| {
        files.extend(b);
        true
    })
    .map_err(|e| super::paths::describe_io_error(&e, folder))?;
    files.sort_by(|a, b| crate::util::natural_cmp(&a.name, &b.name));
    let now = crate::util::now_secs();
    let mut taken: HashSet<PathBuf> = files.iter().map(|e| folder.join(&*e.name)).collect();
    let mut numbers: HashMap<usize, usize> = HashMap::new();
    let mut out = Vec::new();
    for e in files.iter().filter(|e| !left_alone(e)) {
        let from = folder.join(&*e.name);
        if skip.contains(&from) || from.symlink_metadata().is_ok_and(|m| m.is_symlink()) {
            continue;
        }
        let Some((i, r)) = rules.iter().enumerate().find(|(_, r)| r.accepts(e, now)) else {
            continue;
        };
        let mut free = |dir: &Path, name: &str| {
            let name = super::paths::unique_name(name, |n| {
                let p = dir.join(n);
                taken.contains(&p) || p.symlink_metadata().is_ok()
            });
            taken.insert(dir.join(&name));
            name
        };
        let what = match r.act {
            Act::Bin => What::Bin,
            Act::Move => {
                // Joining an absolute path gives that path.
                let dir = folder.join(fill(&r.to, e));
                if dir == folder {
                    continue;
                }
                let name = free(&dir, &e.name);
                What::Move(dir, name)
            }
            Act::Rename => {
                let n = numbers.entry(i).or_insert(0);
                *n += 1;
                let pattern = r.to.trim().replace("{date}", &day(e));
                let name = ops::apply_pattern(&pattern, &e.name, *n, false);
                if name == *e.name {
                    continue;
                }
                ops::validate_name(&name)?;
                What::Rename(free(folder, &name))
            }
        };
        out.push(Step {
            from,
            size: e.size,
            mtime: e.mtime,
            what,
        });
    }
    Ok(out)
}

/// Do the steps, except the Recycle Bin ones (see `bin`). Undoable.
pub fn run(
    steps: &[Step],
    progress: &Progress,
    cancel: &Cancel,
    trasher: &dyn Trasher,
) -> OpResult {
    let mut r = OpResult::default();
    let mut pairs: Vec<(PathBuf, PathBuf)> = Vec::new();
    let mut dirs: Vec<(&Path, Vec<PathBuf>)> = Vec::new();
    for s in steps {
        match &s.what {
            What::Bin => {}
            What::Rename(name) => match ops::rename(&s.from, name) {
                Ok(Undo::Rename(v)) => pairs.extend(v),
                Ok(_) => {}
                Err(e) => r.errors.push(e),
            },
            What::Move(dir, _) => match dirs.iter_mut().find(|(d, _)| d == dir) {
                Some((_, v)) => v.push(s.from.clone()),
                None => dirs.push((dir, vec![s.from.clone()])),
            },
        }
    }
    // A taken name gets a number: never replace, never ask.
    let ask = |q: ConflictAsk| q.reply.send((Choice::KeepBoth, true)).is_ok();
    for (dir, files) in dirs {
        if cancel.is_cancelled() {
            r.cancelled = true;
            break;
        }
        if let Err(e) = std::fs::create_dir_all(dir) {
            r.errors.push(super::paths::describe_io_error(&e, dir));
            continue;
        }
        let m = ops::run_transfer(OpKind::Move, &files, dir, progress, cancel, &ask, trasher);
        if let Some(Undo::Move(v)) = m.undo {
            pairs.extend(v);
        }
        r.errors.extend(m.errors);
        r.changed.extend(m.changed);
        r.cancelled |= m.cancelled;
    }
    r.changed.extend(ops::parents(
        &pairs.iter().map(|(f, _)| f.clone()).collect::<Vec<_>>(),
    ));
    r.created = pairs.iter().map(|(_, t)| t.clone()).collect();
    r.undo = (!pairs.is_empty()).then_some(Undo::Move(pairs));
    r
}

/// The Recycle Bin steps. Where there is no bin the file stays.
pub fn bin(steps: &[Step], trasher: &dyn Trasher) -> OpResult {
    let files: Vec<PathBuf> = steps
        .iter()
        .filter(|s| s.what == What::Bin)
        .map(|s| s.from.clone())
        .collect();
    let mut r = ops::run_trash(&files, trasher);
    for p in std::mem::take(&mut r.no_bin) {
        r.errors.push(format!(
            "{} stays: its drive has no Recycle Bin",
            p.display()
        ));
    }
    r
}

#[cfg(test)]
mod tests {
    use super::super::ops::tests::TempTrash;
    use super::*;

    struct Dir(PathBuf);
    impl Drop for Dir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    fn dir(name: &str) -> Dir {
        let d = std::env::temp_dir().join(format!("swift-rules-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        Dir(d)
    }
    fn rule(folder: &Path, exts: &str, act: Act, to: &str) -> Rule {
        Rule {
            folder: folder.into(),
            exts: exts.into(),
            act,
            to: to.into(),
            ..Default::default()
        }
    }

    #[test]
    fn conditions() {
        let mut e = Entry {
            name: "Invoice March.PDF".into(),
            size: 5 << 20,
            mtime: 1_000_000,
            dir: 0,
            flags: 0,
        };
        let now = 1_000_000 + 10 * 86_400;
        let r = |f: fn(&mut Rule)| {
            let mut r = Rule::default();
            f(&mut r);
            r
        };
        assert!(!Rule::default().has_condition());
        assert!(r(|r| r.exts = ".docx, *.pdf".into()).accepts(&e, now));
        assert!(!r(|r| r.exts = "doc".into()).accepts(&e, now));
        assert!(r(|r| r.name = "march INV".into()).accepts(&e, now));
        assert!(!r(|r| r.name = "april".into()).accepts(&e, now));
        assert!(r(|r| r.kind = KindFilter::Document).accepts(&e, now));
        assert!(!r(|r| r.kind = KindFilter::Image).accepts(&e, now));
        assert!(r(|r| r.min_mb = 5).accepts(&e, now));
        assert!(!r(|r| r.min_mb = 6).accepts(&e, now));
        assert!(r(|r| r.days = 9).accepts(&e, now));
        assert!(!r(|r| r.days = 11).accepts(&e, now));
        e.mtime = i64::MIN;
        assert!(!r(|r| r.days = 1).accepts(&e, now));
        assert!(!r(|r| r.exts = " , ;".into()).has_condition());
        let d = &std::env::temp_dir();
        assert!(rule(d, "pdf", Act::Move, "a/../../b").problem().is_some());
        assert!(rule(d, "pdf", Act::Rename, "same").problem().is_some());
        assert!(rule(d, "pdf", Act::Move, "Papers").problem().is_none());
    }

    #[test]
    fn move_rename_bin_and_back() {
        let t = dir("all");
        let d = &t.0;
        let w = |n: &str, s: &str| std::fs::write(d.join(n), s).unwrap();
        w("a.pdf", "new");
        w("b.PDF", "b");
        w("c.pdf.crdownload", "half");
        w("old.log", "l");
        w("pic.jpg", "p");
        w("keep.txt", "k");
        w("busy.pdf", "still coming");
        std::fs::create_dir_all(d.join("Papers/pdf")).unwrap();
        std::fs::create_dir_all(d.join("folder.pdf")).unwrap();
        w("Papers/pdf/a.pdf", "already here");
        #[cfg(unix)]
        std::os::unix::fs::symlink(d.join("a.pdf"), d.join("link.pdf")).unwrap();
        let mut off = rule(d, "txt", Act::Bin, "");
        off.off = true;
        let rules = [
            rule(d, "pdf", Act::Move, "Papers/{ext}"),
            // The first rule has these already.
            rule(d, "pdf log", Act::Bin, ""),
            rule(d, "jpg", Act::Rename, "holiday {n:2} {name}"),
            off,
            rule(d, "", Act::Bin, ""), // no condition: never runs
            rule(Path::new("/elsewhere"), "txt", Act::Bin, ""),
        ];
        let skip = HashSet::from([d.join("busy.pdf")]);
        let steps = plan(d, &rules, &skip, false).unwrap();
        let to = d.join("Papers/pdf");
        let what: Vec<_> = steps.iter().map(|s| s.what.clone()).collect();
        assert_eq!(
            what,
            [
                What::Move(to.clone(), "a (2).pdf".into()),
                What::Move(to.clone(), "b.PDF".into()),
                What::Bin,
                What::Rename("holiday 01 pic.jpg".into()),
            ]
        );
        assert!(d.join("a.pdf").exists(), "a plan changes nothing");

        let trash = TempTrash::new();
        let read = |n: &str| std::fs::read_to_string(d.join(n)).unwrap_or_default();
        let r = run(&steps, &Progress::default(), &Cancel::new(), &trash);
        let b = bin(&steps, &trash);
        assert!(r.errors.is_empty() && b.errors.is_empty(), "{:?}", r.errors);
        assert_eq!(read("Papers/pdf/a.pdf"), "already here");
        assert_eq!(read("Papers/pdf/a (2).pdf"), "new");
        assert_eq!(read("holiday 01 pic.jpg"), "p");
        assert!(!d.join("old.log").exists() && !d.join("a.pdf").exists());
        assert_eq!(read("busy.pdf"), "still coming");
        assert_eq!(read("keep.txt"), "k");

        // Both steps can be undone.
        ops::invert(&b.undo.unwrap(), &trash).unwrap();
        ops::invert(&r.undo.unwrap(), &trash).unwrap();
        assert_eq!(read("a.pdf"), "new");
        assert_eq!(read("old.log"), "l");
        assert_eq!(read("pic.jpg"), "p");
        assert_eq!(read("Papers/pdf/a.pdf"), "already here");
    }

    #[test]
    fn folders_from_dates() {
        let e = Entry {
            name: "x".into(),
            size: 0,
            mtime: 1_700_000_000,
            dir: 0,
            flags: 0,
        };
        assert_eq!(fill(" A/{year}/{month}/{ext} ", &e), "A/2023/11/no ending");
    }
}
