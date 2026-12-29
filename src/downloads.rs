//! The download manager (off by default).
//!
//! The transfers are done by the system's `curl`, one process per
//! connection. Swift reads each one's output and writes it to its place in a
//! single partial file, so a big file comes over several connections and
//! nothing has to be joined afterwards. The list is kept in
//! `downloads.json`, so paused downloads go on after a restart.

use crate::torrents::{self, Cmd, Event};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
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
    pub torrent: Option<Torrent>,
}

/// What a torrent has besides the usual.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Torrent {
    hash: Option<String>,
    folder: Option<PathBuf>,
    /// The file or folder it makes.
    path: Option<PathBuf>,
    pub files: Vec<(String, u64)>,
    /// Files to get (`None` = all).
    pub only: Option<Vec<usize>>,
    /// Finished, but still uploading to others.
    pub sharing: bool,
    /// The user chooses its files (and folder) before it starts.
    pub ask: bool,
    pub trackers: Vec<String>,
    got: u64,
    /// Uploaded so far, over all sessions.
    pub sent: u64,
    /// What the engine counted last.
    #[serde(skip)]
    counted: u64,
    #[serde(skip)]
    pub peers: usize,
    #[serde(skip)]
    pub found: usize,
    /// Who had it, while it waits for the choice.
    #[serde(skip)]
    known: Vec<std::net::SocketAddr>,
    /// Look at the files on the disk again at the next start.
    #[serde(skip)]
    check: bool,
    #[serde(skip)]
    pub checking: bool,
}

impl Torrent {
    pub fn hash(&self) -> Option<&str> {
        self.hash.as_deref()
    }
    pub fn folder(&self) -> Option<&Path> {
        self.folder.as_deref()
    }
}

