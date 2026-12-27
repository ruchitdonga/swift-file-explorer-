//! Sending files straight to another PC on the same network, without a
//! server, an account or a cable. See `wire` for the security, `discover`
//! for finding PCs, `files` for what is checked before anything is written.
//!
//! Receiving is off until it is switched on in Settings, and works while
//! Swift is open. A PC that isn't remembered is confirmed by the people:
//! both screens show the same six digits.

pub mod crypto;
pub mod discover;
pub mod files;
pub mod store;
pub mod wire;

use files::{Incoming, Item};
use std::io::Read;
use std::net::{IpAddr, SocketAddr, SocketAddrV4, TcpListener, TcpStream, UdpSocket};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::Relaxed, Ordering::SeqCst};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use wire::{Rx, Session, Tx};

/// Kinds of messages.
mod kind {
    pub const HELLO: u8 = 1;
    pub const PROOF: u8 = 2;
    pub const OFFER: u8 = 3;
    pub const OFFERED: u8 = 4;
    pub const ACCEPT: u8 = 5;
    pub const DECLINE: u8 = 6;
    pub const FILE: u8 = 7;
    pub const DATA: u8 = 8;
    pub const END: u8 = 9;
    pub const ALL: u8 = 10;
    pub const DONE: u8 = 11;
    pub const FAIL: u8 = 12;
}

/// People need time to walk to the other PC.
const PEOPLE: Duration = Duration::from_secs(180);
const NET: Duration = Duration::from_secs(30);
const CHUNK: usize = 256 * 1024;

#[derive(Clone, Debug, PartialEq)]
pub enum Stage {
    Connecting,
    /// Both compare the code; the sender says when it matches.
    Check,
    /// The receiver decides.
    Asked,
    Moving,
    Done,
    Failed(String),
}

#[derive(Clone, Debug)]
pub struct View {
    pub sending: bool,
    /// The other PC's name.
    pub peer: String,
    /// It says it's a phone (the app in `android/`).
    pub phone: bool,
    /// It proved to be the PC we remember.
    pub trusted: bool,
    pub code: String,
    pub stage: Stage,
    /// The first few names on offer.
    pub names: Vec<String>,
    /// Entries at the top, files in all, and their size.
    pub tops: usize,
    pub files: usize,
    pub bytes: u64,
    pub done: u64,
    pub started: Option<Instant>,
    /// Receiving: where the files are now.
    pub saved: Vec<PathBuf>,
    /// Files the sender couldn't read.
    pub skipped: usize,
}

impl View {
    pub fn over(&self) -> bool {
        matches!(self.stage, Stage::Done | Stage::Failed(_))
    }
}

pub enum Answer {
    Yes { remember: bool },
    No,
}

pub struct Transfer {
    view: Mutex<View>,
    answer: Mutex<Option<Sender<Answer>>>,
    stop: AtomicBool,
    link: Mutex<Option<TcpStream>>,
    wake: Box<dyn Fn() + Send + Sync>,
}

impl Transfer {
    fn new(sending: bool, peer: &str, wake: impl Fn() + Send + Sync + 'static) -> Arc<Self> {
        Arc::new(Self {
            view: Mutex::new(View {
                sending,
                peer: peer.to_string(),
                phone: false,
                trusted: false,
                code: String::new(),
                stage: Stage::Connecting,
                names: Vec::new(),
                tops: 0,
                files: 0,
                bytes: 0,
                done: 0,
                started: None,
                saved: Vec::new(),
                skipped: 0,
            }),
            answer: Mutex::new(None),
            stop: AtomicBool::new(false),
            link: Mutex::new(None),
            wake: Box::new(wake),
        })
    }

