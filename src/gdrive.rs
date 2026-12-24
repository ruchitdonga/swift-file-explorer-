//! Google Drive: detection, the rclone connect / mount flow, and a mount
//! manager with auto-reconnect.
//!
//! Rules this module keeps:
//! - Nothing is ever downloaded or installed silently. Install commands are
//!   only shown, copied, or run in a *visible* terminal after a click.
//! - Swift never sees the Google password: `rclone config create` opens the
//!   browser for Google's own sign-in and rclone stores the token in its own
//!   config file. That command's output (which echoes the token) is
//!   discarded, never logged or shown.
//! - Every rclone call goes through [`Runner`], so tests use a mock and
//!   never touch a real Google account.

use crate::settings::GDriveSettings;
use crossbeam_channel::{Receiver, RecvTimeoutError, Sender, unbounded};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// Status shown as the coloured dot.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Status {
    /// Nothing set up (grey).
    NotSetUp,
    /// Google Drive for desktop provides the drive (green).
    DesktopApp(PathBuf),
    /// rclone remote exists, not mounted (grey).
    Unmounted,
    /// Mount starting or reconnecting (amber).
    Connecting { attempt: u32 },
    /// Mounted at this path (green).
    Mounted(PathBuf),
    /// Gave up (red).
    Error(String),
}

impl Status {
    pub fn dot(&self) -> Dot {
        match self {
            Status::DesktopApp(_) | Status::Mounted(_) => Dot::Green,
            Status::Connecting { .. } => Dot::Amber,
            Status::Error(_) => Dot::Red,
            Status::NotSetUp | Status::Unmounted => Dot::Grey,
        }
    }
    pub fn text(&self) -> String {
        match self {
            Status::NotSetUp => "Not set up".into(),
            Status::DesktopApp(p) => format!("Google Drive for desktop at {}", p.display()),
            Status::Unmounted => "Not connected".into(),
            Status::Connecting { attempt: 0 } => "Connecting…".into(),
            Status::Connecting { attempt } => format!("Reconnecting (attempt {attempt})…"),
            Status::Mounted(p) => format!("Connected at {}", p.display()),
            Status::Error(e) => format!("Error: {e}"),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dot {
    Green,
    Amber,
    Red,
    Grey,
}

/// What is installed (read-only checks; nothing is changed).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Detect {
    /// Google Drive for desktop's drive, when it is running.
    pub desktop_drive: Option<PathBuf>,
    /// Google Drive for desktop is installed (maybe not running).
    pub desktop_installed: bool,
    pub rclone: Option<PathBuf>,
    pub rclone_version: Option<String>,
    /// WinFsp on Windows, FUSE on Linux.
    pub fuse: bool,
    /// `<remote>:` exists in rclone's config.
    pub remote_ok: bool,
    /// The remote's sign-in works (`rclone about` answered): Some(false)
    /// when Google refused it (an unfinished or expired sign-in), None when
    /// it couldn't be checked (offline).
    pub signed_in: Option<bool>,
    /// Every remote in rclone's config (for "Other cloud drives").
    pub remotes: Vec<String>,
}

impl Detect {
    pub fn ready_to_mount(&self) -> bool {
        self.rclone.is_some() && self.fuse && self.remote_ok && self.signed_in != Some(false)
    }
}

/// Output of one rclone run.
#[derive(Clone, Debug, Default)]
pub struct RunOut {
    pub ok: bool,
    pub stdout: String,
    pub stderr: String,
}

/// A running mount process.
pub trait Proc: Send {
    /// Still running?
    fn alive(&mut self) -> bool;
    fn kill(&mut self);
    /// rclone's last error line, kept in memory only (never logged).
    fn last_error(&self) -> Option<String> {
        None
    }
}

/// An environment variable for rclone. Secrets go here rather than on the
/// command line, where other programs could read them.
pub type Env = (&'static str, String);

/// Runs rclone (mocked in tests).
pub trait Runner: Send + Sync {
    /// Run to completion. `quiet` discards stdout (it may contain tokens).
    fn run(
        &self,
        args: &[String],
        env: &[Env],
        quiet: bool,
        timeout: Duration,
    ) -> Result<RunOut, String>;
    /// Start a long-running process (the mount).
    fn spawn(&self, args: &[String], env: &[Env]) -> Result<Box<dyn Proc>, String>;
}

/// The error text of a run stopped by its Cancel button.
pub const CANCELLED: &str = "cancelled";

/// The real runner: the rclone binary at `exe`.
pub struct RcloneRunner {
    pub exe: PathBuf,
}

struct ChildProc(
    std::process::Child,
    std::sync::Arc<std::sync::Mutex<String>>,
);
impl Proc for ChildProc {
    fn alive(&mut self) -> bool {
        matches!(self.0.try_wait(), Ok(None))
    }
    fn kill(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
    fn last_error(&self) -> Option<String> {
        self.1
            .lock()
            .ok()
            .map(|e| e.clone())
            .filter(|e| !e.is_empty())
    }
}

impl Runner for RcloneRunner {
    fn run(
        &self,
        args: &[String],
        env: &[Env],
        quiet: bool,
        timeout: Duration,
    ) -> Result<RunOut, String> {
        self.run_cancellable(
            args,
            env,
            quiet,
            timeout,
            &std::sync::atomic::AtomicBool::new(false),
        )
    }

    fn spawn(&self, args: &[String], env: &[Env]) -> Result<Box<dyn Proc>, String> {
        self.spawn_proc(args, env)
    }
}

impl RcloneRunner {
    /// `run` that stops (killing rclone) as soon as `cancel` turns true:
    /// the sign-in's Cancel button.
    pub fn run_cancellable(
        &self,
        args: &[String],
        env: &[Env],
        quiet: bool,
        timeout: Duration,
        cancel: &std::sync::atomic::AtomicBool,
    ) -> Result<RunOut, String> {
        use std::io::Read;
        use std::process::{Command, Stdio};
        let mut cmd = Command::new(&self.exe);
        cmd.args(args)
            .envs(env.iter().map(|(k, v)| (*k, v.as_str())))
            .stdin(Stdio::null())
            .stdout(if quiet { Stdio::null() } else { Stdio::piped() })
            .stderr(Stdio::piped());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
        }
        let mut child = cmd
            .spawn()
            .map_err(|e| format!("could not start rclone: {e}"))?;
        // Read pipes on threads so a chatty child can't block on a full pipe.
        let out_t = child.stdout.take().map(|mut s| {
            std::thread::spawn(move || {
                let mut v = String::new();
                let _ = s.read_to_string(&mut v);
                v
            })
        });
        let err_t = child.stderr.take().map(|mut s| {
            std::thread::spawn(move || {
                let mut v = String::new();
                let _ = s.read_to_string(&mut v);
                v
            })
        });
        let t0 = Instant::now();
        let status = loop {
            match child.try_wait() {
                Ok(Some(s)) => break s,
                Ok(None) if cancel.load(std::sync::atomic::Ordering::Relaxed) => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(CANCELLED.into());
                }
                Ok(None) if t0.elapsed() > timeout => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err("rclone timed out".into());
                }
                Ok(None) => std::thread::sleep(Duration::from_millis(50)),
                Err(e) => return Err(e.to_string()),
            }
        };
        Ok(RunOut {
            ok: status.success(),
            stdout: out_t.and_then(|t| t.join().ok()).unwrap_or_default(),
            stderr: err_t.and_then(|t| t.join().ok()).unwrap_or_default(),
        })
    }

    fn spawn_proc(&self, args: &[String], env: &[Env]) -> Result<Box<dyn Proc>, String> {
        use std::process::{Command, Stdio};
        let mut cmd = Command::new(&self.exe);
        cmd.args(args)
            .envs(env.iter().map(|(k, v)| (*k, v.as_str())))
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x0800_0000);
        }
        let mut child = cmd
            .spawn()
            .map_err(|e| format!("could not start rclone: {e}"))?;
        // Should Swift crash, its mounts end with it: a leftover one would
        // hold the drive letter and block the next mount.
        #[cfg(windows)]
        crate::platform::windows::end_with_us(&child);
        // Keep rclone's last error line so a failed mount can say why
        // ("drive letter already in use", "cannot find WinFsp"...).
        let last = std::sync::Arc::new(std::sync::Mutex::new(String::new()));
        if let Some(err) = child.stderr.take() {
            let last = last.clone();
            std::thread::spawn(move || {
                use std::io::BufRead;
                for line in std::io::BufReader::new(err).lines().map_while(Result::ok) {
                    if let Some(msg) = mount_error(&line)
                        && let Ok(mut l) = last.lock()
                    {
                        *l = msg;
                    }
                }
            });
        }
        Ok(Box::new(ChildProc(child, last)) as Box<dyn Proc>)
    }
}

