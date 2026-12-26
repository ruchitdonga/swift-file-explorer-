//! Local control channel for other apps (ShiftDial, scripts, launchers).
//!
//! Windows: named pipe `\\.\pipe\swift-explorer` (local clients only).
//! Linux: Unix socket `$XDG_RUNTIME_DIR/swift-explorer.sock` (mode 0600).
//!
//! One request per connection: the client writes one line, Swift answers
//! with one line of JSON and closes. Commands:
//!
//! - `ping` → `{"app":"swift","protocol":1,"pid":123}`
//! - `state` → the active pane: `folder`, `focused`, `selected` (absolute
//!   paths), `hwnd` (Windows window handle, 0 elsewhere), `pid`.
//! - `open <path>` → show a folder in the active tab; for a file, open its
//!   folder and select it. Brings Swift to the front.
//! - `newtab <path>` → same in a new tab; `newtab` alone opens Home in a
//!   new tab (Win+E uses this).
//! - `quit` → close Swift (Swift Setup uses this before replacing the
//!   program). Refused with `"error":"busy"` while files are being copied,
//!   moved or converted.
//!
//! Nothing here touches files: requests only read Swift's state, navigate
//! or close the window.

use crate::msg::Outbox;
use std::path::PathBuf;
use std::time::Duration;

pub const PROTOCOL: u32 = 1;
#[cfg(windows)]
pub const PIPE_NAME: &str = r"\\.\pipe\swift-explorer";

/// What the IPC thread asks the UI for.
pub enum Request {
    /// Reply with the `state` JSON line.
    State(crossbeam_channel::Sender<String>),
    Open {
        path: PathBuf,
        new_tab: bool,
    },
    /// A new tab at Home, brought to the front.
    Home,
    /// The active folder and selected paths (file-dialog jump).
    #[allow(dead_code)]
    Paths(crossbeam_channel::Sender<(Option<PathBuf>, Vec<PathBuf>)>),
    /// Queue a link in the download manager.
    Download(String, crossbeam_channel::Sender<Result<(), String>>),
    /// Close if idle; answers whether Swift is closing.
    Quit(crossbeam_channel::Sender<bool>),
    /// The same, and start again (as after an update).
    Restart(crossbeam_channel::Sender<bool>),
}

/// Snapshot of the active pane for `state`.
pub struct Snapshot {
    pub folder: Option<PathBuf>,
    pub focused: Option<PathBuf>,
    pub selected: Vec<PathBuf>,
    pub hwnd: isize,
}

pub fn esc(s: &str) -> String {
    let mut o = String::with_capacity(s.len() + 2);
    o.push('"');
    for c in s.chars() {
        match c {
            '"' => o.push_str("\\\""),
            '\\' => o.push_str("\\\\"),
            '\n' => o.push_str("\\n"),
            '\r' => o.push_str("\\r"),
            '\t' => o.push_str("\\t"),
            c if (c as u32) < 0x20 => o.push_str(&format!("\\u{:04x}", c as u32)),
            c => o.push(c),
        }
    }
    o.push('"');
    o
}

fn path_json(p: &Option<PathBuf>) -> String {
    p.as_ref()
        .map_or("null".into(), |p| esc(&p.to_string_lossy()))
}

pub fn state_json(s: &Snapshot) -> String {
    let sel: Vec<String> = s
        .selected
        .iter()
        .map(|p| esc(&p.to_string_lossy()))
        .collect();
    format!(
        "{{\"app\":\"swift\",\"protocol\":{PROTOCOL},\"pid\":{},\"hwnd\":{},\"folder\":{},\"focused\":{},\"selected\":[{}]}}",
        std::process::id(),
        s.hwnd,
        path_json(&s.folder),
        path_json(&s.focused),
        sel.join(",")
    )
}

fn error(msg: &str) -> String {
    format!("{{\"ok\":false,\"error\":{}}}", esc(msg))
}

/// The window is gone, but the process still disconnects cloud drives.
static CLOSING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
const CLOSING_TEXT: &str = "Swift is closing";

pub fn set_closing() {
    CLOSING.store(true, std::sync::atomic::Ordering::Relaxed);
}

/// Just started: is the Swift that was open before still disconnecting its
/// drives? Then wait for it (10 s at most), or their letters are taken.
pub fn wait_for_closing() {
    let t = std::time::Instant::now();
    while t.elapsed() < Duration::from_secs(10)
        && request("ping").is_ok_and(|r| r.contains("\"closing\":true"))
    {
        std::thread::sleep(Duration::from_millis(200));
    }
}

