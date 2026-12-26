//! Torrents for the download manager, with librqbit.
//!
//! The engine runs in its own process (`swift --torrent-engine`), started
//! when the first torrent starts and ended with the last. So Swift itself
//! stays small, and an engine that crashes on data from strangers can't take
//! Swift's window with it. The two talk in JSON lines over stdin and stdout;
//! the engine quits when its stdin closes.
//!
//! It only makes outgoing connections unless the user lets others connect:
//! listening makes Windows ask about the firewall, and it isn't needed to
//! download.

use librqbit::api::TorrentIdOrHash;
use librqbit::limits::LimitsConfig;
use librqbit::{
    AddTorrent, AddTorrentOptions, AddTorrentResponse, ManagedTorrent, Session, SessionOptions,
    SessionPersistenceConfig, TorrentStatsState,
};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::SocketAddr;
use std::num::NonZeroU32;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::mpsc;

pub const ARG: &str = "--torrent-engine";
const MAX_TORRENT_FILE: u64 = 32 << 20;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Add {
    pub id: u64,
    /// Magnet link, web link to a .torrent file, or a path to one.
    pub src: String,
    /// Where new torrents go.
    pub dir: PathBuf,
    /// Known from before: go on in this folder.
    pub folder: Option<PathBuf>,
    pub hash: Option<String>,
    /// Files to get (`None` = all).
    pub only: Option<Vec<usize>>,
    /// Only find out what's in it; the user chooses first.
    pub hold: bool,
    /// Look at the files on the disk again.
    pub check: bool,
    /// Who had it, from when it was held.
    pub peers: Vec<SocketAddr>,
}

/// Limits in bytes per second (0 = none).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Config {
    pub down: u32,
    pub up: u32,
    /// Go on uploading finished torrents, until this many percent of their
    /// size was sent (0 = no end; Swift looks after that).
    pub share: bool,
    pub ratio: u32,
    pub fixed: Fixed,
}

/// What an engine can't change while it runs.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Fixed {
    /// Connections per torrent (0 = the usual number).
    pub peers: usize,
    /// Let others connect to us.
    pub incoming: bool,
    /// Extra trackers for every torrent that isn't private.
    pub trackers: Vec<String>,
}

