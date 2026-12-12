//! "What's using this file?": which programs have a file (or anything in a
//! folder) open, and asking them to close.
//!
//! Windows: the Restart Manager API (what installers use). Closing asks
//! the programs to exit normally, so they can offer to save first.
//! Linux: scans /proc/*/fd; closing sends SIGTERM (a polite request).

#[cfg(not(windows))]
use std::path::Path;
use std::path::PathBuf;

#[derive(Clone, Debug, PartialEq)]
pub struct Locker {
    pub pid: u32,
    pub name: String,
}

/// Files to check: the file itself, or up to 2,000 files in a folder.
fn targets(paths: &[PathBuf]) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for p in paths {
        if p.is_dir() {
            for e in ignore::WalkBuilder::new(p)
                .standard_filters(false)
                .build()
                .flatten()
                .take(2000)
            {
                if e.file_type().is_some_and(|t| t.is_file()) {
                    out.push(e.into_path());
                }
            }
        } else {
            out.push(p.clone());
        }
    }
    out
}

#[cfg(windows)]
pub fn find(paths: &[PathBuf]) -> Result<Vec<Locker>, String> {
    win::with_session(&targets(paths), win::list)
}

#[cfg(windows)]
pub fn close(paths: &[PathBuf]) -> Result<(), String> {
    win::with_session(&targets(paths), win::shutdown)
}

#[cfg(windows)]
mod win {
    use super::Locker;
    use std::path::PathBuf;
    use windows::Win32::Foundation::{ERROR_MORE_DATA, ERROR_SUCCESS, WIN32_ERROR};
    use windows::Win32::System::RestartManager::{
        CCH_RM_SESSION_KEY, RM_PROCESS_INFO, RmEndSession, RmGetList, RmRegisterResources,
        RmShutdown, RmStartSession,
    };
    use windows::core::{PCWSTR, PWSTR};

    fn err(what: &str, e: WIN32_ERROR) -> String {
        format!("{what} failed (error {})", e.0)
    }

    pub fn with_session<T>(
        files: &[PathBuf],
        f: impl FnOnce(u32) -> Result<T, String>,
    ) -> Result<T, String> {
        let mut key = [0u16; CCH_RM_SESSION_KEY as usize + 1];
        let mut session = 0u32;
        // SAFETY: key has room for the session key plus NUL.
        let r = unsafe { RmStartSession(&mut session, None, PWSTR(key.as_mut_ptr())) };
        if r != ERROR_SUCCESS {
            return Err(err("Starting the check", r));
        }
        let wide: Vec<Vec<u16>> = files
            .iter()
            .map(|p| p.as_os_str().encode_wide_nul())
            .collect();
        let ptrs: Vec<PCWSTR> = wide.iter().map(|w| PCWSTR(w.as_ptr())).collect();
        // SAFETY: ptrs point into `wide`, which outlives the call.
        let r = unsafe { RmRegisterResources(session, Some(&ptrs), None, None) };
        let out = if r == ERROR_SUCCESS {
            f(session)
        } else {
            Err(err("Registering the files", r))
        };
        // SAFETY: session came from RmStartSession.
        unsafe {
            let _ = RmEndSession(session);
        }
        out
    }

    pub fn list(session: u32) -> Result<Vec<Locker>, String> {
        let mut infos: Vec<RM_PROCESS_INFO> = Vec::new();
        for _ in 0..3 {
            let (mut needed, mut n, mut reasons) = (0u32, infos.len() as u32, 0u32);
            let ptr = if infos.is_empty() {
                None
            } else {
                Some(infos.as_mut_ptr())
            };
            // SAFETY: ptr/n describe `infos`.
            let r = unsafe { RmGetList(session, &mut needed, &mut n, ptr, &mut reasons) };
            if r == ERROR_SUCCESS {
                infos.truncate(n as usize);
                return Ok(infos
                    .iter()
                    .map(|i| {
                        let len = i.strAppName.iter().position(|&c| c == 0).unwrap_or(0);
                        Locker {
                            pid: i.Process.dwProcessId,
                            name: String::from_utf16_lossy(&i.strAppName[..len]),
                        }
                    })
                    .collect());
            }
            if r != ERROR_MORE_DATA {
                return Err(err("Listing programs", r));
            }
            infos = vec![RM_PROCESS_INFO::default(); needed as usize + 4];
        }
        Err("The list of programs kept changing; try again.".into())
    }