/// Answer one request line. `send` forwards to the UI thread.
pub fn handle(line: &str, send: &dyn Fn(Request) -> bool) -> String {
    let line = line.trim_end_matches(['\r', '\n']);
    let (cmd, arg) = line.split_once(' ').unwrap_or((line, ""));
    let closing = CLOSING.load(std::sync::atomic::Ordering::Relaxed);
    if closing && !matches!(cmd, "ping" | "quit") {
        return error(CLOSING_TEXT);
    }
    match cmd {
        "ping" => format!(
            "{{\"app\":\"swift\",\"protocol\":{PROTOCOL},\"pid\":{},\"closing\":{closing}}}",
            std::process::id()
        ),
        "state" => {
            let (tx, rx) = crossbeam_channel::bounded(1);
            if !send(Request::State(tx)) {
                return error(CLOSING_TEXT);
            }
            rx.recv_timeout(Duration::from_secs(3))
                .unwrap_or_else(|_| error("Swift did not answer in time"))
        }
        "open" | "newtab" => {
            let arg = arg.trim().trim_matches('"');
            if arg.is_empty() && cmd == "newtab" {
                return if send(Request::Home) {
                    "{\"ok\":true}".into()
                } else {
                    error(CLOSING_TEXT)
                };
            }
            if arg.is_empty() {
                return error("missing path");
            }
            let path = PathBuf::from(arg);
            if !path.is_absolute() {
                return error("path must be absolute");
            }
            if !send(Request::Open {
                path,
                new_tab: cmd == "newtab",
            }) {
                return error(CLOSING_TEXT);
            }
            "{\"ok\":true}".into()
        }
        "download" => {
            let (tx, rx) = crossbeam_channel::bounded(1);
            if !send(Request::Download(arg.trim().to_string(), tx)) {
                return error(CLOSING_TEXT);
            }
            match rx.recv_timeout(Duration::from_secs(3)) {
                Ok(Ok(())) => "{\"ok\":true}".into(),
                Ok(Err(e)) => error(&e),
                Err(_) => error("Swift did not answer in time"),
            }
        }
        "quit" | "restart" => {
            let (tx, rx) = crossbeam_channel::bounded(1);
            let r = if cmd == "quit" {
                Request::Quit(tx)
            } else {
                Request::Restart(tx)
            };
            if !send(r) {
                return "{\"ok\":true}".into(); // already closing
            }
            match rx.recv_timeout(Duration::from_secs(3)) {
                Ok(true) => "{\"ok\":true}".into(),
                Ok(false) => error("busy"),
                Err(_) => error("Swift did not answer in time"),
            }
        }
        _ => error(
            "unknown command (try ping, state, open <path>, newtab <path>, download <link>, restart, quit)",
        ),
    }
}

/// Start serving in the background. A second Swift window leaves the
/// channel to the first one.
pub fn serve<M: Send + 'static>(out: Outbox<M>, wrap: fn(Request) -> M) {
    let _ = std::thread::Builder::new()
        .name("ipc".into())
        .spawn(move || {
            let send = move |r: Request| out.send(wrap(r));
            // `run` returns when another Swift owns the channel (or after an
            // error). Try again later: after an update restart, the old
            // window lets go within a moment.
            loop {
                #[cfg(unix)]
                unix::run(&socket_path(), &send);
                #[cfg(windows)]
                win::run(&send);
                std::thread::sleep(std::time::Duration::from_secs(3));
            }
        });
}

/// Send one request line to the running Swift and return its answer.
/// `NotFound` means no Swift is running (or it is just closing).
#[cfg_attr(not(windows), allow(dead_code))]
pub fn request(line: &str) -> std::io::Result<String> {
    use std::io::{Read, Write};
    #[cfg(windows)]
    let mut c = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(PIPE_NAME)?;
    #[cfg(unix)]
    let mut c = std::os::unix::net::UnixStream::connect(socket_path())?;
    c.write_all(format!("{line}\n").as_bytes())?;
    let mut buf = Vec::new();
    let mut chunk = [0u8; 1024];
    while !buf.contains(&b'\n') && buf.len() < 64 * 1024 {
        match c.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => buf.extend_from_slice(&chunk[..n]),
            // The server closes the pipe right after answering.
            Err(_) if !buf.is_empty() => break,
            Err(e) => return Err(e),
        }
    }
    let answer = String::from_utf8_lossy(&buf).trim_end().to_string();
    if answer == error(CLOSING_TEXT) {
        return Err(std::io::ErrorKind::NotFound.into());
    }
    Ok(answer)
}

