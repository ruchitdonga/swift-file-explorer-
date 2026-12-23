//! Opt-in "make Swift the default file manager" (per user, HKCU only).
//! Called only from the Settings toggle, after the user clicks it.
//! Every key touched is listed in `KEYS` (and in the README).

use winreg::RegKey;
use winreg::enums::HKEY_CURRENT_USER;

const VERB: &str = "SwiftOpen";
const BACKUP: &str = r"Software\Swift\Backup";

/// Folder types whose default "open" verb Swift takes over.
const TYPES: [&str; 2] = ["Directory", "Drive"];

/// Every registry key this module creates or changes (all under HKCU).
pub const KEYS: [&str; 7] = [
    r"HKCU\Software\Classes\Directory\shell  (default value = SwiftOpen)",
    r"HKCU\Software\Classes\Directory\shell\SwiftOpen",
    r"HKCU\Software\Classes\Directory\shell\SwiftOpen\command",
    r"HKCU\Software\Classes\Drive\shell  (default value = SwiftOpen)",
    r"HKCU\Software\Classes\Drive\shell\SwiftOpen",
    r"HKCU\Software\Classes\Drive\shell\SwiftOpen\command",
    r"HKCU\Software\Swift\Backup  (previous default values, removed on disable)",
];

fn shell_key(t: &str) -> String {
    format!(r"Software\Classes\{t}\shell")
}

pub fn is_enabled() -> bool {
    let hkcu = RegKey::predef(HKEY_CURRENT_USER);
    TYPES.iter().all(|t| {
        hkcu.open_subkey(shell_key(t))
            .and_then(|k| k.get_value::<String, _>(""))
            .is_ok_and(|v| v == VERB)
    })
}

/// Register `exe` as the handler for opening folders and drives.
pub fn enable(exe: &std::path::Path) -> std::io::Result<()> {
    let hkcu = RegKey::predef(HKEY_CURRENT_USER);
    let (backup, _) = hkcu.create_subkey(BACKUP)?;
    let cmd = format!("\"{}\" \"%1\"", exe.display());
    for t in TYPES {
        let (shell, _) = hkcu.create_subkey(shell_key(t))?;
        // Remember what was there so disabling restores it exactly.
        let prev: String = shell.get_value("").unwrap_or_default();
        if prev != VERB && backup.get_value::<String, _>(t).is_err() {
            backup.set_value(t, &prev)?;
        }
        let (verb, _) = shell.create_subkey(VERB)?;
        verb.set_value("", &"Open in Swift")?;
        let (command, _) = verb.create_subkey("command")?;
        command.set_value("", &cmd)?;
        shell.set_value("", &VERB)?;
    }
    Ok(())
}

/// Undo `enable`: restore previous defaults and delete Swift's keys.
pub fn disable() -> std::io::Result<()> {
    let hkcu = RegKey::predef(HKEY_CURRENT_USER);
    let backup = hkcu.open_subkey(BACKUP).ok();
    for t in TYPES {
        let Ok(shell) = hkcu.open_subkey_with_flags(shell_key(t), winreg::enums::KEY_ALL_ACCESS)
        else {
            continue;
        };
        let prev: Option<String> = backup.as_ref().and_then(|b| b.get_value(t).ok());
        match prev {
            Some(p) if !p.is_empty() => shell.set_value("", &p)?,
            _ => {
                let _ = shell.delete_value("");
            }
        }
        // Keep the verb when the user also wants "Open in Swift" in menus.
        if !menu_entry_enabled() {
            let _ = shell.delete_subkey_all(VERB);
        }
    }
    let _ = hkcu.delete_subkey_all(BACKUP);
    Ok(())
}

// ---------------------------------------------------------------------------
// "Open in Swift" in Explorer's right-click menu (without becoming default).

/// Marks that the user asked for the menu entry, so turning the default
/// file manager off keeps it.
const MENU_FLAG: &str = r"Software\Swift";
const MENU_VALUE: &str = "OpenInSwiftMenu";
const BACKGROUND: &str = r"Software\Classes\Directory\Background\shell\SwiftOpen";

