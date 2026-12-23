//! Streaming filename search over `ignore::WalkParallel`.
//!
//! Each walker thread buffers its hits and flushes them in small batches
//! (quickly for the first results, then every ~40 ms). Counters are shared
//! atomics the UI reads directly. Only directory metadata is touched: file
//! contents are never read, so cloud placeholders are never downloaded.

use crate::jobs::Cancel;
use crate::model::{Entry, Kind, flags};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};

pub const MAX_RESULTS: u64 = 50_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
pub enum KindFilter {
    #[default]
    Any,
    Folder,
    Image,
    Video,
    Audio,
    Document,
    Code,
    Archive,
}

impl KindFilter {
    pub const ALL: [KindFilter; 8] = [
        KindFilter::Any,
        KindFilter::Folder,
        KindFilter::Image,
        KindFilter::Video,
        KindFilter::Audio,
        KindFilter::Document,
        KindFilter::Code,
        KindFilter::Archive,
    ];
    pub fn label(self) -> &'static str {
        match self {
            KindFilter::Any => "Any type",
            KindFilter::Folder => "Folders",
            KindFilter::Image => "Images",
            KindFilter::Video => "Videos",
            KindFilter::Audio => "Music",
            KindFilter::Document => "Documents",
            KindFilter::Code => "Code",
            KindFilter::Archive => "Archives",
        }
    }
    pub fn accepts(self, k: Kind) -> bool {
        match self {
            KindFilter::Any => true,
            KindFilter::Folder => k == Kind::Folder,
            KindFilter::Image => k == Kind::Image,
            KindFilter::Video => k == Kind::Video,
            KindFilter::Audio => k == Kind::Audio,
            KindFilter::Document => k == Kind::Document,
            KindFilter::Code => k == Kind::Code,
            KindFilter::Archive => k == Kind::Archive,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
pub enum DateFilter {
    #[default]
    Any,
    Today,
    Week,
    Month,
    Year,
}

impl DateFilter {
    pub const ALL: [DateFilter; 5] = [
        DateFilter::Any,
        DateFilter::Today,
        DateFilter::Week,
        DateFilter::Month,
        DateFilter::Year,
    ];
    pub fn label(self) -> &'static str {
        match self {
            DateFilter::Any => "Any date",
            DateFilter::Today => "Today",
            DateFilter::Week => "Last 7 days",
            DateFilter::Month => "Last 30 days",
            DateFilter::Year => "Last year",
        }
    }
    /// Oldest accepted mtime, relative to `now`.
    pub fn since(self, now: i64) -> Option<i64> {
        let day = 86_400;
        match self {
            DateFilter::Any => None,
            DateFilter::Today => {
                let off = crate::util::local_offset_secs(now);
                Some((now + off).div_euclid(day) * day - off)
            }
            DateFilter::Week => Some(now - 7 * day),
            DateFilter::Month => Some(now - 30 * day),
            DateFilter::Year => Some(now - 365 * day),
        }
    }
}

/// Name matcher: case-insensitive substring by default, `*`/`?` globs,
/// or fuzzy subsequence with a relevance score.
#[derive(Clone, Debug)]
pub enum Matcher {
    All,
    Substring(Vec<String>),
    Glob(Vec<char>),
    Fuzzy(Vec<char>),
}

impl Matcher {
    pub fn new(text: &str, fuzzy: bool) -> Self {
        let t = text.trim().to_lowercase();
        if t.is_empty() {
            Matcher::All
        } else if t.contains('*') || t.contains('?') {
            Matcher::Glob(t.chars().collect())
        } else if fuzzy {
            Matcher::Fuzzy(t.chars().filter(|c| !c.is_whitespace()).collect())
        } else {
            // Space-separated words must all appear (any order).
            // "Quoted words" stay together.
            let mut words = Vec::new();
            for (i, part) in t.split('"').enumerate() {
                if i % 2 == 1 && !part.trim().is_empty() {
                    words.push(part.to_string());
                } else {
                    words.extend(part.split_whitespace().map(str::to_string));
                }
            }
            if words.is_empty() {
                return Matcher::All;
            }
            Matcher::Substring(words)
        }
    }

    /// `Some(score)` when `name` matches; higher is more relevant.
    pub fn score(&self, name: &str) -> Option<u16> {
        match self {
            Matcher::All => Some(0),
            Matcher::Substring(words) => {
                let lower = lowercase(name);
                let mut score = 0u16;
                for w in words {
                    let pos = lower.find(w.as_str())?;
                    score = score.saturating_add(if pos == 0 { 200 } else { 100 });
                }
                if words.len() == 1 && lower.len() == words[0].len() {
                    score = score.saturating_add(500);
                }
                Some(score)
            }
            Matcher::Glob(p) => {
                let n: Vec<char> = lowercase(name).chars().collect();
                glob_match(p, &n).then_some(100)
            }
            Matcher::Fuzzy(p) => fuzzy_score(p, &lowercase(name)),
        }
    }
}

fn lowercase(s: &str) -> std::borrow::Cow<'_, str> {
    if s.bytes().any(|b| b.is_ascii_uppercase() || b >= 0x80) {
        std::borrow::Cow::Owned(s.to_lowercase())
    } else {
        std::borrow::Cow::Borrowed(s)
    }
}

