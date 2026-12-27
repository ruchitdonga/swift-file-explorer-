//! Browser uploads through Swift.
//!
//! The "Swift file picker" extension (folder `extension/`) catches upload
//! buttons and asks Swift instead of the system dialog. The browser starts
//! `swift` as its native-messaging host (stdin/stdout, 4-byte length +
//! JSON per message). Swift opens a window in pick mode; when the user
//! clicks Upload it streams the files back in pieces small enough for the
//! browser's 1 MB message limit. No hooks and nothing injected into the
//! browser: this is the browser's own extension API.
//!
//! Setting it up (Settings › Browser uploads, on click only) writes the
//! extension folder and the host manifests, and on Windows one registry key
//! per browser pointing at the manifest. Everything is listed in the README.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

pub const HOST_NAME: &str = "com.swift.picker";
pub const FIREFOX_ID: &str = "swift-picker@swift.local";
/// ID of the unpacked extension (fixed by the `key` in its manifest).
pub const CHROME_ID: &str = "kdemnaoncdpcmaenipbacniofmhjohoj";
/// Total size Swift sends to the browser in one pick.
pub const MAX_TOTAL: u64 = 1 << 30;
/// Raw bytes per chunk message (base64 makes it ~683 KB, under the 1 MB
/// limit). Measured: 64 KB–720 KB all run at about the same speed, 512 KB
/// a little faster; the browser's message pipe is the bottleneck.
const CHUNK: usize = 512 * 1024;

/// What the window is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Open,
    Save,
    Folder,
}

/// A line of a dialog's file-type box: its text and the endings
/// (`.png,.jpg`; empty = everything).
#[derive(Clone, Debug, PartialEq)]
pub struct FileType {
    pub label: String,
    pub accept: String,
}

/// What the page asked for, and where the window puts the answer.
#[derive(Clone)]
pub struct PickRequest {
    pub multiple: bool,
    /// The input's `accept` attribute, e.g. `image/*,.pdf`.
    pub accept: String,
    /// Host name of the page, shown in the window.
    pub site: String,
    /// Set by the window: `Some(files)` on Upload.
    pub result: Arc<Mutex<Option<Vec<PathBuf>>>>,
    /// For another app's file dialog (`site` is then the app's name):
    /// "Open" wording, no size limit, files from one folder.
    pub for_app: bool,
    pub kind: Kind,
    /// The dialog's file types and the one it shows.
    pub types: Vec<FileType>,
    pub type_at: usize,
    /// Save: the name the app suggests.
    pub name: String,
    /// The folder the dialog shows.
    pub folder: Option<PathBuf>,
    /// Set by the window: the file type chosen, or `WINDOWS` for "show me
    /// Windows' own dialog".
    pub answer: Arc<std::sync::atomic::AtomicUsize>,
    /// Windows: the asking program's window, to go back to.
    #[cfg_attr(not(windows), allow(dead_code))]
    pub owner: isize,
}

/// `PickRequest::answer`: the user wants Windows' own dialog.
pub const WINDOWS: usize = usize::MAX;

/// What the dialog helper gets back from the picker's output.
#[cfg_attr(not(windows), allow(dead_code))]
#[derive(Debug, Default, PartialEq)]
pub struct Picked {
    pub paths: Vec<PathBuf>,
    pub type_at: Option<usize>,
    /// Show Windows' dialog instead.
    pub system: bool,
}

/// Reads what `print_result` wrote. The extra lines start with a `|`, which
/// no path does.
#[cfg_attr(not(windows), allow(dead_code))]
pub fn parse_result(out: &str) -> Picked {
    let mut r = Picked::default();
    for l in out.lines().map(str::trim).filter(|l| !l.is_empty()) {
        match l.strip_prefix('|') {
            Some("windows") => r.system = true,
            Some(x) => r.type_at = x.strip_prefix("type ").and_then(|n| n.parse().ok()),
            None => r.paths.push(PathBuf::from(l)),
        }
    }
    r
}

