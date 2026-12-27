//! "Use Swift for file dialogs" (Windows, off by default).
//!
//! A windowless helper (`swift --dialog-agent`, started at sign-in from the
//! per-user Run key while the setting is on) is told by Windows when another
//! window comes to the front. When that is a standard **Open**, **Save** or
//! **Select folder** dialog, the helper hides it and shows Swift's picker
//! (`swift --pick-dialog`), in the same folder and with the same file types
//! and name. What you choose is typed into the dialog's name box and its
//! button is pressed for you; Cancel cancels the dialog. Hold **Shift**
//! while the dialog appears to keep the Windows one.
//!
//! Nothing is loaded into other programs (the window events are the "out of
//! context" kind) and the other app is not changed: it still gets its answer
//! from its own dialog. Whether a file is replaced is also the dialog's own
//! question. If anything goes wrong the Windows dialog comes back.

use super::hotkey::{
    SAVE_BOX, class_of, current_program, name_box, name_box_id, names_text, press_ok, set_text,
    wait_hotkey,
};
use crate::picker::Kind;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::SeqCst};
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{ERROR_ALREADY_EXISTS, GetLastError, HWND, LPARAM, WPARAM};
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::Accessibility::{HWINEVENTHOOK, SetWinEventHook, UnhookWinEvent};
use windows::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState;
use windows::Win32::UI::WindowsAndMessaging::{
    BM_CLICK, CB_GETCOUNT, CB_GETCURSEL, CB_GETLBTEXT, CB_GETLBTEXTLEN, CB_SETCURSEL,
    CBN_SELCHANGE, CBN_SELENDOK, EVENT_SYSTEM_FOREGROUND, EnumChildWindows, EnumWindows,
    GA_ROOTOWNER, GW_OWNER, GWL_STYLE, GetAncestor, GetDlgCtrlID, GetDlgItem, GetForegroundWindow,
    GetParent, GetWindow, GetWindowLongW, IsWindow, IsWindowVisible, PostMessageW,
    SMTO_ABORTIFHUNG, SW_HIDE, SW_SHOW, SendMessageTimeoutW, SetForegroundWindow, ShowWindow,
    WINEVENT_OUTOFCONTEXT, WM_COMMAND, WM_GETTEXT, WS_VISIBLE,
};
use windows::core::{BOOL, PCWSTR};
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

/// "Save" likewise.
pub fn is_save_label(label: &str) -> bool {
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
    SAVE.iter().any(|o| l.starts_with(o))
}

/// A word for "folder" ("Select Folder", "Folder:").
pub fn says_folder(label: &str) -> bool {
    const FOLDER: [&str; 15] = [
        "folder",
        "ordner",
        "dossier",
        "carpeta",
        "cartella",
        "pasta",
        "map ",
        "папк",
        "文件夹",
        "資料夾",
        "フォルダ",
        "폴더",
        "klasör",
        "mapp",
        "फ़ोल्डर",
    ];
    let l = label.trim().to_lowercase();
    FOLDER.iter().any(|o| l.contains(o))
}

/// What a dialog with a name box is for. `box_id` is that box's control id:
/// Windows uses 0x47C for opening files and `SAVE_BOX` for saving, whatever
/// the button says (apps can rename it to "Attach" or "Export").
/// `folder` = a label in the dialog speaks of folders, not of file names.
pub fn dialog_kind(box_id: i32, label: &str, folder: bool) -> Option<Kind> {
    if label.trim().is_empty() {
        // A program run as administrator: we may not talk to its windows.
        return None;
    }
    if box_id == SAVE_BOX {
        return Some(Kind::Save);
    }
    if says_folder(label) || (folder && box_id == 0x480) {
        return Some(Kind::Folder);
    }
    if is_save_label(label) {
        return Some(Kind::Save);
    }
    (is_open_label(label) || box_id == 0x47C).then_some(Kind::Open)
}

