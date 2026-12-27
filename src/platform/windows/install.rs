//! Per-user install (no admin): copy swift.exe to
//! %LOCALAPPDATA%\Programs\Swift, add Start menu (and optional desktop)
//! shortcuts, and an entry in Settings › Apps so it uninstalls like any app.
//! Runs only when the user clicks Install / Uninstall. Every registry key is
//! in `KEYS` and the README.

use std::path::{Path, PathBuf};
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance, IPersistFile};
use windows::Win32::UI::Shell::{IShellLinkW, ShellLink};
use windows::core::{HSTRING, Interface, PCWSTR};
use winreg::RegKey;
use winreg::enums::HKEY_CURRENT_USER;

const UNINSTALL: &str = r"Software\Microsoft\Windows\CurrentVersion\Uninstall\Swift";

pub const KEYS: [&str; 1] = [r"HKCU\Software\Microsoft\Windows\CurrentVersion\Uninstall\Swift"];

pub fn install_dir() -> Option<PathBuf> {
    std::env::var_os("LOCALAPPDATA").map(|d| PathBuf::from(d).join("Programs").join("Swift"))
}

fn start_menu_link() -> Option<PathBuf> {
    std::env::var_os("APPDATA").map(|d| {
        PathBuf::from(d)
            .join(r"Microsoft\Windows\Start Menu\Programs")
            .join("Swift.lnk")
    })
}

fn desktop_link() -> Option<PathBuf> {
    directories::UserDirs::new()
        .and_then(|u| u.desktop_dir().map(Path::to_path_buf))
        .map(|d| d.join("Swift.lnk"))
}

/// Is this process the installed copy?
pub fn running_installed() -> bool {
    match (std::env::current_exe(), install_dir()) {
        (Ok(exe), Some(dir)) => exe
            .parent()
            .is_some_and(|p| crate::fs::paths::same_path(p, &dir)),
        _ => false,
    }
}

pub fn is_installed() -> bool {
    RegKey::predef(HKEY_CURRENT_USER)
        .open_subkey(UNINSTALL)
        .is_ok()
}

/// Version of the installed copy (from its Settings › Apps entry).
pub fn installed_version() -> Option<String> {
    RegKey::predef(HKEY_CURRENT_USER)
        .open_subkey(UNINSTALL)
        .ok()?
        .get_value::<String, _>("DisplayVersion")
        .ok()
}

pub fn shortcut(link: &Path, target: &Path) -> std::io::Result<()> {
    // SAFETY: COM calls on this thread; strings live across each call.
    unsafe {
        crate::platform::windows::shell::com_init();
        let l: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)
            .map_err(|e| std::io::Error::other(e.to_string()))?;
        let t = HSTRING::from(target.as_os_str());
        l.SetPath(PCWSTR(t.as_ptr()))
            .map_err(std::io::Error::other)?;
        if let Some(dir) = target.parent() {
            let d = HSTRING::from(dir.as_os_str());
            let _ = l.SetWorkingDirectory(PCWSTR(d.as_ptr()));
        }
        let _ = l.SetIconLocation(PCWSTR(t.as_ptr()), 0);
        let desc = HSTRING::from("Swift: a fast file explorer");
        let _ = l.SetDescription(PCWSTR(desc.as_ptr()));
        let f: IPersistFile = l.cast().map_err(std::io::Error::other)?;
        let p = HSTRING::from(link.as_os_str());
        f.Save(PCWSTR(p.as_ptr()), true)
            .map_err(std::io::Error::other)
    }
}

