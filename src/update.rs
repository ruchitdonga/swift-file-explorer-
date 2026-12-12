//! Self-update from the git checkout Swift was built from.
//!
//! Check: `git fetch`, then compare HEAD with its upstream.
//! Update (only when the user clicks): `git pull --ff-only`, move the
//! running executable aside, `cargo build --release`, then offer a restart.
//! If anything fails, the old executable is put back.

use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

#[derive(Clone, Debug, PartialEq)]
pub enum State {
    Idle,
    Checking,
    UpToDate,
    /// New commits upstream (one-line subjects, newest first).
    Available(Vec<String>),
    /// Update running; the text is the current step.
    Working(String),
    /// Built: restart into this executable.
    Ready(PathBuf),
    Failed(String),
    /// Updating is not possible from this build (with the reason).
    Unavailable(String),
}

/// "1 new change" / "3 new changes".
pub fn changes(n: usize) -> String {
    if n == 1 {
        "1 new change".into()
    } else {
        format!("{n} new changes")
    }
}

impl State {
    pub fn busy(&self) -> bool {
        matches!(self, State::Checking | State::Working(_))
    }
}

/// The folder Swift was compiled from (where Cargo.toml is).
pub fn source_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn command(exe: &Path, dir: &Path) -> Command {
    let mut c = Command::new(exe);
    c.current_dir(dir).stdin(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        c.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    c
}

fn tool(name: &str) -> Option<PathBuf> {
    let mut extra = Vec::new();
    if let Some(h) = directories::BaseDirs::new() {
        extra.push(h.home_dir().join(".cargo").join("bin"));
    }
    if cfg!(windows) {
        extra.push(PathBuf::from(r"C:\Program Files\Git\cmd"));
    }
    crate::platform::which(name, &extra)
}

fn run(exe: &Path, dir: &Path, args: &[&str]) -> Result<String, String> {
    let out = command(exe, dir)
        .args(args)
        .output()
        .map_err(|e| format!("{}: {e}", exe.display()))?;
    if out.status.success() {
        Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
    } else {
        let err = String::from_utf8_lossy(&out.stderr);
        let first = err
            .lines()
            .find(|l| !l.trim().is_empty())
            .unwrap_or("failed");
        Err(format!("git {}: {first}", args.first().unwrap_or(&"")))
    }
}

/// Is updating possible at all? Returns (git, cargo) on success.
fn tools(dir: &Path) -> Result<(PathBuf, PathBuf), String> {
    if !dir.join("Cargo.toml").is_file() {
        return Err(format!(
            "The source folder {} is gone. Rebuild Swift from a git clone to enable updates.",
            dir.display()
        ));
    }
    if !dir.join(".git").exists() {
        return Err(format!(
            "{} is not a git clone (it came from a zip). Clone the repository once and build from there to enable updates.",
            dir.display()
        ));
    }
    let git = tool("git")
        .ok_or("git was not found. Install Git for Windows (git-scm.com) to enable updates.")?;
    let cargo =
        tool("cargo").ok_or("cargo was not found. Install Rust (rustup.rs) to enable updates.")?;
    Ok((git, cargo))
}

/// Fetch and compare. Network: one `git fetch`.
pub fn check(dir: &Path) -> State {
    let (git, _) = match tools(dir) {
        Ok(t) => t,
        Err(e) => return State::Unavailable(e),
    };
    if run(&git, dir, &["rev-parse", "--abbrev-ref", "@{u}"]).is_err() {
        return State::Unavailable(
            "This clone has no remote branch to update from (git clone the GitHub repository to get one).".into(),
        );
    }
    if let Err(e) = run(&git, dir, &["fetch", "--quiet"]) {
        return State::Failed(e);
    }
    match run(&git, dir, &["log", "--format=%s", "HEAD..@{u}"]) {
        Ok(log) if log.is_empty() => State::UpToDate,
        Ok(log) => State::Available(log.lines().take(20).map(str::to_owned).collect()),
        Err(e) => State::Failed(e),
    }
}

/// Where cargo puts the release executable.
pub fn built_exe(dir: &Path) -> PathBuf {
    dir.join("target")
        .join("release")
        .join(if cfg!(windows) { "swift.exe" } else { "swift" })
}

fn aside(exe: &Path) -> PathBuf {
    let mut s = exe.as_os_str().to_owned();
    s.push(".old");
    PathBuf::from(s)
}

/// Delete the executable a previous update moved aside.
pub fn cleanup() {
    if let Ok(exe) = std::env::current_exe() {
        let _ = std::fs::remove_file(aside(&exe));
    }
}

/// Pull and build. `progress` gets short step texts.
pub fn update(dir: &Path, progress: &dyn Fn(String)) -> State {
    let (git, cargo) = match tools(dir) {
        Ok(t) => t,
        Err(e) => return State::Unavailable(e),
    };
    progress("Downloading changes…".into());
    if let Err(e) = run(&git, dir, &["pull", "--ff-only", "--quiet"]) {
        return State::Failed(format!(
            "{e}. If you changed files in {}, commit or undo them first.",
            dir.display()
        ));
    }
    // The running executable is locked on Windows (and busy on Linux):
    // move it aside so cargo can write the new one.
    let target = built_exe(dir);
    let moved = std::env::current_exe()
        .ok()
        .filter(|cur| crate::fs::paths::same_path(cur, &target))
        .and_then(|cur| {
            let old = aside(&cur);
            let _ = std::fs::remove_file(&old);
            std::fs::rename(&cur, &old).ok().map(|_| (cur, old))
        });
    progress("Building… (this takes a few minutes)".into());
    let result = build(&cargo, dir, progress);
    match result {
        Ok(()) if target.is_file() => State::Ready(target),
        Ok(()) => {
            restore(moved);
            State::Failed("The build finished but no executable was produced.".into())
        }
        Err(e) => {
            restore(moved);
            State::Failed(e)
        }
    }
}

fn restore(moved: Option<(PathBuf, PathBuf)>) {
    if let Some((cur, old)) = moved
        && !cur.exists()
    {
        let _ = std::fs::rename(old, cur);
    }
}

fn build(cargo: &Path, dir: &Path, progress: &dyn Fn(String)) -> Result<(), String> {
    let mut child = command(cargo, dir)
        .args(["build", "--release", "--color", "never"])
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("cargo: {e}"))?;
    let mut last_error = String::new();
    if let Some(err) = child.stderr.take() {
        for line in BufReader::new(err).lines().map_while(Result::ok) {
            let l = line.trim();
            if let Some(what) = l.strip_prefix("Compiling ") {
                let name = what.split_whitespace().next().unwrap_or(what);
                progress(format!("Building… {name}"));
            } else if l.starts_with("error") && last_error.is_empty() {
                last_error = l.to_string();
            }
        }
    }
    let status = child.wait().map_err(|e| format!("cargo: {e}"))?;
    if status.success() {
        Ok(())
    } else if last_error.is_empty() {
        Err("The build failed.".into())
    } else {
        Err(format!("The build failed: {last_error}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn aside_name() {
        assert_eq!(
            aside(Path::new("/x/swift"))
                .file_name()
                .and_then(|n| n.to_str()),
            Some("swift.old")
        );
    }

    #[test]
    fn not_a_clone() {
        let d = std::env::temp_dir().join(format!("swift-upd-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&d);
        let _ = std::fs::write(d.join("Cargo.toml"), "[package]\nname=\"x\"\n");
        assert!(matches!(check(&d), State::Unavailable(m) if m.contains("not a git clone")));
        let _ = std::fs::remove_dir_all(&d);
        assert!(matches!(check(&d), State::Unavailable(m) if m.contains("gone")));
    }
}