    pub fn view(&self) -> View {
        self.view.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    fn set(&self, f: impl FnOnce(&mut View)) {
        f(&mut self.view.lock().unwrap_or_else(|e| e.into_inner()));
        (self.wake)();
    }

    /// The user's answer to `Check` (sender) or `Asked` (receiver).
    pub fn reply(&self, a: Answer) {
        if let Ok(g) = self.answer.lock()
            && let Some(tx) = &*g
        {
            let _ = tx.send(a);
        }
    }

    pub fn cancel(&self) {
        self.stop.store(true, SeqCst);
        self.reply(Answer::No);
        if let Ok(l) = self.link.lock()
            && let Some(s) = &*l
        {
            let _ = s.shutdown(std::net::Shutdown::Both);
        }
    }

    fn stopped(&self) -> bool {
        self.stop.load(Relaxed)
    }

    /// Keep a handle, so that `cancel` can end a wait on the network.
    fn attach(&self, s: &TcpStream) {
        if let Ok(mut l) = self.link.lock() {
            *l = s.try_clone().ok();
        }
        if self.stopped() {
            let _ = s.shutdown(std::net::Shutdown::Both);
        }
    }

    fn questions(&self) -> Receiver<Answer> {
        let (tx, rx) = channel();
        if let Ok(mut a) = self.answer.lock() {
            *a = Some(tx);
        }
        rx
    }

    fn finish(&self, r: Result<(), String>) {
        let stopped = self.stopped();
        self.set(|v| {
            v.stage = match r {
                Ok(()) => Stage::Done,
                Err(_) if stopped => Stage::Failed("Cancelled".into()),
                Err(e) => Stage::Failed(e),
            }
        });
        if let Ok(mut l) = self.link.lock() {
            *l = None;
        }
    }
}

/// Who we are, and whether the other end is a PC we remember.
struct Met {
    id: String,
    name: String,
    phone: bool,
    trusted: bool,
}

fn meet(s: &mut Session, own: &store::Store, name: &str) -> Result<Met, String> {
    let hello = serde_json::json!({ "id": own.id, "name": name }).to_string();
    s.tx.send(kind::HELLO, hello.as_bytes())?;
    let (k, b) = s.rx.next(NET)?;
    let v: serde_json::Value = serde_json::from_slice(&b).unwrap_or_default();
    let text = |k: &str| v[k].as_str().unwrap_or_default().to_string();
    let id = text("id");
    if k != kind::HELLO || id.len() != 32 || !id.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err("The other side isn't Swift, or a newer version".into());
    }
    let secret = own
        .known
        .iter()
        .find(|k| k.id == id)
        .and_then(|k| k.secret());
    // Without a secret: random bytes, which prove nothing.
    let proof = match &secret {
        Some(k) => s.proof(k),
        None => crypto::random().ok_or("No random numbers")?,
    };
    s.tx.send(kind::PROOF, &proof)?;
    let (k, b) = s.rx.next(NET)?;
    let trusted = k == kind::PROOF && secret.is_some_and(|k| s.proves(&k, &b));
    let name = store::clean_name(&text("name"));
    Ok(Met {
        id,
        name: if name.is_empty() { "PC".into() } else { name },
        phone: v["phone"].as_bool() == Some(true),
        trusted,
    })
}

/// Waits for the user, and notices when the other end leaves meanwhile.
fn ask(q: &Receiver<Answer>, s: &Session, t: &Transfer) -> Result<Option<bool>, String> {
    let until = Instant::now() + PEOPLE;
    loop {
        match q.recv_timeout(Duration::from_millis(400)) {
            Ok(Answer::Yes { remember }) => return Ok(Some(remember)),
            Ok(Answer::No) | Err(RecvTimeoutError::Disconnected) => return Ok(None),
            Err(RecvTimeoutError::Timeout) => {}
        }
        if t.stopped() {
            return Ok(None);
        }
        if s.rx.gone() {
            return Err("The other device stopped".into());
        }
        if Instant::now() > until {
            return Err("Nobody answered".into());
        }
    }
}

// ---------------------------------------------------------------------------
// Sending.

/// Send `paths` to the PC at `addr`.
pub fn send(
    addr: SocketAddrV4,
    peer: &str,
    name: String,
    paths: Vec<PathBuf>,
    wake: impl Fn() + Send + Sync + 'static,
) -> Arc<Transfer> {
    let t = Transfer::new(true, peer, wake);
    let t2 = t.clone();
    let _ = std::thread::Builder::new()
        .name("nearby-send".into())
        .spawn(move || {
            let r = run_send(addr, &name, &paths, &t2);
            t2.finish(r);
        });
    t
}