/// The message of an rclone ERROR/CRITICAL/Fatal log line, without the
/// date prefix. `None` for other lines.
pub fn mount_error(line: &str) -> Option<String> {
    let at = ["CRITICAL:", "ERROR :", "ERROR:", "Fatal error:"]
        .iter()
        .find_map(|k| line.find(k).map(|i| (i, k.len())))?;
    let msg = line[at.0 + at.1..].trim();
    (!msg.is_empty()).then(|| msg.chars().take(200).collect())
}

/// Folders where installers put rclone besides PATH.
pub fn rclone_dirs() -> Vec<PathBuf> {
    let mut v = Vec::new();
    #[cfg(windows)]
    {
        let env = |k: &str| std::env::var_os(k).map(PathBuf::from);
        if let Some(l) = env("LOCALAPPDATA") {
            v.push(l.join(r"Microsoft\WinGet\Links"));
            // winget's portable install: Packages\Rclone.Rclone_*\rclone-*\
            if let Ok(rd) = std::fs::read_dir(l.join(r"Microsoft\WinGet\Packages")) {
                for e in rd.flatten() {
                    if e.file_name().to_string_lossy().starts_with("Rclone.Rclone")
                        && let Ok(inner) = std::fs::read_dir(e.path())
                    {
                        v.extend(inner.flatten().map(|i| i.path()));
                    }
                }
            }
        }
        if let Some(p) = env("ProgramFiles") {
            v.push(p.join("rclone"));
        }
        if let Some(h) = env("USERPROFILE") {
            v.push(h.join(r"scoop\shims"));
        }
        if let Some(p) = env("ChocolateyInstall") {
            v.push(p.join("bin"));
        }
    }
    #[cfg(not(windows))]
    {
        v.push(PathBuf::from("/usr/local/bin"));
        if let Some(h) = crate::platform::home_dir() {
            v.push(h.join(".local/bin"));
        }
    }
    v
}

fn fuse_present() -> bool {
    #[cfg(windows)]
    {
        ["ProgramFiles(x86)", "ProgramFiles"].iter().any(|k| {
            std::env::var_os(k).is_some_and(|p| {
                let b = PathBuf::from(p).join(r"WinFsp\bin");
                b.join("winfsp-x64.dll").is_file() || b.join("winfsp-a64.dll").is_file()
            })
        })
    }
    #[cfg(not(windows))]
    {
        Path::new("/dev/fuse").exists()
            && (crate::platform::which("fusermount3", &[]).is_some()
                || crate::platform::which("fusermount", &[]).is_some())
    }
}

fn desktop_installed() -> bool {
    #[cfg(windows)]
    {
        std::env::var_os("ProgramFiles")
            .is_some_and(|p| PathBuf::from(p).join(r"Google\Drive File Stream").is_dir())
    }
    #[cfg(not(windows))]
    {
        false
    }
}

/// `rclone listremotes` output contains `<remote>:`.
/// Remote names from `rclone listremotes` ("onedrive:" → "onedrive").
pub fn parse_remotes(listremotes: &str) -> Vec<String> {
    listremotes
        .lines()
        .filter_map(|l| l.trim().strip_suffix(':'))
        .filter(|n| !n.is_empty() && !n.contains(char::is_whitespace))
        .map(str::to_owned)
        .collect()
}

pub fn has_remote(listremotes: &str, remote: &str) -> bool {
    listremotes
        .lines()
        .any(|l| l.trim().trim_end_matches(':') == remote && l.trim().ends_with(':'))
}

/// First line of `rclone version`, e.g. "rclone v1.68.2".
pub fn parse_version(out: &str) -> Option<String> {
    out.lines()
        .next()
        .map(str::trim)
        .filter(|l| l.starts_with("rclone"))
        .map(str::to_owned)
}

/// Read-only detection. Worker only (runs rclone a couple of times).
pub fn detect(
    s: &GDriveSettings,
    drives: &[crate::platform::DriveInfo],
    runner: Option<&dyn Runner>,
) -> Detect {
    let desktop_drive = drives
        .iter()
        .find(|d| d.google_drive && !d.fs.to_ascii_lowercase().contains("rclone"))
        .filter(|d| cfg!(windows) || d.fs.is_empty())
        .map(|d| d.root.clone());
    let rclone = crate::platform::which("rclone", &rclone_dirs());
    let mut d = Detect {
        desktop_installed: desktop_installed() || desktop_drive.is_some(),
        desktop_drive,
        fuse: fuse_present(),
        ..Default::default()
    };
    let real;
    let runner = match (runner, &rclone) {
        (Some(r), _) => Some(r),
        (None, Some(exe)) => {
            real = RcloneRunner { exe: exe.clone() };
            Some(&real as &dyn Runner)
        }
        _ => None,
    };
    d.rclone = rclone;
    if let Some(r) = runner {
        let t = Duration::from_secs(10);
        if let Ok(o) = r.run(&["version".into()], &[], false, t) {
            d.rclone_version = parse_version(&o.stdout);
            if d.rclone.is_none() && d.rclone_version.is_some() {
                d.rclone = Some(PathBuf::from("rclone"));
            }
        }
        if let Ok(o) = r.run(&["listremotes".into()], &[], false, t) {
            d.remote_ok = o.ok && has_remote(&o.stdout, &s.remote);
            if o.ok {
                d.remotes = parse_remotes(&o.stdout);
            }
        }
        // A remote can exist without a working sign-in (the browser step
        // failed or was closed): ask Google, read-only.
        if d.remote_ok {
            d.signed_in = match r.run(&about_args(&s.remote), &[], false, Duration::from_secs(20)) {
                Ok(o) if o.ok => Some(true),
                Ok(o) if sign_in_refused(&o.stderr) => Some(false),
                _ => None,
            };
        }
    }
    d
}

/// Where the drive appears: `G:` on Windows, the expanded mount folder
/// elsewhere.
pub fn mount_target(s: &GDriveSettings) -> PathBuf {
    if cfg!(windows) {
        let l = s
            .letter
            .chars()
            .next()
            .filter(char::is_ascii_alphabetic)
            .unwrap_or('G')
            .to_ascii_uppercase();
        PathBuf::from(format!("{l}:"))
    } else {
        expand_home(&s.mount_point)
    }
}

pub fn expand_home(p: &str) -> PathBuf {
    match p
        .strip_prefix("~/")
        .or(if p == "~" { Some("") } else { None })
    {
        Some(rest) => crate::platform::home_dir()
            .map(|h| h.join(rest))
            .unwrap_or_else(|| PathBuf::from(p)),
        None => PathBuf::from(p),
    }
}

/// Remote-control credentials for one mount: random, in memory only, so
/// another local program can't drive the mount.
#[derive(Clone)]
pub struct RcAuth {
    pub user: String,
    pub pass: String,
}