impl PickRequest {
    /// `swift --pick-dialog --title <app> --kind open --types <label|.png,.jpg
    /// per line>`: the picker for another app's file dialog. Prints the
    /// chosen paths, one per line.
    pub fn for_dialog(args: &[String]) -> Self {
        let val = |k: &str| {
            args.iter()
                .position(|a| a == k)
                .and_then(|i| args.get(i + 1))
                .cloned()
                .unwrap_or_default()
        };
        let kind = match val("--kind").as_str() {
            "save" => Kind::Save,
            "folder" => Kind::Folder,
            _ => Kind::Open,
        };
        let types: Vec<FileType> = val("--types")
            .lines()
            .filter_map(|l| l.rsplit_once('|'))
            .map(|(label, accept)| FileType {
                label: label.trim().to_string(),
                accept: accept.to_string(),
            })
            .collect();
        let type_at: usize = val("--type").parse().unwrap_or(0);
        let type_at = type_at.min(types.len().saturating_sub(1));
        let folder = PathBuf::from(val("--folder"));
        PickRequest {
            multiple: kind == Kind::Open,
            accept: val("--accept"),
            site: val("--title"),
            result: Arc::new(Mutex::new(None)),
            for_app: true,
            kind,
            answer: Arc::new(type_at.into()),
            types,
            type_at,
            name: val("--name"),
            folder: (folder.is_absolute() && folder.is_dir()).then_some(folder),
            owner: val("--owner").parse().unwrap_or(0),
        }
    }

    /// Dialog mode, after the window closed: print the picked paths.
    pub fn print_result(&self) {
        use std::io::Write;
        let picked = self.result.lock().ok().and_then(|mut r| r.take());
        let mut out = std::io::stdout().lock();
        match self.answer.load(std::sync::atomic::Ordering::Relaxed) {
            WINDOWS => {
                let _ = writeln!(out, "|windows");
            }
            n if !self.types.is_empty() => {
                let _ = writeln!(out, "|type {n}");
            }
            _ => {}
        }
        for p in picked.unwrap_or_default() {
            let _ = writeln!(out, "{}", p.display());
        }
        let _ = out.flush();
    }
}

/// Debug builds only, for the automated Windows test: with SWIFT_FAKE_PICK
/// set, print that file's lines as the picked paths instead of showing the
/// picker window.
#[cfg(debug_assertions)]
pub fn fake_pick() -> bool {
    let Some(list) = std::env::var_os("SWIFT_FAKE_PICK") else {
        return false;
    };
    print!("{}", std::fs::read_to_string(list).unwrap_or_default());
    true
}

/// True when the browser started us as its native-messaging host.
pub fn is_host_launch(args: &[String]) -> bool {
    args.iter()
        .any(|a| a.starts_with("chrome-extension://") || a == FIREFOX_ID)
}

// ---------------------------------------------------------------------------
// Protocol.

pub fn read_msg(r: &mut impl Read) -> Option<String> {
    let mut len = [0u8; 4];
    r.read_exact(&mut len).ok()?;
    let n = u32::from_ne_bytes(len) as usize;
    if n > 4 << 20 {
        return None;
    }
    let mut buf = vec![0u8; n];
    r.read_exact(&mut buf).ok()?;
    String::from_utf8(buf).ok()
}

pub fn write_msg(w: &mut impl Write, json: &str) -> std::io::Result<()> {
    w.write_all(&(json.len() as u32).to_ne_bytes())?;
    w.write_all(json.as_bytes())?;
    w.flush()
}

/// `"key": "value"` from a flat JSON object (the extension's request).
pub fn json_str(s: &str, key: &str) -> Option<String> {
    let at = s.find(&format!("\"{key}\""))? + key.len() + 2;
    let rest = s[at..].trim_start().strip_prefix(':')?.trim_start();
    let rest = rest.strip_prefix('"')?;
    let mut out = String::new();
    let mut chars = rest.chars();
    while let Some(c) = chars.next() {
        match c {
            '"' => return Some(out),
            '\\' => match chars.next()? {
                'n' => out.push('\n'),
                't' => out.push('\t'),
                'u' => {
                    let hex: String = chars.by_ref().take(4).collect();
                    out.push(char::from_u32(u32::from_str_radix(&hex, 16).ok()?)?);
                }
                c => out.push(c),
            },
            c => out.push(c),
        }
    }
    None
}

pub fn json_bool(s: &str, key: &str) -> bool {
    s.find(&format!("\"{key}\""))
        .map(|i| s[i + key.len() + 2..].trim_start())
        .and_then(|r| r.strip_prefix(':'))
        .is_some_and(|r| r.trim_start().starts_with("true"))
}