#[cfg(unix)]
pub fn socket_path() -> PathBuf {
    match std::env::var_os("XDG_RUNTIME_DIR") {
        Some(d) if !d.is_empty() => PathBuf::from(d).join("swift-explorer.sock"),
        _ => {
            let user = std::env::var("USER").unwrap_or_else(|_| "user".into());
            std::env::temp_dir().join(format!("swift-explorer-{user}.sock"))
        }
    }
}

#[cfg(unix)]
mod unix {
    use super::Request;
    use std::io::{BufRead, BufReader, Write};
    use std::os::unix::fs::PermissionsExt;
    use std::os::unix::net::{UnixListener, UnixStream};
    use std::path::Path;
    use std::time::Duration;

    pub fn bind(path: &Path) -> Option<UnixListener> {
        if let Ok(l) = UnixListener::bind(path) {
            let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600));
            return Some(l);
        }
        // Another Swift is listening: leave it. Otherwise the file is stale.
        if UnixStream::connect(path).is_ok() {
            return None;
        }
        let _ = std::fs::remove_file(path);
        let l = UnixListener::bind(path).ok()?;
        let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600));
        Some(l)
    }

    pub fn run(path: &Path, send: &dyn Fn(Request) -> bool) {
        let Some(l) = bind(path) else { return };
        for stream in l.incoming() {
            let Ok(mut s) = stream else { continue };
            let _ = s.set_read_timeout(Some(Duration::from_secs(2)));
            let _ = s.set_write_timeout(Some(Duration::from_secs(2)));
            let mut line = String::new();
            let ok = s
                .try_clone()
                .ok()
                .map(|r| {
                    BufReader::new(r)
                        .take(64 * 1024)
                        .read_line(&mut line)
                        .is_ok()
                })
                .unwrap_or(false);
            if !ok {
                continue;
            }
            let reply = super::handle(&line, send);
            let _ = s.write_all(reply.as_bytes());
            let _ = s.write_all(b"\n");
        }
    }

    use std::io::Read as _;
}

#[cfg(windows)]
mod win {
    use super::{PIPE_NAME, Request};
    use windows::Win32::Foundation::{
        CloseHandle, ERROR_PIPE_CONNECTED, HANDLE, INVALID_HANDLE_VALUE,
    };
    use windows::Win32::Storage::FileSystem::{
        FILE_FLAG_FIRST_PIPE_INSTANCE, FILE_FLAGS_AND_ATTRIBUTES, FlushFileBuffers,
        PIPE_ACCESS_DUPLEX, ReadFile, WriteFile,
    };
    use windows::Win32::System::Pipes::{
        ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe, PIPE_READMODE_BYTE,
        PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE, PIPE_UNLIMITED_INSTANCES, PIPE_WAIT,
    };
    use windows::core::PCWSTR;

    fn create(first: bool) -> Option<HANDLE> {
        let name: Vec<u16> = PIPE_NAME.encode_utf16().chain(Some(0)).collect();
        let mut mode = PIPE_ACCESS_DUPLEX;
        if first {
            mode |= FILE_FLAG_FIRST_PIPE_INSTANCE;
        }
        // SAFETY: name is NUL-terminated and outlives the call. The default
        // security descriptor gives write access only to this user, SYSTEM
        // and administrators; remote clients are rejected.
        let h = unsafe {
            CreateNamedPipeW(
                PCWSTR(name.as_ptr()),
                FILE_FLAGS_AND_ATTRIBUTES(mode.0),
                PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
                PIPE_UNLIMITED_INSTANCES,
                64 * 1024,
                64 * 1024,
                0,
                None,
            )
        };
        (!h.is_invalid() && h != INVALID_HANDLE_VALUE).then_some(h)
    }

    pub fn run(send: &dyn Fn(Request) -> bool) {
        let Some(mut h) = create(true) else { return };
        loop {
            // SAFETY: h is a valid pipe handle owned by this loop.
            let connected = unsafe { ConnectNamedPipe(h, None) };
            let ok = connected.is_ok()
                || connected
                    .as_ref()
                    .err()
                    .is_some_and(|e| e.code() == ERROR_PIPE_CONNECTED.to_hresult());
            if ok {
                serve_one(h, send);
            }
            // Create the next instance before letting this one go, so no
            // other process can take the name in between.
            let next = create(false);
            // SAFETY: valid handle; closed once.
            unsafe {
                let _ = DisconnectNamedPipe(h);
                let _ = CloseHandle(h);
            }
            match next {
                Some(n) => h = n,
                None => return,
            }
        }
    }