impl RcAuth {
    /// Environment for `rclone mount` (sets the rc server's login).
    pub fn mount_env(&self) -> Vec<Env> {
        vec![
            ("RCLONE_RC_USER", self.user.clone()),
            ("RCLONE_RC_PASS", self.pass.clone()),
        ]
    }
    /// Environment for `rclone rc` (logs in to that server).
    pub fn client_env(&self) -> Vec<Env> {
        vec![
            ("RCLONE_USER", self.user.clone()),
            ("RCLONE_PASS", self.pass.clone()),
        ]
    }
    pub fn random() -> Self {
        use std::hash::{BuildHasher, Hasher};
        let r = |salt: u64| {
            let mut h = std::collections::hash_map::RandomState::new().build_hasher();
            h.write_u64(salt);
            h.write_u128(
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_nanos())
                    .unwrap_or(0),
            );
            format!("{:016x}", h.finish())
        };
        Self {
            user: format!("swift{}", &r(1)[..6]),
            pass: format!("{}{}", r(2), r(3)),
        }
    }
}

/// Arguments for `rclone mount`.
pub fn mount_args(s: &GDriveSettings, target: &Path) -> Vec<String> {
    let cache = if s.cache_max.trim().is_empty() {
        "2G".to_string()
    } else {
        s.cache_max.trim().to_string()
    };
    let mut a: Vec<String> = vec![
        "mount".into(),
        format!("{}:", s.remote),
        target.to_string_lossy().into_owned(),
        "--vfs-cache-mode".into(),
        "full".into(),
        "--vfs-cache-max-size".into(),
        cache,
        "--dir-cache-time".into(),
        // Google reports changes made elsewhere, so its listings can be
        // kept. Other services may not: look again now and then.
        if s.volname.is_empty() { "1000h" } else { "5m" }.into(),
        "--poll-interval".into(),
        "15s".into(),
        "--rc".into(),
        "--rc-addr".into(),
        format!("127.0.0.1:{}", s.rc_port),
    ];
    if cfg!(windows) {
        // UNC name Swift's drive list recognises as Google Drive (cloud:
        // search never reads its files).
        let vol = if s.volname.is_empty() {
            "GoogleDrive"
        } else {
            s.volname.as_str()
        };
        a.extend(["--volname".into(), format!(r"\\rclone\{vol}")]);
        // Show as a network drive so Explorer treats it as remote.
        a.push("--network-mode".into());
    }
    a
}

/// `rclone mount` as text for the Settings page, with the rc password
/// hidden. This is the only form in which a command is ever shown.
pub fn display_command(args: &[String]) -> String {
    let mut out = vec!["rclone".to_string()];
    let mut hide = false;
    for a in args {
        if hide {
            out.push("********".into());
            hide = false;
            continue;
        }
        hide = a == "--rc-pass";
        out.push(if a.contains(' ') {
            format!("\"{a}\"")
        } else {
            a.clone()
        });
    }
    out.join(" ")
}

/// Arguments that create the remote. rclone opens the browser for Google
/// sign-in and saves the token in its own config.
/// `client`: the user's own Google OAuth client (id, secret). Without it
/// rclone uses its shared client, which Google sometimes rate-limits.
pub fn connect_args(remote: &str, client: Option<(&str, &str)>) -> Vec<String> {
    let mut a: Vec<String> = vec![
        "config".into(),
        "create".into(),
        remote.into(),
        "drive".into(),
        "scope=drive".into(),
    ];
    if let Some((id, secret)) = client {
        a.push(format!("client_id={}", id.trim()));
        a.push(format!("client_secret={}", secret.trim()));
    }
    a
}

/// Does rclone's error say the sign-in is missing or no longer valid (as
/// opposed to being offline)?
pub fn sign_in_refused(stderr: &str) -> bool {
    let e = stderr.to_ascii_lowercase();
    [
        "token",
        "oauth",
        "invalid_grant",
        "invalid_client",
        "unauthorized",
        "401",
        "unauthenticated",
        "reconnect",
    ]
    .iter()
    .any(|k| e.contains(k))
}

/// The port rclone's sign-in helper listens on (the browser comes back
/// to http://localhost:53682 after signing in).
pub const AUTH_PORT: u16 = 53682;

/// Is rclone's sign-in port free? If another rclone is still waiting for a
/// sign-in there, a second sign-in can't receive its answer ("localhost
/// refused to connect").
pub fn auth_port_free() -> bool {
    std::net::TcpListener::bind(("127.0.0.1", AUTH_PORT)).is_ok()
}

/// Did Google refuse because rclone's shared app hit its limit?
pub fn rate_limited(err: &str) -> bool {
    let e = err.to_ascii_lowercase();
    [
        "rate limit",
        "ratelimit",
        "limit reached",
        "quota",
        "access blocked",
        "403",
    ]
    .iter()
    .any(|k| e.contains(k))
}

/// Arguments that remove the remote, and with it rclone's saved sign-in
/// (Sign out). Files in Google Drive are not touched.
/// rclone's scripted setup (`config create … --non-interactive`, then
/// `config update … --continue --state S --result R`) prints each question
/// as JSON. Returns the next (state, answer) to send, `None` when setup is
/// done, or rclone's error. Every question gets rclone's default answer
/// (first choice when there is none), so OneDrive picks the account's own
/// drive and the web-browser sign-in is used.
pub fn next_step(stdout: &str) -> Result<Option<(String, String)>, String> {
    let t = stdout.trim();
    if t.is_empty() {
        return Ok(None);
    }
    let start = t
        .find('{')
        .ok_or_else(|| "rclone's answer could not be read".to_string())?;
    let v: serde_json::Value = serde_json::from_str(&t[start..])
        .map_err(|_| "rclone's answer could not be read".to_string())?;
    if let Some(e) = v["Error"].as_str().filter(|e| !e.is_empty()) {
        return Err(e.to_string());
    }
    let state = v["State"].as_str().unwrap_or("");
    if state.is_empty() {
        return Ok(None);
    }
    let opt = &v["Option"];
    let answer = if opt["Name"].as_str() == Some("config_is_local") {
        "true".to_string()
    } else {
        match &opt["Default"] {
            serde_json::Value::String(s) if !s.is_empty() => s.clone(),
            serde_json::Value::Bool(b) => b.to_string(),
            serde_json::Value::Number(n) => n.to_string(),
            _ => opt["Examples"]
                .as_array()
                .and_then(|e| e.first())
                .and_then(|e| e["Value"].as_str())
                .unwrap_or("")
                .to_string(),
        }
    };
    Ok(Some((state.to_string(), answer)))
}

/// Arguments to answer one setup question.
pub fn continue_args(remote: &str, state: &str, answer: &str) -> Vec<String> {
    [
        "config",
        "update",
        remote,
        "--continue",
        "--non-interactive",
        "--state",
        state,
        "--result",
        answer,
    ]
    .iter()
    .map(|s| s.to_string())
    .collect()
}

/// `remote:folder/sub` for a folder inside a Swift rclone mount at
/// `mount` (e.g. `Z:` or `~/GoogleDrive`). `None` when outside it.
pub fn remote_path(mount: &Path, remote: &str, dir: &Path) -> Option<String> {
    let rel = dir.strip_prefix(mount).ok()?;
    let parts: Vec<String> = rel
        .components()
        .filter_map(|c| match c {
            std::path::Component::Normal(n) => Some(n.to_string_lossy().into_owned()),
            _ => None,
        })
        .collect();
    Some(format!("{remote}:{}", parts.join("/")))
}