impl Item {
    /// Its details are here, and the user has to choose.
    pub fn asks(&self) -> bool {
        self.state == State::Paused
            && self
                .torrent
                .as_ref()
                .is_some_and(|t| t.ask && !t.files.is_empty())
    }
    /// A link to this torrent, also when it came as a file.
    pub fn magnet(&self) -> Option<String> {
        if torrents::magnet_hash(&self.url).is_some() {
            return Some(self.url.clone());
        }
        let t = self.torrent.as_ref()?;
        Some(torrents::magnet(t.hash()?, &self.name, &t.trackers))
    }
    pub fn got(&self) -> u64 {
        if self.state == State::Done {
            return self.total.unwrap_or(0);
        }
        if let Some(t) = &self.torrent {
            return t.got;
        }
        self.parts.iter().map(|p| p.done).sum()
    }
    /// Are a torrent's files still there? Sharing would download missing
    /// ones again.
    fn complete(&self) -> bool {
        let Some((t, d)) = self
            .torrent
            .as_ref()
            .and_then(|t| Some((t, t.folder.as_ref()?)))
        else {
            return false;
        };
        t.files.iter().enumerate().all(|(n, (f, len))| {
            t.only.as_ref().is_some_and(|o| !o.contains(&n))
                || std::fs::metadata(d.join(f)).is_ok_and(|m| m.len() == *len)
        })
    }
    pub fn connections(&self) -> usize {
        self.parts.iter().filter(|p| p.busy).count()
    }
    /// Pausing keeps what's there.
    pub fn can_resume(&self) -> bool {
        self.ranges || self.parts.is_empty() || self.torrent.is_some()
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

type Notify = Box<dyn Fn(Option<Box<Item>>) + Send + Sync>;

struct Shared {
    jobs: Mutex<Vec<Arc<Job>>>,
    limit: Limit,
    connections: AtomicUsize,
    at_once: AtomicUsize,
    closed: AtomicBool,
    store: PathBuf,
    curl: PathBuf,
    engine: Mutex<EngineSlot>,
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
        let _ = crate::keep::write(&self.store, &text);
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
        notify: impl Fn(Option<Box<Item>>) + Send + Sync + 'static,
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
        let text = crate::keep::read(&store)
            .map_err(|e| format!("The list of downloads can't be read: {e}"))?;
        let mut list: Vec<Item> = match text.map(|t| serde_json::from_str(&t)) {
            None => Vec::new(),
            Some(Ok(l)) => l,
            Some(Err(_)) => {
                crate::keep::set_aside(&store).map_err(|e| e.to_string())?;
                Vec::new()
            }
        };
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
                engine: Mutex::default(),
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

    /// Files Swift still writes to, or shares with others.
    pub fn busy_files(&self) -> Vec<PathBuf> {
        let mut v = Vec::new();
        for i in lock(&self.shared.jobs).iter().map(|j| j.get()) {
            let sharing = i.torrent.as_ref().is_some_and(|t| t.sharing);
            if i.state == State::Done && !sharing {
                continue;
            }
            v.push(i.dir.join(&i.name));
            v.extend(i.file);
            v.extend(i.part_file);
            v.extend(i.torrent.and_then(|t| t.path));
        }
        v
    }

    pub fn items(&self) -> Vec<Item> {
        lock(&self.shared.jobs).iter().map(|j| j.get()).collect()
    }

    pub fn configure_torrents(&self, c: torrents::Config) {
        {
            let mut e = lock(&self.shared.engine);
            if e.config == c {
                return;
            }
            let again = e.config.fixed != c.fixed && e.input.is_some();
            e.send(&Cmd::Config(c.clone()));
            e.config = c;
            if !again {
                return;
            }
            e.stop();
        }
        // They go on with a new engine at the next tick.
        for j in lock(&self.shared.jobs).iter() {
            let mut i = lock(&j.item);
            if i.torrent.is_some() && i.state == State::Active {
                i.state = State::Waiting;
            }
        }
    }

    /// The choice for a torrent that asked: which files, and where to.
    pub fn begin(&self, id: u64, only: &[usize], dir: &Path) {
        let Some(j) = self.job(id) else { return };
        {
            let mut guard = lock(&j.item);
            let i = &mut *guard;
            let Some(t) = i.torrent.as_mut().filter(|t| t.ask) else {
                return;
            };
            if only.is_empty() || i.state != State::Paused {
                return;
            }
            t.ask = false;
            t.only = (only.len() < t.files.len()).then(|| only.to_vec());
            i.total = Some(
                only.iter()
                    .filter_map(|&n| t.files.get(n))
                    .map(|f| f.1)
                    .sum(),
            );
            i.dir = dir.to_path_buf();
            i.state = State::Waiting;
        }
        self.shared.save();
    }

    /// Look at a torrent's files again, and get what's missing or broken.
    pub fn check_again(&self, id: u64) {
        let Some(j) = self.job(id) else { return };
        {
            let mut i = lock(&j.item);
            let Some(t) = i.torrent.as_mut().filter(|t| t.folder.is_some()) else {
                return;
            };
            (t.check, t.sharing) = (true, false);
            i.state = State::Waiting;
        }
        self.shared.save();
    }

    /// A torrent's .torrent file, as long as it's in the list.
    pub fn details_file(&self, hash: &str) -> PathBuf {
        torrents::details_file(&self.shared.store.with_file_name("torrents"), hash)
    }

    /// Choose what to get of a torrent (at least one file).
    pub fn choose_files(&self, id: u64, only: Vec<usize>) {
        let Some(j) = self.job(id) else { return };
        if only.is_empty() {
            return;
        }
        if let Some(t) = &mut lock(&j.item).torrent {
            t.only = Some(only.clone());
        }
        lock(&self.shared.engine).send(&Cmd::Files(id, only));
        self.shared.save();
    }

    /// A finished torrent stops uploading.
    pub fn stop_sharing(&self, id: u64) {
        let Some(j) = self.job(id) else { return };
        if let Some(t) = &mut lock(&j.item).torrent {
            t.sharing = false;
        }
        lock(&self.shared.engine).send(&Cmd::Remove(id));
        self.shared.save();
    }

    /// Queue a link: a web link, a magnet link, or the path of a .torrent
    /// file.
    #[cfg(test)]
    pub fn add(&self, url: &str, dir: &Path) -> Result<u64, String> {
        self.queue(url, dir, false)
    }

    /// The same; `ask`: a torrent waits for the user's choice (`begin`).
    pub fn queue(&self, url: &str, dir: &Path, ask: bool) -> Result<u64, String> {
        let url = url.trim();
        let (url, torrent) = if let Some(hash) = torrents::magnet_hash(url) {
            let again = self.items().iter().any(|i| {
                i.state != State::Done
                    && (torrents::magnet_hash(&i.url).as_ref() == Some(&hash)
                        || i.torrent
                            .as_ref()
                            .is_some_and(|t| t.hash.as_ref() == Some(&hash)))
            });
            if again {
                return Err("That torrent is already in the list".into());
            }
            (url.to_string(), true)
        } else if let Some(u) = web_link(url) {
            let torrent = name_from_url(&u).is_some_and(|n| is_torrent_name(&n));
            (u, torrent)
        } else if is_torrent_name(url) && Path::new(url).is_absolute() {
            (url.to_string(), true)
        } else {
            return Err("That isn't a web link or a magnet link".into());
        };
        let name = if let Some((_, q)) = url.split_once("magnet:?") {
            torrents::params(q, "dn").find_map(|n| safe_name(&n))
        } else if torrent {
            name_from_url(&format!("x://{}", url.replace('\\', "/")))
                .map(|n| n[..n.len() - ".torrent".len()].to_string())
        } else {
            name_from_url(&url)
        };
        let id = {
            let mut jobs = lock(&self.shared.jobs);
            let id = jobs.iter().map(|j| lock(&j.item).id).max().unwrap_or(0) + 1;
            jobs.push(Arc::new(Job::new(Item {
                id,
                name: name.unwrap_or_else(|| if torrent { "Torrent" } else { "download" }.into()),
                torrent: torrent.then(|| Torrent {
                    ask,
                    ..Default::default()
                }),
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
            if i.torrent.is_some() {
                lock(&self.shared.engine).send(&Cmd::Pause(id));
            }
        }
        j.halt();
        self.shared.save();
    }

    /// Go on with a paused or failed download.
    pub fn resume(&self, id: u64) {
        let Some(j) = self.job(id) else { return };
        {
            let mut i = lock(&j.item);
            if !i.asks() && matches!(i.state, State::Paused | State::Failed(_)) {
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
        let item = j.get();
        if let Some(t) = item.torrent {
            let same = |i: &Item| i.torrent.as_ref().is_some_and(|o| o.hash == t.hash);
            if let Some(h) = t.hash.as_ref().filter(|_| !self.items().iter().any(same)) {
                let _ = std::fs::remove_file(self.details_file(h));
            }
            // Unfinished: to the Recycle Bin, once the engine has let go. A
            // torrent can have whole files in it already. One that was
            // finished before belongs to the user.
            let unfinished = item.state != State::Done && item.file.is_none();
            let junk = t.path.filter(|_| unfinished);
            let mut e = lock(&self.shared.engine);
            if e.send(&Cmd::Remove(id)) {
                e.leaving.insert(id, junk);
            } else if let Some(p) = junk {
                drop(e);
                to_bin(p);
            }
            return;
        }
        let part = item.part_file;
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
        lock(&self.shared.engine).stop();
    }
}

fn is_torrent_name(n: &str) -> bool {
    crate::model::ext_of(n).eq_ignore_ascii_case("torrent") && n.len() > ".torrent".len()
}

/// Put what's left of a removed torrent in the Recycle Bin (never deleted
/// for good, if that fails it stays).
fn to_bin(p: PathBuf) {
    let _ = std::thread::Builder::new()
        .name("torrent-remove".into())
        .spawn(move || {
            if cfg!(test) {
                let _ = std::fs::rename(&p, p.with_extension("binned"));
            } else if p.symlink_metadata().is_ok() {
                #[cfg(windows)]
                crate::platform::com_init();
                let _ = trash::delete(&p);
            }
        });
}

// ---------------------------------------------------------------------------
// The torrent engine, seen from Swift.

#[derive(Default)]
struct EngineSlot {
    /// Commands go here; closing it ends the engine.
    input: Option<Box<dyn Write + Send>>,
    /// Counts engines, so the reader of an old one can tell.
    number: u64,
    config: torrents::Config,
    /// Removed torrents: what to put in the Recycle Bin when it's let go.
    leaving: HashMap<u64, Option<PathBuf>>,
}

/// Engines that were told to stop.
static ENDING: Mutex<Vec<Child>> = Mutex::new(Vec::new());

/// After Swift's window is gone: give the engine a moment to save.
pub fn finish() {
    let end = Instant::now() + Duration::from_secs(4);
    for c in lock(&ENDING).iter_mut() {
        while Instant::now() < end && matches!(c.try_wait(), Ok(None)) {
            std::thread::sleep(Duration::from_millis(50));
        }
        let _ = c.kill();
        let _ = c.wait();
    }
}

impl EngineSlot {
    /// False when no engine runs.
    fn send(&mut self, c: &Cmd) -> bool {
        let Some(w) = &mut self.input else {
            return false;
        };
        let Ok(mut s) = serde_json::to_string(c) else {
            return false;
        };
        s.push('\n');
        w.write_all(s.as_bytes()).and_then(|()| w.flush()).is_ok()
    }

    fn stop(&mut self) {
        self.input = None;
        self.leaving.clear();
        lock(&ENDING).retain_mut(|c| matches!(c.try_wait(), Ok(None)));
    }

    fn start(&mut self, sh: &Arc<Shared>, keep: Vec<String>) -> Result<(), String> {
        let (input, output) = launch().map_err(|e| format!("Could not start torrents: {e}"))?;
        self.input = Some(input);
        self.number += 1;
        let (number, sh) = (self.number, Arc::downgrade(sh));
        let dir = match sh.upgrade() {
            Some(s) => s.store.with_file_name("torrents"),
            None => return Ok(()),
        };
        std::thread::Builder::new()
            .name("torrent-events".into())
            .spawn(move || {
                for l in BufReader::new(output).lines().map_while(Result::ok) {
                    let Some(sh) = sh.upgrade() else { return };
                    if let Ok(e) = serde_json::from_str(&l) {
                        on_event(&sh, number, e);
                    }
                }
                if let Some(sh) = sh.upgrade() {
                    on_engine_gone(&sh, number);
                }
            })
            .map_err(|e| e.to_string())?;
        self.send(&Cmd::Start {
            dir,
            keep,
            dht: !cfg!(test),
            fixed: self.config.fixed.clone(),
        });
        self.send(&Cmd::Config(self.config.clone()));
        Ok(())
    }
}

type Pipes = (Box<dyn Write + Send>, Box<dyn Read + Send>);

/// Tests run the engine on a thread.
#[cfg(test)]
fn launch() -> std::io::Result<Pipes> {
    let (r, input) = std::io::pipe()?;
    let (output, w) = std::io::pipe()?;
    std::thread::spawn(move || torrents::serve(r, w));
    Ok((Box::new(input), Box::new(output)))
}

#[cfg(not(test))]
fn launch() -> std::io::Result<Pipes> {
    let mut cmd = Command::new(std::env::current_exe()?);
    cmd.arg(torrents::ARG)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    let mut c = cmd.spawn()?;
    #[cfg(windows)]
    crate::platform::windows::end_with_us(&c);
    let pipes = c.stdin.take().zip(c.stdout.take());
    lock(&ENDING).push(c);
    let (i, o) = pipes.ok_or(std::io::ErrorKind::BrokenPipe)?;
    Ok((Box::new(i), Box::new(o)))
}

fn find(sh: &Shared, id: u64) -> Option<Arc<Job>> {
    find_in(&lock(&sh.jobs), id)
}

fn find_in(jobs: &[Arc<Job>], id: u64) -> Option<Arc<Job>> {
    jobs.iter().find(|j| lock(&j.item).id == id).cloned()
}

fn on_event(sh: &Arc<Shared>, number: u64, e: Event) {
    if lock(&sh.engine).number != number || sh.closed.load(Relaxed) {
        return;
    }
    let id = match &e {
        Event::Meta(m) => m.id,
        Event::Stat(s) => s.id,
        Event::Done { id, .. } | Event::Failed(id, _) | Event::Removed(id) => *id,
    };
    if let Event::Removed(_) = e {
        let junk = lock(&sh.engine).leaving.remove(&id).flatten();
        if let Some(p) = junk {
            to_bin(p);
        }
        start_waiting(sh);
        return;
    }
    let Some(j) = find(sh, id) else { return };
    // The same torrent twice, one of them from a file.
    let twice = match &e {
        Event::Meta(m) if m.held => lock(&sh.jobs).iter().any(|o| {
            let o = lock(&o.item);
            o.id != id
                && o.state != State::Done
                && o.torrent.as_ref().and_then(Torrent::hash) == Some(m.hash.as_str())
        }),
        _ => false,
    };
    let ratio = lock(&sh.engine).config.ratio;
    let mut told = None;
    {
        let mut guard = lock(&j.item);
        let i = &mut *guard;
        let Some(t) = &mut i.torrent else { return };
        match e {
            Event::Meta(m) if twice => {
                i.name = m.name;
                if i.state == State::Active {
                    i.state = State::Failed("That torrent is already in the list".into());
                }
            }
            Event::Meta(m) => {
                t.trackers = m.trackers;
                i.name = m.name;
                i.total = Some(m.files.iter().map(|f| f.1).sum());
                t.hash = Some(m.hash);
                t.files = m.files;
                if m.held {
                    t.known = m.peers;
                    if matches!(i.state, State::Active | State::Waiting) {
                        i.state = State::Paused;
                    }
                } else {
                    t.folder = Some(m.folder);
                    t.path = Some(m.path);
                }
            }
            Event::Stat(s) => {
                t.checking = s.checking;
                t.peers = s.peers;
                t.found = s.found;
                // The engine counts from zero again after a pause.
                t.sent += if s.sent < t.counted {
                    s.sent
                } else {
                    s.sent - t.counted
                };
                t.counted = s.sent;
                if !s.checking {
                    t.got = s.got;
                    i.total = Some(s.total);
                }
                // Shared enough.
                let enough = s.total.saturating_mul(u64::from(ratio)) / 100;
                if !(t.sharing && ratio > 0 && t.sent >= enough) {
                    return;
                }
                t.sharing = false;
                lock(&sh.engine).send(&Cmd::Remove(id));
            }
            Event::Done { sharing, .. } => {
                let first = i.state != State::Done;
                if first && i.state != State::Active {
                    return; // paused in the last moment
                }
                t.sharing = sharing;
                i.state = State::Done;
                i.file = t.path.clone();
                if first {
                    told = Some(i.clone());
                }
            }
            Event::Failed(_, e) => {
                t.sharing = false;
                if i.state == State::Active {
                    i.state = State::Failed(e);
                    told = Some(i.clone());
                }
            }
            Event::Removed(_) => {}
        }
    }
    #[cfg(windows)]
    if let Some(i) = told.as_ref().filter(|i| i.state == State::Done)
        && let Some(t) = &i.torrent
        && let Some(d) = &t.folder
    {
        for (f, _) in t.files.iter().take(5000) {
            let f = d.join(f);
            if f.is_file() {
                crate::platform::windows::mark_from_internet(&f);
            }
        }
    }
    sh.save();
    start_waiting(sh);
    (sh.notify)(told.map(Box::new));
}

/// The engine ended. If that wasn't asked for, its torrents failed.
fn on_engine_gone(sh: &Arc<Shared>, number: u64) {
    {
        let mut e = lock(&sh.engine);
        if e.number != number || e.input.is_none() || sh.closed.load(Relaxed) {
            return;
        }
        e.stop();
    }
    let mut last = None;
    for j in lock(&sh.jobs).iter() {
        let mut i = lock(&j.item);
        let Some(t) = &mut i.torrent else { continue };
        t.sharing = false;
        if i.state == State::Active {
            i.state = State::Failed("The torrent engine stopped. Try again".into());
            last = Some(i.clone());
        }
    }
    sh.save();
    (sh.notify)(last.map(Box::new));
}

/// Start a waiting torrent, or go on sharing a finished one.
fn start_torrent(
    sh: &Arc<Shared>,
    jobs: &[Arc<Job>],
    item: &Item,
    keep: &[String],
) -> Result<(), String> {
    let Some(t) = &item.torrent else {
        return Ok(());
    };
    if let Some(j) = find_in(jobs, item.id)
        && let Some(t) = &mut lock(&j.item).torrent
    {
        (t.counted, t.check) = (0, false);
    }
    let mut e = lock(&sh.engine);
    if e.input.is_none() {
        e.start(sh, keep.to_vec())?;
    }
    e.send(&Cmd::Add(torrents::Add {
        id: item.id,
        src: item.url.clone(),
        dir: item.dir.clone(),
        folder: t.folder.clone(),
        hash: t.hash.clone(),
        only: t.only.clone(),
        hold: t.ask && t.files.is_empty(),
        check: t.check,
        peers: t.known.clone(),
    }));
    Ok(())
}

fn start_waiting(sh: &Arc<Shared>) {
    let jobs = lock(&sh.jobs);
    if sh.closed.load(Relaxed) {
        return;
    }
    let mut active = 0;
    // Hashes the engine may keep, and whether anything needs it.
    let (mut keep, mut wanted) = (Vec::new(), false);
    for j in jobs.iter() {
        let i = lock(&j.item);
        match &i.torrent {
            Some(t) => {
                keep.extend(
                    t.hash
                        .clone()
                        .filter(|_| i.state != State::Done || t.sharing),
                );
                active += usize::from(i.state == State::Active);
                wanted |= i.state == State::Active || t.sharing;
            }
            None => active += usize::from(j.running.load(Relaxed)),
        }
    }
    if wanted {
        // Swift was closed while these were uploading.
        let idle = lock(&sh.engine).input.is_none();
        for j in jobs.iter().filter(|_| idle) {
            let i = j.get();
            if i.torrent.as_ref().is_some_and(|t| t.sharing)
                && (!i.complete() || start_torrent(sh, &jobs, &i, &keep).is_err())
                && let Some(t) = &mut lock(&j.item).torrent
            {
                t.sharing = false;
            }
        }
    }
    for j in jobs.iter() {
        if active >= sh.at_once.load(Relaxed) {
            break;
        }
        // Still winding down after a pause: next time.
        if j.running.load(Relaxed) || lock(&j.item).state != State::Waiting {
            continue;
        }
        let item = j.get();
        if item.torrent.is_some() {
            let r = start_torrent(sh, &jobs, &item, &keep);
            lock(&j.item).state = match r {
                Ok(()) => State::Active,
                Err(e) => State::Failed(e),
            };
            (wanted, active) = (true, active + 1);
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
    if !wanted {
        let mut e = lock(&sh.engine);
        if e.leaving.is_empty() && e.input.is_some() {
            e.stop();
        }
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

pub fn percent_decode(s: &str) -> String {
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

/// Names Windows keeps for devices, like `NUL` or `COM1.txt`.
pub fn is_device_name(n: &str) -> bool {
    let stem = n
        .split('.')
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_uppercase();
    ["CON", "PRN", "AUX", "NUL"].contains(&stem.as_str())
        || (stem.len() == 4
            && (stem.starts_with("COM") || stem.starts_with("LPT"))
            && stem.ends_with(|c: char| c.is_ascii_digit()))
}

/// A name that is safe on every system: no folders, no reserved names.
pub fn safe_name(s: &str) -> Option<String> {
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
    let device = is_device_name(&n);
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
    (sh.notify)(ended.map(Box::new));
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

    /// Someone else who has `path` and gives it to others. Returns the
    /// magnet link and the .torrent file.
    fn seeder(path: &Path, name: &str, speed: u32) -> (String, Vec<u8>) {
        use librqbit::*;
        let (tx, rx) = std::sync::mpsc::channel();
        let (path, name) = (path.to_path_buf(), name.to_string());
        std::thread::spawn(move || {
            let rt = tokio::runtime::Runtime::new().unwrap();
            rt.block_on(async {
                let o = CreateTorrentOptions {
                    name: Some(&name),
                    piece_length: Some(65536),
                    ..Default::default()
                };
                let sp = spawn_utils::BlockingSpawner::new(2);
                let t = create_torrent(&path, o, &sp).await.unwrap();
                let s = Session::new_with_opts(
                    path.clone(),
                    SessionOptions {
                        dht: None,
                        disable_local_service_discovery: true,
                        listen: Some(ListenerOptions {
                            listen_addr: "127.0.0.1:0".parse().unwrap(),
                            ..Default::default()
                        }),
                        ratelimits: limits::LimitsConfig {
                            upload_bps: std::num::NonZeroU32::new(speed),
                            download_bps: None,
                        },
                        ..Default::default()
                    },
                )
                .await
                .unwrap();
                let at = if path.is_dir() {
                    path.clone()
                } else {
                    path.parent().unwrap().into()
                };
                let bytes = t.as_bytes().unwrap();
                let h = s
                    .add_torrent(
                        AddTorrent::from_bytes(bytes.clone()),
                        Some(AddTorrentOptions {
                            overwrite: true,
                            output_folder: Some(at.to_string_lossy().into_owned()),
                            ..Default::default()
                        }),
                    )
                    .await
                    .unwrap()
                    .into_handle()
                    .unwrap();
                h.wait_until_completed().await.unwrap();
                let port = s.listen_addr().unwrap().port();
                let hash = format!("{:?}", t.info_hash());
                let m = format!("magnet:?xt=urn:btih:{hash}&dn=x&x.pe=127.0.0.1:{port}");
                tx.send((m, bytes.to_vec())).unwrap();
                std::future::pending::<()>().await;
            });
        });
        rx.recv_timeout(Duration::from_secs(20)).unwrap()
    }

    /// librqbit needs an IPv6 socket, which some containers don't allow.
    fn no_ipv6() -> bool {
        let no = std::net::UdpSocket::bind("[::]:0").is_err();
        if no {
            eprintln!("skipped: no IPv6 here");
        }
        no
    }

    /// A tracker that knows one peer.
    fn tracker(peer: u16) -> u16 {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        std::thread::spawn(move || {
            for mut s in l.incoming().flatten() {
                std::thread::spawn(move || {
                    let r = BufReader::new(s.try_clone().unwrap());
                    let _ = r.lines().map_while(Result::ok).find(|l| l.is_empty());
                    let mut b = b"d8:intervali60e5:peers6:\x7f\0\0\x01".to_vec();
                    b.extend(peer.to_be_bytes());
                    b.push(b'e');
                    let h = format!(
                        "HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Length: {}\r\n\r\n",
                        b.len()
                    );
                    let _ = s.write_all(h.as_bytes()).and_then(|()| s.write_all(&b));
                });
            }
        });
        port
    }

    fn noise(n: usize, seed: u64) -> Vec<u8> {
        (0..n as u64)
            .map(|i| ((i + seed).wrapping_mul(0x9E37_79B9_7F4A_7C15) >> 40) as u8)
            .collect()
    }

    #[test]
    fn torrent_with_folders_pause_restart_and_choosing_files() {
        if no_ipv6() {
            return;
        }
        let d = crate::fs::paths::test_dir("dl-torrent");
        let src = d.join("src");
        std::fs::create_dir_all(src.join("sub")).unwrap();
        let (a, b, c) = (noise(6_000_001, 1), noise(500_000, 2), noise(3_000_000, 3));
        std::fs::write(src.join("a.bin"), &a).unwrap();
        std::fs::write(src.join("sub/b.bin"), &b).unwrap();
        std::fs::write(src.join("z.bin"), &c).unwrap();
        let (magnet, _) = seeder(&src, "My: Pack", 3 << 19);
        // Found through a tracker, as usual, not named in the link.
        let (magnet, port) = magnet.split_once("&x.pe=127.0.0.1:").unwrap();
        let tracker = tracker(port.parse().unwrap());
        let magnet = format!("{magnet}&tr=http%3A%2F%2F127.0.0.1%3A{tracker}%2Fannounce");
        let out = d.join("out");
        // A folder of that name is there already: it is left alone.
        std::fs::create_dir_all(out.join("My_ Pack")).unwrap();
        let cfg = d.join("cfg");
        let m = open(&cfg);
        let id = m.add(&magnet, &out).unwrap();
        assert!(m.add(&magnet, &out).is_err(), "twice");
        until(&m, id, |i| i.torrent.as_ref().unwrap().files.len() == 3);
        let files = m.items()[0].torrent.clone().unwrap().files;
        let want: Vec<usize> = (0..3).filter(|&n| files[n].0 != "z.bin").collect();
        m.choose_files(id, want);
        until(&m, id, |i| {
            i.got() > 1_000_000 && !i.torrent.as_ref().unwrap().checking
        });
        m.pause(id);
        std::thread::sleep(Duration::from_millis(300));
        assert_eq!(m.items()[0].state, State::Paused);
        m.close();
        drop(m);
        let m = open(&cfg);
        let had = m.items()[0].got();
        assert!(had > 1_000_000, "remembered");
        m.resume(id);
        // Closed while it's going: it goes on by itself.
        until(&m, id, |i| i.got() > had + 200_000);
        m.close();
        drop(m);
        let m = open(&cfg);
        let i = m.items().remove(0);
        assert_eq!(i.state, State::Waiting);
        // The engine notes every part it has (of 64 KB) before it goes.
        let hash = i.torrent.as_ref().unwrap().hash.clone().unwrap();
        let note = cfg.join("torrents").join(format!("{hash}.bitv"));
        let noted = || {
            let b = std::fs::read(&note).unwrap_or_default();
            b.iter().map(|b| u64::from(b.count_ones())).sum::<u64>() * 65536
        };
        let t = Instant::now();
        while noted() + 65536 < i.got() {
            assert!(t.elapsed() < Duration::from_secs(8), "{} {i:?}", noted());
            std::thread::sleep(Duration::from_millis(50));
        }
        let i = until(&m, id, ended);
        assert_eq!(i.state, State::Done, "{i:?}");
        let f = i.file.unwrap();
        assert_eq!(f, out.join("My_ Pack (2)"));
        assert!(std::fs::read(f.join("a.bin")).unwrap() == a);
        assert!(std::fs::read(f.join("sub").join("b.bin")).unwrap() == b);
        assert!(!f.join("z.bin").exists(), "not wanted");
        assert_eq!(std::fs::read_dir(out.join("My_ Pack")).unwrap().count(), 0);
        // Nothing to do: the engine goes.
        m.tick();
        assert!(lock(&m.shared.engine).input.is_none());
    }

    #[test]
    fn torrent_file_sharing_and_removing() {
        if no_ipv6() {
            return;
        }
        let d = crate::fs::paths::test_dir("dl-torrent1");
        let src = d.join("src");
        std::fs::create_dir_all(&src).unwrap();
        let a = noise(12_000_000, 5);
        std::fs::write(src.join("one.bin"), &a).unwrap();
        let (magnet, bytes) = seeder(&src.join("one.bin"), "one.bin", 2 << 20);
        let out = d.join("out");
        let m = open(&d.join("cfg"));
        // Removed half way: what's there goes to the bin.
        let id = m.add(&magnet, &out).unwrap();
        until(&m, id, |i| {
            i.got() > 500_000 && !i.torrent.as_ref().unwrap().checking
        });
        assert!(out.join("one.bin").exists());
        // Also after a restart.
        m.close();
        drop(m);
        let m = open(&d.join("cfg"));
        let had = m.items()[0].got();
        let i = until(&m, id, |i| i.got() > had + 300_000);
        assert_eq!(i.state, State::Active, "{had} {i:?}");
        m.remove(id);
        let t = Instant::now();
        while out.join("one.bin").exists() {
            assert!(t.elapsed() < Duration::from_secs(10), "still there");
            std::thread::sleep(Duration::from_millis(50));
        }
        // Again, sharing afterwards until told to stop.
        m.configure_torrents(torrents::Config {
            up: 512 << 10,
            share: true,
            ..Default::default()
        });
        let id = m.add(&magnet, &out).unwrap();
        let i = until(&m, id, |i| i.torrent.as_ref().unwrap().sharing);
        assert_eq!(i.state, State::Done);
        assert!(std::fs::read(out.join("one.bin")).unwrap() == a);
        m.stop_sharing(id);
        assert!(!m.items()[0].torrent.as_ref().unwrap().sharing);
        // A .torrent file that isn't one.
        let bad = d.join("bad.torrent");
        std::fs::write(&bad, "hello").unwrap();
        let id = m.add(&bad.to_string_lossy(), &out).unwrap();
        let i = until(&m, id, ended);
        assert!(
            matches!(&i.state, State::Failed(e) if e.contains("isn't a torrent")),
            "{i:?}"
        );
        // A real one has its name and files at once (nobody to get it from).
        let good = d.join("good one.torrent");
        std::fs::write(&good, bytes).unwrap();
        let id = m.add(&good.to_string_lossy(), &out).unwrap();
        assert_eq!(m.items().last().unwrap().name, "good one");
        let i = until(&m, id, |i| i.name == "one.bin");
        assert_eq!(i.total, Some(12_000_000));
        m.close();
    }

    #[test]
    fn torrent_asks_first_and_repairs() {
        if no_ipv6() {
            return;
        }
        let d = crate::fs::paths::test_dir("dl-torrent-ask");
        let src = d.join("src");
        std::fs::create_dir_all(&src).unwrap();
        let (a, b) = (noise(3_000_000, 1), noise(400_000, 2));
        std::fs::write(src.join("a.bin"), &a).unwrap();
        std::fs::write(src.join("b.bin"), &b).unwrap();
        let (magnet, bytes) = seeder(&src, "Pack", 0);
        let port = magnet.split_once("&x.pe=127.0.0.1:").unwrap().1;
        let file = d.join("pack.torrent");
        std::fs::write(&file, bytes).unwrap();
        let (out, other) = (d.join("out"), d.join("other"));
        let m = open(&d.join("cfg"));
        // Nobody is named in the file: only our own tracker knows them.
        let t = format!(
            "http://127.0.0.1:{}/announce",
            tracker(port.parse().unwrap())
        );
        m.configure_torrents(torrents::Config {
            fixed: torrents::Fixed {
                peers: 32,
                incoming: false,
                trackers: vec![t],
            },
            ..Default::default()
        });
        let id = m.queue(&file.to_string_lossy(), &out, true).unwrap();
        let i = until(&m, id, Item::asks);
        assert_eq!((i.name.as_str(), i.total), ("Pack", Some(3_400_000)));
        assert!(!out.exists(), "nothing made before the choice");
        m.resume(id);
        assert!(m.items()[0].asks(), "resuming doesn't answer for the user");
        let again = m.queue(&file.to_string_lossy(), &out, true).unwrap();
        let i = until(&m, again, ended);
        assert!(matches!(&i.state, State::Failed(e) if e.contains("already")));
        m.remove(again);
        // The answer can come after a restart, without the file.
        m.close();
        let config = lock(&m.shared.engine).config.clone();
        drop(m);
        std::fs::remove_file(&file).unwrap();
        let m = open(&d.join("cfg"));
        m.configure_torrents(config);
        let files = m.items()[0].torrent.clone().unwrap().files;
        let n = files.iter().position(|f| f.0 == "a.bin").unwrap();
        m.begin(id, &[n], &other);
        let i = until(&m, id, ended);
        assert_eq!(i.state, State::Done, "{i:?}");
        let f = other.join("Pack");
        assert!(std::fs::read(f.join("a.bin")).unwrap() == a);
        assert!(!f.join("b.bin").exists());
        assert!(torrents::magnet_hash(&i.magnet().unwrap()).is_some());
        // Damaged: found and repaired. The user's own b.bin is left alone.
        let mut bad = a.clone();
        bad[1_000_000..1_200_000].fill(7);
        std::fs::write(f.join("a.bin"), &bad).unwrap();
        std::fs::write(f.join("b.bin"), "mine").unwrap();
        m.check_again(id);
        let i = until(&m, id, |i| i.state != State::Waiting && ended(i));
        assert_eq!(i.state, State::Done, "{i:?}");
        assert!(std::fs::read(f.join("a.bin")).unwrap() == a, "repaired");
        assert!(f.join("b.bin").exists(), "not Swift's to delete");
        // Finished once: removing it keeps the files, also while it's checked.
        m.check_again(id);
        m.tick();
        m.remove(id);
        std::thread::sleep(Duration::from_millis(1500));
        assert!(f.join("a.bin").exists(), "stays");
        let kept = d.join("cfg/torrents/details");
        assert_eq!(std::fs::read_dir(kept).unwrap().count(), 0);
        m.close();
    }

    #[test]
    fn sharing_ends_at_the_limit() {
        let d = crate::fs::paths::test_dir("dl-torrent-ratio");
        let m = open(&d);
        m.configure_torrents(torrents::Config {
            share: true,
            ratio: 200,
            ..Default::default()
        });
        let id = m.add(
            "magnet:?xt=urn:btih:0123456789abcdef0123456789abcdef01234567",
            &d,
        );
        let id = id.unwrap();
        let j = m.job(id).unwrap();
        {
            let mut i = lock(&j.item);
            i.state = State::Done;
            i.torrent.as_mut().unwrap().sharing = true;
        }
        let stat = |sent| {
            let s = torrents::Stat {
                id,
                got: 1000,
                total: 1000,
                sent,
                ..Default::default()
            };
            on_event(&m.shared, 0, Event::Stat(s));
            let t = m.items()[0].torrent.clone().unwrap();
            (t.sent, t.sharing)
        };
        assert_eq!(stat(900), (900, true));
        assert_eq!(stat(1000), (1000, true));
        assert_eq!(stat(400), (1400, true), "the engine started over");
        assert_eq!(stat(1000), (2000, false), "twice its size");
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