/// Wildcard match (`*` any run, `?` one char), iterative with backtracking.
pub fn glob_match(p: &[char], s: &[char]) -> bool {
    let (mut pi, mut si) = (0, 0);
    let (mut star, mut mark) = (usize::MAX, 0);
    while si < s.len() {
        if pi < p.len() && (p[pi] == '?' || p[pi] == s[si]) {
            pi += 1;
            si += 1;
        } else if pi < p.len() && p[pi] == '*' {
            star = pi;
            mark = si;
            pi += 1;
        } else if star != usize::MAX {
            pi = star + 1;
            mark += 1;
            si = mark;
        } else {
            return false;
        }
    }
    while pi < p.len() && p[pi] == '*' {
        pi += 1;
    }
    pi == p.len()
}

/// Fuzzy subsequence score: rewards consecutive runs and word starts,
/// penalises gaps. `None` if not all pattern chars appear in order.
pub fn fuzzy_score(p: &[char], name: &str) -> Option<u16> {
    let s: Vec<char> = name.chars().collect();
    let mut score: i32 = 0;
    let mut si = 0;
    let mut prev_match: Option<usize> = None;
    for &pc in p {
        let mut found = None;
        while si < s.len() {
            if s[si] == pc {
                found = Some(si);
                si += 1;
                break;
            }
            si += 1;
        }
        let idx = found?;
        score += 10;
        if prev_match == Some(idx.wrapping_sub(1)) {
            score += 15; // consecutive
        }
        if idx == 0 || matches!(s[idx - 1], ' ' | '_' | '-' | '.' | '(' | '[') {
            score += 12; // word start
        }
        if let Some(pm) = prev_match {
            score -= ((idx - pm - 1) as i32).min(10);
        }
        prev_match = Some(idx);
    }
    // Shorter names rank slightly higher.
    score -= (s.len() as i32 / 8).min(10);
    Some(score.clamp(1, u16::MAX as i32) as u16)
}

#[derive(Clone, Debug)]
pub struct Query {
    pub text: String,
    pub fuzzy: bool,
    pub kind: KindFilter,
    pub min_size: Option<u64>,
    pub max_size: Option<u64>,
    pub date: DateFilter,
    pub include_hidden: bool,
    /// Treat every file as a cloud placeholder (Google Drive volume).
    pub cloud_volume: bool,
    /// Whole-drive search may use the NTFS index (Windows, admin).
    pub instant: bool,
    /// `ext:pdf,docx` (lowercase, no dot). Empty = any.
    pub exts: Vec<String>,
    /// `type:file`: files only.
    pub files_only: bool,
    /// `modified:>2024-01-01` / `modified:<…` (unix seconds).
    pub modified_after: Option<i64>,
    pub modified_before: Option<i64>,
}

impl Query {
    pub fn new(text: &str) -> Self {
        Self {
            text: text.to_string(),
            fuzzy: false,
            kind: KindFilter::Any,
            min_size: None,
            max_size: None,
            date: DateFilter::Any,
            include_hidden: false,
            cloud_volume: false,
            instant: false,
            exts: Vec::new(),
            files_only: false,
            modified_after: None,
            modified_before: None,
        }
    }

