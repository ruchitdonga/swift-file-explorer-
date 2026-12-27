//! Global hotkeys through `RegisterHotKey` only: Windows posts `WM_HOTKEY`
//! to the registering thread. No hooks, nothing loaded into other programs.
//!
//! - Win+E agent (`swift --win-e-agent`): a windowless background process
//!   that runs while "Win+E opens Swift" is on (started at sign-in from the
//!   per-user Run key). On Win+E it opens a new tab in the running Swift,
//!   or starts Swift. It quits by itself when the setting is turned off.
//! - File-dialog jump: while Swift runs and a standard Open or Save dialog
//!   is in front, Ctrl+G sends that dialog to Swift's folder and, if files
//!   are selected in Swift, types their names in the File name box. The
//!   hotkey is registered only while such a dialog is in front, so Ctrl+G
//!   keeps working normally in every other program.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::time::Duration;
use windows::Win32::Foundation::{
    CloseHandle, ERROR_ALREADY_EXISTS, GetLastError, HWND, LPARAM, WPARAM,
};
use windows::Win32::System::Threading::{CreateMutexW, OpenMutexW, SYNCHRONIZATION_SYNCHRONIZE};
use windows::Win32::UI::Controls::{EM_REPLACESEL, EM_SETSEL};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    MOD_CONTROL, MOD_NOREPEAT, MOD_WIN, RegisterHotKey, UnregisterHotKey,
};
use windows::Win32::UI::WindowsAndMessaging::{
    ASFW_ANY, AllowSetForegroundWindow, EnumChildWindows, GWL_STYLE, GetClassNameW, GetDlgCtrlID,
    GetDlgItem, GetForegroundWindow, GetParent, GetWindowLongW, MSG, MsgWaitForMultipleObjects,
    PM_REMOVE, PeekMessageW, PostMessageW, QS_ALLINPUT, SMTO_ABORTIFHUNG, SendMessageTimeoutW,
    WM_COMMAND, WM_HOTKEY, WM_SETTEXT, WS_VISIBLE,
};
use windows::core::{BOOL, PCWSTR};

const HK_WIN_E: i32 = 1;
const HK_JUMP: i32 = 2;
const VK_E: u32 = 0x45;
const VK_G: u32 = 0x47;
/// One agent per sign-in session.
const AGENT_MUTEX: &str = r"Local\SwiftWinEAgent";
/// Exists while the agent holds Win+E (Settings shows "active").
const ACTIVE_MUTEX: &str = r"Local\SwiftWinEActive";

/// Wait up to `ms` for this thread's messages; the id of a hotkey that fired.
pub(super) fn wait_hotkey(ms: u32) -> Option<i32> {
    let mut hit = None;
    // SAFETY: plain message-queue calls on this thread with a valid MSG.
    unsafe {
        let _ = MsgWaitForMultipleObjects(None, false, ms, QS_ALLINPUT);
        let mut msg = MSG::default();
        while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
            if msg.message == WM_HOTKEY {
                hit = Some(msg.wParam.0 as i32);
            }
        }
    }
    hit
}

/// A named mutex for other agents (one per sign-in session).
pub(super) fn named_mutex_pub(name: &str) -> Option<windows::Win32::Foundation::HANDLE> {
    named_mutex(name)
}

fn named_mutex(name: &str) -> Option<windows::Win32::Foundation::HANDLE> {
    let w = super::wide(name);
    // SAFETY: w is NUL-terminated and outlives the call.
    unsafe { CreateMutexW(None, false, PCWSTR(w.as_ptr())) }.ok()
}

/// True while the Win+E agent holds the hotkey.
pub fn win_e_active() -> bool {
    let w = super::wide(ACTIVE_MUTEX);
    // SAFETY: w is NUL-terminated; the handle is closed right away.
    match unsafe { OpenMutexW(SYNCHRONIZATION_SYNCHRONIZE, false, PCWSTR(w.as_ptr())) } {
        Ok(h) => {
            // SAFETY: h was just opened.
            unsafe {
                let _ = CloseHandle(h);
            }
            true
        }
        Err(_) => false,
    }
}

