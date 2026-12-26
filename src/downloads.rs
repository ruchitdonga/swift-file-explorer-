//! The download manager (off by default).
//!
//! The transfers are done by the system's `curl`, one process per
//! connection. Swift reads each one's output and writes it to its place in a
//! single partial file, so a big file comes over several connections and
//! nothing has to be joined afterwards. The list is kept in
//! `downloads.json`, so paused downloads go on after a restart.

use serde::{Deserialize, Serialize};
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering::Relaxed};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

/// Another connection takes over half of a part only when both halves are
/// at least this big.
const MIN_PART: u64 = 1 << 20;
const TRIES: u32 = 6;
const EXT: &str = "swiftpart";

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// Bytes `start..end` of the file; the first `done` of them are on disk.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Part {
    start: u64,
    /// `u64::MAX` while the size isn't known.
    end: u64,
    done: u64,
    #[serde(skip)]
    busy: bool,
}

impl Part {
    fn left(&self) -> u64 {
        self.end - self.start - self.done
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub enum State {
    #[default]
    Waiting,
    Active,
    Paused,
    Done,
    Failed(String),
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Item {
    pub id: u64,
    pub url: String,
    pub dir: PathBuf,
    /// Shown name; the real one once the server has answered.
    pub name: String,
    pub total: Option<u64>,
    pub state: State,
    /// The finished file.
    pub file: Option<PathBuf>,
    part_file: Option<PathBuf>,
    parts: Vec<Part>,
    /// The server can send pieces (so: several connections, and resuming).
    ranges: bool,
    /// ETag or date: is it still the same file when we go on?
    tag: String,
}

impl Item {
    pub fn got(&self) -> u64 {
        if self.state == State::Done {
            return self.total.unwrap_or(0);
        }
        self.parts.iter().map(|p| p.done).sum()
    }
    pub fn connections(&self) -> usize {
        self.parts.iter().filter(|p| p.busy).count()
    }
    /// Pausing keeps what's there.
    pub fn can_resume(&self) -> bool {
        self.ranges || self.parts.is_empty()
    }
    fn forget_progress(&mut self) {
        self.parts.clear();
        self.total = None;
        self.ranges = false;
        self.tag.clear();
    }
}

pub struct Job {
    item: Mutex<Item>,
    stop: AtomicBool,
    /// A thread is working on it.
    running: AtomicBool,
    kids: Mutex<Vec<Child>>,
}

impl Job {
    fn new(mut item: Item) -> Self {
        for p in &mut item.parts {
            p.busy = false;
        }
        Self {
            item: Mutex::new(item),
            stop: AtomicBool::new(false),
            running: AtomicBool::new(false),
            kids: Mutex::default(),
        }
    }
    pub fn get(&self) -> Item {
        lock(&self.item).clone()
    }
    fn halt(&self) {
        self.stop.store(true, Relaxed);
        for k in lock(&self.kids).iter_mut() {
            let _ = k.kill();
        }
    }
}

/// Shares one speed limit between all connections.
#[derive(Default)]
struct Limit {
    /// Bytes per second, 0 = none.
    rate: AtomicU64,
    next: Mutex<Option<Instant>>,
}

impl Limit {
    fn pass(&self, n: usize, stop: &AtomicBool) {
        let rate = self.rate.load(Relaxed);
        if rate == 0 {
            return;
        }
        let until = {
            let mut next = lock(&self.next);
            let t = next.map_or_else(Instant::now, |t| t.max(Instant::now()))
                + Duration::from_secs_f64(n as f64 / rate as f64);
            *next = Some(t);
            t
        };
        while !stop.load(Relaxed) {
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() {
                break;
            }
            std::thread::sleep(left.min(Duration::from_millis(100)));
        }
    }
}

type Notify = Box<dyn Fn(Option<Item>) + Send + Sync>;

struct Shared {
    jobs: Mutex<Vec<Arc<Job>>>,
    limit: Limit,
    connections: AtomicUsize,
    at_once: AtomicUsize,
    closed: AtomicBool,
    store: PathBuf,
    curl: PathBuf,
    /// Something ended (with the finished or failed item).
    notify: Notify,
}

impl Shared {
    fn save(&self) {
        let list: Vec<Item> = lock(&self.jobs).iter().map(|j| j.get()).collect();
        let Ok(text) = serde_json::to_string_pretty(&list) else {
            return;
        };
        static ONE: Mutex<()> = Mutex::new(());
        let _one = lock(&ONE);
        let tmp = self.store.with_extension("json.tmp");
        if std::fs::write(&tmp, text).is_ok() {
            let _ = std::fs::rename(&tmp, &self.store);
        }
    }
}

/// All downloads. Only one Swift window has one at a time.
pub struct Manager {
    shared: Arc<Shared>,
    _lock: std::fs::File,
}

impl Manager {
    /// `Ok(None)`: another Swift window is looking after the downloads.
    pub fn open(
        dir: &Path,
        notify: impl Fn(Option<Item>) + Send + Sync + 'static,
    ) -> Result<Option<Self>, String> {
        let curl = find_curl().ok_or("curl was not found. Windows 10 and 11 come with it")?;
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        let file = std::fs::File::create(dir.join("downloads.lock")).map_err(|e| e.to_string())?;
        match file.try_lock() {
            Ok(()) => {}
            Err(std::fs::TryLockError::WouldBlock) => return Ok(None),
            Err(e) => return Err(e.to_string()),
        }
        let store = dir.join("downloads.json");
        let mut list: Vec<Item> = std::fs::read_to_string(&store)
            .ok()
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or_default();
        for i in &mut list {
            // It was going on when Swift closed.
            if i.state == State::Active {
                i.state = State::Waiting;
            }
        }
        Ok(Some(Self {
            shared: Arc::new(Shared {
                jobs: Mutex::new(list.into_iter().map(|i| Arc::new(Job::new(i))).collect()),
                limit: Limit::default(),
                connections: AtomicUsize::new(8),
                at_once: AtomicUsize::new(3),
                closed: AtomicBool::new(false),
                store,
                curl,
                notify: Box::new(notify),
            }),
            _lock: file,
        }))
    }

    pub fn configure(&self, connections: usize, at_once: usize, limit_kb: u64) {
        self.shared
            .connections
            .store(connections.clamp(1, 16), Relaxed);
        self.shared.at_once.store(at_once.clamp(1, 10), Relaxed);
        self.shared.limit.rate.store(limit_kb * 1024, Relaxed);
    }

    pub fn items(&self) -> Vec<Item> {
        lock(&self.shared.jobs).iter().map(|j| j.get()).collect()
    }

    /// Queue a link. An error when it isn't a web link.
    pub fn add(&self, url: &str, dir: &Path) -> Result<u64, String> {
        let url = web_link(url).ok_or("That isn't a web link (http or https)")?;
        let id = {
            let mut jobs = lock(&self.shared.jobs);
            let id = jobs.iter().map(|j| lock(&j.item).id).max().unwrap_or(0) + 1;
            jobs.push(Arc::new(Job::new(Item {
                id,
                name: name_from_url(&url).unwrap_or_else(|| "download".into()),
                url,
                dir: dir.to_path_buf(),
                ..Default::default()
            })));
            id
        };
        self.shared.save();
        Ok(id)
    }

    fn job(&self, id: u64) -> Option<Arc<Job>> {
        lock(&self.shared.jobs)
            .iter()
            .find(|j| lock(&j.item).id == id)
            .cloned()
    }

    pub fn pause(&self, id: u64) {
        let Some(j) = self.job(id) else { return };
        {
            let mut i = lock(&j.item);
            if !matches!(i.state, State::Active | State::Waiting) {
                return;
            }
            i.state = State::Paused;
        }
        j.halt();
        self.shared.save();
    }

    /// Go on with a paused or failed download.
    pub fn resume(&self, id: u64) {
        let Some(j) = self.job(id) else { return };
        {
            let mut i = lock(&j.item);
            if matches!(i.state, State::Paused | State::Failed(_)) {
                i.state = State::Waiting;
            }
        }
        self.shared.save();
    }

    /// Take it off the list. A finished file stays; a partial one (Swift's
    /// own) is deleted.
    pub fn remove(&self, id: u64) {
        let Some(j) = self.job(id) else { return };
        j.halt();
        lock(&self.shared.jobs).retain(|x| !Arc::ptr_eq(x, &j));
        self.shared.save();
        let part = lock(&j.item).part_file.clone();
        if let Some(p) = part.filter(|p| p.extension().is_some_and(|e| e == EXT)) {
            let _ = std::thread::Builder::new()
                .name("download-remove".into())
                .spawn(move || {
                    // Windows can't delete it while a thread still has it open.
                    for _ in 0..50 {
                        if !j.running.load(Relaxed) {
                            break;
                        }
                        std::thread::sleep(Duration::from_millis(100));
                    }
                    let _ = std::fs::remove_file(p);
                });
        }
    }

    /// Start what's waiting, as far as the number at once allows.
    pub fn tick(&self) {
        start_waiting(&self.shared);
    }

    pub fn active(&self) -> usize {
        lock(&self.shared.jobs)
            .iter()
            .filter(|j| matches!(lock(&j.item).state, State::Active | State::Waiting))
            .count()
    }

    /// Swift closes: save where everything is, then stop.
    pub fn close(&self) {
        self.shared.closed.store(true, Relaxed);
        self.shared.save();
        for j in lock(&self.shared.jobs).iter() {
            j.halt();
        }
    }
}

fn start_waiting(sh: &Arc<Shared>) {
    let jobs = lock(&sh.jobs);
    if sh.closed.load(Relaxed) {
        return;
    }
    let mut active = jobs.iter().filter(|j| j.running.load(Relaxed)).count();
    for j in jobs.iter() {
        if active >= sh.at_once.load(Relaxed) {
            break;
        }
        // Still winding down after a pause: next time.
        if j.running.load(Relaxed) || lock(&j.item).state != State::Waiting {
            continue;
        }
        j.stop.store(false, Relaxed);
        j.running.store(true, Relaxed);
        lock(&j.item).state = State::Active;
        let (s, job) = (sh.clone(), j.clone());
        let ok = std::thread::Builder::new()
            .name("download".into())
            .spawn(move || run(&s, &job))
            .is_ok();
        if !ok {
            j.running.store(false, Relaxed);
            lock(&j.item).state = State::Failed("Could not start a thread".into());
        }
        active += 1;
    }
}

/// `http(s)://…` without anything that could confuse curl's config.
pub fn web_link(s: &str) -> Option<String> {
    let s = s.trim();
    let low = s.get(..8.min(s.len()))?.to_ascii_lowercase();
    let host = if low.starts_with("https://") {
        &s[8..]
    } else if low.starts_with("http://") {
        &s[7..]
    } else {
        return None;
    };
    let ok = host.starts_with(|c: char| c.is_alphanumeric() || c == '[')
        && !s.contains(|c: char| c.is_control() || c.is_whitespace());
    ok.then(|| s.to_string())
}

fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        let hex = (b[i] == b'%')
            .then(|| b.get(i + 1..i + 3))
            .flatten()
            .and_then(|h| std::str::from_utf8(h).ok())
            .and_then(|h| u8::from_str_radix(h, 16).ok());
        match hex {
            Some(v) => {
                out.push(v);
                i += 3;
            }
            None => {
                out.push(b[i]);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// A name that is safe on every system: no folders, no reserved names.
fn safe_name(s: &str) -> Option<String> {
    let last = s.rsplit(['/', '\\']).next()?;
    let mut n: String = last
        .chars()
        .map(|c| {
            if c.is_control() || "<>:\"|?*".contains(c) {
                '_'
            } else {
                c
            }
        })
        .collect();
    // Room for the ending of the partial file.
    while n.len() > 180 {
        let cut = crate::model::ext_of(&n).len();
        let at = n.len() - if cut < 20 { cut + 1 } else { 0 };
        let c = n[..at].char_indices().next_back()?.0;
        n.remove(c);
    }
    let n = n.trim().trim_end_matches(['.', ' ']).to_string();
    let stem = n.split('.').next()?.trim().to_ascii_uppercase();
    let device = ["CON", "PRN", "AUX", "NUL"].contains(&stem.as_str())
        || (stem.len() == 4
            && (stem.starts_with("COM") || stem.starts_with("LPT"))
            && stem.ends_with(|c: char| c.is_ascii_digit()));
    match n.as_str() {
        "" => None,
        _ if device => Some(format!("_{n}")),
        _ => Some(n),
    }
}

fn name_from_url(url: &str) -> Option<String> {
    let rest = url.split_once("://").map_or(url, |(_, r)| r);
    let path = rest.split(['?', '#']).next()?;
    let (_, last) = path.rsplit_once('/')?;
    safe_name(&percent_decode(last))
}

/// The name in a Content-Disposition header.
fn name_from_header(v: &str) -> Option<String> {
    let find = |key: &str| {
        // Not inside a quoted value: split at `;` outside quotes.
        let mut quoted = false;
        v.split(|c| {
            quoted ^= c == '"';
            c == ';' && !quoted
        })
        .filter_map(|p| p.split_once('='))
        .find(|(k, _)| k.trim().eq_ignore_ascii_case(key))
        .map(|(_, x)| x.trim().trim_matches('"').to_string())
    };
    if let Some(x) = find("filename*")
        && let Some((_, x)) = x.split_once("''")
        && let Some(n) = safe_name(&percent_decode(x))
    {
        return Some(n);
    }
    safe_name(&find("filename")?)
}

/// The last answer's status line and headers.
#[derive(Default, Debug, PartialEq)]
struct Head {
    status: u16,
    length: Option<u64>,
    /// Content-Range: first byte and full size.
    range: Option<(u64, Option<u64>)>,
    tag: String,
    name: Option<String>,
    /// Where redirects led to.
    location: Option<String>,
}

/// Read headers up to the start of the data, following redirects as curl
/// prints them. `None`: the output ended first.
fn read_head(r: &mut impl BufRead) -> Option<Head> {
    let mut h = Head::default();
    let mut date = String::new();
    let mut redirect = false;
    let mut budget = 256 * 1024u64;
    loop {
        let mut line = Vec::new();
        let n = r.by_ref().take(budget).read_until(b'\n', &mut line).ok()?;
        budget -= n as u64;
        if n == 0 || budget == 0 {
            return None;
        }
        let line = String::from_utf8_lossy(&line);
        let line = line.trim_end();
        if line.is_empty() {
            if (100..200).contains(&h.status) || (redirect && (300..400).contains(&h.status)) {
                continue;
            }
            if h.tag.is_empty() {
                h.tag = date;
            }
            return Some(h);
        }
        if line.starts_with("HTTP/") {
            h = Head {
                status: line.split(' ').nth(1)?.parse().ok()?,
                location: h.location.take(),
                ..Default::default()
            };
            date.clear();
            redirect = false;
            continue;
        }
        let Some((k, v)) = line.split_once(':') else {
            continue;
        };
        let v = v.trim();
        match k.to_ascii_lowercase().as_str() {
            "content-length" => h.length = v.parse().ok(),
            "content-range" => {
                h.range = v.strip_prefix("bytes ").and_then(|v| {
                    let (span, size) = v.split_once('/')?;
                    Some((span.split('-').next()?.parse().ok()?, size.parse().ok()))
                });
            }
            // Weak tags can't be used to go on with a file.
            "etag" if !v.starts_with("W/") => h.tag = v.to_string(),
            "last-modified" => date = v.to_string(),
            "content-disposition" => h.name = name_from_header(v),
            "location" => {
                redirect = true;
                h.location = Some(v.to_string());
            }
            _ => {}
        }
    }
}

enum Fail {
    /// Worth another try.
    Again(String),
    No(String),
    /// Paused or removed.
    Stopped,
}

fn no_space_or(e: &std::io::Error, what: &str) -> Fail {
    Fail::No(match e.kind() {
        std::io::ErrorKind::StorageFull => "The drive is full".into(),
        _ => format!("{what}: {e}"),
    })
}

/// Quote a value for curl's config on stdin.
fn quoted(s: &str) -> String {
    format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\""))
}

/// The whole of one download, on its own thread.
fn run(sh: &Arc<Shared>, job: &Arc<Job>) {
    let result = download(sh, job);
    lock(&job.kids).clear();
    let ended = {
        let mut i = lock(&job.item);
        for p in &mut i.parts {
            p.busy = false;
        }
        match result {
            Ok(file) => {
                i.name = file
                    .file_name()
                    .map_or_else(|| i.name.clone(), |n| n.to_string_lossy().into_owned());
                i.file = Some(file);
                i.part_file = None;
                i.parts.clear();
                i.state = State::Done;
                Some(i.clone())
            }
            // Pause and close set the state themselves.
            Err(Fail::Stopped) => None,
            Err(Fail::Again(e) | Fail::No(e)) => {
                i.state = State::Failed(e);
                Some(i.clone())
            }
        }
    };
    let closing = ended.is_none() && lock(&job.item).state == State::Active;
    job.running.store(false, Relaxed);
    if !closing {
        sh.save();
    }
    start_waiting(sh);
    (sh.notify)(ended);
}

fn download(sh: &Arc<Shared>, job: &Arc<Job>) -> Result<PathBuf, Fail> {
    {
        let mut i = lock(&job.item);
        // The partial file must be there and whole, or we start over.
        let ok = i.ranges
            && i.part_file
                .as_ref()
                .and_then(|p| std::fs::metadata(p).ok())
                .is_some_and(|m| Some(m.len()) == i.total);
        if !ok {
            i.forget_progress();
        }
        if i.parts.is_empty() {
            i.parts.push(Part {
                end: u64::MAX,
                ..Default::default()
            });
        }
    }
    let crew = Arc::new(Crew::default());
    let mut hands = vec![hire(sh, job, &crew)?];
    let mut saved = Instant::now();
    loop {
        std::thread::sleep(Duration::from_millis(if hands.len() == 1 {
            20
        } else {
            100
        }));
        // More connections once we know the server can send pieces.
        let more = {
            let i = lock(&job.item);
            i.ranges && i.total.is_some()
        };
        if more && hands.len() == 1 && !job.stop.load(Relaxed) && crew.working.load(Relaxed) > 0 {
            for _ in 1..sh.connections.load(Relaxed) {
                hands.extend(hire(sh, job, &crew));
            }
        }
        if crew.working.load(Relaxed) == 0 {
            break;
        }
        if saved.elapsed() > Duration::from_secs(3) {
            saved = Instant::now();
            sh.save();
        }
    }
    for h in hands {
        let _ = h.join();
    }
    if job.stop.load(Relaxed) {
        return Err(Fail::Stopped);
    }
    if let Some(e) = lock(&crew.error).take() {
        return Err(e);
    }
    let i = job.get();
    let part = i.part_file.ok_or(Fail::No("Nothing was received".into()))?;
    if i.parts.iter().any(|p| p.left() > 0) {
        return Err(Fail::Again("The download stopped early".into()));
    }
    // The name was free when we started; it may not be any more.
    let file = crate::fs::paths::unique_path(&i.dir, &i.name);
    std::fs::rename(&part, &file).map_err(|e| no_space_or(&e, "Could not name the file"))?;
    #[cfg(windows)]
    crate::platform::windows::mark_from_internet(&file);
    Ok(file)
}

/// The connections working on one download.
#[derive(Default)]
struct Crew {
    working: AtomicUsize,
    error: Mutex<Option<Fail>>,
}

fn hire(
    sh: &Arc<Shared>,
    job: &Arc<Job>,
    crew: &Arc<Crew>,
) -> Result<std::thread::JoinHandle<()>, Fail> {
    crew.working.fetch_add(1, Relaxed);
    let (sh, job, c) = (sh.clone(), job.clone(), crew.clone());
    std::thread::Builder::new()
        .name("download-part".into())
        .spawn(move || work(&sh, &job, &c))
        .map_err(|e| {
            crew.working.fetch_sub(1, Relaxed);
            Fail::No(e.to_string())
        })
}

/// A part nobody works on, or the second half of the biggest one.
fn take_part(i: &mut Item) -> Option<usize> {
    if let Some(k) = i.parts.iter().position(|p| !p.busy && p.left() > 0) {
        i.parts[k].busy = true;
        return Some(k);
    }
    if !i.ranges || i.total.is_none() {
        return None;
    }
    let big = i.parts.iter_mut().max_by_key(|p| p.left())?;
    let left = big.left();
    if left < 2 * MIN_PART {
        return None;
    }
    let mid = big.start + big.done + left / 2;
    let new = Part {
        start: mid,
        end: big.end,
        done: 0,
        busy: true,
    };
    big.end = mid;
    i.parts.push(new);
    Some(i.parts.len() - 1)
}

fn work(sh: &Shared, job: &Job, crew: &Crew) {
    let mut tries = 0;
    let next = || {
        (!job.stop.load(Relaxed))
            .then(|| take_part(&mut lock(&job.item)))
            .flatten()
    };
    while let Some(k) = next() {
        let before = lock(&job.item).parts[k].done;
        let r = fetch(sh, job, k);
        let moved = {
            let mut i = lock(&job.item);
            // `parts` can have been reset when the server can't resume.
            i.parts.get_mut(k).is_some_and(|p| {
                p.busy = false;
                p.done > before
            })
        };
        let e = match r {
            Ok(()) => {
                tries = 0;
                continue;
            }
            Err(Fail::Stopped) => break,
            Err(e) => e,
        };
        // Many servers allow only a few connections: the others go on.
        let left = crew
            .working
            .fetch_update(Relaxed, Relaxed, |n| (n > 1).then(|| n - 1));
        if left.is_ok() {
            return;
        }
        tries = if moved { 1 } else { tries + 1 };
        if matches!(e, Fail::No(_)) || tries >= TRIES {
            *lock(&crew.error) = Some(e);
            break;
        }
        let end = Instant::now() + Duration::from_secs(1 << (tries - 1));
        while Instant::now() < end && !job.stop.load(Relaxed) {
            std::thread::sleep(Duration::from_millis(100));
        }
    }
    crew.working.fetch_sub(1, Relaxed);
}

fn find_curl() -> Option<PathBuf> {
    let extra = [PathBuf::from(r"C:\Windows\System32")];
    crate::platform::which("curl", if cfg!(windows) { &extra } else { &[] })
}

/// curl, writing headers and data to stdout. The link goes through stdin
/// (`-K -`): it may be private, and other programs can see command lines.
fn curl_command(curl: &Path) -> Command {
    let mut cmd = Command::new(curl);
    // -q: without the user's own curl settings.
    cmd.args(["-q", "-sS", "-i", "-L", "-g", "-N", "--max-redirs", "20"])
        .args(["--proto", "=http,https", "--proto-redir", "=http,https"])
        .args(["--suppress-connect-headers", "--connect-timeout", "20"])
        .args(["--speed-limit", "1", "--speed-time", "45"])
        .args(["-A", "Mozilla/5.0 (compatible; Swift)", "-K", "-"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    cmd
}

/// Size of the file behind a link, when it can be had without the browser's
/// sign-in (Swift never sees cookies).
pub fn size_of(url: &str) -> Option<u64> {
    let url = web_link(url)?;
    let mut child = curl_command(&find_curl()?)
        .args(["--max-time", "15"])
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    if let Some(mut i) = child.stdin.take() {
        let _ = i.write_all(format!("url = {}\nrange = \"0-\"\n", quoted(&url)).as_bytes());
    }
    let h = child
        .stdout
        .take()
        .and_then(|o| read_head(&mut BufReader::new(o)));
    let _ = child.kill();
    let _ = child.wait();
    let h = h?;
    match h.status {
        206 => h.range?.1,
        200 => h.length,
        _ => None,
    }
}

/// Get part `k` over one connection.
fn fetch(sh: &Shared, job: &Job, k: usize) -> Result<(), Fail> {
    let (url, from, end, tag, fresh) = {
        let i = lock(&job.item);
        let p = &i.parts[k];
        let fresh = i.total.is_none();
        (i.url.clone(), p.start + p.done, p.end, i.tag.clone(), fresh)
    };
    let mut cfg = format!("url = {}\n", quoted(&url));
    if end == u64::MAX {
        cfg += &format!("range = \"{from}-\"\n");
    } else {
        cfg += &format!("range = \"{from}-{}\"\n", end - 1);
    }
    if from > 0 && !tag.is_empty() {
        cfg += &format!("header = {}\n", quoted(&format!("If-Range: {tag}")));
    }
    let mut cmd = curl_command(&sh.curl);
    let mut child = cmd
        .spawn()
        .map_err(|e| Fail::No(format!("Could not start curl: {e}")))?;
    #[cfg(windows)]
    crate::platform::windows::end_with_us(&child);
    if let Some(mut i) = child.stdin.take() {
        let _ = i.write_all(cfg.as_bytes());
    }
    let (Some(out), Some(mut err)) = (child.stdout.take(), child.stderr.take()) else {
        return Err(Fail::No("Could not read from curl".into()));
    };
    let pid = child.id();
    lock(&job.kids).push(child);
    if job.stop.load(Relaxed) {
        job.halt();
    }
    let result = receive(sh, job, k, from, fresh, out);
    // Take it back and end it: we may have all we need before it's done.
    let kid = {
        let mut kids = lock(&job.kids);
        kids.iter()
            .position(|c| c.id() == pid)
            .map(|at| kids.swap_remove(at))
    };
    let mut fine = false;
    if let Some(mut c) = kid {
        if !matches!(result, Ok(Got::ToTheEnd)) {
            let _ = c.kill();
        }
        fine = c.wait().is_ok_and(|s| s.success());
    }
    if job.stop.load(Relaxed) {
        return Err(Fail::Stopped);
    }
    let mut why = || {
        let mut s = String::new();
        let _ = err.by_ref().take(4096).read_to_string(&mut s);
        let s = s.trim();
        // "curl: (6) Could not resolve host: x"
        let s = s.split_once(") ").map_or(s, |(_, m)| m);
        if s.is_empty() {
            "The connection was lost".to_string()
        } else {
            s.lines().next().unwrap_or_default().to_string()
        }
    };
    match result {
        Ok(Got::Part) => Ok(()),
        Ok(Got::ToTheEnd) if fine => {
            // The size wasn't known: this was all of it.
            let mut i = lock(&job.item);
            let p = &mut i.parts[k];
            p.end = p.start + p.done;
            i.total = Some(i.parts.iter().map(|p| p.done).sum());
            Ok(())
        }
        Ok(Got::ToTheEnd) => Err(Fail::Again(why())),
        Err(Fail::Again(m)) if m.is_empty() => Err(Fail::Again(why())),
        Err(e) => Err(e),
    }
}

enum Got {
    /// All of this part.
    Part,
    /// Size unknown, and the data ended.
    ToTheEnd,
}

fn status_text(s: u16) -> String {
    match s {
        401 | 403 => "The site refused it. It may need you to be signed in".into(),
        404 | 410 => "The file isn't there any more".into(),
        429 => "The site says there are too many downloads. Try again later".into(),
        s => format!("The site answered with error {s}"),
    }
}

fn receive(
    sh: &Shared,
    job: &Job,
    k: usize,
    from: u64,
    fresh: bool,
    out: impl Read,
) -> Result<Got, Fail> {
    let mut r = BufReader::with_capacity(128 * 1024, out);
    let h = read_head(&mut r).ok_or(Fail::Again(String::new()))?;
    let resumed = match (h.status, h.range) {
        (206, Some((s, size))) if s == from => {
            let known = lock(&job.item).total;
            if known.is_some() && size.is_some() && size != known {
                return Err(changed(job));
            }
            true
        }
        (200, _) if from == 0 && fresh => false,
        (200, _) => return Err(changed(job)),
        // Nothing in it.
        (416, _) if fresh && from == 0 => false,
        (408 | 425 | 429 | 500..=599, _) => return Err(Fail::Again(status_text(h.status))),
        (s, _) => return Err(Fail::No(status_text(s))),
    };
    if fresh {
        start_file(job, &h, resumed)?;
        if h.status == 416 {
            let mut i = lock(&job.item);
            i.total = Some(0);
            i.parts[k].end = i.parts[k].start;
            return Ok(Got::Part);
        }
    }
    let path = lock(&job.item)
        .part_file
        .clone()
        .ok_or(Fail::No("The partial file is gone".into()))?;
    let mut f = std::fs::OpenOptions::new()
        .write(true)
        .open(&path)
        .map_err(|e| no_space_or(&e, "Could not write the file"))?;
    f.seek(SeekFrom::Start(from))
        .map_err(|e| no_space_or(&e, "Could not write the file"))?;
    let mut buf = vec![0u8; 128 * 1024];
    loop {
        // Another connection may have taken the rest over meanwhile.
        let left = lock(&job.item).parts[k].left();
        if left == 0 {
            return Ok(Got::Part);
        }
        let want = buf.len().min(usize::try_from(left).unwrap_or(usize::MAX));
        let n = match r.read(&mut buf[..want]) {
            Ok(n) => n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => 0,
        };
        if job.stop.load(Relaxed) {
            return Err(Fail::Stopped);
        }
        if n == 0 {
            let open = lock(&job.item).parts[k].end == u64::MAX;
            return if open {
                Ok(Got::ToTheEnd)
            } else {
                Err(Fail::Again(String::new()))
            };
        }
        f.write_all(&buf[..n])
            .map_err(|e| no_space_or(&e, "Could not write the file"))?;
        {
            let p = &mut lock(&job.item).parts[k];
            p.done = (p.done + n as u64).min(p.end - p.start);
        }
        sh.limit.pass(n, &job.stop);
    }
}

/// The server has another file now (or can't go on in the middle).
fn changed(job: &Job) -> Fail {
    let mut i = lock(&job.item);
    if i.connections() > 1 {
        // Others still get their pieces: only this connection ends.
        return Fail::Again("The site can't send this part".into());
    }
    i.tag = "\"changed\"".into();
    i.ranges = false; // the next try starts over
    Fail::No("The file changed on the site. Try again to start it over".into())
}

/// First answer: now we know the name and size. Make the partial file.
fn start_file(job: &Job, h: &Head, ranges: bool) -> Result<(), Fail> {
    let mut i = lock(&job.item);
    let total = h.range.and_then(|r| r.1).or(h.length.filter(|_| !ranges));
    let name = h
        .name
        .clone()
        .or_else(|| {
            h.location
                .as_deref()
                .and_then(name_from_url)
                .filter(|n| n.contains('.'))
        })
        .unwrap_or_else(|| i.name.clone());
    std::fs::create_dir_all(&i.dir).map_err(|e| no_space_or(&e, "Could not make the folder"))?;
    // A new try writes over its old partial file.
    let old = i.part_file.take();
    let f = match &old {
        Some(p) => std::fs::File::create(p).map(|f| (f, p.clone())),
        None => (0..100)
            .find_map(|_| {
                let p = crate::fs::paths::unique_path(&i.dir, &format!("{name}.{EXT}"));
                match std::fs::File::create_new(&p) {
                    Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => None,
                    r => Some(r.map(|f| (f, p))),
                }
            })
            .unwrap_or_else(|| Err(std::io::ErrorKind::AlreadyExists.into())),
    };
    let (f, path) = f.map_err(|e| no_space_or(&e, "Could not make the file"))?;
    if let Some(t) = total.filter(|_| ranges) {
        // Parts are written all over the file.
        #[cfg(windows)]
        crate::platform::windows::make_sparse(&f);
        f.set_len(t)
            .map_err(|e| no_space_or(&e, "Could not make the file"))?;
    }
    i.name = name;
    i.part_file = Some(path);
    i.total = total;
    i.ranges = ranges && total.is_some();
    i.tag = h.tag.clone();
    i.parts = vec![Part {
        start: 0,
        end: total.unwrap_or(u64::MAX),
        done: 0,
        busy: true,
    }];
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;
    use std::sync::atomic::AtomicU32;

    /// A small web server. `/file` understands ranges, `/plain` doesn't,
    /// `/stream` tells no size, `/drops` cuts connections, `/go` redirects.
    struct Web {
        port: u16,
        hits: Arc<AtomicU32>,
        data: Arc<Mutex<Vec<u8>>>,
    }

    fn web(size: usize) -> Web {
        let data: Vec<u8> = (0..size as u64)
            .map(|i| (i.wrapping_mul(2_654_435_761) >> 13) as u8)
            .collect();
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let w = Web {
            port: l.local_addr().unwrap().port(),
            hits: Arc::default(),
            data: Arc::new(Mutex::new(data)),
        };
        let (hits, data) = (w.hits.clone(), w.data.clone());
        std::thread::spawn(move || {
            for s in l.incoming().flatten() {
                let (hits, data) = (hits.clone(), lock(&data).clone());
                std::thread::spawn(move || serve(s, &hits, &data));
            }
        });
        w
    }

    fn serve(mut s: std::net::TcpStream, hits: &AtomicU32, data: &[u8]) {
        let mut r = BufReader::new(s.try_clone().unwrap());
        let (mut path, mut range, mut if_range) = (String::new(), None, None);
        for l in r.by_ref().lines().map_while(Result::ok) {
            if l.is_empty() {
                break;
            }
            if let Some(p) = l.strip_prefix("GET ") {
                path = p.split(' ').next().unwrap().to_string();
            }
            if let Some(x) = l.strip_prefix("Range: bytes=") {
                let (a, b) = x.split_once('-').unwrap();
                range = Some((a.parse::<usize>().unwrap(), b.parse::<usize>().ok()));
            }
            if let Some(x) = l.strip_prefix("If-Range: ") {
                if_range = Some(x.to_string());
            }
        }
        let hit = hits.fetch_add(1, Relaxed);
        let tag = format!("\"{}\"", data.len());
        let len = data.len();
        let head = match path.as_str() {
            "/go" => "HTTP/1.1 302 Found\r\nLocation: /file/Big%20File.bin?x=1\r\nContent-Length: 0\r\n\r\n".into(),
            "/missing" => "HTTP/1.1 404 Not Found\r\nContent-Length: 3\r\n\r\nno\n".into(),
            "/plain" => format!("HTTP/1.1 200 OK\r\nContent-Length: {len}\r\nContent-Disposition: attachment; filename=\"a; b.txt\"\r\n\r\n"),
            "/stream" => "HTTP/1.1 200 OK\r\nConnection: close\r\n\r\n".into(),
            _ => {
                let (a, b) = range.unwrap_or((0, None));
                if if_range.is_some_and(|t| t != tag) {
                    let _ = s.write_all(format!("HTTP/1.1 200 OK\r\nContent-Length: {len}\r\n\r\n").as_bytes());
                    return;
                }
                let b = b.unwrap_or(len - 1);
                let _ = s.write_all(format!("HTTP/1.1 206 Partial Content\r\nETag: {tag}\r\nContent-Length: {}\r\nContent-Range: bytes {a}-{b}/{len}\r\n\r\n", b + 1 - a).as_bytes());
                // Every third connection breaks off after a while.
                let stop = if path == "/drops" && hit.is_multiple_of(3) { (a + 300_000).min(b) } else { b };
                for c in data[a..=stop].chunks(64 * 1024) {
                    if s.write_all(c).is_err() {
                        return;
                    }
                    if path == "/slow" {
                        std::thread::sleep(Duration::from_millis(40));
                    }
                }
                return;
            }
        };
        let _ = s.write_all(head.as_bytes());
        if path == "/plain" || path == "/stream" {
            let _ = s.write_all(data);
        }
    }

    fn until(m: &Manager, id: u64, ok: impl Fn(&Item) -> bool) -> Item {
        let t = Instant::now();
        loop {
            m.tick();
            let i = m.items().into_iter().find(|i| i.id == id).unwrap();
            if ok(&i) {
                return i;
            }
            assert!(t.elapsed() < Duration::from_secs(40), "stuck: {i:?}");
            std::thread::sleep(Duration::from_millis(20));
        }
    }
    fn ended(i: &Item) -> bool {
        matches!(i.state, State::Done | State::Failed(_))
    }
    fn open(d: &Path) -> Manager {
        Manager::open(d, |_| {}).unwrap().expect("not locked")
    }

    #[test]
    fn whole_files_arrive() {
        let d = crate::fs::paths::test_dir("dl-whole");
        let w = web(9_000_001);
        let want = lock(&w.data).clone();
        let m = open(&d.join("cfg"));
        let out = d.join("out");
        let url = |p: &str| format!("http://127.0.0.1:{}{p}", w.port);
        let ids = ["/go", "/plain", "/stream", "/drops", "/missing"]
            .map(|p| m.add(&url(p), &out).unwrap());
        let r = ids.map(|id| until(&m, id, ended));
        for i in &r[..4] {
            assert_eq!(i.state, State::Done, "{i:?}");
            let f = std::fs::read(i.file.as_ref().unwrap()).unwrap();
            assert!(f == want, "{} differs", i.url);
        }
        assert_eq!(r[0].name, "Big File.bin");
        assert_eq!(r[1].name, "a; b.txt");
        assert!(matches!(&r[4].state, State::Failed(e) if e.contains("isn't there")));
        // The same again gets its own name, and no partial files are left.
        let again = until(&m, m.add(&url("/plain"), &out).unwrap(), ended);
        assert_eq!(again.name, "a; b (2).txt");
        let names: Vec<_> = std::fs::read_dir(&out).unwrap().flatten().collect();
        assert_eq!(names.len(), 5, "{names:?}");
    }

    #[test]
    fn pause_and_go_on_after_a_restart() {
        let d = crate::fs::paths::test_dir("dl-resume");
        let w = web(12_000_000);
        let cfg = d.join("cfg");
        let m = open(&cfg);
        assert!(Manager::open(&cfg, |_| {}).unwrap().is_none(), "one owner");
        let id = m
            .add(&format!("http://127.0.0.1:{}/slow", w.port), &d)
            .unwrap();
        until(&m, id, |i| i.got() > 3_000_000 && i.connections() > 2);
        m.pause(id);
        let i = until(&m, id, |i| i.connections() == 0);
        assert_eq!(i.state, State::Paused);
        let got = i.got();
        assert!(got > 3_000_000 && got < 12_000_000);
        m.close();
        drop(m);
        let m = open(&cfg);
        assert_eq!(m.items()[0].got(), got, "remembered");
        m.resume(id);
        let i = until(&m, id, ended);
        assert_eq!(i.state, State::Done);
        assert!(std::fs::read(i.file.unwrap()).unwrap() == *lock(&w.data));
    }

    #[test]
    fn another_file_on_the_server_is_noticed() {
        let d = crate::fs::paths::test_dir("dl-changed");
        let w = web(12_000_000);
        let m = open(&d.join("cfg"));
        let id = m
            .add(&format!("http://127.0.0.1:{}/slow", w.port), &d)
            .unwrap();
        until(&m, id, |i| i.got() > 1_000_000);
        m.pause(id);
        until(&m, id, |i| i.connections() == 0);
        lock(&w.data).truncate(5_000_000);
        m.resume(id);
        let i = until(&m, id, ended);
        assert!(
            matches!(&i.state, State::Failed(e) if e.contains("changed")),
            "{i:?}"
        );
        m.resume(id);
        let i = until(&m, id, ended);
        assert_eq!(i.state, State::Done, "{i:?}");
        assert!(std::fs::read(i.file.unwrap()).unwrap() == *lock(&w.data));
        // Removing keeps the finished file.
        m.remove(id);
        assert!(m.items().is_empty());
        assert_eq!(std::fs::read_dir(&d).unwrap().count(), 2);
    }

    #[test]
    fn speed_limit() {
        let d = crate::fs::paths::test_dir("dl-limit");
        let w = web(3 << 20);
        let m = open(&d.join("cfg"));
        m.configure(4, 3, 2048);
        let t = Instant::now();
        let id = m
            .add(&format!("http://127.0.0.1:{}/file", w.port), &d)
            .unwrap();
        until(&m, id, ended);
        let s = t.elapsed().as_secs_f32();
        assert!((1.2..6.0).contains(&s), "3 MB at 2 MB/s took {s} s");
    }

    #[test]
    fn size_without_the_browser() {
        let w = web(5_000_000);
        let size = |p: &str| size_of(&format!("http://127.0.0.1:{}{p}", w.port));
        assert_eq!(size("/go"), Some(5_000_000));
        assert_eq!(size("/plain"), Some(5_000_000));
        assert_eq!(size("/stream"), None);
        assert_eq!(size("/missing"), None);
    }

    #[test]
    fn links_and_names() {
        assert!(web_link(" https://a.b/c d").is_none());
        assert_eq!(
            web_link(" HTTPS://a.b/c ").as_deref(),
            Some("HTTPS://a.b/c")
        );
        for bad in [
            "file:///etc/passwd",
            "ftp://x/y",
            "http://",
            "x",
            "",
            "https://-K",
            "é",
        ] {
            assert_eq!(web_link(bad), None, "{bad}");
        }
        assert_eq!(
            name_from_url("https://x.y/a/My%20File.zip?t=1/2"),
            Some("My File.zip".into())
        );
        assert_eq!(name_from_url("https://x.y/"), None);
        assert_eq!(name_from_url("https://x.y"), None);
        assert_eq!(safe_name("..\\..\\evil.exe"), Some("evil.exe".into()));
        assert_eq!(safe_name(".."), None);
        assert_eq!(safe_name("con.txt"), Some("_con.txt".into()));
        assert_eq!(safe_name("a:b?.txt. "), Some("a_b_.txt".into()));
        let long = safe_name(&format!("{}.zip", "é".repeat(300))).unwrap();
        assert!(long.len() <= 180 && long.ends_with(".zip"));
        let h = |s| name_from_header(s);
        assert_eq!(
            h("attachment; filename=\"x.pdf\"; filename*=UTF-8''%C3%A9.pdf"),
            Some("é.pdf".into())
        );
        assert_eq!(h("attachment; filename=../../x.pdf"), Some("x.pdf".into()));
        assert_eq!(h("inline"), None);
        assert_eq!(quoted("a\"b\\c"), "\"a\\\"b\\\\c\"");
    }
}