pub fn base64(data: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for c in data.chunks(3) {
        let n = (u32::from(c[0]) << 16)
            | (u32::from(*c.get(1).unwrap_or(&0)) << 8)
            | u32::from(*c.get(2).unwrap_or(&0));
        out.push(T[(n >> 18) as usize & 63] as char);
        out.push(T[(n >> 12) as usize & 63] as char);
        out.push(if c.len() > 1 {
            T[(n >> 6) as usize & 63] as char
        } else {
            '='
        });
        out.push(if c.len() > 2 {
            T[n as usize & 63] as char
        } else {
            '='
        });
    }
    out
}

/// MIME type for common extensions ("" when unknown; the browser copes).
pub fn mime_of(name: &str) -> &'static str {
    let ext = crate::model::ext_of(name).to_ascii_lowercase();
    match ext.as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" | "jfif" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "bmp" => "image/bmp",
        "svg" => "image/svg+xml",
        "ico" => "image/x-icon",
        "heic" => "image/heic",
        "avif" => "image/avif",
        "tif" | "tiff" => "image/tiff",
        "mp4" | "m4v" => "video/mp4",
        "mov" => "video/quicktime",
        "webm" => "video/webm",
        "mkv" => "video/x-matroska",
        "avi" => "video/x-msvideo",
        "mp3" => "audio/mpeg",
        "wav" => "audio/wav",
        "ogg" => "audio/ogg",
        "flac" => "audio/flac",
        "m4a" => "audio/mp4",
        "pdf" => "application/pdf",
        "zip" => "application/zip",
        "7z" => "application/x-7z-compressed",
        "json" => "application/json",
        "doc" => "application/msword",
        "docx" => "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
        "xls" => "application/vnd.ms-excel",
        "xlsx" => "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
        "ppt" => "application/vnd.ms-powerpoint",
        "pptx" => "application/vnd.openxmlformats-officedocument.presentationml.presentation",
        "txt" | "log" => "text/plain",
        "csv" => "text/csv",
        "html" | "htm" => "text/html",
        "css" => "text/css",
        "js" => "text/javascript",
        "md" => "text/markdown",
        "xml" => "text/xml",
        _ => "",
    }
}

/// Does `name` match an `accept` attribute? Empty or unknown types match.
pub fn accepts(accept: &str, name: &str) -> bool {
    let parts: Vec<&str> = accept
        .split(',')
        .map(str::trim)
        .filter(|p| !p.is_empty())
        .collect();
    if parts.is_empty() {
        return true;
    }
    let lower = name.to_ascii_lowercase();
    let mime = mime_of(name);
    parts.iter().any(|p| {
        let p = p.to_ascii_lowercase();
        if p.starts_with('.') {
            lower.ends_with(&p)
        } else if let Some(group) = p.strip_suffix("/*") {
            mime.is_empty() || mime.starts_with(&format!("{group}/"))
        } else {
            mime.is_empty() || mime == p
        }
    })
}

/// Does the name end in one of the endings of `accept` (`.png,.tar.gz`)?
pub fn ends_like(accept: &str, name: &str) -> bool {
    accept.split(',').any(|e| {
        let (n, e) = (name.as_bytes(), e.as_bytes());
        !e.is_empty() && n.len() > e.len() && n[n.len() - e.len()..].eq_ignore_ascii_case(e)
    })
}

/// The name to save under when the file type `to` is chosen: an ending of
/// the old type goes, and the new type's first one is added unless the name
/// has one that fits. A name keeps an ending of its own (`notes.v2`).
pub fn name_for_type(name: &str, from: &str, to: &str) -> String {
    let name = name.trim();
    if name.is_empty() || to.is_empty() || ends_like(to, name) {
        return name.to_string();
    }
    let old = from
        .split(',')
        .filter(|e| !e.is_empty() && ends_like(e, name))
        .map(str::len)
        .max()
        .unwrap_or(0);
    let stem = name.get(..name.len() - old).unwrap_or(name);
    format!("{stem}{}", to.split(',').next().unwrap_or_default())
}