fn run_send(
    addr: SocketAddrV4,
    name: &str,
    paths: &[PathBuf],
    t: &Arc<Transfer>,
) -> Result<(), String> {
    if !discover::is_local(IpAddr::V4(*addr.ip())) {
        return Err("Only addresses in your own network work (like 192.168.1.20)".into());
    }
    let (items, from) = files::list(paths, &|| t.stopped())?;
    describe(t, &items);
    let s = TcpStream::connect_timeout(&SocketAddr::V4(addr), Duration::from_secs(8))
        .map_err(|_| "Can't reach that PC. Is Swift open there, with receiving switched on?")?;
    t.attach(&s);
    let mut s = Session::new(s, true)?;
    let met = meet(&mut s, &store::load(), name)?;
    let mut remember = false;
    if !met.trusted {
        let q = t.questions();
        t.set(|v| {
            v.peer.clone_from(&met.name);
            v.code.clone_from(&s.code);
            v.stage = Stage::Check;
        });
        match ask(&q, &s, t)? {
            Some(r) => remember = r,
            None => return Err("Cancelled".into()),
        }
    }
    t.set(|v| {
        v.peer.clone_from(&met.name);
        v.trusted = met.trusted;
        v.stage = Stage::Asked;
    });
    // The names go out only now: to a PC that was checked.
    let mut part: Vec<&Item> = Vec::new();
    let mut size = 0;
    for i in &items {
        // JSON may need six bytes for one.
        let n = i.0.len() * 6 + 64;
        if size + n > wire::MAX - 64 {
            let b = serde_json::to_vec(&part).map_err(|e| e.to_string())?;
            s.tx.send(kind::OFFER, &b)?;
            part.clear();
            size = 0;
        }
        size += n;
        part.push(i);
    }
    let b = serde_json::to_vec(&part).map_err(|e| e.to_string())?;
    s.tx.send(kind::OFFER, &b)?;
    s.tx.send(kind::OFFERED, &[u8::from(remember)])?;
    let (k, b) = s.rx.next(PEOPLE + NET)?;
    match k {
        kind::ACCEPT => {
            if remember && b.first() == Some(&1) {
                store::remember(&met.id, &met.name, &s.pair_secret());
            }
        }
        kind::DECLINE => return Err(said(&b, "They said no")),
        _ => return Err("The other device sent something unexpected".into()),
    }
    t.set(|v| {
        v.stage = Stage::Moving;
        v.started = Some(Instant::now());
    });
    // The other PC may say why it stops while we are still sending.
    let Session { mut tx, mut rx, .. } = s;
    let (verdict, last) = channel();
    let _ = std::thread::Builder::new()
        .name("nearby-listen".into())
        .spawn(move || {
            let r = match rx.next(Duration::from_secs(7 * 24 * 3600)) {
                Ok((kind::DONE, _)) => Ok(()),
                Ok((kind::FAIL, b)) => Err(said(&b, "The other device stopped")),
                Ok(_) => Err("The other device sent something unexpected".into()),
                Err(e) => Err(e),
            };
            let over = r.is_err();
            let _ = verdict.send(r);
            // We may be stuck sending to somebody who no longer reads.
            if over {
                rx.close();
            }
        });
    let r = send_files(&mut tx, &items, &from, t);
    // After an error of ours, theirs may be on its way.
    let wait = if r.is_ok() { 120 } else { 1 };
    let theirs = last.recv_timeout(Duration::from_secs(wait));
    tx.close();
    match (r, theirs) {
        (Ok(()), Ok(r)) => r,
        (Ok(()), Err(_)) => Err("The other device doesn't answer".into()),
        (Err(_), Ok(Err(e))) => Err(e),
        (Err(e), _) => Err(e),
    }
}

/// A short text from the other PC.
fn said(b: &[u8], otherwise: &str) -> String {
    let s: String = String::from_utf8_lossy(b)
        .chars()
        .filter(|c| !c.is_control())
        .take(200)
        .collect();
    if s.is_empty() { otherwise.into() } else { s }
}

