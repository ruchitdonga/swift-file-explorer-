//! Quick search (Alt+Space): what it finds and how it opens it. The window
//! is in `app/quick_ui.rs`, the hotkey in `platform/windows/quick.rs`.
//!
//! It is a process of its own that lives only while the window is open, so
//! nothing but a tiny helper stays in memory. File names are read when the
//! window opens, nearest folders first; no file is ever opened for this, so
//! cloud files stay online.

use crate::jobs::Cancel;
use crate::model::Kind;
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, RwLock};

/// `swift --quick-search`: show the window.
pub const ARG: &str = "--quick-search";
/// File and folder names kept at most.
const MAX_FILES: usize = 400_000;
/// Rows shown at most.
pub const SHOWN: usize = 40;
const MAX_RECENT: usize = 30;

#[derive(Clone, Debug, PartialEq)]
pub enum Target {
    /// An app: `shell:AppsFolder\…` (Windows) or a .desktop file (Linux).
    App(String),
    /// A page of the system's settings: `ms-settings:…` or a command.
    Setting(String),
    File(PathBuf, Kind),
}

impl Target {
    /// Stable name for the list of recent picks.
    pub fn id(&self) -> String {
        match self {
            Target::App(s) => format!("app:{s}"),
            Target::Setting(s) => format!("set:{s}"),
            Target::File(p, _) => format!("file:{}", p.display()),
        }
    }
}

#[derive(Clone, Debug)]
pub struct Found {
    pub name: String,
    /// The folder a file is in.
    pub detail: String,
    pub target: Target,
    /// Picture file of an app (Linux).
    pub icon: Option<PathBuf>,
}

/// How well `name` answers `query` (both lowercase): 0 = not at all.
/// Every word must be there; the start of the name and of words count more.
pub fn rank(query: &str, name: &str) -> i32 {
    if query.is_empty() {
        return 0;
    }
    let stem = name.rsplit_once('.').map_or(name, |(s, _)| s);
    if name == query || stem == query {
        return 100;
    }
    if name.starts_with(query) {
        return 85;
    }
    let mut worst = i32::MAX;
    for w in query.split_whitespace() {
        let mut best = 0;
        for (i, _) in name.match_indices(w) {
            let start = name[..i]
                .chars()
                .next_back()
                .is_none_or(|c| !c.is_alphanumeric());
            best = best.max(if start { 60 } else { 30 });
            if start {
                break;
            }
        }
        if best == 0 {
            return 0;
        }
        worst = worst.min(best);
    }
    if worst == i32::MAX { 0 } else { worst }
}

/// First letters of the words: "vsc" finds Visual Studio Code.
fn initials(query: &str, name: &str) -> bool {
    query.chars().count() > 1 && {
        let first: String = name
            .split(|c: char| !c.is_alphanumeric())
            .filter_map(|w| w.chars().next())
            .collect();
        first.starts_with(query)
    }
}

/// Names of files and folders, filled in by `scan` while it runs.
#[derive(Default)]
pub struct Names {
    dirs: Vec<PathBuf>,
    /// (folder, is a folder itself, name)
    items: Vec<(u32, bool, Box<str>)>,
    pub done: bool,
}

impl Names {
    pub fn len(&self) -> usize {
        self.items.len()
    }
}

#[derive(Default)]
struct Queue {
    waiting: VecDeque<PathBuf>,
    working: usize,
}

/// Folders full of files nobody looks for by name. `top`: the folder is
/// at the top of a drive.
fn noise(name: &str, top: bool) -> bool {
    matches!(
        name,
        "node_modules" | "__pycache__" | "$RECYCLE.BIN" | "System Volume Information"
    ) || top
        && cfg!(windows)
        && matches!(
            name,
            "Windows" | "Program Files" | "Program Files (x86)" | "ProgramData" | "Windows.old"
        )
}

/// Read the names under `roots`, nearest folders first, until done or
/// `cancel`led. Links aren't followed and hidden items are left out.
pub fn scan(roots: Vec<PathBuf>, names: &Arc<RwLock<Names>>, cancel: &Cancel) {
    let own: Arc<Vec<PathBuf>> = Arc::new(roots.clone());
    let q = Arc::new((
        Mutex::new(Queue {
            waiting: roots.into(),
            working: 0,
        }),
        Condvar::new(),
    ));
    std::thread::scope(|s| {
        for _ in 0..4 {
            s.spawn(|| scan_worker(&q.0, &q.1, &own, names, cancel));
        }
    });
    if let Ok(mut n) = names.write() {
        n.done = true;
    }
}