/// Stream `files` to the browser: file / chunk… / end per file, then done.
pub fn send_files(w: &mut impl Write, files: &[PathBuf]) -> std::io::Result<()> {
    let mut buf = vec![0u8; CHUNK];
    for path in files {
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let mut f = std::fs::File::open(path)?;
        let meta = f.metadata()?;
        let modified = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map_or(0, |d| d.as_millis());
        write_msg(
            w,
            &format!(
                "{{\"type\":\"file\",\"name\":{},\"mime\":{},\"size\":{},\"modified\":{modified}}}",
                crate::ipc::esc(&name),
                crate::ipc::esc(mime_of(&name)),
                meta.len()
            ),
        )?;
        loop {
            let n = read_full(&mut f, &mut buf)?;
            if n == 0 {
                break;
            }
            write_msg(
                w,
                &format!("{{\"type\":\"chunk\",\"data\":\"{}\"}}", base64(&buf[..n])),
            )?;
            if n < buf.len() {
                break;
            }
        }
        write_msg(w, "{\"type\":\"end\"}")?;
    }
    write_msg(w, "{\"type\":\"done\"}")
}

fn read_full(f: &mut impl Read, buf: &mut [u8]) -> std::io::Result<usize> {
    let mut n = 0;
    while n < buf.len() {
        match f.read(&mut buf[n..])? {
            0 => break,
            k => n += k,
        }
    }
    Ok(n)
}

/// The browser asks Swift to download something. `size` is what the browser
/// was told; `None` when the user chose "Download with Swift" themselves.
pub struct Fetch {
    pub url: String,
    pub size: Option<u64>,
}

pub fn parse_fetch(msg: &str) -> Option<Fetch> {
    let v: serde_json::Value = serde_json::from_str(msg).ok()?;
    (v["type"].as_str() == Some("download")).then_some(())?;
    let url = v["url"].as_str()?;
    Some(Fetch {
        url: crate::downloads::web_link(url)
            .or_else(|| crate::torrents::magnet_hash(url).map(|_| url.trim().to_string()))?,
        size: v["size"].as_u64(),
    })
}

/// Hand a browser download to Swift and tell the browser whether Swift took
/// it. If not, the browser goes on with it.
pub fn answer_fetch(f: &Fetch, s: &crate::settings::Settings) {
    let wanted = match f.size {
        _ if !s.downloads => false,
        // Only when Swift gets the very same file without being signed in.
        Some(n) => s.downloads_from_browser && crate::downloads::size_of(&f.url) == Some(n),
        None => {
            crate::torrents::magnet_hash(&f.url).is_some()
                || crate::downloads::size_of(&f.url).is_some()
        }
    };
    let kind = if wanted && hand_over(&f.url) {
        "taken"
    } else {
        "keep"
    };
    let _ = write_msg(
        &mut std::io::stdout().lock(),
        &format!("{{\"type\":\"{kind}\"}}"),
    );
}

/// Give the link to the open Swift, or start one.
fn hand_over(url: &str) -> bool {
    let ask = || crate::ipc::request(&format!("download {url}"));
    match ask() {
        Ok(r) => return r.contains("\"ok\":true"),
        Err(e) if e.kind() == std::io::ErrorKind::TimedOut => return false,
        Err(_) => {}
    }
    let Ok(exe) = std::env::current_exe() else {
        return false;
    };
    let start = |_flags: u32| {
        let mut c = std::process::Command::new(&exe);
        c.stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null());
        #[cfg(windows)]
        std::os::windows::process::CommandExt::creation_flags(&mut c, _flags);
        c.spawn().is_ok()
    };
    // Firefox ends its helper's children with it, unless they break away
    // (CREATE_BREAKAWAY_FROM_JOB), which isn't always allowed.
    if !start(0x0100_0000) && !start(0) {
        return false;
    }
    for _ in 0..75 {
        std::thread::sleep(std::time::Duration::from_millis(200));
        if let Ok(r) = ask() {
            return r.contains("\"ok\":true");
        }
    }
    false
}

/// Host side: the browser's one request.
pub fn read_host_message() -> Option<String> {
    read_msg(&mut std::io::stdin().lock())
}

