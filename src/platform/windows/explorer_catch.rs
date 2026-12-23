//! "Open folders from other apps in Swift" (opt-in).
//!
//! Many apps skip Windows' default-folder handler: "Show in folder" in
//! browsers, "Reveal in File Explorer" in editors and others call File
//! Explorer directly (`explorer.exe /select,…` or SHOpenFolderAndSelectItems),
//! so no registry setting can send them to Swift. This small background
//! process (`swift --explorer-agent`, started at sign-in while the setting
//! is on) watches Explorer's own list of open windows (the documented
//! ShellWindows object). When a NEW File Explorer window opens on a normal
//! folder, it reads that folder and the selected item, closes the window and
//! shows the same folder in Swift with the same item selected.
//!
//! Nothing is injected into Explorer or hooked. Windows that were already
//! open, and windows that aren't plain folders (Home, This PC, phones,
//! Control Panel, Recycle Bin, network), are left alone, so Explorer stays
//! usable from its own taskbar button.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{ERROR_ALREADY_EXISTS, GetLastError};
use windows::Win32::System::Com::{CLSCTX_ALL, CoCreateInstance, IDispatch};
use windows::Win32::System::Variant::VARIANT;
use windows::Win32::UI::Shell::{
    Folder2, FolderItem, IShellFolderViewDual, IShellWindows, IWebBrowser2, ShellWindows,
};
use windows::core::Interface;

/// One agent per sign-in session.
const AGENT_MUTEX: &str = r"Local\SwiftExplorerAgent";
/// How long to wait for a new window to show its folder.
const READY_WAIT: Duration = Duration::from_secs(4);
/// How long to wait for "Show in folder" to select the item.
const SELECT_WAIT: Duration = Duration::from_millis(900);

/// What a new Explorer window shows, once it is known.
enum Seen {
    /// Not navigated yet.
    Loading,
    /// Not a plain folder: leave it alone.
    NotAFolder,
    /// A folder and its selected items.
    Folder(PathBuf, Vec<PathBuf>),
}

/// `swift --explorer-agent`. Returns when the setting is turned off.
pub fn run_agent() {
    let Some(one) = super::hotkey::named_mutex_pub(AGENT_MUTEX) else {
        return;
    };
    // SAFETY: reads this thread's last error, set by CreateMutexW.
    if unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
        return;
    }
    let watch = super::helpers::Watch::new("--explorer-agent", one);
    super::shell::com_init();
    // SAFETY: COM is initialised on this thread.
    let Ok(sw) = (unsafe { CoCreateInstance::<_, IShellWindows>(&ShellWindows, None, CLSCTX_ALL) })
    else {
        return;
    };
    // Windows already open when the agent starts are the user's: keep them.
    let mut known: HashSet<isize> = windows_now(&sw).into_iter().map(|(h, _)| h).collect();
    let mut pending: HashMap<isize, Instant> = HashMap::new();
    let mut last_check = Instant::now();
    loop {
        std::thread::sleep(Duration::from_millis(250));
        if last_check.elapsed() > Duration::from_secs(5) {
            last_check = Instant::now();
            if !super::default_fm::explorer_catch_wanted() || watch.replaced() {
                return;
            }
        }
        let now = windows_now(&sw);
        let alive: HashSet<isize> = now.iter().map(|(h, _)| *h).collect();
        known.retain(|h| alive.contains(h));
        pending.retain(|h, _| alive.contains(h));
        for (hwnd, wb) in now {
            if known.contains(&hwnd) {
                continue;
            }
            let first = *pending.entry(hwnd).or_insert_with(Instant::now);
            let age = first.elapsed();
            match seen(&wb) {
                Seen::Loading if age < READY_WAIT => continue,
                Seen::Loading | Seen::NotAFolder => {
                    known.insert(hwnd);
                }
                Seen::Folder(_, sel) if sel.is_empty() && age < SELECT_WAIT => continue,
                Seen::Folder(folder, sel) => {
                    known.insert(hwnd);
                    pending.remove(&hwnd);
                    let target = sel.into_iter().next().unwrap_or(folder);
                    // SAFETY: plain COM call on a live window object.
                    let _ = unsafe { wb.Quit() };
                    open_in_swift(&target);
                }
            }
        }
    }
}

/// Every Explorer window right now: (window handle, its browser object).
fn windows_now(sw: &IShellWindows) -> Vec<(isize, IWebBrowser2)> {
    let mut out = Vec::new();
    // SAFETY: plain COM calls; every object is reference counted.
    unsafe {
        let n = sw.Count().unwrap_or(0);
        for i in 0..n {
            let Ok(d): Result<IDispatch, _> = sw.Item(&VARIANT::from(i)) else {
                continue;
            };
            let Ok(wb) = d.cast::<IWebBrowser2>() else {
                continue;
            };
            let Ok(h) = wb.HWND() else { continue };
            out.push((h.0, wb));
        }
    }
    out
}

fn item_path(i: &FolderItem) -> Option<PathBuf> {
    // SAFETY: plain COM calls on a live item.
    unsafe {
        if !i.IsFileSystem().ok()?.as_bool() {
            return None;
        }
        let p = String::from_utf16_lossy(&i.Path().ok()?);
        (!p.is_empty()).then(|| PathBuf::from(p))
    }
}

fn seen(wb: &IWebBrowser2) -> Seen {
    // SAFETY: plain COM calls; a window still loading just fails.
    unsafe {
        let Ok(doc) = wb.Document() else {
            return Seen::Loading;
        };
        let Ok(view) = doc.cast::<IShellFolderViewDual>() else {
            return Seen::Loading;
        };
        let Ok(folder) = view.Folder().and_then(|f| f.cast::<Folder2>()) else {
            return Seen::Loading;
        };
        let Ok(me) = folder.Self_() else {
            return Seen::Loading;
        };
        let Some(path) = item_path(&me) else {
            return Seen::NotAFolder;
        };
        // Only real folders on disk (or network shares): not zip files
        // Explorer shows as folders, nor library or search views.
        if !path.is_dir() {
            return Seen::NotAFolder;
        }
        let mut sel = Vec::new();
        if let Ok(items) = view.SelectedItems() {
            let n = items.Count().unwrap_or(0).min(32);
            for i in 0..n {
                if let Ok(it) = items.Item(&VARIANT::from(i))
                    && let Some(p) = item_path(&it)
                {
                    sel.push(p);
                }
            }
        }
        Seen::Folder(path, sel)
    }
}

/// Show `target` in Swift: a folder, or a file selected in its folder.
fn open_in_swift(target: &std::path::Path) {
    use windows::Win32::UI::WindowsAndMessaging::{ASFW_ANY, AllowSetForegroundWindow};
    // SAFETY: no pointers involved.
    unsafe {
        let _ = AllowSetForegroundWindow(ASFW_ANY);
    }
    let line = format!("newtab {}", target.display());
    for _ in 0..3 {
        match crate::ipc::request(&line) {
            Ok(_) => return,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => break,
            Err(_) => std::thread::sleep(Duration::from_millis(150)),
        }
    }
    if let Ok(exe) = std::env::current_exe() {
        let _ = std::process::Command::new(super::hotkey::current_program(&exe))
            .arg(target)
            .spawn();
    }
}