/// All windows inside `dlg`.
fn children(dlg: HWND) -> Vec<HWND> {
    unsafe extern "system" fn visit(h: HWND, lp: LPARAM) -> BOOL {
        // SAFETY: lp points to the list below, alive for the enumeration.
        unsafe { (*(lp.0 as *mut Vec<HWND>)).push(h) };
        BOOL(1)
    }
    let mut v: Vec<HWND> = Vec::new();
    // SAFETY: the callback only touches `v`, which outlives the call.
    unsafe {
        let _ = EnumChildWindows(Some(dlg), Some(visit), LPARAM(&raw mut v as isize));
    }
    v
}

/// Its own "visible" style: `IsWindowVisible` says no for everything inside
/// a dialog that we have hidden.
fn styled_visible(h: HWND) -> bool {
    // SAFETY: plain window query.
    unsafe { GetWindowLongW(h, GWL_STYLE) as u32 & WS_VISIBLE.0 != 0 }
}

/// A dialog in front that we should take over?
fn file_dialog(h: HWND) -> Option<Kind> {
    // SAFETY: plain window query.
    let visible = unsafe { IsWindowVisible(h) }.as_bool();
    if !visible || class_of(h) != "#32770" {
        return None;
    }
    let (_, id) = name_box_id(h)?;
    let folder = id == 0x480
        && children(h)
            .into_iter()
            .filter(|c| class_of(*c) == "Static" && styled_visible(*c))
            .any(|c| says_folder(&text_of(c)));
    dialog_kind(id, &ok_label(h), folder)
}

fn send(h: HWND, msg: u32, w: usize, l: isize) -> Option<isize> {
    let mut out = 0usize;
    // SAFETY: only used with messages Windows marshals between processes;
    // pointers in `l` outlive the call; the timeout keeps a hung program
    // from blocking us.
    let ok = unsafe {
        SendMessageTimeoutW(
            h,
            msg,
            WPARAM(w),
            LPARAM(l),
            SMTO_ABORTIFHUNG,
            500,
            Some(&mut out),
        )
    };
    (ok.0 != 0).then_some(out as isize)
}

/// The box with the file types, if the dialog has one.
fn type_box(dlg: HWND) -> Option<HWND> {
    // SAFETY: plain window query.
    let own = unsafe { GetDlgItem(Some(dlg), TYPE_BOX) }.unwrap_or_default();
    if !own.is_invalid() {
        return styled_visible(own).then_some(own);
    }
    // The Save dialog: a combo box without a text field, on a carrier like
    // the one of the name box.
    children(dlg).into_iter().find(|c| {
        // SAFETY: plain window query.
        let parent = unsafe { GetParent(*c) }.unwrap_or_default();
        class_of(*c) == "ComboBox"
            && class_of(parent) == "FloatNotifySink"
            && !children(*c).into_iter().any(|e| class_of(e) == "Edit")
    })
}

/// The file types on offer, and which one is chosen.
fn types_of(combo: HWND) -> (Vec<String>, usize) {
    let n = send(combo, CB_GETCOUNT, 0, 0).unwrap_or(0).clamp(0, 200) as usize;
    let mut v = Vec::with_capacity(n);
    for i in 0..n {
        let len = send(combo, CB_GETLBTEXTLEN, i, 0).unwrap_or(-1);
        if !(0..=30_000).contains(&len) {
            return (Vec::new(), 0);
        }
        let mut buf = vec![0u16; len as usize + 2];
        let got = send(combo, CB_GETLBTEXT, i, buf.as_mut_ptr() as isize).unwrap_or(0);
        let got = (got.max(0) as usize).min(buf.len());
        v.push(String::from_utf16_lossy(&buf[..got]));
    }
    let at = send(combo, CB_GETCURSEL, 0, 0).unwrap_or(0).max(0) as usize;
    (v, at)
}