/// Install the running executable. Returns the installed exe path.
pub fn install(desktop: bool) -> std::io::Result<PathBuf> {
    let dir = install_dir().ok_or_else(|| std::io::Error::other("LOCALAPPDATA is not set"))?;
    std::fs::create_dir_all(&dir)?;
    let exe = dir.join("swift.exe");
    let cur = std::env::current_exe()?;
    if !crate::fs::paths::same_path(&cur, &exe) {
        // An older installed copy may be running; move it aside first.
        if exe.exists() {
            let old = dir.join("swift.exe.old");
            super::helpers::stop_stale(&old);
            let _ = std::fs::remove_file(&old);
            let _ = std::fs::rename(&exe, &old);
        }
        if let Err(e) = std::fs::copy(&cur, &exe) {
            // Put the version that was there back.
            let old = dir.join("swift.exe.old");
            if old.exists() {
                let _ = std::fs::remove_file(&exe);
                let _ = std::fs::rename(&old, &exe);
            }
            return Err(e);
        }
    }
    if let Some(l) = start_menu_link() {
        shortcut(&l, &exe)?;
    }
    if desktop && let Some(l) = desktop_link() {
        shortcut(&l, &exe)?;
    }
    let size_kb = std::fs::metadata(&exe)
        .map(|m| (m.len() / 1024) as u32)
        .unwrap_or(0);
    let (k, _) = RegKey::predef(HKEY_CURRENT_USER).create_subkey(UNINSTALL)?;
    let quoted = format!("\"{}\"", exe.display());
    k.set_value("DisplayName", &"Swift")?;
    k.set_value("DisplayVersion", &env!("CARGO_PKG_VERSION"))?;
    k.set_value("Publisher", &"ruchitdonga")?;
    k.set_value("DisplayIcon", &format!("{},0", exe.display()))?;
    k.set_value("InstallLocation", &dir.display().to_string())?;
    k.set_value("UninstallString", &format!("{quoted} --uninstall"))?;
    k.set_value("NoModify", &1u32)?;
    k.set_value("NoRepair", &1u32)?;
    k.set_value("EstimatedSize", &size_kb)?;
    // Point opt-in integrations at the installed copy.
    use super::default_fm as fm;
    if fm::is_enabled() {
        fm::enable(&exe)?;
    }
    if fm::menu_entry_enabled() {
        fm::set_menu_entry(&exe, true)?;
    }
    if fm::win_e_enabled() {
        fm::set_win_e(&exe, true)?;
    }
    if super::dialogs::is_enabled() {
        super::dialogs::set_enabled(&exe, true)?;
    }
    if fm::explorer_catch_wanted() {
        fm::set_explorer_catch(&exe, true)?;
    }
    if let Some(key) = super::quick::wanted() {
        super::quick::set(&exe, Some(key))?;
    }
    if crate::picker::is_installed() {
        crate::picker::install(&exe)?;
    }
    Ok(exe)
}

/// Undo `install` (settings are kept). Deletes the program folder after
/// this process exits.
pub fn uninstall() -> std::io::Result<()> {
    use super::default_fm as fm;
    let _ = fm::disable();
    let exe = std::env::current_exe()?;
    let _ = fm::set_menu_entry(&exe, false);
    let _ = fm::set_win_e(&exe, false);
    let _ = super::dialogs::set_enabled(&exe, false);
    let _ = fm::set_explorer_catch(&exe, false);
    let _ = super::quick::set(&exe, None);
    crate::picker::uninstall();
    crate::thumbstore::clear();
    for l in [start_menu_link(), desktop_link()].into_iter().flatten() {
        let _ = std::fs::remove_file(l);
    }
    let _ = RegKey::predef(HKEY_CURRENT_USER).delete_subkey_all(UNINSTALL);
    if let Some(dir) = install_dir()
        && dir.is_dir()
    {
        // The running exe can't delete itself: a hidden cmd waits a moment,
        // then removes the folder (after the Win+E agent has quit, ≤5 s).
        use std::os::windows::process::CommandExt;
        let cmd = format!(
            "/C \"ping 127.0.0.1 -n 8 >nul & rmdir /s /q \"{}\"\"",
            dir.display()
        );
        let _ = std::process::Command::new("cmd")
            .raw_arg(&cmd) // as written: cmd doesn't know \" escapes
            .current_dir(std::env::temp_dir()) // not the folder that goes
            .creation_flags(0x0800_0000)
            .spawn();
    }
    Ok(())
}

/// `swift.exe --uninstall` (from Settings › Apps): confirm, uninstall.
pub fn uninstall_from_cli() {
    use windows::Win32::UI::WindowsAndMessaging::{
        IDYES, MB_ICONQUESTION, MB_OK, MB_SETFOREGROUND, MB_TOPMOST, MB_YESNO, MessageBoxW,
    };
    let title = HSTRING::from("Uninstall Swift");
    let ask = HSTRING::from(
        "Remove Swift, its Start menu shortcut and its Windows integrations?\n\nYour Swift settings are kept.",
    );
    // Not behind another window: it would seem that nothing happened.
    let front = MB_SETFOREGROUND | MB_TOPMOST;
    // SAFETY: plain message boxes with valid strings.
    unsafe {
        if MessageBoxW(None, &ask, &title, MB_YESNO | MB_ICONQUESTION | front) != IDYES {
            return;
        }
        let msg = match uninstall() {
            Ok(()) => HSTRING::from("Swift was uninstalled."),
            Err(e) => HSTRING::from(format!("Uninstall failed: {e}")),
        };
        MessageBoxW(None, &msg, &title, MB_OK | front);
    }
}
