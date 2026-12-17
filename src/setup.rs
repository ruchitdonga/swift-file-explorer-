//! Swift Setup: the installer is Swift itself. Started under a name with
//! "setup" in it (the release ships it as `Swift-Setup-<version>.exe`) or
//! with `--setup`, the executable shows a small install window instead of
//! the file explorer. Installing copies it to one fixed place, so there is
//! only ever one Swift: running Setup again (or a newer Setup after a failed
//! auto-update) replaces that copy instead of adding a second one.
//!
//! Windows: `%LOCALAPPDATA%\Programs\Swift\swift.exe`, Start menu, Settings ›
//! Apps (see `platform::windows::install`). Linux: `~/.local/bin/swift` and an
//! app menu entry. Nothing happens until the user clicks Install.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

#[cfg(target_os = "linux")]
use crate::platform::linux::install as backend;
#[cfg(windows)]
use crate::platform::windows::install as backend;

/// Should this process show Setup rather than Swift?
pub fn is_setup_launch(args: &[String]) -> bool {
    args.iter().any(|a| a == "--setup")
        || std::env::current_exe()
            .ok()
            .is_some_and(|e| name_means_setup(&e))
}

/// "Swift-Setup-0.7.1.exe", "swift-setup (1).exe", "SwiftSetup.exe"…
pub fn name_means_setup(exe: &Path) -> bool {
    exe.file_stem()
        .map(|s| s.to_string_lossy().to_lowercase())
        .is_some_and(|s| s.contains("setup"))
}

pub fn install_dir() -> Option<PathBuf> {
    backend::install_dir()
}

/// Version of the copy already installed, if any.
pub fn installed_version() -> Option<String> {
    backend::installed_version()
}

/// What happened to a Swift window that was open.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Running {
    NoneOpen,
    Closed,
    /// An older Swift without the `quit` command: it keeps running on the
    /// old program until the user closes it.
    StillOpen,
}

/// Is a Swift window open?
pub fn swift_running() -> bool {
    crate::ipc::request("ping").is_ok_and(|r| r.contains("\"app\":\"swift\""))
}

/// Ask an open Swift to close (it refuses while copying or converting).
pub fn close_running() -> Result<Running, String> {
    if !swift_running() {
        return Ok(Running::NoneOpen);
    }
    let answer = crate::ipc::request("quit").unwrap_or_default();
    if answer.contains("\"busy\"") {
        return Err(
            "Swift is copying or converting files. Let it finish, then press Install again.".into(),
        );
    }
    if !answer.contains("\"ok\":true") {
        return Ok(Running::StillOpen);
    }
    let t = Instant::now();
    while t.elapsed() < Duration::from_secs(8) {
        std::thread::sleep(Duration::from_millis(150));
        if !swift_running() {
            // Let the process exit after its window closed.
            std::thread::sleep(Duration::from_millis(400));
            return Ok(Running::Closed);
        }
    }
    Ok(Running::StillOpen)
}

/// Close Swift if it's open, then install this executable.
pub fn install(desktop: bool) -> Result<(PathBuf, Running), String> {
    let closed = close_running()?;
    let exe = backend::install(desktop).map_err(|e| format!("Install failed: {e}"))?;
    Ok((exe, closed))
}

/// Start the installed Swift.
pub fn launch(exe: &Path) -> std::io::Result<()> {
    let mut cmd = std::process::Command::new(exe);
    if let Some(d) = exe.parent() {
        cmd.current_dir(d);
    }
    crate::platform::spawn_detached(&mut cmd).map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn setup_names() {
        for n in [
            "Swift-Setup-0.7.1.exe",
            "swift-setup (1).exe",
            "SwiftSetup.exe",
            "Swift Setup",
        ] {
            assert!(name_means_setup(Path::new(n)), "{n}");
        }
        for n in ["swift.exe", "swift-windows-x86_64.exe", "swift"] {
            assert!(!name_means_setup(Path::new(n)), "{n}");
        }
    }
}