fn scan_worker(
    q: &Mutex<Queue>,
    more: &Condvar,
    own: &[PathBuf],
    names: &RwLock<Names>,
    cancel: &Cancel,
) {
    loop {
        let dir = {
            let Ok(mut g) = q.lock() else { return };
            loop {
                if cancel.is_cancelled() {
                    more.notify_all();
                    return;
                }
                if let Some(d) = g.waiting.pop_front() {
                    g.working += 1;
                    break d;
                }
                if g.working == 0 {
                    more.notify_all();
                    return;
                }
                let Ok(next) = more.wait(g) else { return };
                g = next;
            }
        };
        let mut found: Vec<(bool, Box<str>)> = Vec::new();
        let mut deeper = Vec::new();
        for e in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            if name.starts_with('.') || hidden(&e) || noise(&name, dir.parent().is_none()) {
                continue;
            }
            let is_dir = e.file_type().is_ok_and(|t| t.is_dir());
            if is_dir {
                let path = dir.join(e.file_name());
                // Another root: it has its own turn.
                if !own.contains(&path) {
                    deeper.push(path);
                }
            }
            found.push((is_dir, name.into_boxed_str()));
        }
        let mut full = false;
        if !found.is_empty()
            && let Ok(mut n) = names.write()
        {
            let i = n.dirs.len() as u32;
            n.dirs.push(dir);
            n.items.extend(found.into_iter().map(|(d, s)| (i, d, s)));
            full = n.items.len() >= MAX_FILES;
        }
        let Ok(mut g) = q.lock() else { return };
        g.working -= 1;
        if full {
            g.waiting.clear();
        } else {
            g.waiting.extend(deeper);
        }
        more.notify_all();
    }
}

#[cfg(windows)]
fn hidden(e: &std::fs::DirEntry) -> bool {
    use std::os::windows::fs::MetadataExt;
    // From the listing itself: the file isn't touched.
    e.metadata()
        .is_ok_and(|m| m.file_attributes() & (0x2 | 0x4) != 0)
}

#[cfg(not(windows))]
fn hidden(_: &std::fs::DirEntry) -> bool {
    false
}

/// Where files are looked for: the user's own folders, then other drives.
pub fn roots() -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = Vec::new();
    v.extend(crate::platform::home_dir());
    // Documents and others can be moved out of the home folder.
    for (_, p) in crate::platform::user_folders().list() {
        if !v.iter().any(|r| p.starts_with(r)) && p.is_dir() {
            v.push(p);
        }
    }
    if cfg!(windows) {
        for d in crate::platform::list_drives() {
            if d.kind == crate::platform::DriveKind::Fixed && !v.contains(&d.root) {
                v.push(d.root);
            }
        }
    }
    v
}

/// The best answers to `text`, best first.
pub fn find(text: &str, fixed: &[Found], names: &Names, recent: &[String]) -> Vec<Found> {
    let q = text.trim().to_lowercase();
    if q.is_empty() {
        return recent
            .iter()
            .filter_map(|id| {
                if let Some(f) = fixed.iter().find(|f| f.target.id() == *id) {
                    return Some(f.clone());
                }
                let p = PathBuf::from(id.strip_prefix("file:")?);
                let is_dir = std::fs::symlink_metadata(&p).ok()?.is_dir();
                file(&p, is_dir)
            })
            .take(8)
            .collect();
    }
    // (score, shorter first) of what is in the two lists.
    let mut best: Vec<(i32, bool, usize)> = Vec::new();
    for (i, f) in fixed.iter().enumerate() {
        let name = f.name.to_lowercase();
        let mut r = rank(&q, &name);
        if r < 50 && initials(&q, &name) {
            r = 50;
        }
        if r > 0 {
            r += match f.target {
                Target::App(_) => 20,
                _ => 10,
            };
            best.push((r * 1000 - name.len().min(200) as i32, true, i));
        }
    }
    let ascii = q.is_ascii();
    for (i, (dir, is_dir, name)) in names.items.iter().enumerate() {
        // Most names don't match: rule them out without a copy.
        if ascii && name.is_ascii() && !contains_ascii(name, q.split(' ').next().unwrap_or(&q)) {
            continue;
        }
        let r = rank(&q, &name.to_lowercase());
        if r > 0 {
            let depth = names
                .dirs
                .get(*dir as usize)
                .map_or(0, |d| d.components().count());
            let s = (r + if *is_dir { 3 } else { 0 }) * 1000
                - name.len().min(200) as i32
                - depth.min(40) as i32 * 100;
            best.push((s, false, i));
        }
    }
    let top = |v: &mut Vec<(i32, bool, usize)>| {
        // Before the recent ones move up, keep more than are shown.
        let n = SHOWN * 10;
        if v.len() > n {
            v.select_nth_unstable_by(n, |a, b| b.cmp(a));
            v.truncate(n);
        }
    };
    top(&mut best);
    let mut out: Vec<(i32, Found)> = best
        .into_iter()
        .filter_map(|(s, is_fixed, i)| {
            let f = if is_fixed {
                fixed.get(i)?.clone()
            } else {
                let (dir, is_dir, name) = names.items.get(i)?;
                file(&names.dirs.get(*dir as usize)?.join(&**name), *is_dir)?
            };
            let id = f.target.id();
            let used = recent.contains(&id);
            Some((s + if used { 25_000 } else { 0 }, f))
        })
        .collect();
    out.sort_by(|a, b| {
        (b.0.cmp(&a.0)).then_with(|| crate::util::natural_cmp(&a.1.name, &b.1.name))
    });
    out.truncate(SHOWN);
    out.into_iter().map(|(_, f)| f).collect()
}