pub const MENU_KEYS: [&str; 4] = [
    r"HKCU\Software\Classes\Directory\shell\SwiftOpen (+ \command)",
    r"HKCU\Software\Classes\Drive\shell\SwiftOpen (+ \command)",
    r"HKCU\Software\Classes\Directory\Background\shell\SwiftOpen (+ \command)",
    r"HKCU\Software\Swift  (value OpenInSwiftMenu = 1)",
];

pub fn menu_entry_enabled() -> bool {
    RegKey::predef(HKEY_CURRENT_USER)
        .open_subkey(MENU_FLAG)
        .and_then(|k| k.get_value::<u32, _>(MENU_VALUE))
        .is_ok_and(|v| v == 1)
}

pub fn set_menu_entry(exe: &std::path::Path, on: bool) -> std::io::Result<()> {
    let hkcu = RegKey::predef(HKEY_CURRENT_USER);
    if on {
        let cmd = format!("\"{}\" \"%1\"", exe.display());
        for t in TYPES {
            let (verb, _) = hkcu.create_subkey(format!(r"{}\{VERB}", shell_key(t)))?;
            verb.set_value("", &"Open in Swift")?;
            verb.set_value("Icon", &format!("\"{}\",0", exe.display()))?;
            let (c, _) = verb.create_subkey("command")?;
            c.set_value("", &cmd)?;
        }
        // Right-click on empty space inside a folder: open that folder.
        let (bg, _) = hkcu.create_subkey(BACKGROUND)?;
        bg.set_value("", &"Open in Swift")?;
        bg.set_value("Icon", &format!("\"{}\",0", exe.display()))?;
        let (c, _) = bg.create_subkey("command")?;
        c.set_value("", &format!("\"{}\" \"%V\"", exe.display()))?;
        let (flag, _) = hkcu.create_subkey(MENU_FLAG)?;
        flag.set_value(MENU_VALUE, &1u32)?;
    } else {
        if let Ok(flag) = hkcu.open_subkey_with_flags(MENU_FLAG, winreg::enums::KEY_ALL_ACCESS) {
            let _ = flag.delete_value(MENU_VALUE);
        }
        let _ = hkcu.delete_subkey_all(BACKGROUND);
        // The folder/drive verbs also serve "default file manager".
        if !is_enabled() {
            for t in TYPES {
                let _ = hkcu.delete_subkey_all(format!(r"{}\{VERB}", shell_key(t)));
            }
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Win+E opens Swift. Win+E runs the "opennewwindow" verb of File Explorer's
// start page: Quick access (Windows 10), Home or This PC (Windows 11,
// depending on "Open File Explorer to"). A per-user override of that verb
// on all three is how other Explorer replacements do it. Turning it off
// deletes only those verbs (and keys Swift created), restoring Explorer.

const WIN_E_CLSIDS: [&str; 3] = [
    "{52205fd8-5dfb-447d-801a-d0b52f2e83e1}", // Quick access
    "{f874310e-b6b7-47dc-bc84-b9e6b38f5903}", // Home (Windows 11)
    "{20d04fe0-3aea-1069-a2d8-08002b30309d}", // This PC
];

pub const WIN_E_KEYS: [&str; 6] = [
    r"HKCU\Software\Classes\CLSID\{52205fd8-5dfb-447d-801a-d0b52f2e83e1}\shell\opennewwindow\command",
    r"HKCU\Software\Classes\CLSID\{f874310e-b6b7-47dc-bc84-b9e6b38f5903}\shell\opennewwindow\command",
    r"HKCU\Software\Classes\CLSID\{20d04fe0-3aea-1069-a2d8-08002b30309d}\shell\opennewwindow\command",
    r"HKCU\Software\Microsoft\Windows\CurrentVersion\Explorer\Advanced  (value DisabledHotkeys: adds E)",
    r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run  (value SwiftWinE: swift.exe --win-e-agent)",
    r"HKCU\Software\Swift  (value WinEHotkeyAdded: remembers that Swift added the E)",
];

const ADVANCED: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer\Advanced";
const RUN: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const RUN_VALUE: &str = "SwiftWinE";
const ADDED_E: &str = "WinEHotkeyAdded";

// ---------------------------------------------------------------------------
// "Open folders from other apps in Swift": a sign-in helper that catches new
// File Explorer windows (see explorer_catch.rs). One registry value only.

const CATCH_VALUE: &str = "SwiftExplorerCatch";

pub const CATCH_KEYS: [&str; 1] = [
    r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run  (value SwiftExplorerCatch: swift.exe --explorer-agent)",
];

/// The helper keeps running while its sign-in entry exists.
pub fn explorer_catch_wanted() -> bool {
    RegKey::predef(HKEY_CURRENT_USER)
        .open_subkey(RUN)
        .and_then(|k| k.get_value::<String, _>(CATCH_VALUE))
        .is_ok_and(|v| v.contains("--explorer-agent"))
}

/// Turn the helper on (sign-in entry + start it now) or off (remove the
/// entry; the helper sees that within 5 seconds and quits). Only on click.
pub fn set_explorer_catch(exe: &std::path::Path, on: bool) -> std::io::Result<()> {
    let hkcu = RegKey::predef(HKEY_CURRENT_USER);
    if on {
        let (run, _) = hkcu.create_subkey(RUN)?;
        run.set_value(
            CATCH_VALUE,
            &format!("\"{}\" --explorer-agent", exe.display()),
        )?;
        let _ = std::process::Command::new(exe)
            .arg("--explorer-agent")
            .spawn();
    } else if let Ok(run) = hkcu.open_subkey_with_flags(RUN, winreg::enums::KEY_ALL_ACCESS) {
        let _ = run.delete_value(CATCH_VALUE);
    }
    Ok(())
}

/// The Win+E agent keeps running while its sign-in entry exists.
pub fn win_e_agent_wanted() -> bool {
    RegKey::predef(HKEY_CURRENT_USER)
        .open_subkey(RUN)
        .and_then(|k| k.get_value::<String, _>(RUN_VALUE))
        .is_ok_and(|v| v.contains("--win-e-agent"))
}

/// Ask Explorer to leave Win+E alone (takes effect when Explorer restarts),
/// so Swift's agent can register it. Leaves a value it can't read alone.
fn disable_explorer_win_e(hkcu: &RegKey) -> std::io::Result<()> {
    let (k, _) = hkcu.create_subkey(ADVANCED)?;
    let cur = match k.get_value::<String, _>("DisabledHotkeys") {
        Ok(v) => v,
        Err(_) if k.get_raw_value("DisabledHotkeys").is_err() => String::new(),
        Err(_) => return Ok(()), // some other type: not ours to change
    };
    if !cur.contains(['E', 'e']) {
        k.set_value("DisabledHotkeys", &format!("{cur}E"))?;
        let (s, _) = hkcu.create_subkey(MENU_FLAG)?;
        s.set_value(ADDED_E, &1u32)?;
    }
    Ok(())
}

/// Undo `disable_explorer_win_e`, only if Swift added the E.
fn restore_explorer_win_e(hkcu: &RegKey) {
    let Ok(flag) = hkcu.open_subkey_with_flags(MENU_FLAG, winreg::enums::KEY_ALL_ACCESS) else {
        return;
    };
    if flag.get_value::<u32, _>(ADDED_E).is_err() {
        return;
    }
    if let Ok(k) = hkcu.open_subkey_with_flags(ADVANCED, winreg::enums::KEY_ALL_ACCESS)
        && let Ok(cur) = k.get_value::<String, _>("DisabledHotkeys")
    {
        let rest = cur.replacen('E', "", 1);
        let _ = if rest.is_empty() {
            k.delete_value("DisabledHotkeys")
        } else {
            k.set_value("DisabledHotkeys", &rest)
        };
    }
    let _ = flag.delete_value(ADDED_E);
}

/// Restart Explorer so it lets go of Win+E (closes open Explorer windows).
/// Runs on a worker thread; only after the user clicks the button.
pub fn restart_explorer() {
    use std::os::windows::process::CommandExt;
    use std::process::Command;
    const NO_WINDOW: u32 = 0x0800_0000;
    let _ = Command::new("taskkill")
        .args(["/f", "/im", "explorer.exe"])
        .creation_flags(NO_WINDOW)
        .status();
    // Windows usually brings the shell back by itself; start it if not.
    std::thread::sleep(std::time::Duration::from_secs(3));
    let running = Command::new("tasklist")
        .args(["/fi", "imagename eq explorer.exe", "/nh"])
        .creation_flags(NO_WINDOW)
        .output()
        .is_ok_and(|o| {
            String::from_utf8_lossy(&o.stdout)
                .to_ascii_lowercase()
                .contains("explorer.exe")
        });
    if !running {
        let _ = Command::new("explorer.exe").spawn();
    }
}

fn verb_key(clsid: &str) -> String {
    format!(r"Software\Classes\CLSID\{clsid}\shell\opennewwindow")
}

fn ours(clsid: &str) -> bool {
    RegKey::predef(HKEY_CURRENT_USER)
        .open_subkey(format!(r"{}\command", verb_key(clsid)))
        .and_then(|k| k.get_value::<String, _>(""))
        .is_ok_and(|v| v.to_ascii_lowercase().contains("swift"))
}

pub fn win_e_enabled() -> bool {
    WIN_E_CLSIDS.iter().any(|c| ours(c)) || win_e_agent_wanted()
}

/// Delete `path` if it has no subkeys and no values (cleans up keys Swift
/// created without touching ones that hold something else).
fn delete_if_empty(hkcu: &RegKey, path: &str) {
    if let Ok(k) = hkcu.open_subkey(path)
        && k.enum_keys().next().is_none()
        && k.enum_values().next().is_none()
    {
        drop(k);
        let _ = hkcu.delete_subkey(path);
    }
}

pub fn set_win_e(exe: &std::path::Path, on: bool) -> std::io::Result<()> {
    let hkcu = RegKey::predef(HKEY_CURRENT_USER);
    if on {
        // Never overwrite another app's Win+E handler.
        for c in WIN_E_CLSIDS {
            if hkcu
                .open_subkey(format!(r"{}\command", verb_key(c)))
                .is_ok()
                && !ours(c)
            {
                return Err(std::io::Error::other(
                    "another app already handles Win+E; turn it off there first",
                ));
            }
        }
        for c in WIN_E_CLSIDS {
            let (k, _) = hkcu.create_subkey(format!(r"{}\command", verb_key(c)))?;
            k.set_value("", &format!("\"{}\"", exe.display()))?;
            k.set_value("DelegateExecute", &"")?;
        }
        // Newer Windows 11 builds handle Win+E inside Explorer and skip the
        // verbs above, so Swift also takes the hotkey itself: a small
        // windowless agent started at sign-in.
        disable_explorer_win_e(&hkcu)?;
        let (run, _) = hkcu.create_subkey(RUN)?;
        run.set_value(RUN_VALUE, &format!("\"{}\" --win-e-agent", exe.display()))?;
        let _ = std::process::Command::new(exe).arg("--win-e-agent").spawn();
    } else {
        if win_e_agent_wanted()
            && let Ok(run) = hkcu.open_subkey_with_flags(RUN, winreg::enums::KEY_ALL_ACCESS)
        {
            // The agent sees this within 5 seconds and quits.
            let _ = run.delete_value(RUN_VALUE);
        }
        restore_explorer_win_e(&hkcu);
        for c in WIN_E_CLSIDS {
            if ours(c) {
                let _ = hkcu.delete_subkey_all(verb_key(c));
                delete_if_empty(&hkcu, &format!(r"Software\Classes\CLSID\{c}\shell"));
                delete_if_empty(&hkcu, &format!(r"Software\Classes\CLSID\{c}"));
            }
        }
    }
    Ok(())
}