/// Swift → engine.
#[derive(Debug, Serialize, Deserialize)]
pub enum Cmd {
    /// Always first. `keep`: torrents still in Swift's list (hashes).
    Start {
        dir: PathBuf,
        keep: Vec<String>,
        dht: bool,
        fixed: Fixed,
    },
    Config(Config),
    Add(Add),
    Pause(u64),
    Files(u64, Vec<usize>),
    /// Let go of it. The files stay.
    Remove(u64),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Meta {
    pub id: u64,
    pub hash: String,
    pub name: String,
    pub folder: PathBuf,
    /// The file, or the torrent's own folder.
    pub path: PathBuf,
    pub files: Vec<(String, u64)>,
    pub trackers: Vec<String>,
    /// Waiting for the user's choice: nothing was made on the disk.
    pub held: bool,
    pub peers: Vec<SocketAddr>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Stat {
    pub id: u64,
    /// Looking at what's on the disk already.
    pub checking: bool,
    pub got: u64,
    pub total: u64,
    /// Bytes uploaded since the engine started.
    pub sent: u64,
    pub peers: usize,
    /// Everyone it heard of.
    pub found: usize,
}

/// Engine → Swift.
#[derive(Debug, Serialize, Deserialize)]
pub enum Event {
    Meta(Meta),
    Stat(Stat),
    /// Everything wanted is there. `sharing`: it goes on uploading.
    Done {
        id: u64,
        sharing: bool,
    },
    Failed(u64, String),
    /// The files are closed.
    Removed(u64),
}

// ---------------------------------------------------------------------------
// Links.

/// A magnet link for a BitTorrent v1 torrent, and its hash.
pub fn magnet_hash(s: &str) -> Option<String> {
    let s = s.trim();
    let q = s
        .get(..8)
        .filter(|p| p.eq_ignore_ascii_case("magnet:?"))
        .map(|_| &s[8..])?;
    if s.contains(|c: char| c.is_control() || c.is_whitespace()) {
        return None;
    }
    params(q, "xt").find_map(|v| {
        let v = v.to_ascii_lowercase();
        let h = v.strip_prefix("urn:btih:")?.to_string();
        let hex = h.len() == 40 && h.bytes().all(|b| b.is_ascii_hexdigit());
        let b32 = h.len() == 32 && h.bytes().all(|b| b.is_ascii_alphanumeric());
        (hex || b32).then_some(h)
    })
}

pub fn params<'a>(query: &'a str, key: &'a str) -> impl Iterator<Item = String> + 'a {
    query
        .split('&')
        .filter_map(|p| p.split_once('='))
        .filter(move |(k, _)| {
            // xt.1=, xt.2= …
            k.split('.')
                .next()
                .is_some_and(|k| k.eq_ignore_ascii_case(key))
                || *k == key
        })
        .map(|(_, v)| crate::downloads::percent_decode(v))
}

/// Peers named in the link (`x.pe=host:port`, IP addresses only).
fn magnet_peers(s: &str) -> Vec<SocketAddr> {
    let q = s.split_once('?').map_or("", |(_, q)| q);
    q.split('&')
        .filter_map(|p| p.strip_prefix("x.pe="))
        .filter_map(|v| crate::downloads::percent_decode(v).parse().ok())
        .collect()
}

/// A link to a torrent that came as a file.
pub fn magnet(hash: &str, name: &str, trackers: &[String]) -> String {
    let enc = |s: &str| {
        s.bytes().fold(String::new(), |mut o, b| {
            if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) {
                o.push(b as char);
            } else {
                o += &format!("%{b:02X}");
            }
            o
        })
    };
    let mut m = format!("magnet:?xt=urn:btih:{hash}&dn={}", enc(name));
    for t in trackers {
        m += &format!("&tr={}", enc(t));
    }
    m
}

/// Tracker addresses in what the user typed.
pub fn tracker_list(text: &str) -> Vec<String> {
    let ok = |w: &&str| {
        ["http://", "https://", "udp://"].iter().any(|p| {
            w.get(..p.len()).is_some_and(|h| h.eq_ignore_ascii_case(p)) && w.len() > p.len()
        })
    };
    let list = text.split([' ', '\n', '\r', '\t', ',']).filter(ok);
    list.take(100).map(str::to_string).collect()
}

/// Where a torrent's .torrent file is kept while it's in the list.
pub fn details_file(dir: &Path, hash: &str) -> PathBuf {
    dir.join("details").join(format!("{hash}.torrent"))
}

/// Can this name be a file or folder here? librqbit already refuses "..",
/// slashes and backslashes.
fn name_ok(part: &str, windows: bool) -> bool {
    if part.is_empty() || part == "." || part == ".." || part.contains(['/', '\\', '\0']) {
        return false;
    }
    !windows
        || (!part.contains(|c: char| c.is_control() || "<>:\"|?*".contains(c))
            && !part.ends_with(['.', ' '])
            && !crate::downloads::is_device_name(part))
}

// ---------------------------------------------------------------------------
// The engine process.

type Handle = Arc<ManagedTorrent>;

#[derive(Default)]
struct Torrent {
    handle: Option<Handle>,
    /// Finding the torrent's details, or adding it.
    task: Option<tokio::task::AbortHandle>,
    done: bool,
    single: bool,
    /// Wanted, not paused.
    run: bool,
    /// Its files were there before: never tidy up between them.
    checked: bool,
    /// Files to get, until the engine has it that way.
    only: Option<HashSet<usize>>,
}

/// Runs until `input` ends.
pub fn serve(input: impl Read + Send + 'static, out: impl Write + Send + 'static) {
    let (tx, rx) = mpsc::unbounded_channel();
    let _ = std::thread::Builder::new()
        .name("torrent-commands".into())
        .spawn(move || {
            for line in BufReader::new(input).lines().map_while(Result::ok) {
                if let Ok(c) = serde_json::from_str::<Cmd>(&line)
                    && tx.send(c).is_err()
                {
                    break;
                }
            }
        });
    let Ok(rt) = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .max_blocking_threads(8)
        .enable_all()
        .build()
    else {
        return;
    };
    rt.block_on(engine(rx, Out(Arc::new(std::sync::Mutex::new(out)))));
    rt.shutdown_timeout(Duration::from_secs(1));
}

struct Out<W>(Arc<std::sync::Mutex<W>>);

impl<W> Clone for Out<W> {
    fn clone(&self) -> Self {
        Out(self.0.clone())
    }
}

impl<W: Write> Out<W> {
    fn send(&self, e: &Event) {
        if let Ok(mut s) = serde_json::to_string(e) {
            s.push('\n');
            let mut w = self.0.lock().unwrap_or_else(|e| e.into_inner());
            let _ = w.write_all(s.as_bytes()).and_then(|()| w.flush());
        }
    }
}

/// An error for people. `e` is the whole chain (`{:#}`).
fn plain(e: &str) -> String {
    let low = e.to_ascii_lowercase();
    if low.contains("no space") || low.contains("os error 112") {
        return "The drive is full".into();
    }
    if low.contains("access is denied") || low.contains("permission denied") {
        return "Swift isn't allowed to write there".into();
    }
    if low.contains("os error 97") || low.contains("os error 10047") {
        return "Torrents need IPv6, which is switched off on this computer".into();
    }
    if low.contains("error decoding torrent") || low.contains("infohash") {
        return "That isn't a torrent Swift can read".into();
    }
    e.chars().take(200).collect()
}

macro_rules! say {
    ($r:expr) => {
        $r.map_err(|e| plain(&format!("{e:#}")))
    };
}

struct Engine<W> {
    dir: PathBuf,
    session: Arc<Session>,
    list: HashMap<u64, Torrent>,
    out: Out<W>,
    share: bool,
}

/// `None`: it's held.
type Added = (u64, Result<Option<(Handle, bool)>, String>);

async fn engine<W: Write + Send + 'static>(mut rx: mpsc::UnboundedReceiver<Cmd>, out: Out<W>) {
    let Some(Cmd::Start {
        dir,
        keep,
        dht,
        fixed,
    }) = rx.recv().await
    else {
        return;
    };
    let _ = std::fs::create_dir_all(&dir);
    // The engine before this one may still be closing its files.
    let lock_at = dir.join("engine.lock");
    let _lock = tokio::task::spawn_blocking(move || {
        let f = std::fs::File::create(lock_at)?;
        f.lock().map(|()| f)
    })
    .await;
    let mut session = start(&dir, dht, &fixed).await;
    if session.is_err() {
        // What it remembers may be broken: without it, it looks at the files.
        for f in ["session.json", "dht.json"] {
            let _ = std::fs::remove_file(dir.join(f));
        }
        session = start(&dir, dht, &fixed).await;
    }
    if session.is_err() && fixed.incoming {
        // Something is in the way of listening: go without.
        let fixed = Fixed {
            incoming: false,
            ..fixed
        };
        session = start(&dir, dht, &fixed).await;
    }
    let session = match session {
        Ok(s) => s,
        Err(e) => {
            // Tell every torrent that asks.
            while let Some(c) = rx.recv().await {
                if let Cmd::Add(a) = c {
                    out.send(&Event::Failed(a.id, e.clone()));
                }
            }
            return;
        }
    };
    // What the last session left behind waits until Swift asks for it.
    let old: Vec<Handle> = session.with_torrents(|l| l.map(|(_, h)| h.clone()).collect());
    for h in old {
        if keep.contains(&hash_of(&h)) {
            let _ = session.pause(&h).await;
        } else {
            let _ = session.delete(TorrentIdOrHash::Id(h.id()), false).await;
        }
    }
    let mut e = Engine {
        dir: dir.clone(),
        session,
        list: HashMap::new(),
        out,
        share: false,
    };
    let (atx, mut arx) = mpsc::unbounded_channel::<Added>();
    let mut tick = tokio::time::interval(Duration::from_millis(700));
    loop {
        tokio::select! {
            c = rx.recv() => match c {
                Some(c) => e.command(c, &atx).await,
                None => break,
            },
            Some(a) = arx.recv() => e.added(a).await,
            _ = tick.tick() => e.look().await,
        }
    }
    e.session.stop().await;
    // librqbit only notes every 16 MB which parts are there, and would get
    // the last ones again.
    let api = librqbit::api::Api::new(e.session.clone(), None);
    let all: Vec<Handle> = e
        .session
        .with_torrents(|l| l.map(|(_, h)| h.clone()).collect());
    for h in all {
        if let Ok((have, _)) = api.api_dump_haves(TorrentIdOrHash::Id(h.id())) {
            let _ = std::fs::write(
                dir.join(format!("{}.bitv", hash_of(&h))),
                have.as_raw_slice(),
            );
        }
    }
}