    /// Pull filter words out of the search text (`ext:`, `type:`, `size:`,
    /// `modified:`) into the query; the rest stays the name to match.
    /// Unknown or malformed filters are left in the text, unchanged.
    pub fn apply_filters(&mut self) {
        let mut rest: Vec<&str> = Vec::new();
        let text = std::mem::take(&mut self.text);
        for word in text.split_whitespace() {
            let Some((key, val)) = word.split_once(':') else {
                rest.push(word);
                continue;
            };
            let ok = match key.to_ascii_lowercase().as_str() {
                "ext" => {
                    let v: Vec<String> = val
                        .split(',')
                        .map(|e| e.trim_start_matches('.').to_ascii_lowercase())
                        .filter(|e| !e.is_empty())
                        .collect();
                    let any = !v.is_empty();
                    self.exts.extend(v);
                    any
                }
                "type" | "kind" => self.set_kind(val),
                "size" => self.set_size(val),
                "modified" | "date" => self.set_modified(val),
                _ => false,
            };
            if !ok {
                rest.push(word);
            }
        }
        self.text = rest.join(" ");
    }

    fn set_kind(&mut self, v: &str) -> bool {
        self.kind = match v.to_ascii_lowercase().trim_end_matches('s') {
            "folder" | "dir" | "directory" => KindFilter::Folder,
            "image" | "picture" | "photo" => KindFilter::Image,
            "video" | "movie" => KindFilter::Video,
            "audio" | "music" | "song" => KindFilter::Audio,
            "doc" | "document" => KindFilter::Document,
            "code" | "source" => KindFilter::Code,
            "archive" | "zip" => KindFilter::Archive,
            "file" => {
                self.files_only = true;
                return true;
            }
            _ => return false,
        };
        true
    }

    fn set_size(&mut self, v: &str) -> bool {
        if let Some((a, b)) = v.split_once("..") {
            return match (parse_size(a), parse_size(b)) {
                (Some(a), Some(b)) => {
                    self.min_size = Some(a);
                    self.max_size = Some(b);
                    true
                }
                _ => false,
            };
        }
        if let Some(n) = v
            .strip_prefix(">=")
            .or_else(|| v.strip_prefix('>'))
            .and_then(parse_size)
        {
            self.min_size = Some(n);
            return true;
        }
        if let Some(n) = v
            .strip_prefix("<=")
            .or_else(|| v.strip_prefix('<'))
            .and_then(parse_size)
        {
            self.max_size = Some(n);
            return true;
        }
        false
    }

    fn set_modified(&mut self, v: &str) -> bool {
        let lower = v.to_ascii_lowercase();
        let d = match lower
            .trim_start_matches("this-")
            .trim_start_matches("last-")
        {
            "today" => Some(DateFilter::Today),
            "week" => Some(DateFilter::Week),
            "month" => Some(DateFilter::Month),
            "year" => Some(DateFilter::Year),
            _ => None,
        };
        if let Some(d) = d {
            self.date = d;
            return true;
        }
        let local = |s: &str| parse_date(s).map(|t| t - crate::util::local_offset_secs(t));
        if let Some(t) = v.strip_prefix('>').and_then(local) {
            self.modified_after = Some(t);
            return true;
        }
        if let Some(t) = v.strip_prefix('<').and_then(local) {
            self.modified_before = Some(t);
            return true;
        }
        false
    }

    /// Size/date/kind filters (name already matched).
    pub fn accepts(&self, e: &Entry, since: Option<i64>) -> bool {
        if !self.kind.accepts(e.kind()) {
            return false;
        }
        if (self.files_only || !self.exts.is_empty()) && e.is_dir() {
            return false;
        }
        if !self.exts.is_empty() && !self.exts.iter().any(|x| e.ext().eq_ignore_ascii_case(x)) {
            return false;
        }
        if self.modified_after.is_some_and(|t| e.mtime < t)
            || self.modified_before.is_some_and(|t| e.mtime >= t)
        {
            return false;
        }
        if !e.is_dir() {
            if self.min_size.is_some_and(|m| e.size < m)
                || self.max_size.is_some_and(|m| e.size > m)
            {
                return false;
            }
        } else if self.min_size.is_some() || self.max_size.is_some() {
            return false;
        }
        if let Some(s) = since
            && e.mtime < s
        {
            return false;
        }
        true
    }
}

/// "100MB", "1.5gb", "500k", "42" (bytes).
pub fn parse_size(s: &str) -> Option<u64> {
    let s = s.trim().to_ascii_lowercase();
    let split = s
        .find(|c: char| !(c.is_ascii_digit() || c == '.'))
        .unwrap_or(s.len());
    let (num, unit) = s.split_at(split);
    let n: f64 = num.parse().ok()?;
    let mul: f64 = match unit.trim_end_matches('b') {
        "" => 1.0,
        "k" => 1024.0,
        "m" => 1024.0 * 1024.0,
        "g" => 1024.0 * 1024.0 * 1024.0,
        "t" => 1024f64.powi(4),
        _ => return None,
    };
    (n >= 0.0).then_some((n * mul) as u64)
}