/// `rclone copyto/moveto` (a file) or `copy/move` (a folder) of a local
/// `src` straight to `remote_dir/name`, with a progress line every second.
/// Uploading directly is far faster than writing through the mount.
pub fn upload_args(
    src: &Path,
    is_dir: bool,
    remote_dir: &str,
    name: &str,
    mv: bool,
) -> Vec<String> {
    let sep = if remote_dir.ends_with(':') { "" } else { "/" };
    let target = format!("{remote_dir}{sep}{name}");
    let verb = match (is_dir, mv) {
        (false, false) => "copyto",
        (false, true) => "moveto",
        (true, false) => "copy",
        (true, true) => "move",
    };
    let mut a: Vec<String> = vec![
        verb.into(),
        src.to_string_lossy().into_owned(),
        target,
        "--stats".into(),
        "1s".into(),
        "--use-json-log".into(),
        "--log-level".into(),
        "NOTICE".into(),
        "--stats-log-level".into(),
        "NOTICE".into(),
    ];
    if is_dir {
        // Never over a different file already there. (rclone ignores this
        // for single files: the caller looks for those itself.)
        a.push("--immutable".into());
        a.push("--create-empty-src-dirs".into());
        if mv {
            a.push("--delete-empty-src-dirs".into());
        }
    }
    a
}

/// (bytes done, bytes total) from one of rclone's JSON stats log lines.
pub fn parse_stats(line: &str) -> Option<(u64, u64)> {
    let v: serde_json::Value = serde_json::from_str(line.trim()).ok()?;
    let st = &v["stats"];
    Some((
        st["bytes"].as_u64()?,
        st["totalBytes"].as_u64().unwrap_or(0),
    ))
}

/// Runs an upload, reporting progress from rclone's stats lines. Stops
/// (killing rclone) when `cancel` says so. The last error line on failure.
pub fn run_upload(
    exe: &Path,
    args: &[String],
    mut on_stats: impl FnMut(u64, u64),
    cancelled: impl Fn() -> bool,
) -> Result<(), String> {
    use std::io::BufRead;
    use std::process::{Command, Stdio};
    let mut cmd = Command::new(exe);
    cmd.args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    let mut child = cmd
        .spawn()
        .map_err(|e| format!("could not start rclone: {e}"))?;
    let (tx, rx) = std::sync::mpsc::channel::<String>();
    if let Some(err) = child.stderr.take() {
        std::thread::spawn(move || {
            for line in std::io::BufReader::new(err).lines().map_while(Result::ok) {
                if tx.send(line).is_err() {
                    break;
                }
            }
        });
    }
    let mut last_err = String::new();
    let mut handle = |line: String, last_err: &mut String| {
        if let Some((done, total)) = parse_stats(&line) {
            on_stats(done, total);
        } else if let Ok(v) = serde_json::from_str::<serde_json::Value>(&line) {
            if v["level"].as_str() == Some("error")
                && let Some(m) = v["msg"].as_str()
            {
                *last_err = m.to_string();
            }
        } else if !line.trim().is_empty() {
            *last_err = line;
        }
    };
    loop {
        while let Ok(line) = rx.try_recv() {
            handle(line, &mut last_err);
        }
        if cancelled() {
            let _ = child.kill();
            let _ = child.wait();
            return Err(CANCELLED.into());
        }
        match child.try_wait() {
            Ok(Some(status)) => {
                // Drain what's left (until rclone's stderr closes).
                while let Ok(line) = rx.recv_timeout(Duration::from_secs(2)) {
                    handle(line, &mut last_err);
                }
                return if status.success() {
                    Ok(())
                } else if last_err.is_empty() {
                    Err("rclone could not upload it".into())
                } else {
                    Err(last_err)
                };
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(100)),
            Err(e) => return Err(e.to_string()),
        }
    }
}

pub fn delete_args(remote: &str) -> Vec<String> {
    vec!["config".into(), "delete".into(), remote.into()]
}

/// Commands the user can run to install the missing pieces. Shown, copied,
/// or run in a visible terminal only on click.
pub fn install_commands(d: &Detect) -> Vec<(&'static str, &'static str)> {
    let mut v = Vec::new();
    if cfg!(windows) {
        if d.rclone.is_none() {
            v.push(("rclone", "winget install --id Rclone.Rclone -e"));
        }
        if !d.fuse {
            v.push(("WinFsp", "winget install --id WinFsp.WinFsp -e"));
        }
    } else {
        if d.rclone.is_none() {
            v.push(("rclone", "sudo apt install rclone"));
        }
        if !d.fuse {
            v.push(("FUSE", "sudo apt install fuse3"));
        }
    }
    v
}

/// Open a visible terminal running `cmd` (explicit click only). The user
/// sees every prompt the installer shows.
pub fn run_in_terminal(cmd: &str) -> std::io::Result<()> {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // cmd takes everything between the outer quotes as it is, so paths
        // quoted inside `cmd` work.
        std::process::Command::new("cmd.exe")
            .raw_arg(format!("/k \"{cmd}\""))
            .creation_flags(0x0000_0010) // CREATE_NEW_CONSOLE
            .spawn()
            .map(|_| ())
    }
    #[cfg(not(windows))]
    {
        let _ = cmd;
        Err(std::io::Error::other(
            "copy the command and run it in a terminal",
        ))
    }
}

/// Delay before reconnect attempt `n` (1-based); `None` = give up.
pub fn backoff(n: u32) -> Option<Duration> {
    const STEPS: [u64; 5] = [2, 5, 15, 30, 60];
    STEPS
        .get(n.saturating_sub(1) as usize)
        .map(|s| Duration::from_secs(*s))
}

/// Commands to the manager thread.
pub enum Cmd {
    /// Files were uploaded into this folder (`a/b`, "" = the top) around
    /// the mount: make it look again. Answers when that's done.
    Forget(String, Sender<()>),
    Mount(GDriveSettings),
    Unmount,
    Quit,
}

/// Events from the manager thread.
#[derive(Debug, PartialEq)]
pub enum Event {
    Status(Status),
    Toast {
        error: bool,
        text: String,
    },
    /// Account storage from `rclone about` (bytes).
    Quota {
        total: u64,
        free: u64,
    },
    /// rclone's latest error line while mounting (empty: none).
    Detail(String),
}

/// `rclone about <remote>: --json`: read-only, prints only storage numbers.
pub fn about_args(remote: &str) -> Vec<String> {
    vec!["about".into(), format!("{remote}:"), "--json".into()]
}

/// Total and free bytes from `rclone about --json` output. Free falls back
/// to total - used when the remote does not report it.
pub fn parse_about(json: &str) -> Option<(u64, u64)> {
    let num = |key: &str| -> Option<u64> {
        let at = json.find(&format!("\"{key}\""))?;
        let rest = json[at + key.len() + 2..]
            .trim_start()
            .strip_prefix(':')?
            .trim_start();
        let end = rest
            .find(|c: char| !c.is_ascii_digit())
            .unwrap_or(rest.len());
        rest[..end].parse().ok()
    };
    let total = num("total")?;
    let free = num("free").or_else(|| num("used").map(|u| total.saturating_sub(u)))?;
    (total > 0).then_some((total, free.min(total)))
}

/// Mount manager state machine. Pure: `step` takes the current facts and
/// returns what to do, so it is unit-tested without processes.
pub struct Manager {
    pub settings: Option<GDriveSettings>,
    pub want_mounted: bool,
    pub proc: Option<Box<dyn Proc>>,
    pub attempt: u32,
    pub retry_at: Option<Instant>,
    pub status: Status,
    pub rc: RcAuth,
    /// When the last spawn happened (the drive takes a moment to appear).
    pub started: Option<Instant>,
    /// The control port in use: the settings' one, or a free one when
    /// something else (an rclone left from a crash) sits on it.
    pub port: u16,
    /// Last rclone error line sent to the UI.
    pub detail: String,
}

impl Default for Manager {
    fn default() -> Self {
        Self {
            settings: None,
            want_mounted: false,
            proc: None,
            attempt: 0,
            retry_at: None,
            status: Status::Unmounted,
            rc: RcAuth::random(),
            started: None,
            port: 0,
            detail: String::new(),
        }
    }
}