fn hash_of(h: &Handle) -> String {
    format!("{:?}", h.info_hash()).to_ascii_lowercase()
}

async fn start(dir: &Path, dht: bool, fixed: &Fixed) -> Result<Arc<Session>, String> {
    let opts = SessionOptions {
        dht: dht.then(|| librqbit::DhtSessionConfig {
            bootstrap_addrs: None,
            port: None,
            persistence: Some(librqbit::dht::DhtPersistenceConfig {
                dump_interval: None,
                config_filename: Some(dir.join("dht.json")),
            }),
        }),
        fastresume: true,
        persistence: Some(SessionPersistenceConfig::Json {
            folder: Some(dir.to_path_buf()),
        }),
        listen: fixed.incoming.then(|| librqbit::ListenerOptions {
            enable_upnp_port_forwarding: true,
            ..Default::default()
        }),
        peer_limit: (fixed.peers > 0).then_some(fixed.peers),
        trackers: fixed
            .trackers
            .iter()
            .filter_map(|t| t.parse().ok())
            .collect(),
        disable_local_service_discovery: true,
        ratelimits: LimitsConfig::default(),
        client_name_and_version: Some(concat!("Swift ", env!("CARGO_PKG_VERSION")).into()),
        ..Default::default()
    };
    say!(Session::new_with_opts(dir.join("unused"), opts).await)
}

