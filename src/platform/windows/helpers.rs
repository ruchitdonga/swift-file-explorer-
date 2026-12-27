//! The opt-in background helpers (`swift --win-e-agent`, `--dialog-agent`,
//! `--explorer-agent`): keeping them running and up to date.
//!
//! A helper started before an update would keep running the old program
//! (`swift.exe.old`) until the next sign-in, without the fixes in the new
//! one, and would block the next update by keeping that file in use. So:
//! - each helper restarts itself when its program file is replaced;
//! - Swift, when it starts, ends helpers still running from the old file
//!   and starts any helper that is switched on but not running.
//!
//! Nothing here writes to the registry: it only reads the sign-in entries
//! the user switched on in Settings.

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};
use windows::Win32::Foundation::{CloseHandle, HANDLE, HWND, LPARAM};
use windows::Win32::System::Threading::{
    OpenMutexW, OpenProcess, PROCESS_TERMINATE, SYNCHRONIZATION_SYNCHRONIZE, TerminateProcess,
};
use windows::Win32::UI::WindowsAndMessaging::{
    ASFW_ANY, AllowSetForegroundWindow, EnumWindows, GetForegroundWindow, GetWindowRect,
    GetWindowThreadProcessId, IsIconic, IsWindowVisible, SW_RESTORE, SetForegroundWindow,
    ShowWindowAsync,
};
use windows::core::{BOOL, PCWSTR};
use winreg::RegKey;
use winreg::enums::HKEY_CURRENT_USER;

const RUN: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";

/// (sign-in value name, command-line flag, "one per session" mutex)
const HELPERS: [(&str, &str, &str); 4] = [
    (
        super::quick::RUN_VALUE,
        super::quick::AGENT,
        super::quick::AGENT_MUTEX,
    ),
    ("SwiftWinE", "--win-e-agent", r"Local\SwiftWinEAgent"),
    (
        "SwiftOpenDialogs",
        "--dialog-agent",
        r"Local\SwiftDialogAgent",
    ),
    (
        "SwiftExplorerCatch",
        "--explorer-agent",
        r"Local\SwiftExplorerAgent",
    ),
];

pub(super) fn mutex_exists(name: &str) -> bool {
    let w = super::wide(name);
    // SAFETY: w is NUL-terminated; the handle is closed right away.
    unsafe {
        match OpenMutexW(SYNCHRONIZATION_SYNCHRONIZE, false, PCWSTR(w.as_ptr())) {
            Ok(h) => {
                let _ = CloseHandle(h);
                true
            }
            Err(_) => false,
        }
    }
}

/// Is the helper with this command-line flag running right now?
pub fn is_running(flag: &str) -> bool {
    HELPERS
        .iter()
        .any(|(_, f, mutex)| *f == flag && mutex_exists(mutex))
}

/// `"C:\…\swift.exe" --dialog-agent` → the program's path.
fn exe_of(command: &str) -> Option<PathBuf> {
    let rest = command.trim().strip_prefix('"')?;
    let path = PathBuf::from(&rest[..rest.find('"')?]);
    path.is_file().then_some(path)
}

/// Start every helper that is switched on but not running (for example
/// because "Startup apps" in Windows blocked it, or it was ended).
pub fn start_missing() {
    let Ok(run) = RegKey::predef(HKEY_CURRENT_USER).open_subkey(RUN) else {
        return;
    };
    for (value, flag, mutex) in HELPERS {
        let Ok(cmd) = run.get_value::<String, _>(value) else {
            continue;
        };
        if !cmd.contains(flag) || mutex_exists(mutex) {
            continue;
        }
        if let Some(exe) = exe_of(&cmd).or_else(|| std::env::current_exe().ok()) {
            let mut c = std::process::Command::new(exe);
            c.arg(flag);
            let _ = crate::platform::spawn_detached(&mut c);
        }
    }
}

/// The window in front now.
pub fn front_window() -> isize {
    // SAFETY: plain window query.
    unsafe { GetForegroundWindow() }.0 as isize
}

/// Put another program's window in front. Windows allows it when we are in
/// front ourselves, or the one that was gave it away (`give_back`).
pub fn to_front(h: isize) {
    let h = HWND(h as *mut _);
    // SAFETY: plain window calls, harmless on a window that is gone.
    unsafe {
        if h.is_invalid() || !IsWindowVisible(h).as_bool() || GetForegroundWindow() == h {
            return;
        }
        if IsIconic(h).as_bool() {
            let _ = ShowWindowAsync(h, SW_RESTORE);
        }
        let _ = SetForegroundWindow(h);
    }
}

/// Swift's picker closes: go back to the program that asked. A program with
/// an open dialog is locked, and Windows skips it when it looks for the next
/// window, so both would seem to have been minimized.
pub fn give_back(owner: isize) {
    to_front(owner);
    // The dialog helper does it once more when the dialog is closed.
    // SAFETY: no pointers involved.
    unsafe {
        let _ = AllowSetForegroundWindow(ASFW_ANY);
    }
}