/// `None` if it isn't a pick request.
pub fn parse_request(msg: &str) -> Option<PickRequest> {
    if json_str(msg, "type").as_deref() != Some("pick") {
        return None;
    }
    Some(PickRequest {
        multiple: json_bool(msg, "multiple"),
        accept: json_str(msg, "accept").unwrap_or_default(),
        site: json_str(msg, "site").unwrap_or_default(),
        result: Arc::new(Mutex::new(None)),
        for_app: false,
        kind: Kind::Open,
        types: Vec::new(),
        type_at: 0,
        name: String::new(),
        folder: None,
        answer: Default::default(),
        #[cfg(windows)]
        owner: crate::platform::windows::helpers::front_window(),
        #[cfg(not(windows))]
        owner: 0,
    })
}

/// Host side, after the window closed: send the picked files (or cancel).
pub fn answer(req: &PickRequest) {
    let picked = req.result.lock().ok().and_then(|mut r| r.take());
    let mut out = std::io::stdout().lock();
    let _ = match picked {
        Some(files) if !files.is_empty() => {
            if let Err(e) = send_files(&mut out, &files) {
                write_msg(
                    &mut out,
                    &format!(
                        "{{\"type\":\"error\",\"message\":{}}}",
                        crate::ipc::esc(&format!("Swift could not read a file: {e}"))
                    ),
                )
            } else {
                Ok(())
            }
        }
        _ => write_msg(&mut out, "{\"type\":\"cancel\"}"),
    };
}

/// When the browser closes the channel (tab closed), quit the picker.
pub fn exit_when_browser_leaves() {
    let _ = std::thread::Builder::new()
        .name("host-stdin".into())
        .spawn(|| {
            let mut sink = [0u8; 256];
            let mut stdin = std::io::stdin().lock();
            while matches!(stdin.read(&mut sink), Ok(n) if n > 0) {}
            std::process::exit(0);
        });
}

// ---------------------------------------------------------------------------
// Setup (Settings button). Writes only when the user clicks.

const EXT_FILES: [(&str, &str); 4] = [
    ("manifest.json", include_str!("../extension/manifest.json")),
    ("background.js", include_str!("../extension/background.js")),
    ("content.js", include_str!("../extension/content.js")),
    ("page.js", include_str!("../extension/page.js")),
];

/// Where Swift puts the extension folder for "Load unpacked".
pub fn extension_dir() -> Option<PathBuf> {
    crate::settings::config_dir().map(|d| d.join("browser-extension"))
}

fn host_dir() -> Option<PathBuf> {
    crate::settings::config_dir().map(|d| d.join("native-host"))
}

fn chrome_manifest(exe: &Path) -> String {
    format!(
        "{{\n  \"name\": \"{HOST_NAME}\",\n  \"description\": \"Swift file picker\",\n  \"path\": {},\n  \"type\": \"stdio\",\n  \"allowed_origins\": [\"chrome-extension://{CHROME_ID}/\"]\n}}\n",
        crate::ipc::esc(&exe.to_string_lossy())
    )
}

fn firefox_manifest(exe: &Path) -> String {
    format!(
        "{{\n  \"name\": \"{HOST_NAME}\",\n  \"description\": \"Swift file picker\",\n  \"path\": {},\n  \"type\": \"stdio\",\n  \"allowed_extensions\": [\"{FIREFOX_ID}\"]\n}}\n",
        crate::ipc::esc(&exe.to_string_lossy())
    )
}

/// Linux: per-user host folders of the browsers that are installed.
#[cfg(unix)]
fn linux_host_dirs() -> Vec<(PathBuf, bool)> {
    let Some(home) = directories::BaseDirs::new().map(|b| b.home_dir().to_path_buf()) else {
        return Vec::new();
    };
    let cfg = home.join(".config");
    let mut v: Vec<(PathBuf, bool)> = [
        "google-chrome",
        "chromium",
        "microsoft-edge",
        "BraveSoftware/Brave-Browser",
        "vivaldi",
    ]
    .iter()
    .map(|b| cfg.join(b))
    .filter(|d| d.is_dir())
    .map(|d| (d.join("NativeMessagingHosts"), false))
    .collect();
    if home.join(".mozilla").is_dir() {
        v.push((home.join(".mozilla/native-messaging-hosts"), true));
    }
    v
}