impl<W: Write + Send + 'static> Engine<W> {
    async fn command(&mut self, c: Cmd, atx: &mpsc::UnboundedSender<Added>) {
        match c {
            Cmd::Start { .. } => {}
            Cmd::Config(Config {
                down, up, share, ..
            }) => {
                self.session
                    .ratelimits
                    .set_download_bps(NonZeroU32::new(down));
                self.session.ratelimits.set_upload_bps(NonZeroU32::new(up));
                self.share = share;
            }
            Cmd::Add(a) => {
                if a.check
                    && let Some(t) = self.list.remove(&a.id)
                    && let Some(t) = t.task
                {
                    t.abort();
                }
                let t = self.list.entry(a.id).or_default();
                t.run = true;
                t.checked |= a.check;
                if let Some(h) = &t.handle {
                    if h.is_paused() {
                        let _ = self.session.unpause(h).await;
                    }
                    return;
                }
                if t.task.as_ref().is_some_and(|t| !t.is_finished()) {
                    return;
                }
                let (session, out, atx) = (self.session.clone(), self.out.clone(), atx.clone());
                let (id, dir) = (a.id, self.dir.clone());
                let task = tokio::spawn(async move {
                    let r = add(&session, a, &dir, &out).await;
                    let _ = atx.send((id, r));
                });
                t.task = Some(task.abort_handle());
            }
            Cmd::Pause(id) => {
                let Some(t) = self.list.get_mut(&id) else {
                    return;
                };
                t.run = false;
                if let Some(t) = t.task.take() {
                    t.abort();
                }
                if let Some(h) = &t.handle {
                    let _ = self.session.pause(h).await;
                }
            }
            Cmd::Files(id, only) => {
                if let Some(t) = self.list.get_mut(&id) {
                    t.only = Some(only.into_iter().collect());
                    self.look().await;
                }
            }
            Cmd::Remove(id) => {
                if let Some(t) = self.list.remove(&id) {
                    self.let_go(t).await;
                }
                self.out.send(&Event::Removed(id));
            }
        }
    }

    async fn added(&mut self, (id, r): Added) {
        match r {
            Ok(None) => {
                self.list.remove(&id);
            }
            Ok(Some((h, single))) => {
                let Some(t) = self.list.get_mut(&id) else {
                    let _ = self
                        .session
                        .delete(TorrentIdOrHash::Id(h.id()), false)
                        .await;
                    return;
                };
                // Paused meanwhile: then `task` was taken.
                if t.task.take().is_none() {
                    let _ = self.session.pause(&h).await;
                }
                t.handle = Some(h);
                t.single = single;
            }
            Err(e) => {
                self.list.remove(&id);
                self.out.send(&Event::Failed(id, e));
            }
        }
    }

    /// Once in a while: tell Swift how it's going.
    async fn look(&mut self) {
        let mut over = Vec::new();
        for (&id, t) in &mut self.list {
            let Some(h) = &t.handle else { continue };
            let s = h.stats();
            if let TorrentStatsState::Error = s.state {
                let e = s.error.unwrap_or_default();
                over.push(id);
                self.out.send(&Event::Failed(id, plain(&e)));
                continue;
            }
            let checking = matches!(s.state, TorrentStatsState::Initializing { .. });
            // librqbit forgets a start or pause that comes while it looks at
            // the files, so make sure of it here.
            let paused = matches!(
                s.state,
                TorrentStatsState::Paused | TorrentStatsState::Initializing { paused: true }
            );
            if let Some(only) = t.only.as_ref().filter(|_| !checking) {
                if self.session.update_only_files(h, only).await.is_ok() {
                    t.only = None;
                }
                continue; // the numbers are for the files before
            }
            if t.run && paused {
                let _ = self.session.unpause(h).await;
            } else if !t.run && !paused {
                let _ = self.session.pause(h).await;
            }
            if t.run {
                let peers = s.live.map(|l| l.snapshot.peer_stats);
                #[allow(clippy::useless_conversion)]
                self.out.send(&Event::Stat(Stat {
                    id,
                    checking,
                    got: s.progress_bytes,
                    total: s.total_bytes,
                    sent: s.uploaded_bytes,
                    peers: peers
                        .as_ref()
                        .map_or(0, |p| usize::try_from(p.live).unwrap_or(0)),
                    found: peers
                        .as_ref()
                        .map_or(0, |p| usize::try_from(p.seen).unwrap_or(0)),
                }));
            }
            if t.run && !checking && s.finished {
                if !t.done {
                    t.done = true;
                    if self.share {
                        self.out.send(&Event::Done { id, sharing: true });
                    }
                }
                if !self.share {
                    over.push(id);
                }
            }
        }
        for id in over {
            if let Some(t) = self.list.remove(&id) {
                let done = t.done;
                self.let_go(t).await;
                if done {
                    // Now nothing has the files open any more.
                    self.out.send(&Event::Done { id, sharing: false });
                }
            }
        }
    }

    /// Stop with a torrent and close its files. They stay, except what
    /// arrived of files the user didn't want: pieces go across file borders,
    /// so a neighbour gets a few bytes and looks like a whole file.
    async fn let_go(&self, t: Torrent) {
        if let Some(t) = t.task {
            t.abort();
        }
        let Some(h) = t.handle else { return };
        let have = h.stats().file_progress;
        let only = h.only_files();
        let folder = h.output_folder().to_path_buf();
        let files = h
            .with_metadata(|m| {
                m.file_infos
                    .iter()
                    .map(|f| (f.relative_filename.clone(), f.len))
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        let _ = self
            .session
            .delete(TorrentIdOrHash::Id(h.id()), false)
            .await;
        drop(h);
        let Some(only) = only.filter(|_| t.done && !t.single && !t.checked) else {
            return;
        };
        for (n, (name, len)) in files.iter().enumerate() {
            if !only.contains(&n) && have.get(n).is_some_and(|h| h < len) {
                let _ = std::fs::remove_file(folder.join(name));
            }
        }
    }
}

/// Find the torrent's details, choose its folder and start it.
async fn add<W: Write + Send + 'static>(
    session: &Arc<Session>,
    a: Add,
    dir: &Path,
    out: &Out<W>,
) -> Result<Option<(Handle, bool)>, String> {
    // The last session had it already.
    if let Some(hash) = &a.hash {
        let old =
            session.with_torrents(|l| l.map(|(_, h)| h).find(|h| hash_of(h) == *hash).cloned());
        if let Some(h) = old {
            let single = h
                .with_metadata(|m| m.file_infos.len() == 1)
                .unwrap_or_default();
            let peers = magnet_peers(&a.src);
            if peers.is_empty() && !a.check {
                if let Some(only) = &a.only {
                    let only = only.iter().copied().collect();
                    let _ = session.update_only_files(&h, &only).await;
                }
                // `look` starts it, unless it runs already.
                return Ok(Some((h, single)));
            }
            // The session doesn't remember who the link named: add it anew,
            // which looks at what's on the disk.
            let folder = h.output_folder().to_path_buf();
            let bytes = say!(h.with_metadata(|m| m.torrent_bytes.clone()))?;
            let id = TorrentIdOrHash::Id(h.id());
            drop(h);
            say!(session.delete(id, false).await)?;
            let add = AddTorrent::from_bytes(bytes);
            return begin(session, add, &a, &folder, peers)
                .await
                .map(|h| Some((h, single)));
        }
    }
    let magnet = magnet_hash(&a.src).is_some();
    let kept = a.hash.as_ref().map(|h| details_file(dir, h));
    let src = || -> Result<AddTorrent<'static>, String> {
        if let Some(b) = kept.and_then(|f| std::fs::read(f).ok()) {
            return Ok(AddTorrent::from_bytes(b));
        }
        if magnet || crate::downloads::web_link(&a.src).is_some() {
            return Ok(AddTorrent::from_url(a.src.clone()));
        }
        let f = std::fs::File::open(&a.src).map_err(|e| format!("The torrent file: {e}"))?;
        let mut b = Vec::new();
        f.take(MAX_TORRENT_FILE)
            .read_to_end(&mut b)
            .map_err(|e| format!("The torrent file: {e}"))?;
        Ok(AddTorrent::from_bytes(b))
    };
    let mut peers = magnet_peers(&a.src);
    peers.extend(&a.peers);
    let list = AddTorrentOptions {
        list_only: true,
        initial_peers: Some(peers.clone()),
        ..Default::default()
    };
    let AddTorrentResponse::ListOnly(l) = say!(session.add_torrent(src()?, Some(list)).await)?
    else {
        return Err("That torrent is already in the list".into());
    };
    let files: Vec<(Vec<String>, u64)> = l
        .info
        .iter_file_details()
        .map(|f| (f.filename.to_vec(), f.len))
        .collect();
    for (parts, _) in &files {
        if let Some(bad) = parts.iter().find(|p| !name_ok(p, cfg!(windows))) {
            return Err(format!("It has a file name that isn't allowed here: {bad}"));
        }
    }
    let single = files.len() == 1 && files[0].0.len() == 1;
    let title = l
        .info
        .name()
        .and_then(|n| crate::downloads::safe_name(&n))
        .or_else(|| crate::downloads::safe_name(&files.first()?.0.concat()))
        .unwrap_or_else(|| "Torrent".into());
    let hash = format!("{:?}", l.info_hash).to_ascii_lowercase();
    let trackers = librqbit::torrent_from_bytes(&l.torrent_bytes)
        .map(|t| {
            t.iter_announce()
                .map(|a| String::from_utf8_lossy(a.as_ref()).into_owned())
                .filter(|a| !a.is_empty())
                .collect()
        })
        .unwrap_or_default();
    let kept = details_file(dir, &hash);
    if !kept.exists() {
        let _ = std::fs::create_dir_all(dir.join("details"));
        let _ = std::fs::write(kept, &l.torrent_bytes);
    }
    peers.extend(l.seen_peers);
    let folder = match a.folder.clone() {
        Some(f) => f,
        None if a.hold => PathBuf::new(),
        None => {
            let f = if !single {
                crate::fs::paths::unique_path(&a.dir, &title)
            } else if a.dir.join(&files[0].0[0]).symlink_metadata().is_ok() {
                // Never write into a file that's there already.
                let stem = title.rsplit_once('.').map_or(title.as_str(), |(s, _)| s);
                crate::fs::paths::unique_path(&a.dir, stem)
            } else {
                a.dir.clone()
            };
            std::fs::create_dir_all(&f)
                .map_err(|e| plain(&format!("Could not make the folder: {e}")))?;
            f
        }
    };
    let name = if single { files[0].0[0].clone() } else { title };
    out.send(&Event::Meta(Meta {
        id: a.id,
        hash,
        trackers,
        held: a.hold,
        peers: if a.hold {
            peers.iter().take(200).copied().collect()
        } else {
            Vec::new()
        },
        path: if single {
            folder.join(&name)
        } else {
            folder.clone()
        },
        name,
        folder: folder.clone(),
        files: files
            .iter()
            .map(|(p, len)| (p.join(std::path::MAIN_SEPARATOR_STR), *len))
            .collect(),
    }));
    if a.hold {
        return Ok(None);
    }
    let add = AddTorrent::from_bytes(l.torrent_bytes);
    begin(session, add, &a, &folder, peers)
        .await
        .map(|h| Some((h, single)))
}