/// `swift --win-e-agent`. Returns when Win+E is turned off in Settings.
pub fn run_agent() {
    let Some(one) = named_mutex(AGENT_MUTEX) else {
        return;
    };
    // SAFETY: reads this thread's last error, set by CreateMutexW.
    if unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
        return;
    }
    let watch = super::helpers::Watch::new("--win-e-agent", one);
    let mut active = None;
    loop {
        if active.is_none() {
            // Explorer lets go of Win+E only after it restarts (it reads
            // DisabledHotkeys at start), so keep trying until then.
            // SAFETY: registers for this thread's queue.
            if unsafe { RegisterHotKey(None, HK_WIN_E, MOD_WIN | MOD_NOREPEAT, VK_E) }.is_ok() {
                active = named_mutex(ACTIVE_MUTEX);
            }
        }
        if wait_hotkey(5000) == Some(HK_WIN_E) {
            open_swift();
        }
        if !super::default_fm::win_e_agent_wanted() || watch.replaced() {
            break;
        }
    }
    // SAFETY: undoes the registration above (harmless if it failed).
    unsafe {
        let _ = UnregisterHotKey(None, HK_WIN_E);
    }
}

/// A new tab at Home in the running Swift, or a new Swift.
fn open_swift() {
    // We just got the hotkey, so we may hand the foreground to Swift.
    // SAFETY: no pointers involved.
    unsafe {
        let _ = AllowSetForegroundWindow(ASFW_ANY);
    }
    for _ in 0..3 {
        match crate::ipc::request("newtab") {
            Ok(_) => return,
            // No Swift is running.
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => break,
            // Busy answering someone else: try again shortly.
            Err(_) => std::thread::sleep(Duration::from_millis(150)),
        }
    }
    if let Ok(exe) = std::env::current_exe() {
        let _ = std::process::Command::new(current_program(&exe)).spawn();
    }
}

/// After an update or Setup, this agent may still run from the old file
/// (`swift.exe.old`): start the new `swift.exe` next to it instead.
pub(super) fn current_program(exe: &std::path::Path) -> std::path::PathBuf {
    let s = exe.as_os_str().to_string_lossy();
    match s.strip_suffix(".old") {
        Some(base) if std::path::Path::new(base).is_file() => base.into(),
        _ => exe.to_path_buf(),
    }
}

// ---------------------------------------------------------------------------
// File-dialog jump.

/// What Swift shows right now: the active folder and the selected paths.
pub type Jump = (Option<PathBuf>, Vec<PathBuf>);

static JUMP_ON: AtomicBool = AtomicBool::new(false);
static JUMP_RUNNING: AtomicBool = AtomicBool::new(false);

/// Called every frame with the setting. Starts the watcher thread when
/// needed; it stops by itself once `on` turns false. `make` builds the
/// function that asks the UI for the current folder and selection.
pub fn dialog_jump<F>(on: bool, make: impl FnOnce() -> F)
where
    F: Fn() -> Option<Jump> + Send + 'static,
{
    JUMP_ON.store(on, Relaxed);
    if !on || JUMP_RUNNING.swap(true, Relaxed) {
        return;
    }
    let ask = make();
    let spawned = std::thread::Builder::new()
        .name("dialog-jump".into())
        .spawn(move || {
            let mut registered = false;
            while JUMP_ON.load(Relaxed) {
                // SAFETY: plain window queries.
                let fg = unsafe { GetForegroundWindow() };
                let want = name_box(fg).is_some();
                if want != registered {
                    // SAFETY: registers or unregisters for this thread.
                    registered = if want {
                        unsafe { RegisterHotKey(None, HK_JUMP, MOD_CONTROL | MOD_NOREPEAT, VK_G) }
                            .is_ok()
                    } else {
                        unsafe {
                            let _ = UnregisterHotKey(None, HK_JUMP);
                        }
                        false
                    };
                }
                if wait_hotkey(250) == Some(HK_JUMP) {
                    // SAFETY: as above.
                    let dlg = unsafe { GetForegroundWindow() };
                    if name_box(dlg).is_some()
                        && let Some((folder, sel)) = ask()
                    {
                        fill_dialog(dlg, folder.as_deref(), &sel);
                    }
                }
            }
            if registered {
                // SAFETY: undoes our registration.
                unsafe {
                    let _ = UnregisterHotKey(None, HK_JUMP);
                }
            }
            JUMP_RUNNING.store(false, Relaxed);
        });
    if spawned.is_err() {
        JUMP_RUNNING.store(false, Relaxed);
    }
}

