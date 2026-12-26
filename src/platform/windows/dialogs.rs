//! "Use Swift for Open dialogs" (Windows, off by default).
//!
//! A windowless helper (`swift --dialog-agent`, started at sign-in from the
//! per-user Run key while the setting is on) looks at the front window a few
//! times a second. When it is a standard Windows **Open** dialog, the helper
//! hides that dialog and shows Swift's picker (`swift --pick-dialog`). The
//! files you choose are typed into the dialog's File name box and Open is
//! pressed for you; Cancel cancels the dialog. Hold **Shift** while the
//! dialog appears to keep the Windows one.
//!
//! No hooks, nothing loaded into other programs, and the other app is not
//! changed: it still gets its answer from its own dialog. Save dialogs and
//! folder pickers are left alone. If anything goes wrong the Windows dialog
//! comes back.

use super::hotkey::{
    class_of, current_program, name_box, name_box_id, names_text, press_ok, set_text,
};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{ERROR_ALREADY_EXISTS, GetLastError, HWND, LPARAM, WPARAM};
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState;
use windows::Win32::UI::WindowsAndMessaging::{
    BM_CLICK, GA_ROOTOWNER, GW_OWNER, GetAncestor, GetDlgItem, GetForegroundWindow, GetWindow,
    IsWindow, IsWindowVisible, PostMessageW, SMTO_ABORTIFHUNG, SW_HIDE, SW_SHOW,
    SendMessageTimeoutW, SetForegroundWindow, ShowWindow, WM_COMMAND, WM_GETTEXT,
};
use windows::core::PCWSTR;
use winreg::RegKey;
use winreg::enums::{HKEY_CURRENT_USER, KEY_ALL_ACCESS};

const RUN: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const RUN_VALUE: &str = "SwiftOpenDialogs";
const AGENT_MUTEX: &str = r"Local\SwiftDialogAgent";
const VK_SHIFT: i32 = 0x10;
/// Control id of the file-type box (cmb1 in dlgs.h).
const TYPE_BOX: i32 = 0x470;

/// The registry value this feature adds (for the README and Settings).
pub const KEY: &str =
    r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run  (value SwiftOpenDialogs)";

/// Is the helper set to run (the setting is on)?
pub fn is_enabled() -> bool {
    RegKey::predef(HKEY_CURRENT_USER)
        .open_subkey(RUN)
        .and_then(|k| k.get_value::<String, _>(RUN_VALUE))
        .is_ok_and(|v| v.contains("--dialog-agent"))
}

/// Turn the feature on (adds the sign-in entry and starts the helper) or
/// off (removes the entry; the helper quits within a few seconds).
pub fn set_enabled(exe: &Path, on: bool) -> std::io::Result<()> {
    let hkcu = RegKey::predef(HKEY_CURRENT_USER);
    if on {
        let (run, _) = hkcu.create_subkey(RUN)?;
        run.set_value(RUN_VALUE, &format!("\"{}\" --dialog-agent", exe.display()))?;
        let mut cmd = std::process::Command::new(exe);
        cmd.arg("--dialog-agent");
        let _ = crate::platform::spawn_detached(&mut cmd);
    } else if is_enabled()
        && let Ok(run) = hkcu.open_subkey_with_flags(RUN, KEY_ALL_ACCESS)
    {
        run.delete_value(RUN_VALUE)?;
    }
    Ok(())
}

fn text_of(h: HWND) -> String {
    let mut buf = [0u16; 1024];
    let mut n = 0usize;
    // SAFETY: WM_GETTEXT is marshalled across processes (GetWindowText
    // isn't, for controls); buf outlives the call and its size is passed;
    // the timeout keeps a hung program from blocking us.
    unsafe {
        let _ = SendMessageTimeoutW(
            h,
            WM_GETTEXT,
            WPARAM(buf.len()),
            LPARAM(buf.as_mut_ptr() as isize),
            SMTO_ABORTIFHUNG,
            500,
            Some(&mut n),
        );
    }
    String::from_utf16_lossy(&buf[..n.min(buf.len())])
}

/// The label of the dialog's OK button, without the `&` accelerator.
fn ok_label(dlg: HWND) -> String {
    // SAFETY: plain window query.
    let btn = unsafe { GetDlgItem(Some(dlg), 1) }.unwrap_or_default();
    if btn.is_invalid() {
        return String::new();
    }
    text_of(btn).replace('&', "").trim().to_lowercase()
}

/// "Open" in the languages Windows ships most (the button is the only
/// reliable sign that this is an Open dialog, not a Save one).
pub fn is_open_label(label: &str) -> bool {
    const OPEN: [&str; 13] = [
        "open",
        "öffnen",
        "ouvrir",
        "abrir",
        "apri",
        "openen",
        "otwórz",
        "открыть",
        "打开",
        "開く",
        "열기",
        "aç",
        "खोलें",
    ];
    let l = label.trim().to_lowercase();
    !l.contains("folder") && OPEN.iter().any(|o| l.starts_with(o))
}