/// `want` if nothing listens there, else any free port.
fn free_port(want: u16) -> u16 {
    use std::net::TcpListener;
    if TcpListener::bind(("127.0.0.1", want)).is_ok() {
        return want;
    }
    TcpListener::bind(("127.0.0.1", 0))
        .and_then(|l| l.local_addr())
        .map_or(want, |a| a.port())
}

impl Manager {
    /// The account's name for messages.
    fn name(&self) -> String {
        match &self.settings {
            Some(s) if !s.volname.is_empty() => s.volname.clone(),
            _ => "Google Drive".into(),
        }
    }

    fn set(&mut self, s: Status, out: &mut Vec<Event>) {
        if self.status != s {
            self.status = s.clone();
            out.push(Event::Status(s));
        }
    }

    fn start(&mut self, runner: &dyn Runner, now: Instant, out: &mut Vec<Event>) {
        let Some(s) = self.settings.clone() else {
            return;
        };
        let target = mount_target(&s);
        if !cfg!(windows) && !target.exists() {
            let _ = std::fs::create_dir_all(&target);
        }
        self.rc = RcAuth::random();
        self.port = free_port(s.rc_port);
        let mut s = s;
        s.rc_port = self.port;
        match runner.spawn(&mount_args(&s, &target), &self.rc.mount_env()) {
            Ok(p) => {
                self.proc = Some(p);
                self.started = Some(now);
                self.retry_at = None;
                self.set(
                    Status::Connecting {
                        attempt: self.attempt,
                    },
                    out,
                );
            }
            Err(e) => self.failed(e, now, out),
        }
    }

    fn failed(&mut self, why: String, now: Instant, out: &mut Vec<Event>) {
        self.proc = None;
        self.attempt += 1;
        match backoff(self.attempt) {
            Some(d) => {
                self.retry_at = Some(now + d);
                self.set(
                    Status::Connecting {
                        attempt: self.attempt,
                    },
                    out,
                );
            }
            None => {
                self.want_mounted = false;
                self.retry_at = None;
                self.set(Status::Error(why.clone()), out);
                out.push(Event::Toast {
                    error: true,
                    text: format!("{} could not reconnect: {why}", self.name()),
                });
            }
        }
    }

    /// Handle a command.
    pub fn command(&mut self, c: Cmd, runner: &dyn Runner, now: Instant) -> Vec<Event> {
        let mut out = Vec::new();
        match c {
            Cmd::Forget(dir, done) => {
                if self.proc.is_some() {
                    let mut a: Vec<String> = vec!["rc".into(), "vfs/forget".into()];
                    if !dir.is_empty() {
                        a.push(format!("dir={dir}"));
                    }
                    a.extend(["--url".into(), format!("http://127.0.0.1:{}/", self.port)]);
                    let _ = runner.run(&a, &self.rc.client_env(), true, Duration::from_secs(5));
                }
                let _ = done.send(());
            }
            Cmd::Mount(s) => {
                let changed = self.settings.as_ref() != Some(&s);
                let running = self.proc.as_mut().is_some_and(|p| p.alive());
                if running && !changed {
                    // Already mounting or mounted with these settings.
                    self.want_mounted = true;
                    return out;
                }
                if running {
                    // New letter or folder: restart rclone there.
                    self.stop(runner);
                }
                self.settings = Some(s);
                self.want_mounted = true;
                self.attempt = 0;
                self.start(runner, now, &mut out);
            }
            Cmd::Unmount => {
                self.want_mounted = false;
                self.retry_at = None;
                self.stop(runner);
                self.set(Status::Unmounted, &mut out);
            }
            Cmd::Quit => self.stop(runner),
        }
        out
    }

    /// Stop the mount: ask rclone to quit (it unmounts cleanly), then kill.
    pub fn stop(&mut self, runner: &dyn Runner) {
        let Some(mut p) = self.proc.take() else {
            return;
        };
        if self.settings.is_some() {
            #[cfg(not(windows))]
            if let Some(s) = &self.settings {
                let t = mount_target(s);
                for fm in ["fusermount3", "fusermount"] {
                    if crate::platform::which(fm, &[]).is_some() {
                        let _ = crate::platform::run_hidden(
                            std::process::Command::new(fm).arg("-u").arg(&t),
                        );
                        break;
                    }
                }
            }
            let _ = runner.run(
                &[
                    "rc".into(),
                    "core/quit".into(),
                    "--url".into(),
                    format!("http://127.0.0.1:{}/", self.port),
                ],
                &self.rc.client_env(),
                true,
                Duration::from_secs(3),
            );
            for _ in 0..20 {
                if !p.alive() {
                    return;
                }
                std::thread::sleep(Duration::from_millis(100));
            }
        }
        p.kill();
    }

    /// Periodic check. `mounted` says whether the target is mounted now.
    pub fn tick(&mut self, runner: &dyn Runner, now: Instant, mounted: bool) -> Vec<Event> {
        let mut out = Vec::new();
        if !self.want_mounted {
            return out;
        }
        let alive = self.proc.as_mut().is_some_and(|p| p.alive());
        // Show rclone's latest error as soon as it prints one.
        if let Some(e) = self.proc.as_ref().and_then(|p| p.last_error())
            && e != self.detail
        {
            self.detail = e.clone();
            out.push(Event::Detail(e));
        }
        let target = self.settings.as_ref().map(mount_target);
        if alive && mounted {
            if self.attempt > 0 {
                out.push(Event::Toast {
                    error: false,
                    text: format!("{} reconnected", self.name()),
                });
            }
            self.attempt = 0;
            if !self.detail.is_empty() {
                self.detail.clear();
                out.push(Event::Detail(String::new()));
            }
            if let Some(t) = target {
                self.set(Status::Mounted(t), &mut out);
            }
        } else if self.proc.is_some() && !alive {
            // The mount process died: reconnect with backoff.
            let was_up = matches!(self.status, Status::Mounted(_));
            let why = self
                .proc
                .as_ref()
                .and_then(|p| p.last_error())
                .unwrap_or_else(|| "rclone mount stopped".into());
            self.proc = None;
            if was_up {
                out.push(Event::Toast {
                    error: true,
                    text: format!("{} disconnected. Reconnecting…", self.name()),
                });
            }
            self.failed(why, now, &mut out);
        } else if alive
            && !mounted
            && self
                .started
                .is_some_and(|s| now.duration_since(s) > Duration::from_secs(30))
        {
            // Running but the drive never appeared.
            let why = self
                .proc
                .as_ref()
                .and_then(|p| p.last_error())
                .unwrap_or_else(|| "the drive did not appear".into());
            self.stop(runner);
            self.failed(why, now, &mut out);
        } else if self.proc.is_none() && self.retry_at.is_some_and(|t| now >= t) {
            self.start(runner, now, &mut out);
        }
        out
    }
}

/// Is `target` mounted right now? Windows: the drive letter is in use
/// (asked from Windows' drive list, which never blocks, unlike touching a
/// stalled network drive). Linux: it is listed in /proc/mounts.
pub fn is_mounted(target: &Path) -> bool {
    #[cfg(windows)]
    {
        let t = target.to_string_lossy();
        match t.chars().next().filter(|c| c.is_ascii_alphabetic()) {
            Some(l) if t.len() <= 3 => {
                crate::platform::windows::used_letters().contains(&l.to_ascii_uppercase())
            }
            _ => {
                let mut t = t.into_owned();
                if !t.ends_with('\\') {
                    t.push('\\');
                }
                Path::new(&t).exists()
            }
        }
    }
    #[cfg(not(windows))]
    {
        let want = target.to_string_lossy();
        std::fs::read_to_string("/proc/mounts").is_ok_and(|m| {
            m.lines().any(|l| {
                l.split_whitespace()
                    .nth(1)
                    .is_some_and(|mp| crate::platform::linux::unescape_mount(mp) == want)
            })
        })
    }
}

