//! Compact directory entries plus the pure sorting / grouping logic used by
//! every view. Nothing in here touches the disk except `sort_order` with
//! `SortKey::Created`, which is only ever called from worker threads.

use crate::util::{self, natural_cmp};
use serde::{Deserialize, Serialize};
use std::cmp::Ordering;
use std::path::{Path, PathBuf};

pub mod flags {
    pub const DIR: u8 = 1;
    pub const HIDDEN: u8 = 2;
    pub const SYMLINK: u8 = 4;
    pub const READONLY: u8 = 8;
    /// Online-only cloud placeholder (OneDrive / Google Drive / rclone).
    pub const CLOUD: u8 = 16;
    #[cfg_attr(not(windows), allow(dead_code))]
    pub const SYSTEM: u8 = 32;
    /// Cloud file that is pinned / always available offline.
    pub const PINNED: u8 = 64;
    /// Error reading metadata.
    pub const ERR: u8 = 128;
}

/// One file system entry. Kept small on purpose (40 bytes + name):
/// no PathBuf per entry, paths are built on demand from `dir`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub name: Box<str>,
    pub size: u64,
    /// Modification time, unix seconds (`i64::MIN` = unknown).
    pub mtime: i64,
    /// Index into the listing's directory table (always 0 for a plain folder).
    pub dir: u32,
    pub flags: u8,
}

impl Entry {
    pub fn is_dir(&self) -> bool {
        self.flags & flags::DIR != 0
    }
    pub fn is_hidden(&self) -> bool {
        self.flags & flags::HIDDEN != 0
    }
    pub fn ext(&self) -> &str {
        if self.is_dir() {
            ""
        } else {
            ext_of(&self.name)
        }
    }
    pub fn kind(&self) -> Kind {
        if self.is_dir() {
            Kind::Folder
        } else {
            kind_of_ext(self.ext())
        }
    }
}

/// Extension without the dot, as written ("" when none). Leading-dot names
/// like ".bashrc" have no extension.
pub fn ext_of(name: &str) -> &str {
    match name.rfind('.') {
        Some(0) | None => "",
        Some(i) => &name[i + 1..],
    }
}