/// A Save button or a folder picker's button, which we leave alone.
pub fn is_save_or_folder_label(label: &str) -> bool {
    const SAVE: [&str; 12] = [
        "save",
        "speichern",
        "enregistrer",
        "guardar",
        "salva",
        "opslaan",
        "zapisz",
        "сохранить",
        "保存",
        "저장",
        "kaydet",
        "सहेजें",
    ];
    let l = label.trim().to_lowercase();
    l.contains("folder") || SAVE.iter().any(|o| l.starts_with(o))
}

/// Is this an Open dialog? `box_id` is the File name box's control id:
/// Windows uses 0x47C for opening files (its current Save dialog and
/// folder picker use others), whatever the button says: apps can rename it
/// to "Attach" or "Upload".
pub fn is_open_dialog(box_id: i32, label: &str) -> bool {
    !is_save_or_folder_label(label) && (is_open_label(label) || box_id == 0x47C)
}

/// An Open dialog in front that we should take over?
fn open_dialog(h: HWND) -> bool {
    // SAFETY: plain window queries.
    let visible = unsafe { IsWindowVisible(h) }.as_bool();
    visible
        && class_of(h) == "#32770"
        && name_box_id(h).is_some_and(|(_, id)| is_open_dialog(id, &ok_label(h)))
}

/// `Images (*.png;*.jpg)` → `.png,.jpg`; "All files" → "" (anything).
pub fn accept_from_filter(text: &str) -> String {
    let inner = match (text.rfind('('), text.rfind(')')) {
        (Some(a), Some(b)) if b > a => &text[a + 1..b],
        _ => text,
    };
    let mut out = Vec::new();
    for pat in inner.split([';', ',', ' ']) {
        let pat = pat.trim();
        if pat == "*.*" || pat == "*" {
            return String::new();
        }
        if let Some(ext) = pat.strip_prefix("*.")
            && !ext.is_empty()
            && !ext.contains(['*', '?'])
        {
            out.push(format!(".{}", ext.to_lowercase()));
        }
    }
    out.join(",")
}

fn hide(h: HWND, on: bool) {
    // SAFETY: ShowWindow works on other processes' top-level windows.
    unsafe {
        let _ = ShowWindow(h, if on { SW_HIDE } else { SW_SHOW });
    }
}

fn alive(h: HWND) -> bool {
    // SAFETY: plain window query.
    unsafe { IsWindow(Some(h)) }.as_bool()
}

/// Show the dialog again and bring it to the front.
fn restore(dlg: HWND) {
    if alive(dlg) {
        hide(dlg, false);
        // SAFETY: plain window call.
        unsafe {
            let _ = SetForegroundWindow(dlg);
        }
    }
}

fn cancel(dlg: HWND) {
    // SAFETY: IDCANCEL, as if the user pressed Cancel.
    unsafe {
        let btn = GetDlgItem(Some(dlg), 2).unwrap_or_default();
        let _ = PostMessageW(Some(dlg), WM_COMMAND, WPARAM(2), LPARAM(btn.0 as isize));
    }
}