/// Handle to the manager thread.
pub struct Handle {
    tx: Sender<Cmd>,
    /// Closed when the manager thread has stopped (mount cleaned up).
    done: Receiver<()>,
}

impl Handle {
    pub fn send(&self, c: Cmd) {
        let _ = self.tx.send(c);
    }

    /// To send commands from another thread.
    pub fn sender(&self) -> Sender<Cmd> {
        self.tx.clone()
    }
}

impl Drop for Handle {
    /// Closing Swift unmounts, which can take seconds. Never wait here (the
    /// window would freeze): `finish_unmounts` does once the window is gone.
    fn drop(&mut self) {
        let _ = self.tx.send(Cmd::Quit);
        if let Ok(mut l) = LEAVING.lock() {
            l.push(self.done.clone());
        }
    }
}

/// Mounts told to stop that may still be busy with it.
static LEAVING: std::sync::Mutex<Vec<Receiver<()>>> = std::sync::Mutex::new(Vec::new());

/// Wait (bounded) until every rclone has been stopped, so the process
/// doesn't exit and leave a mount running. Call without a window.
pub fn finish_unmounts() {
    let end = Instant::now() + Duration::from_secs(8);
    let left = LEAVING
        .lock()
        .map(|mut l| std::mem::take(&mut *l))
        .unwrap_or_default();
    for done in left {
        let _ = done.recv_deadline(end);
    }
}