/// Wait (a few seconds at most) for a new process's window, and put it in
/// front.
pub fn front_when_open(pid: u32) {
    // SAFETY: no pointers involved.
    unsafe {
        let _ = AllowSetForegroundWindow(pid);
    }
    // It has to stay there for a moment: while it starts, Windows may
    // still be busy handing over.
    let (t, mut good) = (std::time::Instant::now(), 0);
    while good < 5 && t.elapsed() < std::time::Duration::from_secs(8) {
        std::thread::sleep(std::time::Duration::from_millis(40));
        let Some(h) = window_of(pid) else { continue };
        if front_window() == h {
            good += 1;
        } else {
            good = 0;
            to_front(h);
        }
    }
}

/// Does the process show any window? (Swift itself does, a helper doesn't.)
fn has_window(pid: u32) -> bool {
    window_of(pid).is_some()
}

pub(super) fn window_of(pid: u32) -> Option<isize> {
    struct Find {
        pid: u32,
        found: Option<isize>,
    }
    unsafe extern "system" fn visit(h: HWND, lp: LPARAM) -> BOOL {
        // SAFETY: lp points to the Find below, alive for the enumeration.
        let f = unsafe { &mut *(lp.0 as *mut Find) };
        let mut pid = 0;
        // SAFETY: plain window queries on a window Windows handed us.
        unsafe {
            GetWindowThreadProcessId(h, Some(&mut pid));
            // The window library keeps a "visible" one without any size.
            let mut r = windows::Win32::Foundation::RECT::default();
            let sized = GetWindowRect(h, &mut r).is_ok() && r.right > r.left && r.bottom > r.top;
            if pid == f.pid && sized && IsWindowVisible(h).as_bool() {
                f.found = Some(h.0 as isize);
                return BOOL(0);
            }
        }
        BOOL(1)
    }
    let mut f = Find { pid, found: None };
    // SAFETY: the callback only touches `f`, which outlives the call.
    unsafe {
        let _ = EnumWindows(Some(visit), LPARAM(&mut f as *mut Find as isize));
    }
    f.found
}

/// End helpers still running from `old` (`swift.exe.old`, the program an
/// update replaced). A Swift with a window is never touched: it may be
/// copying files.
pub fn stop_stale(old: &Path) {
    if !old.is_file() {
        return;
    }
    let me = std::process::id();
    for l in crate::locks::find(&[old.to_path_buf()]).unwrap_or_default() {
        if l.pid == me || !l.name.to_ascii_lowercase().contains("swift") || has_window(l.pid) {
            continue;
        }
        // SAFETY: a plain handle to one process, closed below.
        unsafe {
            if let Ok(p) = OpenProcess(PROCESS_TERMINATE, false, l.pid) {
                let _ = TerminateProcess(p, 0);
                let _ = CloseHandle(p);
            }
        }
    }
}

/// When Swift starts: retire outdated helpers, start missing ones.
pub fn refresh(old: PathBuf) {
    let _ = std::thread::Builder::new()
        .name("helpers".into())
        .spawn(move || {
            stop_stale(&old);
            std::thread::sleep(Duration::from_millis(300));
            let _ = std::fs::remove_file(&old);
            start_missing();
        });
}

/// Give back the memory that starting took: a helper only waits, and what
/// it does need comes back by itself.
pub fn trim() {
    use windows::Win32::System::{ProcessStatus::K32EmptyWorkingSet, Threading::GetCurrentProcess};
    // SAFETY: our own process.
    unsafe {
        let _ = K32EmptyWorkingSet(GetCurrentProcess());
    }
}

/// Lets a running helper notice that its program was updated.
pub struct Watch {
    exe: PathBuf,
    stamp: Option<(SystemTime, u64)>,
    flag: &'static str,
    mutex: HANDLE,
}

fn stamp(p: &Path) -> Option<(SystemTime, u64)> {
    let m = std::fs::metadata(p).ok()?;
    Some((m.modified().ok()?, m.len()))
}

impl Watch {
    pub fn new(flag: &'static str, mutex: HANDLE) -> Self {
        trim();
        let exe = std::env::current_exe().unwrap_or_default();
        Watch {
            stamp: stamp(&exe),
            exe,
            flag,
            mutex,
        }
    }

    /// If the program file was replaced, start the new one and return true:
    /// the caller must then quit.
    pub fn replaced(&self) -> bool {
        let now = stamp(&self.exe);
        if now.is_none() || self.stamp.is_none() || now == self.stamp {
            return false;
        }
        // Let the copy finish.
        std::thread::sleep(Duration::from_secs(1));
        // SAFETY: our own handle; the new helper needs the name free.
        unsafe {
            let _ = CloseHandle(self.mutex);
        }
        let mut c = std::process::Command::new(&self.exe);
        c.arg(self.flag);
        crate::platform::spawn_detached(&mut c).is_ok()
    }
}