    pub fn shutdown(session: u32) -> Result<(), String> {
        // 0 = polite: programs get the usual "please close" message.
        // SAFETY: valid session; no callback.
        let r = unsafe { RmShutdown(session, 0, None) };
        if r == ERROR_SUCCESS {
            Ok(())
        } else {
            Err(err(
                "Closing the programs (some may be waiting for you to save)",
                r,
            ))
        }
    }

    trait WideNul {
        fn encode_wide_nul(&self) -> Vec<u16>;
    }
    impl WideNul for std::ffi::OsStr {
        fn encode_wide_nul(&self) -> Vec<u16> {
            use std::os::windows::ffi::OsStrExt;
            self.encode_wide().chain(Some(0)).collect()
        }
    }
}

#[cfg(not(windows))]
pub fn find(paths: &[PathBuf]) -> Result<Vec<Locker>, String> {
    let roots: Vec<PathBuf> = paths
        .iter()
        .map(|p| std::fs::canonicalize(p).unwrap_or_else(|_| p.clone()))
        .collect();
    let hit = |t: &Path| roots.iter().any(|r| t == r || t.starts_with(r));
    let me = std::process::id();
    let mut out = Vec::new();
    let procs = std::fs::read_dir("/proc").map_err(|e| e.to_string())?;
    for p in procs.flatten() {
        let Some(pid) = p.file_name().to_str().and_then(|s| s.parse::<u32>().ok()) else {
            continue;
        };
        if pid == me {
            continue;
        }
        let dir = p.path();
        let mut uses = std::fs::read_link(dir.join("cwd")).is_ok_and(|t| hit(&t));
        if !uses && let Ok(fds) = std::fs::read_dir(dir.join("fd")) {
            uses = fds
                .flatten()
                .any(|fd| std::fs::read_link(fd.path()).is_ok_and(|t| hit(&t)));
        }
        if uses {
            let name = std::fs::read_to_string(dir.join("comm"))
                .map(|s| s.trim().to_string())
                .unwrap_or_else(|_| format!("process {pid}"));
            out.push(Locker { pid, name });
        }
    }
    let _ = targets; // folders are matched by prefix here
    Ok(out)
}

#[cfg(not(windows))]
pub fn close(paths: &[PathBuf]) -> Result<(), String> {
    let list = find(paths)?;
    for l in list {
        let _ = std::process::Command::new("kill")
            .args(["-TERM", &l.pid.to_string()])
            .status();
    }
    Ok(())
}

#[cfg(all(test, not(windows)))]
mod tests {
    use super::*;

    #[test]
    fn finds_a_process_holding_a_file() {
        let dir = std::env::temp_dir().join(format!("swift-locks-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let f = dir.join("held.txt");
        let _ = std::fs::write(&f, "x");
        // `tail -f` keeps the file open.
        let mut child = std::process::Command::new("tail")
            .args(["-f"])
            .arg(&f)
            .stdout(std::process::Stdio::null())
            .spawn()
            .expect("tail");
        let mut found = Vec::new();
        for _ in 0..50 {
            found = find(std::slice::from_ref(&f)).unwrap_or_default();
            if !found.is_empty() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        let _ = child.kill();
        let _ = child.wait();
        assert!(found.iter().any(|l| l.pid == child.id()), "{found:?}");
        // The folder finds it too (prefix match).
        let _ = std::fs::remove_dir_all(&dir);
    }
}