/// Wait up to `ms` for the dialog to close.
fn closes_within(dlg: HWND, ms: u64) -> bool {
    let t = Instant::now();
    while t.elapsed() < Duration::from_millis(ms) {
        if !alive(dlg) {
            return true;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    !alive(dlg)
}

/// Press the OK button and wait for the dialog to close. Some programs
/// ignore the plain command, so the second try clicks the button itself.
fn press_and_wait(dlg: HWND) -> bool {
    press_ok(dlg);
    if closes_within(dlg, 1500) {
        return true;
    }
    restore(dlg); // a click needs the dialog shown and in front
    std::thread::sleep(Duration::from_millis(100));
    // SAFETY: plain window calls on the dialog's own button.
    unsafe {
        if let Ok(btn) = GetDlgItem(Some(dlg), 1) {
            let _ = PostMessageW(Some(btn), BM_CLICK, WPARAM(0), LPARAM(0));
        }
    }
    closes_within(dlg, 1500)
}

/// Type the picked files into the dialog and press Open. If the dialog
/// refuses (one file only, a missing file…) it stays open, with the names
/// filled in, so the user sees why.
fn answer(dlg: HWND, files: &[PathBuf]) {
    let Some(edit) = name_box(dlg) else {
        return restore(dlg);
    };
    match files {
        [one] => set_text(edit, &one.to_string_lossy()),
        many => {
            // Several files: go to their folder, then type the names.
            let Some(dir) = many.first().and_then(|f| f.parent()) else {
                return restore(dlg);
            };
            let dir = dir.to_string_lossy();
            set_text(edit, &dir);
            press_ok(dlg);
            // The dialog clears the box once it has opened the folder.
            let t = Instant::now();
            while t.elapsed() < Duration::from_secs(4) && text_of(edit) == dir {
                std::thread::sleep(Duration::from_millis(50));
            }
            std::thread::sleep(Duration::from_millis(150));
            let Some(edit) = name_box(dlg) else {
                return restore(dlg);
            };
            set_text(edit, &names_text(many));
        }
    }
    if !press_and_wait(dlg) {
        restore(dlg);
    }
}

/// Handle one Open dialog: hide it, run Swift's picker, answer. `before` was
/// in front before the dialog.
fn take_over(dlg: HWND, exe: &Path, before: HWND) {
    // SAFETY: plain window query.
    let owner = unsafe { GetWindow(dlg, GW_OWNER) }.unwrap_or_default();
    let mut title = if owner.is_invalid() {
        String::new()
    } else {
        text_of(owner)
    };
    // "Document - App" → "App".
    if let Some((_, app)) = title.rsplit_once(" - ") {
        title = app.trim().to_string();
    }
    // SAFETY: plain window query.
    let types = unsafe { GetDlgItem(Some(dlg), TYPE_BOX) }.unwrap_or_default();
    let accept = if types.is_invalid() {
        String::new()
    } else {
        accept_from_filter(&text_of(types))
    };
    // Some programs open the dialog without saying which window it belongs
    // to, or name a hidden one: go back to the one that was in front.
    // SAFETY: plain window query.
    let back = if !owner.is_invalid() && unsafe { IsWindowVisible(owner) }.as_bool() {
        owner
    } else {
        before
    };
    hide(dlg, true);
    let out = std::process::Command::new(exe)
        .args(["--pick-dialog", "--title", &title, "--accept", &accept])
        .args(["--owner", &(back.0 as isize).to_string()])
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .output();
    let files: Vec<PathBuf> = match out {
        Ok(o) => String::from_utf8_lossy(&o.stdout)
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty())
            // The dialog refuses forward slashes.
            .map(|l| PathBuf::from(l.replace('/', "\\")))
            .collect(),
        Err(_) => return restore(dlg), // Swift didn't start: keep Windows'
    };
    if !alive(dlg) {
        return;
    }
    if files.is_empty() {
        cancel(dlg);
        if !closes_within(dlg, 1000) {
            restore(dlg);
        }
    } else {
        answer(dlg, &files);
    }
    // The program was locked by its dialog until now, so Windows may have
    // put another window in front.
    if !alive(dlg) {
        super::helpers::to_front(back.0 as isize);
    }
}

/// `swift --dialog-agent`. Returns when the setting is turned off.
pub fn run_agent() {
    let w = super::wide(AGENT_MUTEX);
    // SAFETY: w is NUL-terminated; the mutex lives as long as this process.
    let Ok(one) = (unsafe { CreateMutexW(None, false, PCWSTR(w.as_ptr())) }) else {
        return;
    };
    // SAFETY: reads this thread's last error, set by CreateMutexW.
    if unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
        return;
    }
    let Ok(me) = std::env::current_exe() else {
        return;
    };
    let watch = super::helpers::Watch::new("--dialog-agent", one);
    let mut seen: HashSet<isize> = HashSet::new();
    let mut last_check = Instant::now();
    let mut before = HWND::default();
    loop {
        std::thread::sleep(Duration::from_millis(150));
        if last_check.elapsed() > Duration::from_secs(3) {
            last_check = Instant::now();
            if !is_enabled() || watch.replaced() {
                break;
            }
            seen.retain(|&h| alive(HWND(h as *mut _)));
        }
        // SAFETY: plain window query.
        let fg = unsafe { GetForegroundWindow() };
        if fg.is_invalid() || seen.contains(&(fg.0 as isize)) {
            continue;
        }
        if !open_dialog(fg) {
            // The program's own window, also when a menu of it is in front.
            // SAFETY: plain window query.
            before = unsafe { GetAncestor(fg, GA_ROOTOWNER) };
            continue;
        }
        seen.insert(fg.0 as isize);
        // Shift held: the user wants the Windows dialog this time.
        // SAFETY: reads the key state, no pointers.
        if unsafe { GetAsyncKeyState(VK_SHIFT) } as u16 & 0x8000 != 0 {
            continue;
        }
        take_over(fg, &current_program(&me), before);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filters_become_accept_lists() {
        assert_eq!(accept_from_filter("Images (*.PNG;*.jpg)"), ".png,.jpg");
        assert_eq!(accept_from_filter("All files (*.*)"), "");
        assert_eq!(accept_from_filter("Text (*.txt, *.md)"), ".txt,.md");
        assert_eq!(accept_from_filter("Documents"), "");
    }

    #[test]
    fn open_dialogs_by_id_or_label() {
        assert!(is_open_dialog(0x47C, "attach"), "renamed button");
        assert!(is_open_dialog(0x480, "open"), "old-style dialog");
        assert!(!is_open_dialog(0x47C, "save"));
        assert!(!is_open_dialog(0x480, "select folder"));
        assert!(!is_open_dialog(0x480, "ok"));
    }

    #[test]
    fn open_labels() {
        assert!(is_open_label("open"));
        assert!(is_open_label("Öffnen"));
        assert!(!is_open_label("save"));
        assert!(!is_open_label("select folder"));
        assert!(!is_open_label("open folder"));
    }
}