/// "2024-01-31" → seconds since the epoch at 00:00 UTC.
pub fn parse_date(s: &str) -> Option<i64> {
    let mut it = s.split('-');
    let y: i64 = it.next()?.parse().ok()?;
    let m: i64 = it.next()?.parse().ok()?;
    let d: i64 = it.next()?.parse().ok()?;
    if it.next().is_some() || !(1..=12).contains(&m) || !(1..=31).contains(&d) {
        return None;
    }
    // Days from civil (Howard Hinnant's algorithm).
    let y2 = if m <= 2 { y - 1 } else { y };
    let era = y2.div_euclid(400);
    let yoe = y2 - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    Some((era * 146_097 + doe - 719_468) * 86_400)
}

#[derive(Default, Debug)]
pub struct Stats {
    pub scanned: AtomicU64,
    pub matches: AtomicU64,
    pub truncated: AtomicBool,
}

pub struct Hit {
    pub parent: Box<str>,
    pub entry: Entry,
    pub score: u16,
    /// Content search: the matching line.
    pub line: Option<Box<str>>,
}

pub enum SearchEvent {
    Batch(Vec<Hit>),
    Done { ms: u64, error: Option<String> },
}

/// Per-thread hit buffer that flushes on size/time and when dropped.
pub(crate) struct Buf<F: Fn(SearchEvent) -> bool> {
    hits: Vec<Hit>,
    last: Instant,
    sent_any: bool,
    send: Arc<F>,
}

impl<F: Fn(SearchEvent) -> bool> Buf<F> {
    pub(crate) fn new(send: Arc<F>) -> Self {
        Self {
            hits: Vec::new(),
            last: Instant::now(),
            sent_any: false,
            send,
        }
    }

    pub(crate) fn push(&mut self, h: Hit) {
        self.hits.push(h);
        // First result goes out immediately so it shows in well under 200 ms.
        let due = !self.sent_any
            || self.last.elapsed() > Duration::from_millis(40)
            || self.hits.len() >= 512;
        if due {
            self.flush();
        }
    }
    fn flush(&mut self) {
        if !self.hits.is_empty() {
            (self.send)(SearchEvent::Batch(std::mem::take(&mut self.hits)));
            self.sent_any = true;
        }
        self.last = Instant::now();
    }
}

impl<F: Fn(SearchEvent) -> bool> Drop for Buf<F> {
    fn drop(&mut self) {
        self.flush();
    }
}

/// Build a compact entry from an `ignore` dir entry (metadata only).
pub fn entry_from(de: &ignore::DirEntry, cloud_volume: bool) -> Option<Entry> {
    let name = de.file_name().to_string_lossy().into_owned();
    let md = de.metadata().ok();
    let mut f = match &md {
        Some(md) => crate::fs::list::flags_from_meta(&name, md, false),
        None => flags::ERR,
    };
    if de.file_type().is_some_and(|t| t.is_dir()) {
        f |= flags::DIR;
    }
    if cloud_volume && f & flags::DIR == 0 {
        f |= flags::CLOUD;
    }
    Some(Entry {
        size: if f & flags::DIR != 0 {
            0
        } else {
            md.as_ref().map_or(0, |m| m.len())
        },
        mtime: md.as_ref().map_or(i64::MIN, crate::fs::list::mtime_of),
        name: name.into_boxed_str(),
        dir: 0,
        flags: f,
    })
}

pub fn walker(root: &Path, include_hidden: bool) -> ignore::WalkParallel {
    let threads = std::thread::available_parallelism()
        .map_or(4, |n| n.get())
        .clamp(2, 12);
    ignore::WalkBuilder::new(root)
        .hidden(!include_hidden)
        .ignore(false)
        .git_ignore(false)
        .git_global(false)
        .git_exclude(false)
        .parents(false)
        .follow_links(false)
        .threads(threads)
        .build_parallel()
}