fn describe(t: &Transfer, items: &[Item]) {
    let tops: Vec<&Item> = items.iter().filter(|i| !i.0.contains('/')).collect();
    // A folder may be offered through its files only.
    let n = tops.len();
    t.set(|v| {
        v.names = tops
            .iter()
            .take(4)
            .map(|i| store::clean_name(&i.0))
            .collect();
        v.tops = n;
        v.files = items.iter().filter(|i| i.1.is_some()).count();
        v.bytes = items
            .iter()
            .fold(0, |n, i| n.saturating_add(i.1.unwrap_or(0)));
    });
}

fn send_files(tx: &mut Tx, items: &[Item], from: &[PathBuf], t: &Transfer) -> Result<(), String> {
    let mut buf = vec![0u8; CHUNK];
    let mut shown = Instant::now();
    let mut done = 0u64;
    let mut skipped = 0;
    for (i, (item, path)) in items.iter().zip(from).enumerate() {
        let Some(size) = item.1 else { continue };
        tx.send(kind::FILE, &(i as u32).to_le_bytes())?;
        let mut left = size;
        let good;
        match std::fs::File::open(crate::fs::paths::long_path(path)) {
            Ok(mut f) => {
                while left > 0 {
                    if t.stopped() {
                        return Err("Cancelled".into());
                    }
                    let want = left.min(CHUNK as u64) as usize;
                    match f.read(&mut buf[..want]) {
                        // Shorter than when we looked, or unreadable.
                        Ok(0) => break,
                        Ok(n) => {
                            tx.send(kind::DATA, &buf[..n])?;
                            left -= n as u64;
                            done += n as u64;
                        }
                        Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                        Err(_) => break,
                    }
                    if shown.elapsed() > Duration::from_millis(80) {
                        shown = Instant::now();
                        t.set(|v| v.done = done);
                    }
                }
                good = left == 0;
            }
            Err(_) => good = false,
        }
        skipped += usize::from(!good);
        tx.send(kind::END, &[u8::from(good)])?;
    }
    tx.send(kind::ALL, &[])?;
    t.set(|v| {
        v.done = done;
        v.skipped = skipped;
    });
    Ok(())
}

// ---------------------------------------------------------------------------
// Receiving.

#[derive(Clone, Debug, PartialEq)]
pub struct Config {
    pub name: String,
    pub folder: PathBuf,
    /// Take files from remembered PCs without a question.
    pub auto: bool,
}

type Fresh = Box<dyn Fn(Arc<Transfer>) + Send + Sync>;

struct Shared {
    config: Mutex<Config>,
    stop: AtomicBool,
    /// Connections being served.
    open: AtomicUsize,
    /// Somebody's request is on the screen (or about to be).
    asking: AtomicBool,
    /// Declined addresses: how often, and until when they are ignored.
    ignored: Mutex<Vec<(IpAddr, u32, Instant)>>,
    fresh: Fresh,
    wake: Arc<dyn Fn() + Send + Sync>,
}

/// Listens for other PCs while it lives.
pub struct Receiving {
    shared: Arc<Shared>,
    pub addr: SocketAddr,
}

impl Receiving {
    /// `fresh` gets each request as soon as there is something to show.
    pub fn start(
        port: u16,
        config: Config,
        fresh: impl Fn(Arc<Transfer>) + Send + Sync + 'static,
        wake: impl Fn() + Send + Sync + 'static,
    ) -> Result<Self, String> {
        let say = |e: std::io::Error| match e.kind() {
            std::io::ErrorKind::AddrInUse => {
                "Another Swift (or another program) is already receiving".to_string()
            }
            _ => format!("Can't receive: {e}"),
        };
        let any = std::net::Ipv4Addr::UNSPECIFIED;
        let udp = UdpSocket::bind((any, port)).map_err(say)?;
        let tcp = TcpListener::bind((any, port)).map_err(say)?;
        let addr = tcp.local_addr().map_err(say)?;
        let shared = Arc::new(Shared {
            config: Mutex::new(config.clone()),
            stop: AtomicBool::new(false),
            open: AtomicUsize::new(0),
            asking: AtomicBool::new(false),
            ignored: Mutex::new(Vec::new()),
            fresh: Box::new(fresh),
            wake: Arc::new(wake),
        });
        let s = shared.clone();
        std::thread::Builder::new()
            .name("nearby-answer".into())
            .spawn(move || {
                discover::respond(&udp, addr.port(), &store::load().id, &config.name, &s.stop)
            })
            .map_err(say)?;
        let s = shared.clone();
        std::thread::Builder::new()
            .name("nearby-receive".into())
            .spawn(move || listen(&tcp, &s))
            .map_err(say)?;
        Ok(Self { shared, addr })
    }