fn contains_ascii(hay: &str, needle: &str) -> bool {
    let (h, n) = (hay.as_bytes(), needle.as_bytes());
    n.is_empty() || h.len() >= n.len() && h.windows(n.len()).any(|w| w.eq_ignore_ascii_case(n))
}

fn file(p: &Path, is_dir: bool) -> Option<Found> {
    let name = p.file_name()?.to_string_lossy().into_owned();
    let kind = if is_dir {
        Kind::Folder
    } else {
        crate::model::kind_of_ext(crate::model::ext_of(&name))
    };
    Some(Found {
        detail: p
            .parent()
            .map(|d| d.display().to_string())
            .unwrap_or_default(),
        name,
        target: Target::File(p.to_path_buf(), kind),
        icon: None,
    })
}

// ---------------------------------------------------------------------------
// What was picked before.

fn recent_path() -> Option<PathBuf> {
    crate::settings::config_dir().map(|d| d.join("quick-recent.txt"))
}

pub fn load_recent() -> Vec<String> {
    recent_path()
        .and_then(|p| std::fs::read_to_string(p).ok())
        .map(|s| s.lines().take(MAX_RECENT).map(str::to_string).collect())
        .unwrap_or_default()
}

pub fn remember(id: &str) {
    if id.contains(['\n', '\r']) {
        return;
    }
    let mut v = load_recent();
    v.retain(|r| r != id);
    v.insert(0, id.to_string());
    v.truncate(MAX_RECENT);
    if let Some(p) = recent_path() {
        if let Some(d) = p.parent() {
            let _ = std::fs::create_dir_all(d);
        }
        let _ = std::fs::write(p, v.join("\n"));
    }
}

// ---------------------------------------------------------------------------
// Opening.

/// Open a result. `reveal` shows a file in its folder instead.
pub fn open(t: &Target, reveal: bool) -> Result<(), String> {
    match t {
        Target::File(p, kind) if reveal || *kind == Kind::Folder => in_swift(p),
        Target::File(p, _) => opener::open(p).map_err(|e| e.to_string()),
        #[cfg(not(target_os = "linux"))]
        Target::App(s) | Target::Setting(s) => opener::open(s).map_err(|e| e.to_string()),
        #[cfg(target_os = "linux")]
        Target::App(s) | Target::Setting(s) => desktop::launch(Path::new(s)),
    }
}

/// A new tab in the running Swift, or a new Swift.
fn in_swift(p: &Path) -> Result<(), String> {
    match crate::ipc::request(&format!("newtab {}", p.display())) {
        Ok(a) if !a.contains("error") => return Ok(()),
        _ => {}
    }
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    crate::platform::spawn_detached(std::process::Command::new(exe).arg(p))
        .map(|_| ())
        .map_err(|e| e.to_string())
}