pub(super) fn class_of(h: HWND) -> String {
    let mut buf = [0u16; 64];
    // SAFETY: buf is a valid output buffer.
    let n = unsafe { GetClassNameW(h, &mut buf) }.max(0) as usize;
    String::from_utf16_lossy(&buf[..n])
}

/// The "File name" edit box of a standard Open/Save dialog, if `dlg` is one.
pub(super) fn name_box(dlg: HWND) -> Option<HWND> {
    name_box_id(dlg).map(|(h, _)| h)
}

/// The File name box and the control id that identified it (0x47C in Open
/// dialogs, 0x480 in folder pickers and old-style dialogs, `SAVE_BOX` in
/// today's Save dialogs).
pub(super) fn name_box_id(dlg: HWND) -> Option<(HWND, i32)> {
    if dlg.is_invalid() || class_of(dlg) != "#32770" {
        return None;
    }
    // Control ids of the file name box (cmb13 / edt1 in dlgs.h); the edit
    // sits inside a ComboBoxEx32 → ComboBox in the modern dialog.
    struct Find {
        edit: Option<(HWND, i32)>,
    }
    unsafe extern "system" fn visit(h: HWND, lp: LPARAM) -> BOOL {
        // SAFETY: lp points to the Find below, alive for the enumeration.
        let f = unsafe { &mut *(lp.0 as *mut Find) };
        // SAFETY: plain window queries on a window Windows handed us.
        unsafe {
            // The box's own WS_VISIBLE style, not IsWindowVisible: that says
            // no for everything inside a dialog we have hidden.
            let shown = GetWindowLongW(h, GWL_STYLE) as u32 & WS_VISIBLE.0 != 0;
            if shown && class_of(h) == "Edit" {
                let mut p = h;
                for _ in 0..3 {
                    let id = GetDlgCtrlID(p);
                    if id == 0x47C || id == 0x480 || (id == SAVE_BOX && in_save_host(p)) {
                        f.edit = Some((h, id));
                        return BOOL(0);
                    }
                    match GetParent(p) {
                        Ok(q) if !q.is_invalid() => p = q,
                        _ => break,
                    }
                }
            }
        }
        BOOL(1)
    }
    let mut f = Find { edit: None };
    // SAFETY: the callback only touches `f`, which outlives the call.
    unsafe {
        let _ = EnumChildWindows(Some(dlg), Some(visit), LPARAM(&mut f as *mut Find as isize));
    }
    f.edit
}

/// Control id of the name box in the Save dialog of Windows Vista and later.
pub(super) const SAVE_BOX: i32 = 0x3E9;

/// Id 0x3E9 is also used elsewhere: the name box sits in a combo box on one
/// of the dialog's own carriers.
fn in_save_host(h: HWND) -> bool {
    let mut p = h;
    for _ in 0..3 {
        // SAFETY: plain window query.
        match unsafe { GetParent(p) } {
            Ok(q) if !q.is_invalid() => p = q,
            _ => return false,
        }
        if class_of(p) == "FloatNotifySink" {
            return true;
        }
    }
    false
}