    /// New settings (another name needs a new start).
    pub fn configure(&self, c: Config) {
        if let Ok(mut old) = self.shared.config.lock() {
            *old = c;
        }
    }
}

impl Drop for Receiving {
    fn drop(&mut self) {
        self.shared.stop.store(true, SeqCst);
        // Both threads wait for the network: give them something.
        let to = (std::net::Ipv4Addr::LOCALHOST, self.addr.port());
        if let Ok(s) = UdpSocket::bind((std::net::Ipv4Addr::LOCALHOST, 0)) {
            let _ = s.send_to(b"", to);
        }
        let _ = TcpStream::connect_timeout(&to.into(), Duration::from_millis(300));
    }
}

fn listen(l: &TcpListener, shared: &Arc<Shared>) {
    loop {
        let r = l.accept();
        if shared.stop.load(SeqCst) {
            return;
        }
        let Ok((s, from)) = r else {
            std::thread::sleep(Duration::from_millis(100));
            continue;
        };
        let ignored = shared.ignored.lock().is_ok_and(|v| {
            v.iter()
                .any(|(ip, _, until)| *ip == from.ip() && *until > Instant::now())
        });
        if !discover::is_local(from.ip()) || ignored || shared.open.load(SeqCst) >= 6 {
            continue; // closes it
        }
        shared.open.fetch_add(1, SeqCst);
        let sh = shared.clone();
        let ok = std::thread::Builder::new()
            .name("nearby-in".into())
            .spawn(move || {
                serve(s, from.ip(), &sh);
                sh.open.fetch_sub(1, SeqCst);
            });
        if ok.is_err() {
            shared.open.fetch_sub(1, SeqCst);
        }
    }
}

/// Lets go of the question on the screen, also when a step fails.
struct Asking<'a>(&'a AtomicBool);
impl Drop for Asking<'_> {
    fn drop(&mut self) {
        self.0.store(false, SeqCst);
    }
}

fn serve(s: TcpStream, from: IpAddr, shared: &Arc<Shared>) {
    let wake = shared.wake.clone();
    let t = Transfer::new(false, "PC", move || wake());
    t.attach(&s);
    let Ok(mut s) = Session::new(s, false) else {
        return; // never came as far as a name: nothing to show
    };
    let Ok(config) = shared.config.lock().map(|c| c.clone()) else {
        return;
    };
    let Ok(met) = meet(&mut s, &store::load(), &config.name) else {
        return;
    };
    // One question at a time.
    if shared.asking.swap(true, SeqCst) {
        let _ =
            s.tx.send(kind::DECLINE, b"Somebody else is just sending to that PC");
        goodbye(s.rx, &s.tx);
        return;
    }
    let asking = Asking(&shared.asking);
    let r = run_receive(&mut s, &met, &config, &t, asking, shared, from);
    if let Err(e) = &r {
        let _ = s.tx.send(kind::FAIL, e.as_bytes());
        t.finish(r);
        goodbye(s.rx, &s.tx);
    } else {
        t.finish(r);
        goodbye(s.rx, &s.tx);
    }
}

/// Closing at once could take our last words with it: let the other end
/// close first, for a moment.
fn goodbye(mut rx: Rx, tx: &Tx) {
    let until = Instant::now() + Duration::from_secs(2);
    while Instant::now() < until && rx.next(Duration::from_secs(1)).is_ok() {}
    tx.close();
}