/// Installed apps and the system's settings pages. Worker only: this asks
/// the system and can take a moment.
pub fn apps_and_settings() -> Vec<Found> {
    #[cfg(windows)]
    {
        let mut v = crate::platform::windows::quick::apps();
        v.extend(SETTINGS.iter().map(|(name, uri)| Found {
            name: (*name).into(),
            detail: "Settings".into(),
            target: Target::Setting((*uri).into()),
            icon: None,
        }));
        v
    }
    #[cfg(target_os = "linux")]
    {
        desktop::all()
    }
    #[cfg(not(any(windows, target_os = "linux")))]
    {
        Vec::new()
    }
}

#[cfg(any(windows, test))]
const SETTINGS: &[(&str, &str)] = &[
    ("Settings", "ms-settings:"),
    ("Display settings", "ms-settings:display"),
    ("Night light", "ms-settings:nightlight"),
    ("Screen resolution", "ms-settings:display"),
    ("Sound settings", "ms-settings:sound"),
    ("Volume mixer", "ms-settings:apps-volume"),
    ("Notifications", "ms-settings:notifications"),
    ("Focus / Do not disturb", "ms-settings:quiethours"),
    ("Power & sleep", "ms-settings:powersleep"),
    ("Battery settings", "ms-settings:batterysaver"),
    ("Storage settings", "ms-settings:storagesense"),
    ("Multitasking", "ms-settings:multitasking"),
    ("Clipboard settings", "ms-settings:clipboard"),
    ("Remote Desktop settings", "ms-settings:remotedesktop"),
    ("About this PC", "ms-settings:about"),
    ("Bluetooth & devices", "ms-settings:bluetooth"),
    ("Printers & scanners", "ms-settings:printers"),
    ("Mouse settings", "ms-settings:mousetouchpad"),
    ("Touchpad settings", "ms-settings:devices-touchpad"),
    ("Typing settings", "ms-settings:typing"),
    ("USB settings", "ms-settings:usb"),
    ("Network & internet", "ms-settings:network"),
    ("Wi-Fi settings", "ms-settings:network-wifi"),
    ("Ethernet settings", "ms-settings:network-ethernet"),
    ("VPN settings", "ms-settings:network-vpn"),
    ("Mobile hotspot", "ms-settings:network-mobilehotspot"),
    ("Airplane mode", "ms-settings:network-airplanemode"),
    ("Proxy settings", "ms-settings:network-proxy"),
    ("Personalization", "ms-settings:personalization"),
    (
        "Desktop background",
        "ms-settings:personalization-background",
    ),
    ("Colors / dark mode", "ms-settings:colors"),
    ("Themes", "ms-settings:themes"),
    ("Lock screen", "ms-settings:lockscreen"),
    ("Taskbar settings", "ms-settings:taskbar"),
    ("Start menu settings", "ms-settings:personalization-start"),
    ("Fonts", "ms-settings:fonts"),
    ("Installed apps / uninstall", "ms-settings:appsfeatures"),
    ("Default apps", "ms-settings:defaultapps"),
    ("Startup apps", "ms-settings:startupapps"),
    ("Optional features", "ms-settings:optionalfeatures"),
    ("Your account info", "ms-settings:yourinfo"),
    ("Email & accounts", "ms-settings:emailandaccounts"),
    (
        "Sign-in options / password / PIN",
        "ms-settings:signinoptions",
    ),
    ("Other users", "ms-settings:otherusers"),
    ("Date & time", "ms-settings:dateandtime"),
    ("Language & region", "ms-settings:regionlanguage"),
    ("Game Mode", "ms-settings:gaming-gamemode"),
    (
        "Accessibility: text size",
        "ms-settings:easeofaccess-display",
    ),
    ("Magnifier", "ms-settings:easeofaccess-magnifier"),
    (
        "Mouse pointer size",
        "ms-settings:easeofaccess-mousepointer",
    ),
    ("Privacy settings", "ms-settings:privacy"),
    ("Camera permissions", "ms-settings:privacy-webcam"),
    ("Microphone permissions", "ms-settings:privacy-microphone"),
    ("Location permissions", "ms-settings:privacy-location"),
    ("Windows Security", "ms-settings:windowsdefender"),
    ("Windows Update", "ms-settings:windowsupdate"),
    ("Update history", "ms-settings:windowsupdate-history"),
    ("Troubleshoot", "ms-settings:troubleshoot"),
    ("Recovery / reset this PC", "ms-settings:recovery"),
    ("Activation", "ms-settings:activation"),
    ("Device Manager", "devmgmt.msc"),
    ("Disk Management", "diskmgmt.msc"),
];