fn choose_type(combo: HWND, i: usize) {
    if send(combo, CB_GETCURSEL, 0, 0) == Some(i as isize) {
        return;
    }
    send(combo, CB_SETCURSEL, i, 0);
    // The dialog only learns of it from these messages (the Save dialog
    // needs both).
    // SAFETY: plain window queries.
    let (parent, id) = unsafe { (GetParent(combo).unwrap_or_default(), GetDlgCtrlID(combo)) };
    for code in [CBN_SELENDOK, CBN_SELCHANGE] {
        let w = (id as usize & 0xFFFF) | (code as usize) << 16;
        send(parent, WM_COMMAND, w, combo.0 as isize);
    }
}

/// The folder the dialog shows, from its address bar.
fn folder_of(dlg: HWND) -> Option<String> {
    children(dlg)
        .into_iter()
        .filter(|c| class_of(*c) == "ToolbarWindow32")
        .find(|c| {
            // SAFETY: plain window query.
            let p = unsafe { GetParent(*c) }.unwrap_or_default();
            class_of(p) == "Breadcrumb Parent"
        })
        .map(text_of)
        .filter(|t| !t.is_empty())
}

/// `Address: C:\a` (in any language) → the folder. The user's own folders
/// are shown by name only.
pub fn folder_from_address(text: &str, known: &[PathBuf]) -> Option<PathBuf> {
    let place = text.split_once(": ").map_or(text, |(_, p)| p).trim();
    let p = PathBuf::from(place);
    if p.is_absolute() {
        return Some(p);
    }
    known
        .iter()
        .find(|k| {
            k.file_name()
                .is_some_and(|n| n.to_string_lossy().eq_ignore_ascii_case(place))
        })
        .cloned()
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
        std::thread::sleep(Duration::from_millis(30));
    }
    !alive(dlg)
}

/// A question or message the dialog has put up ("Replace it?").
fn question(dlg: HWND) -> Option<HWND> {
    struct Find {
        owner: HWND,
        found: Option<HWND>,
    }
    unsafe extern "system" fn visit(h: HWND, lp: LPARAM) -> BOOL {
        // SAFETY: lp points to the Find below, alive for the enumeration.
        let f = unsafe { &mut *(lp.0 as *mut Find) };
        // SAFETY: plain window queries on a window Windows handed us.
        let ours = unsafe {
            GetWindow(h, GW_OWNER).unwrap_or_default() == f.owner && IsWindowVisible(h).as_bool()
        };
        if ours && class_of(h) == "#32770" {
            f.found = Some(h);
            return BOOL(0);
        }
        BOOL(1)
    }
    let mut f = Find {
        owner: dlg,
        found: None,
    };
    // SAFETY: the callback only touches `f`, which outlives the call.
    unsafe {
        let _ = EnumWindows(Some(visit), LPARAM(&raw mut f as isize));
    }
    f.found
}

#[derive(PartialEq)]
enum Pressed {
    Closed,
    /// The user said no to its question, or it complained.
    Refused,
    /// Nothing happened.
    Still,
}

/// After pressing the button: wait for the dialog to close, and as long as
/// it takes for its questions to be answered.
fn settle(dlg: HWND) -> Pressed {
    let mut asked = false;
    let mut t = Instant::now();
    while t.elapsed() < Duration::from_millis(1500) {
        if !alive(dlg) {
            return Pressed::Closed;
        }
        if let Some(q) = question(dlg) {
            asked = true;
            super::helpers::to_front(q.0 as isize);
            while alive(q) && alive(dlg) {
                std::thread::sleep(Duration::from_millis(50));
            }
            t = Instant::now();
        }
        std::thread::sleep(Duration::from_millis(30));
    }
    if asked {
        Pressed::Refused
    } else {
        Pressed::Still
    }
}