fn run_receive(
    s: &mut Session,
    met: &Met,
    config: &Config,
    t: &Arc<Transfer>,
    asking: Asking,
    shared: &Shared,
    from: IpAddr,
) -> Result<(), String> {
    let q = t.questions();
    let quiet = met.trusted && config.auto;
    t.set(|v| {
        v.peer.clone_from(&met.name);
        v.phone = met.phone;
        v.trusted = met.trusted;
        if !met.trusted {
            v.code.clone_from(&s.code);
            v.stage = Stage::Check;
        }
    });
    if !met.trusted {
        // The code has to be on both screens now.
        (shared.fresh)(t.clone());
    }
    let mut items: Vec<Item> = Vec::new();
    let wait = if met.trusted { NET } else { PEOPLE };
    let until = Instant::now() + wait + NET;
    let remember = loop {
        let left = until.saturating_duration_since(Instant::now());
        let (k, b) = match s.rx.next(left.min(wait)) {
            Ok(m) => m,
            Err(e) => {
                // Refused by the user while the code was on the screen.
                if t.stopped() {
                    shared.ignore(from);
                }
                return Err(e);
            }
        };
        match k {
            kind::OFFER => {
                let mut part: Vec<Item> =
                    serde_json::from_slice(&b).map_err(|_| "The offer can't be read")?;
                if items.len() + part.len() > files::MAX_ENTRIES {
                    return Err("Too many files".into());
                }
                items.append(&mut part);
            }
            kind::OFFERED => break b.first() == Some(&1),
            _ => return Err("The other device sent something unexpected".into()),
        }
    };
    let total = files::check(&items).ok_or("The offer isn't valid")?;
    describe(t, &items);
    let mut keep = false;
    if quiet {
        (shared.fresh)(t.clone());
    } else {
        t.set(|v| v.stage = Stage::Asked);
        if met.trusted {
            (shared.fresh)(t.clone());
        }
        match ask(&q, s, t)? {
            Some(r) => keep = r,
            None => {
                shared.ignore(from);
                let _ = s.tx.send(kind::DECLINE, b"");
                return Err("Declined".into());
            }
        }
    }
    let mut into = Incoming::new(&config.folder, total)?;
    let keep = keep && remember && !met.trusted;
    if keep {
        store::remember(&met.id, &met.name, &s.pair_secret());
    }
    s.tx.send(kind::ACCEPT, &[u8::from(keep)])?;
    drop(asking);
    t.set(|v| {
        v.stage = Stage::Moving;
        v.started = Some(Instant::now());
    });
    for i in items.iter().filter(|i| i.1.is_none()) {
        into.folder(&i.0)?;
    }
    let mut next = 0usize;
    let mut done = 0u64;
    let mut skipped = 0;
    let mut shown = Instant::now();
    loop {
        if t.stopped() {
            return Err("They stopped it".into());
        }
        let (k, b) = s.rx.next(NET)?;
        match k {
            kind::FILE => {
                let i = <[u8; 4]>::try_from(b.as_slice())
                    .map_or(usize::MAX, |b| u32::from_le_bytes(b) as usize);
                // Each file once, in the order of the offer.
                if i < next {
                    return Err("The other device mixed up its files".into());
                }
                let item = items.get(i).ok_or("The other device mixed up its files")?;
                into.begin(item)?;
                next = i + 1;
            }
            kind::DATA => {
                into.data(&b)?;
                done += b.len() as u64;
                if shown.elapsed() > Duration::from_millis(80) {
                    shown = Instant::now();
                    t.set(|v| v.done = done);
                }
            }
            kind::END => skipped += usize::from(!into.end(b.first() == Some(&1))?),
            kind::ALL => break,
            _ => return Err("The other device sent something unexpected".into()),
        }
    }
    let saved = into.finish()?;
    t.set(|v| {
        v.done = done;
        v.skipped = skipped;
        v.saved = saved;
    });
    s.tx.send(kind::DONE, &[])
}

impl Shared {
    /// After a "no", the same PC can't ask again at once, and after a few
    /// not for a while.
    fn ignore(&self, ip: IpAddr) {
        let Ok(mut v) = self.ignored.lock() else {
            return;
        };
        let n = v.iter().find(|e| e.0 == ip).map_or(0, |e| e.1) + 1;
        v.retain(|e| e.0 != ip);
        let secs = if n < 3 { 5 } else { 300 };
        v.push((ip, n, Instant::now() + Duration::from_secs(secs)));
        let extra = v.len().saturating_sub(200);
        v.drain(..extra);
    }
}

#[cfg(test)]
mod tests;