/// Windows: (registry key under HKCU, manifest is Firefox's).
#[cfg(windows)]
pub const REG_KEYS: [(&str, bool); 3] = [
    (
        r"Software\Google\Chrome\NativeMessagingHosts\com.swift.picker",
        false,
    ),
    (
        r"Software\Microsoft\Edge\NativeMessagingHosts\com.swift.picker",
        false,
    ),
    (
        r"Software\Mozilla\NativeMessagingHosts\com.swift.picker",
        true,
    ),
];

/// Write the extension folder and register the host. Returns the
/// extension folder to load in the browser.
pub fn install(exe: &Path) -> std::io::Result<PathBuf> {
    let ext = extension_dir().ok_or_else(|| std::io::Error::other("no settings folder"))?;
    std::fs::create_dir_all(&ext)?;
    for (name, text) in EXT_FILES {
        std::fs::write(ext.join(name), text)?;
    }
    let hosts = host_dir().ok_or_else(|| std::io::Error::other("no settings folder"))?;
    std::fs::create_dir_all(&hosts)?;
    let chrome = hosts.join(format!("{HOST_NAME}.json"));
    let firefox = hosts.join(format!("{HOST_NAME}.firefox.json"));
    std::fs::write(&chrome, chrome_manifest(exe))?;
    std::fs::write(&firefox, firefox_manifest(exe))?;
    #[cfg(windows)]
    {
        let hkcu = winreg::RegKey::predef(winreg::enums::HKEY_CURRENT_USER);
        for (key, ff) in REG_KEYS {
            let (k, _) = hkcu.create_subkey(key)?;
            let m = if ff { &firefox } else { &chrome };
            k.set_value("", &m.to_string_lossy().into_owned())?;
        }
    }
    #[cfg(unix)]
    for (dir, ff) in linux_host_dirs() {
        std::fs::create_dir_all(&dir)?;
        let text = if ff {
            firefox_manifest(exe)
        } else {
            chrome_manifest(exe)
        };
        std::fs::write(dir.join(format!("{HOST_NAME}.json")), text)?;
    }
    Ok(ext)
}

/// Undo `install` (the browser extension itself is removed in the browser).
pub fn uninstall() {
    #[cfg(windows)]
    {
        let hkcu = winreg::RegKey::predef(winreg::enums::HKEY_CURRENT_USER);
        for (key, _) in REG_KEYS {
            let _ = hkcu.delete_subkey_all(key);
        }
    }
    #[cfg(unix)]
    for (dir, _) in linux_host_dirs() {
        let _ = std::fs::remove_file(dir.join(format!("{HOST_NAME}.json")));
        let _ = std::fs::remove_dir(&dir); // only if now empty
    }
    if let Some(d) = host_dir() {
        let _ = std::fs::remove_dir_all(d);
    }
    if let Some(d) = extension_dir() {
        let _ = std::fs::remove_dir_all(d);
    }
}