/// Linux: apps from .desktop files.
#[cfg(any(target_os = "linux", test))]
pub mod desktop {
    #[cfg(target_os = "linux")]
    use super::{Found, Target};
    #[cfg(target_os = "linux")]
    use std::path::{Path, PathBuf};

    #[derive(Debug, Default, PartialEq)]
    pub struct Entry {
        pub name: String,
        pub exec: String,
        pub icon: String,
        pub terminal: bool,
        pub hidden: bool,
        pub settings: bool,
    }

    pub fn parse(text: &str) -> Option<Entry> {
        let mut e = Entry::default();
        let mut inside = false;
        let mut app = false;
        for line in text.lines() {
            let line = line.trim();
            if line.starts_with('[') {
                inside = line == "[Desktop Entry]";
                continue;
            }
            let Some((k, v)) = line.split_once('=').filter(|_| inside) else {
                continue;
            };
            let v = v.trim();
            match k.trim() {
                "Type" => app = v == "Application",
                "Name" => e.name = v.into(),
                "Exec" => e.exec = v.into(),
                "Icon" => e.icon = v.into(),
                "Terminal" => e.terminal = v == "true",
                "NoDisplay" | "Hidden" => e.hidden |= v == "true",
                "Categories" => e.settings = v.split(';').any(|c| c == "Settings"),
                _ => {}
            }
        }
        (app && !e.name.is_empty() && !e.exec.is_empty()).then_some(e)
    }

    /// The Exec line as program and arguments, without the %f placeholders.
    pub fn command(exec: &str) -> Vec<String> {
        let mut out = Vec::new();
        let mut cur = String::new();
        let (mut quoted, mut any) = (false, false);
        let mut it = exec.chars().peekable();
        while let Some(c) = it.next() {
            match c {
                '"' => {
                    quoted = !quoted;
                    any = true;
                }
                '\\' if quoted => cur.extend(it.next()),
                '%' => {
                    if it.next() == Some('%') {
                        cur.push('%');
                    }
                }
                c if c.is_whitespace() && !quoted => {
                    if any || !cur.is_empty() {
                        out.push(std::mem::take(&mut cur));
                    }
                    any = false;
                }
                c => cur.push(c),
            }
        }
        if any || !cur.is_empty() {
            out.push(cur);
        }
        out
    }

    #[cfg(target_os = "linux")]
    fn data_dirs() -> Vec<PathBuf> {
        let mut v: Vec<PathBuf> = Vec::new();
        v.extend(directories::BaseDirs::new().map(|b| b.data_dir().to_path_buf()));
        let sys = std::env::var("XDG_DATA_DIRS").unwrap_or_default();
        let sys = if sys.is_empty() {
            "/usr/local/share:/usr/share"
        } else {
            &sys
        };
        v.extend(sys.split(':').filter(|s| !s.is_empty()).map(PathBuf::from));
        v
    }

    #[cfg(target_os = "linux")]
    pub fn all() -> Vec<Found> {
        let dirs = data_dirs();
        let mut seen = std::collections::HashSet::new();
        let mut out = Vec::new();
        for d in &dirs {
            for f in std::fs::read_dir(d.join("applications"))
                .into_iter()
                .flatten()
                .flatten()
            {
                let path = f.path();
                if path.extension().is_none_or(|e| e != "desktop") || !seen.insert(f.file_name()) {
                    continue; // the user's own copy comes first
                }
                let Some(e) = std::fs::read_to_string(&path).ok().and_then(|t| parse(&t)) else {
                    continue;
                };
                // GNOME hides its settings pages from the list of apps.
                let page = e.settings && e.exec.starts_with("gnome-control-center ");
                if e.terminal || e.hidden && !page {
                    continue;
                }
                let id = path.display().to_string();
                out.push(Found {
                    icon: icon(&e.icon, &dirs),
                    name: e.name,
                    detail: if e.settings { "Settings" } else { "App" }.into(),
                    target: if e.settings {
                        Target::Setting(id)
                    } else {
                        Target::App(id)
                    },
                });
            }
        }
        out
    }