pub fn stem_of(name: &str) -> &str {
    match name.rfind('.') {
        Some(0) | None => name,
        Some(i) => &name[..i],
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Kind {
    Folder,
    Image,
    Video,
    Audio,
    Document,
    Code,
    Archive,
    Executable,
    Other,
}

pub fn kind_of_ext(ext: &str) -> Kind {
    let mut buf = [0u8; 8];
    if ext.len() > buf.len() || ext.is_empty() {
        return Kind::Other;
    }
    for (i, b) in ext.bytes().enumerate() {
        buf[i] = b.to_ascii_lowercase();
    }
    let e = std::str::from_utf8(&buf[..ext.len()]).unwrap_or("");
    match e {
        "jpg" | "jpeg" | "png" | "gif" | "bmp" | "webp" | "tif" | "tiff" | "ico" | "heic"
        | "heif" | "avif" | "svg" | "raw" | "cr2" | "nef" | "arw" | "dng" | "psd" => Kind::Image,
        "mp4" | "mkv" | "avi" | "mov" | "wmv" | "webm" | "m4v" | "flv" | "mpg" | "mpeg" | "3gp"
        | "ts" | "m2ts" => Kind::Video,
        "mp3" | "wav" | "flac" | "aac" | "ogg" | "m4a" | "wma" | "opus" | "aiff" => Kind::Audio,
        "pdf" | "doc" | "docx" | "xls" | "xlsx" | "ppt" | "pptx" | "odt" | "ods" | "odp"
        | "rtf" | "txt" | "md" | "csv" | "epub" | "pages" | "numbers" | "key" | "log" => {
            Kind::Document
        }
        "rs" | "c" | "h" | "cpp" | "hpp" | "cc" | "cs" | "java" | "kt" | "py" | "js" | "jsx"
        | "tsx" | "go" | "rb" | "php" | "swift" | "html" | "htm" | "css" | "scss" | "json"
        | "toml" | "yaml" | "yml" | "xml" | "sh" | "ps1" | "bat" | "cmd" | "sql" | "lua"
        | "vue" | "dart" | "zig" | "ini" | "cfg" | "conf" | "gradle" | "cmake" | "mk" => Kind::Code,
        "zip" | "7z" | "rar" | "tar" | "gz" | "bz2" | "xz" | "zst" | "tgz" | "iso" | "cab"
        | "vhd" | "vhdx" => Kind::Archive,
        "exe" | "msi" | "lnk" | "appimage" | "deb" | "rpm" | "dll" | "com" => Kind::Executable,
        _ => Kind::Other,
    }
}

/// Is this a text-like file worth previewing / grepping?
pub fn is_text_ext(ext: &str) -> bool {
    let e = ext.to_ascii_lowercase();
    matches!(kind_of_ext(&e), Kind::Code)
        || matches!(
            e.as_str(),
            "txt"
                | "md"
                | "csv"
                | "log"
                | "tsv"
                | "rst"
                | "tex"
                | "srt"
                | "vtt"
                | "properties"
                | "env"
                | "gitignore"
                | "dockerfile"
                | "makefile"
                | "lock"
                | "svg"
                | "reg"
                | "inf"
                | "nfo"
        )
}

/// Generic type name, e.g. "PNG File". The Windows build overrides this
/// with the shell's registered type names.
pub fn type_name(name: &str, is_dir: bool) -> String {
    if is_dir {
        return "File folder".into();
    }
    let ext = ext_of(name);
    if ext.is_empty() {
        return "File".into();
    }
    let known = match ext.to_ascii_lowercase().as_str() {
        "txt" => "Text Document",
        "jpg" | "jpeg" => "JPEG image",
        "png" => "PNG image",
        "gif" => "GIF image",
        "pdf" => "PDF Document",
        "zip" => "Compressed (zipped) Folder",
        "exe" => "Application",
        "lnk" => "Shortcut",
        "md" => "Markdown File",
        "mp3" => "MP3 audio",
        "mp4" => "MP4 video",
        "docx" => "Word Document",
        "xlsx" => "Excel Worksheet",
        "pptx" => "PowerPoint Presentation",
        "rs" => "Rust Source File",
        "html" | "htm" => "HTML Document",
        _ => "",
    };
    if known.is_empty() {
        format!("{} File", ext.to_uppercase())
    } else {
        known.into()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
pub enum SortKey {
    #[default]
    Name,
    Size,
    Modified,
    Created,
    Type,
    /// Search results: the containing folder.
    Path,
    /// Search results: fuzzy match score.
    Relevance,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
pub enum GroupBy {
    #[default]
    None,
    Type,
    Modified,
    Size,
}

impl GroupBy {
    pub const ALL: [GroupBy; 4] = [
        GroupBy::None,
        GroupBy::Type,
        GroupBy::Modified,
        GroupBy::Size,
    ];
    pub fn label(self) -> &'static str {
        match self {
            GroupBy::None => "(None)",
            GroupBy::Type => "Type",
            GroupBy::Modified => "Date modified",
            GroupBy::Size => "Size",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SortSpec {
    pub key: SortKey,
    pub ascending: bool,
    /// Sorts items the first key calls equal (Shift+click on a header).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub then: Option<SortKey>,
    #[serde(default)]
    pub then_ascending: bool,
}

impl SortSpec {
    pub fn by(key: SortKey, ascending: bool) -> Self {
        Self {
            key,
            ascending,
            then: None,
            then_ascending: false,
        }
    }

    /// The direction a column starts with: newest and biggest first.
    fn starts_ascending(key: SortKey) -> bool {
        !matches!(key, SortKey::Modified | SortKey::Size | SortKey::Created)
    }

    /// Clicked a column: sort by it, or turn it round.
    pub fn click(&mut self, key: SortKey) {
        if self.key == key {
            self.ascending = !self.ascending;
        } else {
            *self = Self::by(key, Self::starts_ascending(key));
        }
    }

    /// Shift+clicked a column: sort by it second, turn it round, or (the
    /// third time) stop sorting by it.
    pub fn click_then(&mut self, key: SortKey) {
        let first = Self::starts_ascending(key);
        if self.key == key {
            self.ascending = !self.ascending;
        } else if self.then != Some(key) {
            self.then = Some(key);
            self.then_ascending = first;
        } else if self.then_ascending == first {
            self.then_ascending = !first;
        } else {
            self.then = None;
            self.then_ascending = false;
        }
    }

    pub fn uses(&self, key: SortKey) -> bool {
        self.key == key || self.then == Some(key)
    }
}

impl Default for SortSpec {
    fn default() -> Self {
        Self::by(SortKey::Name, true)
    }
}

/// Extra per-listing data needed by some sort keys.
pub struct SortCtx<'a> {
    pub dirs: &'a [Box<str>],
    pub scores: Option<&'a [u16]>,
}

/// Compute a display order for `entries`: folders first, then by key.
/// For `Created` this stats every file, so call it on a worker thread.
pub fn sort_order(entries: &[Entry], spec: SortSpec, cx: &SortCtx) -> Vec<u32> {
    let mut order: Vec<u32> = (0..entries.len() as u32).collect();
    let created: Option<Vec<i64>> = spec.uses(SortKey::Created).then(|| {
        entries
            .iter()
            .map(|e| {
                let p = Path::new(&*cx.dirs[e.dir as usize]).join(&*e.name);
                std::fs::symlink_metadata(&p)
                    .and_then(|m| m.created())
                    .ok()
                    .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                    .map(|d| d.as_secs() as i64)
                    .unwrap_or(i64::MIN)
            })
            .collect()
    });
    let type_names: Option<Vec<String>> = spec.uses(SortKey::Type).then(|| {
        entries
            .iter()
            .map(|e| type_name(&e.name, e.is_dir()))
            .collect()
    });
    let cmp = |a: &u32, b: &u32| -> Ordering {
        let ea = &entries[*a as usize];
        let eb = &entries[*b as usize];
        // Folders always first, whatever the direction (Explorer behaviour).
        if spec.key != SortKey::Relevance {
            let d = eb.is_dir().cmp(&ea.is_dir());
            if d != Ordering::Equal {
                return d;
            }
        }
        let by = |key: SortKey, ascending: bool| -> Ordering {
            let o = match key {
                SortKey::Name => natural_cmp(&ea.name, &eb.name),
                SortKey::Size => ea.size.cmp(&eb.size),
                SortKey::Modified => ea.mtime.cmp(&eb.mtime),
                SortKey::Created => {
                    let c = created.as_deref().unwrap_or(&[]);
                    c.get(*a as usize).cmp(&c.get(*b as usize))
                }
                SortKey::Type => {
                    let t = type_names.as_deref().unwrap_or(&[]);
                    match (t.get(*a as usize), t.get(*b as usize)) {
                        (Some(x), Some(y)) => x.cmp(y),
                        _ => Ordering::Equal,
                    }
                }
                SortKey::Path => natural_cmp(&cx.dirs[ea.dir as usize], &cx.dirs[eb.dir as usize]),
                SortKey::Relevance => {
                    let s = cx.scores.unwrap_or(&[]);
                    // Higher score is better: "ascending" shows best first.
                    s.get(*b as usize).cmp(&s.get(*a as usize))
                }
            };
            if ascending { o } else { o.reverse() }
        };
        by(spec.key, spec.ascending)
            .then_with(|| match spec.then {
                Some(k) => by(k, spec.then_ascending),
                None => Ordering::Equal,
            })
            .then_with(|| natural_cmp(&ea.name, &eb.name))
    };
    par_sort(&mut order, &cmp);
    order
}

/// Sort on several threads for big folders: sort chunks in parallel, then
/// merge them pairwise. Small inputs sort in place on this thread.
fn par_sort<F>(v: &mut Vec<u32>, cmp: &F)
where
    F: Fn(&u32, &u32) -> Ordering + Sync,
{
    const MIN_PAR: usize = 16_384;
    let threads = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(1)
        .min(8);
    if v.len() < MIN_PAR || threads < 2 {
        v.sort_unstable_by(cmp);
        return;
    }
    let chunk = v.len().div_ceil(threads);
    std::thread::scope(|s| {
        for c in v.chunks_mut(chunk) {
            s.spawn(move || c.sort_unstable_by(cmp));
        }
    });
    let mut runs: Vec<Vec<u32>> = v.chunks(chunk).map(<[u32]>::to_vec).collect();
    while runs.len() > 1 {
        let mut next = Vec::with_capacity(runs.len().div_ceil(2));
        // Pair up neighbours, merging each pair on its own thread.
        let mut grouped = Vec::new();
        let mut it = runs.into_iter();
        while let Some(a) = it.next() {
            grouped.push((a, it.next()));
        }
        std::thread::scope(|s| {
            let hs: Vec<_> = grouped
                .into_iter()
                .map(|(a, b)| {
                    s.spawn(move || match b {
                        Some(b) => merge(&a, &b, cmp),
                        None => a,
                    })
                })
                .collect();
            for h in hs {
                if let Ok(r) = h.join() {
                    next.push(r);
                }
            }
        });
        runs = next;
    }
    if let Some(r) = runs.pop()
        && r.len() == v.len()
    {
        *v = r;
    } else {
        // A merge thread panicked (it can't, but never lose entries).
        v.sort_unstable_by(cmp);
    }
}

fn merge<F>(a: &[u32], b: &[u32], cmp: &F) -> Vec<u32>
where
    F: Fn(&u32, &u32) -> Ordering,
{
    let mut out = Vec::with_capacity(a.len() + b.len());
    let (mut i, mut j) = (0, 0);
    while i < a.len() && j < b.len() {
        if cmp(&b[j], &a[i]) == Ordering::Less {
            out.push(b[j]);
            j += 1;
        } else {
            out.push(a[i]);
            i += 1;
        }
    }
    out.extend_from_slice(&a[i..]);
    out.extend_from_slice(&b[j..]);
    out
}

/// A row in a (possibly grouped) view.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Row {
    Header(u16),
    Item(u32),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Group {
    pub label: String,
    pub count: usize,
    pub collapsed: bool,
}

/// Explorer's date buckets, relative to `now` (local seconds).
pub fn date_bucket(mtime: i64, now_local: i64, offset: i64) -> (u16, &'static str) {
    if mtime == i64::MIN {
        return (9, "Unknown");
    }
    let t = mtime + offset;
    let today = now_local.div_euclid(86_400);
    let day = t.div_euclid(86_400);
    // 1970-01-01 was a Thursday; weekday 0 = Monday.
    let weekday = (today + 3).rem_euclid(7);
    let week_start = today - weekday;
    let (y, m, _) = util::civil_from_days(today);
    let (fy, fm, _) = util::civil_from_days(day);
    if day > today {
        (0, "In the future")
    } else if day == today {
        (1, "Today")
    } else if day == today - 1 {
        (2, "Yesterday")
    } else if day >= week_start {
        (3, "Earlier this week")
    } else if day >= week_start - 7 {
        (4, "Last week")
    } else if fy == y && fm == m {
        (5, "Earlier this month")
    } else if (fy == y && fm + 1 == m) || (fy + 1 == y && fm == 12 && m == 1) {
        (6, "Last month")
    } else if fy == y {
        (7, "Earlier this year")
    } else {
        (8, "A long time ago")
    }
}

pub fn size_bucket(e: &Entry) -> (u16, &'static str) {
    if e.is_dir() {
        return (0, "Folders");
    }
    const KB: u64 = 1024;
    const MB: u64 = 1024 * KB;
    const GB: u64 = 1024 * MB;
    match e.size {
        0 => (1, "Empty (0 KB)"),
        s if s < 16 * KB => (2, "Tiny (0 - 16 KB)"),
        s if s < MB => (3, "Small (16 KB - 1 MB)"),
        s if s < 128 * MB => (4, "Medium (1 - 128 MB)"),
        s if s < GB => (5, "Large (128 MB - 1 GB)"),
        s if s < 4 * GB => (6, "Huge (1 - 4 GB)"),
        _ => (7, "Gigantic (> 4 GB)"),
    }
}

/// Build the visible rows from a sorted order. `order` is already filtered
/// (e.g. hidden files removed). Group membership is stable so the sort
/// within each group is preserved. `collapsed` lists collapsed group labels.
pub fn build_rows(
    entries: &[Entry],
    order: &[u32],
    group_by: GroupBy,
    collapsed: &[String],
    now: i64,
) -> (Vec<Row>, Vec<Group>) {
    if group_by == GroupBy::None {
        return (order.iter().map(|&i| Row::Item(i)).collect(), Vec::new());
    }
    let offset = util::local_offset_secs(now);
    let now_local = now + offset;
    // label -> (rank, group idx)
    let mut labels: Vec<(u16, String)> = Vec::new();
    let mut members: Vec<Vec<u32>> = Vec::new();
    let mut lookup: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
    for &i in order {
        let e = &entries[i as usize];
        let (rank, label): (u16, std::borrow::Cow<str>) = match group_by {
            GroupBy::Type => {
                if e.is_dir() {
                    (0, "File folder".into())
                } else {
                    (1, type_name(&e.name, false).into())
                }
            }
            GroupBy::Modified => {
                let (r, l) = date_bucket(e.mtime, now_local, offset);
                (r, l.into())
            }
            GroupBy::Size => {
                let (r, l) = size_bucket(e);
                (r, l.into())
            }
            GroupBy::None => unreachable!(),
        };
        let gi = match lookup.get(label.as_ref()) {
            Some(&g) => g,
            None => {
                let g = labels.len();
                lookup.insert(label.to_string(), g);
                labels.push((rank, label.into_owned()));
                members.push(Vec::new());
                g
            }
        };
        members[gi].push(i);
    }
    let mut gorder: Vec<usize> = (0..labels.len()).collect();
    gorder.sort_by(|&a, &b| {
        labels[a]
            .0
            .cmp(&labels[b].0)
            .then_with(|| natural_cmp(&labels[a].1, &labels[b].1))
    });
    let mut rows = Vec::with_capacity(order.len() + labels.len());
    let mut groups = Vec::with_capacity(labels.len());
    for g in gorder {
        let label = std::mem::take(&mut labels[g].1);
        let is_collapsed = collapsed.contains(&label);
        rows.push(Row::Header(groups.len() as u16));
        if !is_collapsed {
            rows.extend(members[g].iter().map(|&i| Row::Item(i)));
        }
        groups.push(Group {
            label,
            count: members[g].len(),
            collapsed: is_collapsed,
        });
    }
    (rows, groups)
}

/// Fixed-size selection bitset over entry indices.
#[derive(Clone, Default, Debug)]
pub struct Selection {
    bits: Vec<u64>,
    count: usize,
}

impl Selection {
    #[cfg(test)]
    pub fn with_len(n: usize) -> Self {
        Self {
            bits: vec![0; n.div_ceil(64)],
            count: 0,
        }
    }
    pub fn resize(&mut self, n: usize) {
        self.bits.resize(n.div_ceil(64), 0);
    }
    pub fn contains(&self, i: u32) -> bool {
        self.bits
            .get(i as usize / 64)
            .is_some_and(|w| w & (1 << (i % 64)) != 0)
    }
    pub fn set(&mut self, i: u32, on: bool) {
        let w = i as usize / 64;
        if w >= self.bits.len() {
            self.bits.resize(w + 1, 0);
        }
        let m = 1u64 << (i % 64);
        let was = self.bits[w] & m != 0;
        if on && !was {
            self.bits[w] |= m;
            self.count += 1;
        } else if !on && was {
            self.bits[w] &= !m;
            self.count -= 1;
        }
    }
    pub fn toggle(&mut self, i: u32) {
        let c = self.contains(i);
        self.set(i, !c);
    }
    pub fn clear(&mut self) {
        self.bits.iter_mut().for_each(|w| *w = 0);
        self.count = 0;
    }
    pub fn len(&self) -> usize {
        self.count
    }
    pub fn is_empty(&self) -> bool {
        self.count == 0
    }
    pub fn iter(&self) -> impl Iterator<Item = u32> + '_ {
        self.bits.iter().enumerate().flat_map(|(w, &bits)| {
            let mut b = bits;
            std::iter::from_fn(move || {
                if b == 0 {
                    return None;
                }
                let t = b.trailing_zeros();
                b &= b - 1;
                Some(w as u32 * 64 + t)
            })
        })
    }
}

/// Build a full path for an entry from the listing's directory table.
pub fn entry_path(dirs: &[Box<str>], e: &Entry) -> PathBuf {
    Path::new(&*dirs[e.dir as usize]).join(&*e.name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parallel_sort_matches_sequential() {
        // Big enough to take the multi-threaded path; mixed ASCII, accents,
        // CJK, emoji and digit runs.
        let words = [
            "report", "Résumé", "日本", "😀", "file", "File", "a10", "a9",
        ];
        let mut x: u64 = 42;
        let mut v: Vec<u32> = (0..50_000u32).collect();
        let names: Vec<String> = v
            .iter()
            .map(|i| {
                x ^= x << 13;
                x ^= x >> 7;
                x ^= x << 17;
                format!("{}_{}_{}", words[(x % 8) as usize], x % 1000, i % 7)
            })
            .collect();
        let cmp =
            |a: &u32, b: &u32| crate::util::natural_cmp(&names[*a as usize], &names[*b as usize]);
        let mut want = v.clone();
        want.sort_by(cmp);
        par_sort(&mut v, &cmp);
        let got: Vec<&str> = v.iter().map(|i| names[*i as usize].as_str()).collect();
        let exp: Vec<&str> = want.iter().map(|i| names[*i as usize].as_str()).collect();
        assert_eq!(got, exp);
        assert_eq!(v.len(), 50_000);
    }

    fn e(name: &str, dir: bool, size: u64, mtime: i64) -> Entry {
        Entry {
            name: name.into(),
            size,
            mtime,
            dir: 0,
            flags: if dir { flags::DIR } else { 0 },
        }
    }

    fn names(entries: &[Entry], order: &[u32]) -> Vec<String> {
        order
            .iter()
            .map(|&i| entries[i as usize].name.to_string())
            .collect()
    }

    fn cx() -> SortCtx<'static> {
        SortCtx {
            dirs: &[],
            scores: None,
        }
    }

    #[test]
    fn entry_is_compact() {
        assert!(std::mem::size_of::<Entry>() <= 40);
    }

    #[test]
    fn sort_by_name_folders_first() {
        let v = vec![
            e("b.txt", false, 1, 0),
            e("Zeta", true, 0, 0),
            e("a10.txt", false, 1, 0),
            e("a2.txt", false, 1, 0),
            e("alpha", true, 0, 0),
        ];
        let o = sort_order(&v, SortSpec::default(), &cx());
        assert_eq!(
            names(&v, &o),
            ["alpha", "Zeta", "a2.txt", "a10.txt", "b.txt"]
        );
        let o = sort_order(&v, SortSpec::by(SortKey::Name, false), &cx());
        assert_eq!(
            names(&v, &o),
            ["Zeta", "alpha", "b.txt", "a10.txt", "a2.txt"]
        );
    }

    #[test]
    fn sort_by_size_and_date() {
        let v = vec![
            e("big", false, 300, 3),
            e("small", false, 1, 1),
            e("mid", false, 20, 2),
            e("dir", true, 0, 0),
        ];
        let spec = SortSpec::by(SortKey::Size, false);
        assert_eq!(
            names(&v, &sort_order(&v, spec, &cx())),
            ["dir", "big", "mid", "small"]
        );
        let spec = SortSpec::by(SortKey::Modified, true);
        assert_eq!(
            names(&v, &sort_order(&v, spec, &cx())),
            ["dir", "small", "mid", "big"]
        );
    }

    #[test]
    fn sort_by_type_and_relevance() {
        let v = vec![
            e("z.png", false, 1, 0),
            e("a.txt", false, 1, 0),
            e("m.png", false, 1, 0),
        ];
        let spec = SortSpec::by(SortKey::Type, true);
        assert_eq!(
            names(&v, &sort_order(&v, spec, &cx())),
            ["m.png", "z.png", "a.txt"]
        );
        let scores = [5u16, 9, 1];
        let c = SortCtx {
            dirs: &[],
            scores: Some(&scores),
        };
        let spec = SortSpec::by(SortKey::Relevance, true);
        assert_eq!(
            names(&v, &sort_order(&v, spec, &c)),
            ["a.txt", "z.png", "m.png"]
        );
    }

    #[test]
    fn sort_by_two_columns() {
        let v = vec![
            e("b.png", false, 10, 5),
            e("a.png", false, 30, 5),
            e("c.txt", false, 20, 9),
            e("d.png", false, 20, 1),
        ];
        let mut spec = SortSpec::by(SortKey::Type, true);
        spec.click_then(SortKey::Size);
        assert_eq!(
            names(&v, &sort_order(&v, spec, &cx())),
            ["a.png", "d.png", "b.png", "c.txt"]
        );
        spec.click_then(SortKey::Size);
        assert_eq!(
            names(&v, &sort_order(&v, spec, &cx())),
            ["b.png", "d.png", "a.png", "c.txt"]
        );
        // The third click ends it; a plain click starts afresh.
        spec.click_then(SortKey::Size);
        assert_eq!(spec, SortSpec::by(SortKey::Type, true));
        spec.click_then(SortKey::Name);
        spec.click(SortKey::Modified);
        assert_eq!(spec, SortSpec::by(SortKey::Modified, false));
    }

    #[test]
    fn grouping_by_size_with_collapse() {
        let v = vec![
            e("d", true, 0, 0),
            e("empty", false, 0, 0),
            e("tiny", false, 10, 0),
            e("huge", false, 2 << 30, 0),
            e("tiny2", false, 100, 0),
        ];
        let order = sort_order(&v, SortSpec::default(), &cx());
        let (rows, groups) = build_rows(&v, &order, GroupBy::Size, &[], 0);
        let labels: Vec<_> = groups.iter().map(|g| g.label.as_str()).collect();
        assert_eq!(
            labels,
            [
                "Folders",
                "Empty (0 KB)",
                "Tiny (0 - 16 KB)",
                "Huge (1 - 4 GB)"
            ]
        );
        assert_eq!(groups[2].count, 2);
        assert_eq!(rows.len(), 5 + 4);
        assert_eq!(rows[0], Row::Header(0));
        // Collapse "Tiny": its two items disappear, header stays.
        let (rows, groups) = build_rows(
            &v,
            &order,
            GroupBy::Size,
            &["Tiny (0 - 16 KB)".to_string()],
            0,
        );
        assert_eq!(rows.len(), 3 + 4);
        assert!(groups[2].collapsed);
    }

    #[test]
    fn grouping_by_type_and_date() {
        let v = vec![
            e("a.png", false, 1, 0),
            e("b.txt", false, 1, 0),
            e("c.png", false, 1, 0),
            e("f", true, 0, 0),
        ];
        let order = sort_order(&v, SortSpec::default(), &cx());
        let (rows, groups) = build_rows(&v, &order, GroupBy::Type, &[], 0);
        let labels: Vec<_> = groups.iter().map(|g| g.label.as_str()).collect();
        assert_eq!(labels, ["File folder", "PNG image", "Text Document"]);
        assert_eq!(rows[2], Row::Header(1));

        // Date buckets relative to a fixed "now" (UTC offset 0):
        // 2026-12-12 is a Saturday.
        let now = crate::util::days_from_civil(2026, 12, 12) * 86_400 + 12 * 3600;
        let day = 86_400;
        assert_eq!(date_bucket(now - 60, now, 0).1, "Today");
        assert_eq!(date_bucket(now - day, now, 0).1, "Yesterday");
        assert_eq!(date_bucket(now - 4 * day, now, 0).1, "Earlier this week");
        assert_eq!(date_bucket(now - 7 * day, now, 0).1, "Last week");
        assert_eq!(date_bucket(now - 30 * day, now, 0).1, "Last month");
        assert_eq!(date_bucket(now - 200 * day, now, 0).1, "Earlier this year");
        assert_eq!(date_bucket(now - 400 * day, now, 0).1, "A long time ago");
    }

    #[test]
    fn selection_bitset() {
        let mut s = Selection::with_len(130);
        s.set(0, true);
        s.set(64, true);
        s.set(129, true);
        s.set(129, true);
        assert_eq!(s.len(), 3);
        assert_eq!(s.iter().collect::<Vec<_>>(), [0, 64, 129]);
        s.toggle(64);
        assert!(!s.contains(64));
        assert_eq!(s.len(), 2);
        s.clear();
        assert!(s.is_empty());
    }

    #[test]
    fn ext_and_stem() {
        assert_eq!(ext_of("a.tar.gz"), "gz");
        assert_eq!(ext_of(".bashrc"), "");
        assert_eq!(stem_of("photo.JPG"), "photo");
        assert_eq!(kind_of_ext("JPG"), Kind::Image);
    }
}