pub(super) fn set_text(edit: HWND, text: &str) {
    let w = super::wide(text);
    // The Save dialog only learns of typed text: a plain "set" shows the
    // new name and then saves under the old one.
    // SAFETY: plain window query.
    if unsafe { GetDlgCtrlID(edit) } == SAVE_BOX {
        // SAFETY: both messages are marshalled across processes; w outlives
        // the calls, and the timeout keeps a hung dialog from blocking us.
        unsafe {
            let to = SMTO_ABORTIFHUNG;
            let _ = SendMessageTimeoutW(edit, EM_SETSEL, WPARAM(0), LPARAM(-1), to, 1000, None);
            let text = LPARAM(w.as_ptr() as isize);
            let _ = SendMessageTimeoutW(edit, EM_REPLACESEL, WPARAM(1), text, to, 1000, None);
        }
        return;
    }
    // SAFETY: WM_SETTEXT is marshalled across processes; w outlives the
    // call, and the timeout keeps a hung dialog from blocking us.
    unsafe {
        let _ = SendMessageTimeoutW(
            edit,
            WM_SETTEXT,
            WPARAM(0),
            LPARAM(w.as_ptr() as isize),
            SMTO_ABORTIFHUNG,
            1000,
            None,
        );
    }
}

/// Press the dialog's Open/Save button (IDOK). With a folder path in the
/// name box this only changes the dialog's folder.
pub(super) fn press_ok(dlg: HWND) {
    // SAFETY: plain window calls; the dialog validates the command.
    unsafe {
        let btn = GetDlgItem(Some(dlg), 1).unwrap_or_default();
        let _ = PostMessageW(Some(dlg), WM_COMMAND, WPARAM(1), LPARAM(btn.0 as isize));
    }
}

/// The text for the name box: `a.txt` or `"a.txt" "b.txt"`.
pub fn names_text(files: &[PathBuf]) -> String {
    let names: Vec<String> = files
        .iter()
        .filter_map(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()))
        .collect();
    match names.as_slice() {
        [one] => one.clone(),
        many => many
            .iter()
            .map(|n| format!("\"{n}\""))
            .collect::<Vec<_>>()
            .join(" "),
    }
}

/// Send the dialog to Swift's folder, then type the selected file names.
/// It never presses Open/Save for files: the user confirms, so a Save
/// dialog can't overwrite anything behind their back.
fn fill_dialog(dlg: HWND, folder: Option<&Path>, sel: &[PathBuf]) {
    let (dir, files): (Option<PathBuf>, Vec<PathBuf>) = match sel {
        [one] if one.is_dir() => (Some(one.clone()), Vec::new()),
        _ => {
            let files: Vec<PathBuf> = sel.iter().filter(|p| !p.is_dir()).cloned().collect();
            let dir = files
                .first()
                .and_then(|f| f.parent())
                .map(Path::to_path_buf)
                .or_else(|| folder.map(Path::to_path_buf));
            // Names only work for files in one folder.
            let files = files
                .into_iter()
                .filter(|f| f.parent() == dir.as_deref())
                .collect();
            (dir, files)
        }
    };
    let Some(dir) = dir else { return };
    let Some(edit) = name_box(dlg) else { return };
    set_text(edit, &dir.to_string_lossy());
    press_ok(dlg);
    if files.is_empty() {
        return;
    }
    // Give the dialog a moment to change folder (it clears the box).
    std::thread::sleep(Duration::from_millis(350));
    if let Some(edit) = name_box(dlg) {
        set_text(edit, &names_text(&files));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names() {
        assert_eq!(names_text(&[PathBuf::from(r"C:\a\x.txt")]), "x.txt");
        assert_eq!(
            names_text(&[PathBuf::from(r"C:\a\x.txt"), PathBuf::from(r"C:\a\y z.png")]),
            "\"x.txt\" \"y z.png\""
        );
    }
}