/// Run a filename search synchronously (call from a worker thread).
pub fn run<F>(root: &Path, q: &Query, cancel: &Cancel, stats: &Arc<Stats>, send: F)
where
    F: Fn(SearchEvent) -> bool + Send + Sync + 'static,
{
    let t0 = Instant::now();
    let matcher = Arc::new(Matcher::new(&q.text, q.fuzzy));
    let since = q.date.since(crate::util::now_secs());
    let send = Arc::new(send);
    #[cfg(windows)]
    if q.instant
        && root.parent().is_none()
        && crate::platform::windows::mft::search(root, q, &matcher, cancel, stats, &*send).is_some()
    {
        if !cancel.is_cancelled() {
            send(SearchEvent::Done {
                ms: t0.elapsed().as_millis() as u64,
                error: None,
            });
        }
        return;
    }
    let q = Arc::new(q.clone());
    walker(root, q.include_hidden).run(|| {
        let mut buf = Buf::new(Arc::clone(&send));
        let matcher = Arc::clone(&matcher);
        let stats = Arc::clone(stats);
        let cancel = cancel.clone();
        let q = Arc::clone(&q);
        Box::new(move |res| {
            if cancel.is_cancelled() {
                return ignore::WalkState::Quit;
            }
            let Ok(de) = res else {
                return ignore::WalkState::Continue;
            };
            if de.depth() == 0 {
                return ignore::WalkState::Continue;
            }
            stats.scanned.fetch_add(1, Ordering::Relaxed);
            let name = de.file_name().to_string_lossy();
            let Some(score) = matcher.score(&name) else {
                return ignore::WalkState::Continue;
            };
            let Some(entry) = entry_from(&de, q.cloud_volume) else {
                return ignore::WalkState::Continue;
            };
            if !q.accepts(&entry, since) {
                return ignore::WalkState::Continue;
            }
            let n = stats.matches.fetch_add(1, Ordering::Relaxed) + 1;
            if n > MAX_RESULTS {
                stats.truncated.store(true, Ordering::Relaxed);
                stats.matches.store(MAX_RESULTS, Ordering::Relaxed);
                return ignore::WalkState::Quit;
            }
            let parent = de
                .path()
                .parent()
                .map(|p| p.to_string_lossy().into_owned())
                .unwrap_or_default()
                .into_boxed_str();
            buf.push(Hit {
                parent,
                entry,
                score,
                line: None,
            });
            ignore::WalkState::Continue
        })
    });
    if !cancel.is_cancelled() {
        send(SearchEvent::Done {
            ms: t0.elapsed().as_millis() as u64,
            error: None,
        });
    }
}

