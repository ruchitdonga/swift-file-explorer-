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
        let _ = shell.delete_subkey_all(VERB);
    }
    let _ = hkcu.delete_subkey_all(BACKUP);
    Ok(())
}