/// Press the OK button and wait for the dialog to close. Some programs
/// ignore the plain command, so the second try clicks the button itself.
fn press_and_wait(dlg: HWND) -> Pressed {
    press_ok(dlg);
    let r = settle(dlg);
    if r != Pressed::Still {
        return r;
    }
    restore(dlg); // a click needs the dialog shown and in front
    std::thread::sleep(Duration::from_millis(100));
    // SAFETY: plain window calls on the dialog's own button.
    unsafe {
        if let Ok(btn) = GetDlgItem(Some(dlg), 1) {
            let _ = PostMessageW(Some(btn), BM_CLICK, WPARAM(0), LPARAM(0));
        }
    }
    settle(dlg)
}

/// Type the picked files into the dialog and press its button.
fn answer(dlg: HWND, files: &[PathBuf]) -> Pressed {
    let Some(edit) = name_box(dlg) else {
        return Pressed::Still;
    };
    match files {
        [one] => set_text(edit, &one.to_string_lossy()),
        many => {
            // Several files: go to their folder, then type the names.
            let Some(dir) = many.first().and_then(|f| f.parent()) else {
                return Pressed::Still;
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
                return Pressed::Still;
            };
            set_text(edit, &names_text(many));
        }
    }
    press_and_wait(dlg)
}

/// What the picker is told about the dialog.
struct Asked {
    app: String,
    folder: String,
    name: String,
    types: Vec<String>,
    type_at: usize,
}

fn read(dlg: HWND, owner: HWND, kind: Kind) -> Asked {
    // The dialog fills its parts in while it opens.
    let t = Instant::now();
    let mut address = folder_of(dlg);
    while address.is_none() && t.elapsed() < Duration::from_millis(400) && alive(dlg) {
        std::thread::sleep(Duration::from_millis(20));
        // It may show itself once more while it starts.
        // SAFETY: plain window query.
        if unsafe { IsWindowVisible(dlg) }.as_bool() {
            hide(dlg, true);
        }
        address = folder_of(dlg);
    }
    let known: Vec<PathBuf> = crate::platform::user_folders()
        .list()
        .into_iter()
        .map(|(_, p)| p)
        .collect();
    let folder = address
        .and_then(|a| folder_from_address(&a, &known))
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_default();
    let mut app = if owner.is_invalid() {
        String::new()
    } else {
        text_of(owner)
    };
    // "Document - App" → "App".
    if let Some((_, name)) = app.rsplit_once(" - ") {
        app = name.trim().to_string();
    }
    let name = match (kind, name_box(dlg)) {
        (Kind::Save, Some(b)) => text_of(b),
        _ => String::new(),
    };
    let (types, type_at) = match (kind, type_box(dlg)) {
        (Kind::Folder, _) | (_, None) => (Vec::new(), 0),
        (_, Some(b)) => types_of(b),
    };
    Asked {
        app,
        folder,
        name,
        types,
        type_at,
    }
}

fn pick(exe: &Path, kind: Kind, a: &Asked, back: HWND) -> Option<crate::picker::Picked> {
    let types: Vec<String> = a
        .types
        .iter()
        .map(|t| format!("{}|{}", t.replace(['\n', '\r'], " "), accept_from_filter(t)))
        .collect();
    let kind = match kind {
        Kind::Open => "open",
        Kind::Save => "save",
        Kind::Folder => "folder",
    };
    let out = std::process::Command::new(exe)
        .args(["--pick-dialog", "--kind", kind, "--title", &a.app])
        .args(["--folder", &a.folder, "--name", &a.name])
        .args(["--types", &types.join("\n")])
        .args(["--type", &a.type_at.to_string()])
        .args(["--owner", &(back.0 as isize).to_string()])
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .output()
        .ok()?;
    // Swift didn't start, or crashed: not the same as Cancel.
    if !out.status.success() {
        return None;
    }
    let mut r = crate::picker::parse_result(&String::from_utf8_lossy(&out.stdout));
    for p in &mut r.paths {
        // The dialog refuses forward slashes.
        *p = PathBuf::from(p.to_string_lossy().replace('/', "\\"));
    }
    Some(r)
}