pub fn spawn<F>(root: PathBuf, q: Query, cancel: Cancel, stats: Arc<Stats>, send: F)
where
    F: Fn(SearchEvent) -> bool + Send + Sync + 'static,
{
    let _ = std::thread::Builder::new()
        .name("search".into())
        .spawn(move || run(&root, &q, &cancel, &stats, send));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filter_words() {
        let mut q = Query::new("report ext:pdf,.DOCX size:>1.5MB modified:>2024-01-01 type:file");
        q.apply_filters();
        assert_eq!(q.text, "report");
        assert_eq!(q.exts, vec!["pdf", "docx"]);
        assert_eq!(q.min_size, Some((1.5 * 1024.0 * 1024.0) as u64));
        assert!(q.files_only);
        assert!(q.modified_after.is_some());
        let mut q = Query::new("size:10mb..1gb modified:this-week type:images");
        q.apply_filters();
        assert_eq!(q.text, "");
        assert_eq!((q.min_size, q.max_size), (Some(10 << 20), Some(1 << 30)));
        assert_eq!(q.date, DateFilter::Week);
        assert_eq!(q.kind, KindFilter::Image);
        // Unknown filters and URLs stay in the text.
        let mut q = Query::new("http://x foo:bar size:huge");
        q.apply_filters();
        assert_eq!(q.text, "http://x foo:bar size:huge");
    }

    #[test]
    fn dates_and_sizes() {
        assert_eq!(parse_date("1970-01-01"), Some(0));
        assert_eq!(parse_date("2000-03-01"), Some(951_868_800));
        assert_eq!(parse_date("2024-13-01"), None);
        assert_eq!(parse_size("500k"), Some(512_000));
        assert_eq!(parse_size("2GB"), Some(2 << 30));
        assert_eq!(parse_size("7"), Some(7));
        assert_eq!(parse_size("x"), None);
    }
    use std::sync::Mutex;

    #[test]
    fn substring_and_words() {
        let m = Matcher::new("Report", false);
        assert!(m.score("annual-report.PDF").is_some());
        assert!(m.score("summary.txt").is_none());
        let m = Matcher::new("2024 tax", false);
        assert!(m.score("Tax return 2024.pdf").is_some());
        assert!(m.score("tax 2023.pdf").is_none());
        let m = Matcher::new("\"tax return\" 2024", false);
        assert!(m.score("Tax return 2024.pdf").is_some());
        assert!(m.score("return tax 2024.pdf").is_none());
        assert!(Matcher::new("ÜBER", false).score("über-cool.txt").is_some());
        // Exact name ranks above prefix ranks above inner match.
        let m = Matcher::new("notes", false);
        assert!(m.score("notes").unwrap() > m.score("notes.txt").unwrap());
        assert!(m.score("notes.txt").unwrap() > m.score("my notes.txt").unwrap());
    }

    #[test]
    fn globs() {
        let m = Matcher::new("*.RS", false);
        assert!(m.score("main.rs").is_some());
        assert!(m.score("main.rsx").is_none());
        let m = Matcher::new("img_??.jpg", false);
        assert!(m.score("IMG_01.jpg").is_some());
        assert!(m.score("IMG_001.jpg").is_none());
        assert!(glob_match(&['*'], &[]));
        assert!(glob_match(
            &"a*b*c".chars().collect::<Vec<_>>(),
            &"axxbyyc".chars().collect::<Vec<_>>()
        ));
    }

    #[test]
    fn fuzzy_ranking() {
        let m = Matcher::new("mnrs", true);
        assert!(m.score("main.rs").is_some());
        assert!(m.score("readme.md").is_none());
        let m = Matcher::new("bud", true);
        let a = m.score("budget.xlsx").unwrap();
        let b = m.score("big_useless_document.txt").unwrap();
        assert!(a > b, "consecutive prefix beats scattered ({a} vs {b})");
    }

    #[test]
    fn filters() {
        let mut q = Query::new("");
        q.kind = KindFilter::Image;
        let img = Entry {
            name: "a.png".into(),
            size: 5000,
            mtime: 100,
            dir: 0,
            flags: 0,
        };
        let dir = Entry {
            name: "pics".into(),
            size: 0,
            mtime: 100,
            dir: 0,
            flags: flags::DIR,
        };
        assert!(q.accepts(&img, None));
        assert!(!q.accepts(&dir, None));
        q.kind = KindFilter::Any;
        q.min_size = Some(10_000);
        assert!(!q.accepts(&img, None));
        assert!(!q.accepts(&dir, None), "size filter excludes folders");
        q.min_size = None;
        assert!(!q.accepts(&img, Some(200)), "too old");
        assert!(q.accepts(&img, Some(50)));
    }

    #[test]
    fn streams_results_and_cancels() {
        let d = crate::fs::paths::test_dir("search");
        for i in 0..200 {
            let sub = d.join(format!("dir{}", i % 10));
            std::fs::create_dir_all(&sub).unwrap();
            std::fs::write(sub.join(format!("file{i}.txt")), b"x").unwrap();
            std::fs::write(sub.join(format!("other{i}.log")), b"y").unwrap();
        }
        let got = Arc::new(Mutex::new(Vec::new()));
        let done = Arc::new(AtomicBool::new(false));
        let stats = Arc::new(Stats::default());
        let (g, dn) = (got.clone(), done.clone());
        run(
            &d,
            &Query::new("*.txt"),
            &Cancel::new(),
            &stats,
            move |ev| {
                match ev {
                    SearchEvent::Batch(b) => g
                        .lock()
                        .unwrap()
                        .extend(b.into_iter().map(|h| h.entry.name)),
                    SearchEvent::Done { .. } => dn.store(true, Ordering::Relaxed),
                }
                true
            },
        );
        assert!(done.load(Ordering::Relaxed));
        assert_eq!(got.lock().unwrap().len(), 200);
        assert_eq!(stats.matches.load(Ordering::Relaxed), 200);
        assert!(stats.scanned.load(Ordering::Relaxed) >= 410);

        // Cancelled before start: nothing, and no Done.
        let c = Cancel::new();
        c.cancel();
        let n = Arc::new(AtomicU64::new(0));
        let n2 = n.clone();
        run(
            &d,
            &Query::new(""),
            &c,
            &Arc::new(Stats::default()),
            move |_| {
                n2.fetch_add(1, Ordering::Relaxed);
                true
            },
        );
        assert_eq!(n.load(Ordering::Relaxed), 0);
        std::fs::remove_dir_all(&d).unwrap();
    }
}