/// Start the manager thread. `emit` returns false when the UI is gone.
pub fn spawn_manager(
    runner: Box<dyn Runner>,
    emit: impl Fn(Event) -> bool + Send + 'static,
) -> Handle {
    let (tx, rx): (Sender<Cmd>, Receiver<Cmd>) = unbounded();
    let (done_tx, done) = crossbeam_channel::bounded::<()>(1);
    let _ = std::thread::Builder::new()
        .name("gdrive".into())
        .spawn(move || {
            // Dropped when this thread ends, which wakes Handle::drop.
            let _done = done_tx;
            if cfg!(not(test)) {
                crate::ipc::wait_for_closing();
            }
            let mut m = Manager::default();
            let mut last_about: Option<Instant> = None;
            loop {
                let evs = match rx.recv_timeout(Duration::from_secs(2)) {
                    Ok(Cmd::Quit) | Err(RecvTimeoutError::Disconnected) => {
                        m.stop(runner.as_ref());
                        return;
                    }
                    Ok(c) => m.command(c, runner.as_ref(), Instant::now()),
                    Err(RecvTimeoutError::Timeout) => {
                        let mounted = m
                            .settings
                            .as_ref()
                            .is_some_and(|s| is_mounted(&mount_target(s)));
                        let mut evs = m.tick(runner.as_ref(), Instant::now(), mounted);
                        // Real account size, every 10 minutes while mounted:
                        // the mount itself may report the cache disk's size.
                        if !mounted {
                            last_about = None;
                        } else if last_about.is_none_or(|t| t.elapsed() > Duration::from_secs(600))
                            && let Some(s) = &m.settings
                        {
                            last_about = Some(Instant::now());
                            let args = about_args(&s.remote);
                            if let Ok(o) = runner.run(&args, &[], false, Duration::from_secs(30))
                                && o.ok
                                && let Some((total, free)) = parse_about(&o.stdout)
                            {
                                evs.push(Event::Quota { total, free });
                            }
                        }
                        evs
                    }
                };
                for e in evs {
                    if !emit(e) {
                        m.stop(runner.as_ref());
                        return;
                    }
                }
            }
        });
    Handle { tx, done }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex};

    #[test]
    fn own_client_id() {
        let a = connect_args(
            "gdrive",
            Some((" 123.apps.googleusercontent.com ", "s3cret")),
        );
        assert_eq!(
            &a[..5],
            &["config", "create", "gdrive", "drive", "scope=drive"]
        );
        assert_eq!(a[5], "client_id=123.apps.googleusercontent.com");
        assert_eq!(a[6], "client_secret=s3cret");
        assert_eq!(connect_args("gdrive", None).len(), 5);
    }

    /// Real rclone and a real mount of a throwaway local folder (its own
    /// empty config, no account). Skipped where rclone or FUSE is missing.
    #[cfg(target_os = "linux")]
    #[test]
    fn uploads_show_up_in_the_mount() {
        use std::os::unix::fs::PermissionsExt;
        let (Some(real), true) = (crate::platform::which("rclone", &[]), fuse_present()) else {
            return;
        };
        let d = crate::fs::paths::test_dir("rclone-mount");
        let (cloud, mnt) = (d.join("cloud"), d.join("mnt"));
        std::fs::create_dir_all(cloud.join("docs/sub")).unwrap();
        let exe = d.join("rclone.sh");
        std::fs::write(
            &exe,
            format!(
                "#!/bin/sh\nexport RCLONE_CONFIG={0}/none.conf RCLONE_CACHE_DIR={0}/cache\n\
                 export RCLONE_CONFIG_BOX_TYPE=alias RCLONE_CONFIG_BOX_REMOTE={0}/cloud\n\
                 exec {1} \"$@\"\n",
                d.display(),
                real.display()
            ),
        )
        .unwrap();
        std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755)).unwrap();
        // Something already sits on the control port.
        let busy = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let s = GDriveSettings {
            remote: "box".into(),
            volname: "box".into(),
            mount_point: mnt.to_string_lossy().into_owned(),
            rc_port: busy.local_addr().unwrap().port(),
            ..Default::default()
        };
        let r = RcloneRunner { exe: exe.clone() };
        let mut m = Manager::default();
        m.command(Cmd::Mount(s), &r, Instant::now());
        for _ in 0..100 {
            if is_mounted(&mnt) {
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        let up = is_mounted(&mnt);
        let names = || {
            std::fs::read_dir(mnt.join("docs"))
                .map(|r| r.flatten().map(|e| e.file_name()).collect::<Vec<_>>())
                .unwrap_or_default()
        };
        let before = names();
        let src = d.join("new file.txt");
        std::fs::write(&src, "hello").unwrap();
        let args = upload_args(&src, false, "box:docs", "new file.txt", false);
        let sent = run_upload(&exe, &args, |_, _| {}, || false);
        let stale = names();
        let (tx, rx) = crossbeam_channel::bounded(1);
        m.command(Cmd::Forget("docs".into(), tx), &r, Instant::now());
        let after = names();
        m.stop(&r);
        assert!(up, "did not mount: {:?}", m.detail);
        assert_eq!(before, ["sub"]);
        assert!(sent.is_ok(), "{sent:?}");
        assert_eq!(
            stale,
            ["sub"],
            "the mount noticed by itself: Forget isn't needed"
        );
        assert!(rx.try_recv().is_ok());
        assert_eq!(after.len(), 2, "{after:?}");
        assert!(!is_mounted(&mnt), "still mounted");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn about_json() {
        let j = r#"{
    "total": 5497558138880,
    "used": 4517058138880,
    "trashed": 1024,
    "other": 0,
    "free": 980500000000
}"#;
        assert_eq!(parse_about(j), Some((5_497_558_138_880, 980_500_000_000)));
        assert_eq!(parse_about(r#"{"total":100,"used":30}"#), Some((100, 70)));
        assert_eq!(parse_about(r#"{"used":30}"#), None);
        assert_eq!(about_args("gdrive"), ["about", "gdrive:", "--json"]);
    }

    /// Mock rclone: records calls, never runs anything.
    #[derive(Default)]
    struct Mock {
        calls: Mutex<Vec<Vec<String>>>,
        envs: Mutex<Vec<Vec<Env>>>,
        spawns: AtomicUsize,
        fail_spawn: AtomicBool,
        /// Shared "is the mount process alive" flag of the last spawn.
        alive: Arc<AtomicBool>,
        remotes: String,
        /// Non-empty: `rclone about` fails with this error.
        about_err: String,
    }
    struct MockProc(Arc<AtomicBool>);
    impl Proc for MockProc {
        fn alive(&mut self) -> bool {
            self.0.load(Ordering::SeqCst)
        }
        fn kill(&mut self) {
            self.0.store(false, Ordering::SeqCst);
        }
    }
    impl Runner for Mock {
        fn run(
            &self,
            args: &[String],
            env: &[Env],
            _q: bool,
            _t: Duration,
        ) -> Result<RunOut, String> {
            self.calls.lock().unwrap().push(args.to_vec());
            self.envs.lock().unwrap().push(env.to_vec());
            let stdout = match args.first().map(String::as_str) {
                Some("version") => "rclone v1.68.2\n- os/version: test\n".into(),
                Some("listremotes") => self.remotes.clone(),
                _ => String::new(),
            };
            if args.get(1).map(String::as_str) == Some("core/quit") {
                self.alive.store(false, Ordering::SeqCst);
            }
            if args.first().map(String::as_str) == Some("about") && !self.about_err.is_empty() {
                return Ok(RunOut {
                    ok: false,
                    stdout: String::new(),
                    stderr: self.about_err.clone(),
                });
            }
            Ok(RunOut {
                ok: true,
                stdout,
                stderr: String::new(),
            })
        }
        fn spawn(&self, args: &[String], env: &[Env]) -> Result<Box<dyn Proc>, String> {
            self.calls.lock().unwrap().push(args.to_vec());
            self.envs.lock().unwrap().push(env.to_vec());
            self.spawns.fetch_add(1, Ordering::SeqCst);
            if self.fail_spawn.load(Ordering::SeqCst) {
                return Err("boom".into());
            }
            self.alive.store(true, Ordering::SeqCst);
            Ok(Box::new(MockProc(self.alive.clone())))
        }
    }

    fn settings() -> GDriveSettings {
        GDriveSettings {
            // Mount point inside the temp dir: tests never touch $HOME.
            mount_point: std::env::temp_dir()
                .join(format!("swift-gd-{}", std::process::id()))
                .to_string_lossy()
                .into_owned(),
            ..Default::default()
        }
    }

    #[test]
    fn parses_rclone_output() {
        assert!(has_remote("gdrive:\nwork:\n", "gdrive"));
        assert!(!has_remote("gdrive2:\n", "gdrive"));
        assert!(!has_remote("", "gdrive"));
        assert_eq!(
            parse_version("rclone v1.68.2\n- os").as_deref(),
            Some("rclone v1.68.2")
        );
        assert_eq!(parse_version("garbage"), None);
    }

    #[test]
    fn detect_uses_runner() {
        let m = Mock {
            remotes: "gdrive:\n".into(),
            ..Default::default()
        };
        let d = detect(&settings(), &[], Some(&m));
        assert_eq!(d.rclone_version.as_deref(), Some("rclone v1.68.2"));
        assert!(d.remote_ok);
        assert!(d.rclone.is_some());
        assert_eq!(d.signed_in, Some(true));
    }

    #[test]
    fn unfinished_sign_in_is_not_connected() {
        // The remote exists, but Google refuses it (no token).
        let m = Mock {
            remotes: "gdrive:\n".into(),
            about_err: "Failed to about: couldn't fetch token: empty token found - please run rclone config reconnect".into(),
            ..Default::default()
        };
        let d = detect(&settings(), &[], Some(&m));
        assert!(d.remote_ok);
        assert_eq!(d.signed_in, Some(false));
        assert!(
            !d.ready_to_mount(),
            "never mount a remote without a sign-in"
        );
        // Offline is "can't tell", not "signed out".
        let m = Mock {
            remotes: "gdrive:\n".into(),
            about_err: "dial tcp: lookup www.googleapis.com: no such host".into(),
            ..Default::default()
        };
        assert_eq!(detect(&settings(), &[], Some(&m)).signed_in, None);
        // No remote: nothing to check.
        let m = Mock::default();
        let d = detect(&settings(), &[], Some(&m));
        assert!(!d.remote_ok && d.signed_in.is_none());
        assert!(!m.calls.lock().unwrap().iter().any(|c| c[0] == "about"));
    }

    #[test]
    fn sign_out_deletes_only_the_remote() {
        assert_eq!(delete_args("gdrive"), ["config", "delete", "gdrive"]);
        assert!(sign_in_refused(
            "oauth2: cannot fetch token: 400 invalid_grant"
        ));
        assert!(!sign_in_refused("context deadline exceeded"));
        assert!(rate_limited(
            "googleapi: Error 403: User Rate Limit Exceeded, userRateLimitExceeded"
        ));
        assert!(!rate_limited("connection reset"));
        // While something holds rclone's sign-in port, a new sign-in won't start.
        if let Ok(held) = std::net::TcpListener::bind(("127.0.0.1", AUTH_PORT)) {
            assert!(!auth_port_free());
            drop(held);
        }
    }

    #[test]
    fn mount_command_and_redaction() {
        let s = GDriveSettings::default();
        let a = mount_args(&s, Path::new("G:"));
        assert_eq!(&a[..3], &["mount", "gdrive:", "G:"]);
        assert!(a.windows(2).any(|w| w == ["--vfs-cache-mode", "full"]));
        assert!(a.windows(2).any(|w| w == ["--vfs-cache-max-size", "2G"]));
        assert!(a.windows(2).any(|w| w == ["--rc-addr", "127.0.0.1:5572"]));
        // Secrets never go on the command line.
        assert!(!a.iter().any(|x| x.contains("pass") || x.contains("user")));
        let shown = display_command(&["--rc-pass".into(), "secretpass".into()]);
        assert!(!shown.contains("secretpass"));
        assert_eq!(
            connect_args("gdrive", None),
            ["config", "create", "gdrive", "drive", "scope=drive"]
        );
        let r1 = RcAuth::random();
        assert!(r1.pass.len() >= 32);
    }

    #[test]
    fn install_commands_only_for_missing() {
        let mut d = Detect::default();
        assert_eq!(install_commands(&d).len(), 2);
        d.rclone = Some("rclone".into());
        d.fuse = true;
        assert!(install_commands(&d).is_empty());
    }

    #[test]
    fn mount_then_auto_reconnect() {
        let m = Mock::default();
        let mut mg = Manager::default();
        let t0 = Instant::now();
        let ev = mg.command(Cmd::Mount(settings()), &m, t0);
        assert_eq!(ev, vec![Event::Status(Status::Connecting { attempt: 0 })]);
        assert_eq!(m.spawns.load(Ordering::SeqCst), 1);
        // Drive appears.
        let ev = mg.tick(&m, t0, true);
        assert!(matches!(ev.as_slice(), [Event::Status(Status::Mounted(_))]));
        // Process dies: toast + reconnect scheduled with backoff.
        m.alive.store(false, Ordering::SeqCst);
        let ev = mg.tick(&m, t0, false);
        assert!(
            ev.iter()
                .any(|e| matches!(e, Event::Toast { error: true, .. }))
        );
        assert_eq!(mg.status, Status::Connecting { attempt: 1 });
        // Too early: nothing happens.
        assert!(mg.tick(&m, t0 + Duration::from_secs(1), false).is_empty());
        assert_eq!(m.spawns.load(Ordering::SeqCst), 1);
        // After the backoff it respawns, and coming back up says so.
        mg.tick(&m, t0 + Duration::from_secs(3), false);
        assert_eq!(m.spawns.load(Ordering::SeqCst), 2);
        let ev = mg.tick(&m, t0 + Duration::from_secs(4), true);
        assert!(ev.contains(&Event::Toast {
            error: false,
            text: "Google Drive reconnected".into()
        }));
        assert_eq!(mg.attempt, 0);
    }

    #[test]
    fn gives_up_after_backoff_runs_out() {
        let m = Mock::default();
        m.fail_spawn.store(true, Ordering::SeqCst);
        let mut mg = Manager::default();
        let mut t = Instant::now();
        mg.command(Cmd::Mount(settings()), &m, t);
        for _ in 0..10 {
            t += Duration::from_secs(61);
            mg.tick(&m, t, false);
        }
        assert!(matches!(mg.status, Status::Error(_)));
        assert!(!mg.want_mounted);
        assert_eq!(m.spawns.load(Ordering::SeqCst), 6);
        assert_eq!(backoff(6), None);
    }

    #[test]
    fn unmount_asks_rclone_to_quit() {
        let m = Mock::default();
        let mut mg = Manager::default();
        mg.command(Cmd::Mount(settings()), &m, Instant::now());
        let ev = mg.command(Cmd::Unmount, &m, Instant::now());
        assert_eq!(ev, vec![Event::Status(Status::Unmounted)]);
        assert!(!m.alive.load(Ordering::SeqCst));
        let calls = m.calls.lock().unwrap();
        let quit = calls
            .iter()
            .position(|c| c.get(1).map(String::as_str) == Some("core/quit"))
            .unwrap();
        // The rc login travels in the environment, matching the mount's.
        let envs = m.envs.lock().unwrap();
        assert_eq!(envs[0][1].0, "RCLONE_RC_PASS");
        assert_eq!(envs[quit][1].0, "RCLONE_PASS");
        assert_eq!(envs[0][1].1, envs[quit][1].1);
        assert!(!calls.iter().flatten().any(|a| a == &envs[0][1].1));
        drop(calls);
        drop(envs);
        // No reconnect after a deliberate unmount.
        assert!(
            mg.tick(&m, Instant::now() + Duration::from_secs(120), false)
                .is_empty()
        );
        let _ = std::fs::remove_dir_all(settings().mount_point);
    }

    #[test]
    fn mount_that_never_appears_is_retried() {
        let m = Mock::default();
        let mut mg = Manager::default();
        let t0 = Instant::now();
        mg.command(Cmd::Mount(settings()), &m, t0);
        assert!(mg.tick(&m, t0 + Duration::from_secs(10), false).is_empty());
        mg.tick(&m, t0 + Duration::from_secs(31), false);
        assert_eq!(mg.status, Status::Connecting { attempt: 1 });
        let _ = std::fs::remove_dir_all(settings().mount_point);
    }

    #[test]
    fn scripted_setup_answers() {
        let q = r#"{"State":"*oauth-islocal,,","Option":{"Name":"config_is_local","Default":true,"Examples":[{"Value":"true"}]},"Error":""}"#;
        assert_eq!(
            next_step(q).unwrap(),
            Some(("*oauth-islocal,,".into(), "true".into()))
        );
        let pick = r#"{"State":"choose_type","Option":{"Name":"config_type","Default":"","Examples":[{"Value":"onedrive"},{"Value":"sharepoint"}]},"Error":""}"#;
        assert_eq!(next_step(pick).unwrap().unwrap().1, "onedrive");
        let def = r#"{"State":"driveid_final","Option":{"Name":"config_driveid","Default":"b!abc"},"Error":""}"#;
        assert_eq!(next_step(def).unwrap().unwrap().1, "b!abc");
        assert_eq!(
            next_step(r#"{"State":"","Option":null,"Error":""}"#).unwrap(),
            None
        );
        assert_eq!(next_step("").unwrap(), None);
        assert!(next_step(r#"{"State":"x","Error":"failed to get token"}"#).is_err());
        assert_eq!(continue_args("od", "s", "r")[2], "od");
    }

    #[test]
    fn direct_upload_args() {
        let mount = Path::new("/home/u/GoogleDrive");
        assert_eq!(
            remote_path(
                mount,
                "gdrive2",
                Path::new("/home/u/GoogleDrive/Movies/2026")
            )
            .as_deref(),
            Some("gdrive2:Movies/2026")
        );
        assert_eq!(remote_path(mount, "g", mount).as_deref(), Some("g:"));
        assert_eq!(remote_path(mount, "g", Path::new("/tmp")), None);
        let a = upload_args(Path::new("/d/big.mkv"), false, "g:", "big.mkv", true);
        assert_eq!(&a[..3], ["moveto", "/d/big.mkv", "g:big.mkv"]);
        let a = upload_args(Path::new("/d/Pics"), true, "g:Backup", "Pics", false);
        assert_eq!(&a[..3], ["copy", "/d/Pics", "g:Backup/Pics"]);
        assert!(a.contains(&"--create-empty-src-dirs".to_string()));
        assert_eq!(
            parse_stats(
                r#"{"level":"notice","msg":"x","stats":{"bytes":1048576,"totalBytes":30000000,"speed":5.1e6}}"#
            ),
            Some((1_048_576, 30_000_000))
        );
        assert_eq!(parse_stats(r#"{"level":"error","msg":"boom"}"#), None);
    }

    #[cfg(unix)]
    #[test]
    fn upload_reports_progress_and_errors() {
        use std::os::unix::fs::PermissionsExt;
        let d = crate::fs::paths::test_dir("fake-rclone-upload");
        std::fs::create_dir_all(&d).unwrap();
        let ok = d.join("ok.sh");
        std::fs::write(
            &ok,
            "#!/bin/sh\necho '{\"level\":\"notice\",\"stats\":{\"bytes\":10,\"totalBytes\":40}}' >&2\n\
             echo '{\"level\":\"notice\",\"stats\":{\"bytes\":40,\"totalBytes\":40}}' >&2\nexit 0\n",
        )
        .unwrap();
        let bad = d.join("bad.sh");
        std::fs::write(
            &bad,
            "#!/bin/sh\necho '{\"level\":\"error\",\"msg\":\"quota exceeded\"}' >&2\nexit 3\n",
        )
        .unwrap();
        for f in [&ok, &bad] {
            std::fs::set_permissions(f, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let mut seen = Vec::new();
        assert!(run_upload(&ok, &[], |a, b| seen.push((a, b)), || false).is_ok());
        assert_eq!(seen.last(), Some(&(40, 40)));
        assert_eq!(
            run_upload(&bad, &[], |_, _| {}, || false),
            Err("quota exceeded".to_string())
        );
        assert_eq!(
            run_upload(&ok, &[], |_, _| {}, || true),
            Err(CANCELLED.to_string())
        );
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn mount_error_lines() {
        assert_eq!(
            mount_error("2026/12/19 10:00:01 ERROR : drive letter \"Z:\" already in use")
                .as_deref(),
            Some("drive letter \"Z:\" already in use")
        );
        assert_eq!(
            mount_error("2026/12/19 CRITICAL: Fatal error: failed to mount FUSE fs").as_deref(),
            Some("Fatal error: failed to mount FUSE fs")
        );
        assert_eq!(mount_error("2026/12/19 NOTICE: something"), None);
    }

    #[test]
    fn repeated_mount_keeps_running_mount() {
        let m = Mock::default();
        let mut man = Manager::default();
        let s = GDriveSettings::default();
        man.command(Cmd::Mount(s.clone()), &m, Instant::now());
        man.command(Cmd::Mount(s.clone()), &m, Instant::now());
        assert_eq!(
            m.spawns.load(Ordering::SeqCst),
            1,
            "same settings: no restart"
        );
        let mut other = s.clone();
        other.letter = "Y".into();
        man.command(Cmd::Mount(other), &m, Instant::now());
        assert_eq!(m.spawns.load(Ordering::SeqCst), 2, "new letter: restarted");
    }
}