/// While `f` runs: some programs show their dialog once more after we have
/// hidden it.
fn keep_hidden<T>(dlg: HWND, f: impl FnOnce() -> T) -> T {
    let done = AtomicBool::new(false);
    let h = dlg.0 as isize;
    std::thread::scope(|s| {
        s.spawn(|| {
            let t = Instant::now();
            while !done.load(SeqCst) {
                let dlg = HWND(h as *mut _);
                // SAFETY: plain window query.
                if unsafe { IsWindowVisible(dlg) }.as_bool() {
                    hide(dlg, true);
                }
                let early = t.elapsed() < Duration::from_secs(3);
                std::thread::park_timeout(Duration::from_millis(if early { 40 } else { 500 }));
            }
        });
        let r = f();
        done.store(true, SeqCst);
        r
    })
}

/// Handle one dialog: hide it, run Swift's picker, answer. `before` was in
/// front before the dialog.
fn take_over(dlg: HWND, kind: Kind, exe: &Path, before: HWND) {
    hide(dlg, true);
    // SAFETY: plain window query.
    let owner = unsafe { GetWindow(dlg, GW_OWNER) }.unwrap_or_default();
    // Some programs open the dialog without saying which window it belongs
    // to, or name a hidden one: go back to the one that was in front.
    // SAFETY: plain window query.
    let back = if !owner.is_invalid() && unsafe { IsWindowVisible(owner) }.as_bool() {
        owner
    } else {
        before
    };
    let mut asked = read(dlg, owner, kind);
    loop {
        let got = keep_hidden(dlg, || pick(exe, kind, &asked, back));
        let Some(got) = got else {
            return restore(dlg);
        };
        if !alive(dlg) {
            return;
        }
        if got.system {
            return restore(dlg);
        }
        let Some(first) = got.paths.first() else {
            cancel(dlg);
            if !closes_within(dlg, 1000) {
                restore(dlg);
            }
            break;
        };
        if kind == Kind::Save
            && let (Some(i), Some(b)) = (got.type_at, type_box(dlg))
            && i < asked.types.len()
        {
            choose_type(b, i);
            asked.type_at = i;
        }
        match answer(dlg, &got.paths) {
            Pressed::Closed => break,
            // "Replace it?" No: choose again.
            Pressed::Refused if kind == Kind::Save => {
                hide(dlg, true);
                let text = |p: Option<&std::ffi::OsStr>| {
                    p.map(|p| p.to_string_lossy().into_owned())
                        .unwrap_or_default()
                };
                asked.folder = text(first.parent().map(|p| p.as_os_str()));
                asked.name = text(first.file_name());
            }
            // It stays open with the names filled in, so the user sees why
            // (one file only, a missing file…).
            _ => return restore(dlg),
        }
    }
    // The program was locked by its dialog until now, so Windows may have
    // put another window in front.
    if !alive(dlg) {
        super::helpers::to_front(back.0 as isize);
    }
}