pub fn is_installed() -> bool {
    host_dir().is_some_and(|d| d.join(format!("{HOST_NAME}.json")).is_file())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_follow_the_type() {
        let f = name_for_type;
        assert_eq!(f("report.docx", ".docx", ".pdf"), "report.pdf");
        assert_eq!(f("report", "", ".jpg,.jpeg"), "report.jpg");
        assert_eq!(f("a.JPEG", ".png", ".jpg,.jpeg"), "a.JPEG");
        assert_eq!(f("notes.v2", ".txt", ".txt"), "notes.v2.txt");
        assert_eq!(f("x.tar.gz", ".gz,.tar.gz", ".zip"), "x.zip");
        assert_eq!(f("any.thing", ".txt", ""), "any.thing");
        assert!(!ends_like(".png", ".png"), "a name that is only an ending");
    }

    #[test]
    fn dialog_answers() {
        let r = parse_result("|type 2\nC:\\a b\\x.txt\r\n\n");
        assert_eq!((r.type_at, r.system, r.paths.len()), (Some(2), false, 1));
        assert!(parse_result("|windows\n").system);
        assert_eq!(parse_result(""), Picked::default());
        let args: Vec<String> = [
            "--kind",
            "save",
            "--types",
            "Text (*.txt)|.txt\nAll|",
            "--type",
            "9",
        ]
        .map(String::from)
        .to_vec();
        let q = PickRequest::for_dialog(&args);
        assert_eq!((q.kind, q.types.len(), q.type_at), (Kind::Save, 2, 1));
        assert_eq!(q.types[0].accept, ".txt");
    }

    #[test]
    fn base64_matches_rfc4648() {
        for (i, o) in [
            ("", ""),
            ("f", "Zg=="),
            ("fo", "Zm8="),
            ("foo", "Zm9v"),
            ("foob", "Zm9vYg=="),
            ("fooba", "Zm9vYmE="),
            ("foobar", "Zm9vYmFy"),
        ] {
            assert_eq!(base64(i.as_bytes()), o);
        }
    }

    #[test]
    fn parses_downloads() {
        assert!(parse_fetch("{").is_none());
        let f = parse_fetch(r#"{"type":"download","url":"https://a.b/x?a=1&b=%20","size":12}"#);
        let f = f.unwrap();
        assert_eq!(
            (f.url.as_str(), f.size),
            ("https://a.b/x?a=1&b=%20", Some(12))
        );
        assert!(parse_fetch(r#"{"type":"download","url":"file:///etc/passwd"}"#).is_none());
        assert!(parse_fetch(r#"{"type":"pick","url":"https://a.b/"}"#).is_none());
        // Magnet links, but never a path to a file.
        let m = "magnet:?xt=urn:btih:0123456789abcdef0123456789abcdef01234567";
        let f = parse_fetch(&format!(r#"{{"type":"download","url":"{m}"}}"#));
        assert_eq!(f.unwrap().url, m);
        assert!(parse_fetch(r#"{"type":"download","url":"/tmp/x.torrent"}"#).is_none());
    }

    #[test]
    fn parses_request() {
        let m = r#"{"type":"pick","multiple":true,"accept":"image/*,.pdf","site":"example.com"}"#;
        assert_eq!(json_str(m, "type").as_deref(), Some("pick"));
        assert!(json_bool(m, "multiple"));
        assert!(!json_bool(r#"{"multiple": false}"#, "multiple"));
        assert_eq!(json_str(m, "accept").as_deref(), Some("image/*,.pdf"));
        assert_eq!(json_str(m, "site").as_deref(), Some("example.com"));
    }

    #[test]
    fn accept_filter() {
        assert!(accepts("", "a.exe"));
        assert!(accepts("image/*", "a.PNG"));
        assert!(!accepts("image/*", "a.pdf"));
        assert!(accepts("image/*,.pdf", "a.pdf"));
        assert!(accepts("application/pdf", "x.pdf"));
        assert!(!accepts(".docx", "x.pdf"));
        assert!(accepts("image/*", "weird.unknownext"));
    }

    #[test]
    fn host_launch_args() {
        assert!(is_host_launch(&["chrome-extension://abc/".into()]));
        assert!(is_host_launch(&["/x/m.json".into(), FIREFOX_ID.into()]));
        assert!(!is_host_launch(&["/home/u".into()]));
    }

    #[test]
    fn streams_files_in_chunks() {
        let d = std::env::temp_dir().join(format!("swift-pick-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let p = d.join("big.bin");
        let data: Vec<u8> = (0..(CHUNK + 10)).map(|i| (i % 251) as u8).collect();
        std::fs::write(&p, &data).unwrap();
        let mut out = Vec::new();
        send_files(&mut out, std::slice::from_ref(&p)).unwrap();
        let mut r = std::io::Cursor::new(out);
        let mut msgs = Vec::new();
        while let Some(m) = read_msg(&mut r) {
            assert!(m.len() < 1024 * 1024, "message over 1 MB");
            msgs.push(m);
        }
        assert_eq!(msgs.len(), 5, "file, 2 chunks, end, done");
        assert!(msgs[0].contains("\"name\":\"big.bin\""));
        assert!(msgs[0].contains(&format!("\"size\":{}", data.len())));
        let joined: String = msgs[1..3]
            .iter()
            .map(|m| json_str(m, "data").unwrap())
            .collect::<Vec<_>>()
            .join("|");
        assert_eq!(
            joined,
            format!("{}|{}", base64(&data[..CHUNK]), base64(&data[CHUNK..]))
        );
        assert_eq!(msgs[4], "{\"type\":\"done\"}");
        std::fs::remove_dir_all(&d).unwrap();
    }
}