    #[cfg(target_os = "linux")]
    fn icon(name: &str, dirs: &[PathBuf]) -> Option<PathBuf> {
        if name.is_empty() {
            return None;
        }
        if name.starts_with('/') {
            let p = PathBuf::from(name);
            return (p.extension().is_some_and(|e| e == "png") && p.is_file()).then_some(p);
        }
        for d in dirs {
            for s in ["64x64", "48x48", "128x128", "256x256", "32x32"] {
                let p = d.join(format!("icons/hicolor/{s}/apps/{name}.png"));
                if p.is_file() {
                    return Some(p);
                }
            }
            let p = d.join(format!("pixmaps/{name}.png"));
            if p.is_file() {
                return Some(p);
            }
        }
        None
    }

    #[cfg(target_os = "linux")]
    pub fn launch(file: &Path) -> Result<(), String> {
        let text = std::fs::read_to_string(file).map_err(|e| e.to_string())?;
        let e = parse(&text).ok_or("this app's entry can't be read")?;
        let cmd = command(&e.exec);
        let (prog, args) = cmd.split_first().ok_or("this app has no command")?;
        let mut c = std::process::Command::new(prog);
        c.args(args);
        if let Some(h) = crate::platform::home_dir() {
            c.current_dir(h);
        }
        crate::platform::spawn_detached(&mut c)
            .map(|_| ())
            .map_err(|e| format!("{prog}: {e}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app(name: &str) -> Found {
        Found {
            name: name.into(),
            detail: "App".into(),
            target: Target::App(name.into()),
            icon: None,
        }
    }

    #[test]
    fn ranking() {
        assert_eq!(rank("report", "report.pdf"), 100);
        assert!(rank("rep", "report.pdf") > rank("rep", "my report.pdf"));
        assert!(rank("rep", "my report.pdf") > rank("port", "my report.pdf"));
        assert!(rank("report 2024", "2024 final report.pdf") > 0);
        assert_eq!(rank("report 2025", "2024 final report.pdf"), 0);
        assert_eq!(rank("   ", "x"), 0);
        assert!(rank("çay", "çay listesi.txt") > 0);
        for (_, uri) in SETTINGS {
            assert!(uri.starts_with("ms-settings:") || uri.ends_with(".msc"));
        }
    }

    #[test]
    fn finds_everything() {
        let t = std::env::temp_dir().join(format!("swift-quick-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&t);
        std::fs::create_dir_all(t.join("work/deep/er")).unwrap();
        std::fs::create_dir_all(t.join("node_modules/code")).unwrap();
        std::fs::create_dir_all(t.join(".cache/code")).unwrap();
        std::fs::write(t.join("work/Code notes.txt"), "x").unwrap();
        std::fs::write(t.join("work/deep/er/code.txt"), "x").unwrap();
        let names = Arc::new(RwLock::new(Names::default()));
        // A root inside another is read once.
        scan(vec![t.clone(), t.join("work")], &names, &Cancel::new());
        let n = names.read().unwrap();
        assert!(n.done);
        assert_eq!(n.len(), 5, "{:?}", n.items);
        let apps = [app("Visual Studio Code"), app("Calculator")];
        let got = |q: &str, recent: &[String]| -> Vec<String> {
            find(q, &apps, &n, recent)
                .into_iter()
                .map(|f| f.name)
                .collect()
        };
        assert_eq!(got("vsc", &[]), ["Visual Studio Code"]);
        let code = got("code", &[]);
        assert_eq!(code.len(), 3);
        assert_eq!(code[0], "code.txt");
        // Picked before: first from now on.
        let id = apps[0].target.id();
        assert_eq!(
            got("code", std::slice::from_ref(&id))[0],
            "Visual Studio Code"
        );
        // Nothing typed: what was picked lately, but not what is gone.
        let gone = format!("file:{}", t.join("gone").display());
        let here = format!("file:{}", t.join("work").display());
        assert_eq!(got("", &[gone, id, here]), ["Visual Studio Code", "work"]);
        drop(n);
        let _ = std::fs::remove_dir_all(&t);
    }

    #[test]
    fn desktop_files() {
        let e = desktop::parse(
            "[Desktop Entry]\nType=Application\nName=Files\nName[de]=Dateien\nExec=\"/opt/a b/x\" --new %U\nIcon=x\n[Desktop Action new]\nName=Other\nExec=y\n",
        )
        .unwrap();
        assert_eq!(e.name, "Files");
        assert_eq!(desktop::command(&e.exec), ["/opt/a b/x", "--new"]);
        assert_eq!(desktop::command("a \"\" 100%%"), ["a", "", "100%"]);
        assert!(desktop::parse("[Desktop Entry]\nType=Link\nName=a\nExec=b").is_none());
    }
}