/// Only wakes the helper's loop, which looks at the front window itself.
unsafe extern "system" fn front_changed(
    _: HWINEVENTHOOK,
    _: u32,
    _: HWND,
    _: i32,
    _: i32,
    _: u32,
    _: u32,
) {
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
    // SAFETY: an out-of-context hook: Windows posts to this thread, nothing
    // is loaded anywhere. The callback is a plain function.
    let hook = unsafe {
        SetWinEventHook(
            EVENT_SYSTEM_FOREGROUND,
            EVENT_SYSTEM_FOREGROUND,
            None,
            Some(front_changed),
            0,
            0,
            WINEVENT_OUTOFCONTEXT,
        )
    };
    /// Dialogs being answered: they are hidden, so the helper has to stay.
    static BUSY: AtomicUsize = AtomicUsize::new(0);
    let mut seen: HashSet<isize> = HashSet::new();
    let mut last_check = Instant::now();
    let mut before = HWND::default();
    // The window in front, and since when.
    let mut front = (0isize, Instant::now());
    loop {
        // A new dialog needs a moment before its parts can be recognised.
        let fresh = front.1.elapsed() < Duration::from_millis(1500);
        let dialog = class_of(HWND(front.0 as *mut _)) == "#32770";
        let _ = wait_hotkey(match (dialog && !seen.contains(&front.0), fresh) {
            (true, true) => 15,
            (true, false) => 300,
            // The event tells us; this is only in case one gets lost.
            _ if hook.is_invalid() => 150,
            _ => 1000,
        });
        if last_check.elapsed() > Duration::from_secs(3) {
            last_check = Instant::now();
            if BUSY.load(SeqCst) == 0 && (!is_enabled() || watch.replaced()) {
                break;
            }
            seen.retain(|&h| alive(HWND(h as *mut _)));
        }
        // SAFETY: plain window query.
        let fg = unsafe { GetForegroundWindow() };
        if fg.0 as isize != front.0 {
            front = (fg.0 as isize, Instant::now());
        }
        if fg.is_invalid() || seen.contains(&(fg.0 as isize)) {
            continue;
        }
        let Some(kind) = file_dialog(fg) else {
            // The program's own window, also when a menu of it is in front.
            // SAFETY: plain window query.
            before = unsafe { GetAncestor(fg, GA_ROOTOWNER) };
            continue;
        };
        seen.insert(fg.0 as isize);
        // Shift held: the user wants the Windows dialog this time.
        // SAFETY: reads the key state, no pointers.
        if unsafe { GetAsyncKeyState(VK_SHIFT) } as u16 & 0x8000 != 0 {
            continue;
        }
        // On its own thread: another program may ask in the meantime.
        let (dlg, back) = (fg.0 as isize, before.0 as isize);
        let exe = current_program(&me);
        BUSY.fetch_add(1, SeqCst);
        let started = std::thread::Builder::new().spawn(move || {
            take_over(HWND(dlg as *mut _), kind, &exe, HWND(back as *mut _));
            BUSY.fetch_sub(1, SeqCst);
        });
        if started.is_err() {
            BUSY.fetch_sub(1, SeqCst);
        }
    }
    // SAFETY: undoes the hook above.
    unsafe {
        let _ = UnhookWinEvent(hook);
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
    fn kinds_of_dialogs() {
        let k = |id, label| dialog_kind(id, label, false);
        assert_eq!(k(0x47C, "attach"), Some(Kind::Open), "renamed button");
        assert_eq!(k(0x480, "open"), Some(Kind::Open), "old-style dialog");
        assert_eq!(k(0x47C, "save"), Some(Kind::Save), "old-style Save");
        assert_eq!(k(SAVE_BOX, "export"), Some(Kind::Save));
        assert_eq!(k(0x480, "select folder"), Some(Kind::Folder));
        assert_eq!(k(0x480, "ordner auswählen"), Some(Kind::Folder));
        assert_eq!(dialog_kind(0x480, "choose", true), Some(Kind::Folder));
        assert_eq!(k(0x480, "ok"), None);
        assert_eq!(k(0x47C, ""), None, "not allowed to look inside");
    }

    #[test]
    fn address_bars() {
        let known = [PathBuf::from(r"C:\Users\a\Downloads")];
        let f = |t| folder_from_address(t, &known);
        assert_eq!(f(r"Address: D:\x y"), Some(PathBuf::from(r"D:\x y")));
        assert_eq!(f(r"Adresse: D:\x"), Some(PathBuf::from(r"D:\x")));
        assert_eq!(f("Address: Downloads"), Some(known[0].clone()));
        assert_eq!(f("Address: This PC"), None);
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