async fn begin(
    session: &Arc<Session>,
    torrent: AddTorrent<'static>,
    a: &Add,
    folder: &Path,
    peers: Vec<SocketAddr>,
) -> Result<Handle, String> {
    // The details from a magnet link don't name its trackers.
    let trackers = magnet_hash(&a.src).and_then(|_| {
        let (_, q) = a.src.split_once('?')?;
        Some(params(q, "tr").collect())
    });
    let opts = AddTorrentOptions {
        overwrite: true,
        only_files: a.only.clone(),
        output_folder: Some(folder.to_string_lossy().into_owned()),
        initial_peers: Some(peers),
        trackers,
        ..Default::default()
    };
    match say!(session.add_torrent(torrent, Some(opts)).await)? {
        AddTorrentResponse::Added(_, h) => Ok(h),
        _ => Err("That torrent is already in the list".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn magnets() {
        let h = "0123456789abcdef0123456789ABCDEF01234567";
        let m = format!("magnet:?xt=urn:btih:{h}&dn=a%20b&tr=udp%3A%2F%2Fx%3A1&x.pe=127.0.0.1:80");
        assert_eq!(magnet_hash(&m), Some(h.to_ascii_lowercase()));
        assert_eq!(magnet_peers(&m), ["127.0.0.1:80".parse().unwrap()]);
        assert_eq!(params(&m[8..], "tr").next().as_deref(), Some("udp://x:1"));
        for bad in [
            "magnet:?dn=x",
            "magnet:?xt=urn:btih:12",
            "https://x/",
            "é",
            "",
        ] {
            assert_eq!(magnet_hash(bad), None, "{bad}");
        }
        assert_eq!(magnet_hash(&format!("{m}\nx")), None);
        let m = magnet(&h.to_ascii_lowercase(), "é b&c", &["udp://x:1/a?b".into()]);
        assert_eq!(magnet_hash(&m), Some(h.to_ascii_lowercase()));
        let get = |k| params(&m[8..], k).next();
        assert_eq!(get("dn").as_deref(), Some("é b&c"));
        assert_eq!(get("tr").as_deref(), Some("udp://x:1/a?b"));
        assert_eq!(
            tracker_list("udp://a:1/x\n\nfile:///x, https://b/an udp:// é"),
            ["udp://a:1/x", "https://b/an"]
        );
    }

    #[test]
    fn names_from_strangers() {
        for bad in ["..", ".", "", "a/b", "a\\b"] {
            assert!(!name_ok(bad, false) && !name_ok(bad, true), "{bad}");
        }
        for bad in ["a:b", "C:", "NUL", "com1.txt", "x.", "x ", "a?"] {
            assert!(!name_ok(bad, true), "{bad}");
        }
        assert!(name_ok("a: b?", false) && name_ok("Ünï 1.0.mkv", true));
    }
}