    fn serve_one(h: HANDLE, send: &dyn Fn(Request) -> bool) {
        let mut buf = Vec::with_capacity(512);
        let mut chunk = [0u8; 1024];
        while !buf.contains(&b'\n') && buf.len() < 64 * 1024 {
            let mut n = 0u32;
            // SAFETY: chunk and n are valid for the call.
            let r = unsafe { ReadFile(h, Some(&mut chunk), Some(&mut n), None) };
            if r.is_err() || n == 0 {
                break;
            }
            buf.extend_from_slice(&chunk[..n as usize]);
        }
        let line = String::from_utf8_lossy(&buf);
        let line = line.lines().next().unwrap_or("");
        let mut reply = super::handle(line, send).into_bytes();
        reply.push(b'\n');
        let mut written = 0u32;
        // SAFETY: reply and written are valid for the call.
        unsafe {
            let _ = WriteFile(h, Some(&reply), Some(&mut written), None);
            let _ = FlushFileBuffers(h);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    #[test]
    fn json_escapes() {
        assert_eq!(esc(r#"C:\a "b""#), r#""C:\\a \"b\"""#);
        assert_eq!(esc("x\ny"), r#""x\ny""#);
        let s = Snapshot {
            folder: Some(PathBuf::from("/home/u/Docs")),
            focused: None,
            selected: vec![
                PathBuf::from("/home/u/Docs/a.txt"),
                PathBuf::from("/home/u/Docs/b c"),
            ],
            hwnd: 0,
        };
        let j = state_json(&s);
        assert!(j.contains(r#""folder":"/home/u/Docs""#), "{j}");
        assert!(j.contains(r#""focused":null"#));
        assert!(j.contains(r#""selected":["/home/u/Docs/a.txt","/home/u/Docs/b c"]"#));
    }

    #[test]
    fn commands() {
        let got: Mutex<Vec<String>> = Mutex::new(Vec::new());
        let send = |r: Request| {
            match r {
                Request::State(tx) => {
                    let _ = tx.send("{\"state\":1}".into());
                }
                Request::Open { path, new_tab } => {
                    got.lock()
                        .unwrap()
                        .push(format!("{}:{new_tab}", path.display()));
                }
                Request::Home => got.lock().unwrap().push("home".into()),
                Request::Paths(_) => {}
                Request::Download(url, tx) => {
                    let _ = tx.send(url.contains("ok").then_some(()).ok_or("no".into()));
                }
                Request::Quit(tx) | Request::Restart(tx) => {
                    let _ = tx.send(true);
                }
            }
            true
        };
        assert!(handle("ping\n", &send).contains("\"protocol\":1"));
        assert_eq!(handle("state", &send), "{\"state\":1}");
        assert_eq!(handle("download https://ok/", &send), "{\"ok\":true}");
        assert_eq!(handle("download x", &send), error("no"));
        let abs = if cfg!(windows) { r"C:\Users" } else { "/tmp" };
        assert_eq!(handle(&format!("open {abs}"), &send), "{\"ok\":true}");
        assert_eq!(
            handle(&format!("newtab \"{abs}\"\r\n"), &send),
            "{\"ok\":true}"
        );
        assert!(handle("open relative/path", &send).contains("absolute"));
        assert!(handle("open", &send).contains("missing"));
        assert_eq!(handle("newtab", &send), "{\"ok\":true}");
        assert!(handle("rm -rf /", &send).contains("unknown"));
        assert_eq!(
            *got.lock().unwrap(),
            vec![format!("{abs}:false"), format!("{abs}:true"), "home".into()]
        );
    }

    #[cfg(unix)]
    #[test]
    fn unix_socket_roundtrip() {
        use std::io::{BufRead, BufReader, Write};
        let dir = std::env::temp_dir().join(format!("swift-ipc-test-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let path = dir.join("s.sock");
        let p2 = path.clone();
        std::thread::spawn(move || unix::run(&p2, &|_| true));
        let mut s = None;
        for _ in 0..50 {
            if let Ok(c) = std::os::unix::net::UnixStream::connect(&path) {
                s = Some(c);
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        let mut s = s.expect("socket");
        s.write_all(b"ping\n").unwrap();
        let mut line = String::new();
        BufReader::new(s).read_line(&mut line).unwrap();
        assert!(line.contains("\"app\":\"swift\""), "{line}");
        // A second listener on the same path stays out of the way.
        assert!(unix::bind(&path).is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
