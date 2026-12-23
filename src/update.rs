//! Self-update.
//!
//! Downloaded builds update from GitHub Releases: check the latest
//! release, and on the user's click download the new executable with
//! `curl` (built into Windows 10/11), swap it in and restart.
//!
//! Builds run from a git clone update from the clone instead:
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

/// Windows: end helpers left over from before an update, start missing ones.
#[cfg(windows)]
pub fn refresh_helpers() {
    if let Ok(exe) = std::env::current_exe() {
        crate::platform::windows::helpers::refresh(aside(&exe));
    }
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
            #[cfg(windows)]
            crate::platform::windows::helpers::stop_stale(&old);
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

/// GitHub repository the releases come from.
pub const REPO: &str = "ruchitdonga/swift-file-explorer-";

/// Running from the git clone it was built in? Then update with git.
fn git_mode() -> bool {
    let dir = source_dir();
    dir.join(".git").exists()
        && std::env::current_exe()
            .ok()
            .is_some_and(|e| crate::fs::paths::same_path(&e, &built_exe(&dir)))
}

/// Check for a new version (release or git, whichever applies).
pub fn check_any() -> State {
    if git_mode() {
        check(&source_dir())
    } else {
        release::check()
    }
}

/// Install the new version (only on the user's click).
pub fn update_any(progress: &dyn Fn(String)) -> State {
    if git_mode() {
        update(&source_dir(), progress)
    } else {
        release::update(progress)
    }
}

/// Updating from GitHub releases (not from a git clone)?
pub fn uses_releases() -> bool {
    !git_mode()
}

/// The latest release's page, where Swift-Setup is.
pub fn download_page() -> String {
    format!("https://github.com/{REPO}/releases/latest")
}

/// Where updates come from, for Settings.
pub fn source_label() -> String {
    if git_mode() {
        format!("git clone at {}", source_dir().display())
    } else {
        format!("GitHub releases of {REPO}")
    }
}

pub use release::newer;

mod release {
    use super::{State, aside, command};
    use std::path::{Path, PathBuf};

    /// Name of this platform's file in a release.
    pub fn asset_name() -> &'static str {
        if cfg!(windows) {
            "swift-windows-x86_64.exe"
        } else {
            "swift-linux-x86_64"
        }
    }

    fn curl() -> Option<PathBuf> {
        let mut extra = Vec::new();
        if cfg!(windows) {
            extra.push(PathBuf::from(r"C:\Windows\System32"));
        }
        crate::platform::which("curl", &extra)
    }

    /// What the recent releases offer this platform.
    #[derive(Debug, PartialEq)]
    pub struct Picked {
        /// Newest release that has this platform's file uploaded: (tag, URL).
        pub ready: Option<(String, String)>,
        /// Newest release at all (its files may still be building).
        pub newest: Option<String>,
    }

    /// Picks from GitHub's release list (newest first, drafts and
    /// pre-releases skipped). A release whose build is still running has no
    /// files yet: the one before it is offered instead.
    pub fn pick(json: &str) -> Option<Picked> {
        let v: serde_json::Value = serde_json::from_str(json).ok()?;
        let mut out = Picked {
            ready: None,
            newest: None,
        };
        for r in v.as_array()? {
            if r["draft"].as_bool() == Some(true) || r["prerelease"].as_bool() == Some(true) {
                continue;
            }
            let Some(tag) = r["tag_name"].as_str() else {
                continue;
            };
            if out.newest.as_deref().is_none_or(|n| newer(tag, n)) {
                out.newest = Some(tag.to_string());
            }
            let url = r["assets"].as_array().and_then(|a| {
                a.iter()
                    .filter(|x| x["state"].as_str().is_none_or(|s| s == "uploaded"))
                    .filter_map(|x| x["browser_download_url"].as_str())
                    .find(|u| u.ends_with(asset_name()))
            });
            if let Some(u) = url
                && out.ready.as_ref().is_none_or(|(t, _)| newer(tag, t))
            {
                out.ready = Some((tag.to_string(), u.to_string()));
            }
        }
        Some(out)
    }

    /// "v0.10.1" > "0.9.3"?
    pub fn newer(tag: &str, current: &str) -> bool {
        let parse = |s: &str| -> Vec<u64> {
            s.trim_start_matches(['v', 'V'])
                .split(['.', '-', '+'])
                .map_while(|p| p.parse().ok())
                .collect()
        };
        parse(tag) > parse(current)
    }

    fn latest() -> Result<Picked, String> {
        let curl = curl().ok_or("curl was not found, so Swift can't check for updates.")?;
        let url = format!(
            "https://api.github.com/repos/{}/releases?per_page=10",
            super::REPO
        );
        let dir = std::env::temp_dir();
        let out = command(&curl, &dir)
            .args([
                "-sS",
                "-L",
                "--max-time",
                "20",
                "-H",
                "Accept: application/vnd.github+json",
                "-w",
                "\n%{http_code}",
                &url,
            ])
            .output()
            .map_err(|e| format!("curl: {e}"))?;
        let text = String::from_utf8_lossy(&out.stdout);
        let (body, code) = text.rsplit_once('\n').unwrap_or((&text, ""));
        match code.trim() {
            "200" => pick(body).ok_or_else(|| "GitHub's answer could not be read.".into()),
            "404" => Err("There is no release on GitHub yet.".into()),
            "403" | "429" => Err("GitHub is rate-limiting update checks. Try again later.".into()),
            _ if !out.status.success() => Err(format!(
                "Could not reach GitHub: {}",
                String::from_utf8_lossy(&out.stderr).trim()
            )),
            c => Err(format!("GitHub answered with status {c}.")),
        }
    }

    pub fn check() -> State {
        let current = env!("CARGO_PKG_VERSION");
        match latest() {
            Ok(Picked {
                ready: Some((tag, _)),
                ..
            }) if newer(&tag, current) => State::Available(vec![format!("Swift {tag}")]),
            Ok(Picked {
                newest: Some(tag), ..
            }) if newer(&tag, current) => State::Failed(format!(
                "Swift {tag} is still being built on GitHub. Check again in a few minutes."
            )),
            Ok(_) => State::UpToDate,
            Err(e) => State::Failed(e),
        }
    }

    /// The file starts like an executable for this platform and isn't tiny.
    fn looks_like_exe(p: &Path) -> bool {
        use std::io::Read;
        let big = std::fs::metadata(p).is_ok_and(|m| m.len() > 1_000_000);
        let mut head = [0u8; 4];
        let ok = std::fs::File::open(p)
            .and_then(|mut f| f.read_exact(&mut head))
            .is_ok();
        let magic = if cfg!(windows) {
            head.starts_with(b"MZ")
        } else {
            head == *b"\x7fELF"
        };
        big && ok && magic
    }

    pub fn update(progress: &dyn Fn(String)) -> State {
        let (tag, url) = match latest() {
            Ok(Picked { ready: Some(r), .. }) => r,
            Ok(_) => {
                return State::Failed(format!("No release has a {} file yet.", asset_name()));
            }
            Err(e) => return State::Failed(e),
        };
        let Some(curl) = curl() else {
            return State::Failed("curl was not found.".into());
        };
        let Ok(cur) = std::env::current_exe() else {
            return State::Failed("Could not find Swift's own executable.".into());
        };
        let Some(dir) = cur.parent().map(Path::to_path_buf) else {
            return State::Failed("Could not find Swift's folder.".into());
        };
        let mut new = cur.as_os_str().to_owned();
        new.push(".new");
        let new = PathBuf::from(new);
        progress(format!("Downloading Swift {tag}…"));
        let ok = command(&curl, &dir)
            .args(["-fsSL", "--max-time", "900", "-o"])
            .arg(&new)
            .arg(&url)
            .status()
            .is_ok_and(|s| s.success());
        if !ok || !looks_like_exe(&new) {
            let _ = std::fs::remove_file(&new);
            return State::Failed(format!("Downloading Swift {tag} failed. Try again later."));
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&new, std::fs::Permissions::from_mode(0o755));
        }
        // The running file can be renamed (not overwritten) on Windows.
        let old = aside(&cur);
        #[cfg(windows)]
        crate::platform::windows::helpers::stop_stale(&old);
        let _ = std::fs::remove_file(&old);
        if let Err(e) = std::fs::rename(&cur, &old) {
            let _ = std::fs::remove_file(&new);
            return State::Failed(format!(
                "Could not replace {}: {e}. Is the folder read-only?",
                cur.display()
            ));
        }
        if let Err(e) = std::fs::rename(&new, &cur) {
            let _ = std::fs::rename(&old, &cur);
            let _ = std::fs::remove_file(&new);
            return State::Failed(format!("Could not install the new version: {e}"));
        }
        State::Ready(cur)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn release_still_building_falls_back() {
        let a = release::asset_name();
        let j = format!(
            r#"[{{"tag_name":"v0.8.4","draft":false,"prerelease":false,"assets":[]}},
               {{"tag_name":"v0.8.3","draft":false,"prerelease":false,"assets":[
                 {{"state":"uploaded","browser_download_url":"https://x/v0.8.3/{a}"}}]}},
               {{"tag_name":"v0.9.0","draft":true,"assets":[]}}]"#
        );
        let p = release::pick(&j).unwrap();
        assert_eq!(p.newest.as_deref(), Some("v0.8.4"));
        assert_eq!(p.ready.as_ref().map(|r| r.0.as_str()), Some("v0.8.3"));
        assert!(release::pick("[]").unwrap().ready.is_none());
    }

    #[test]
    fn versions() {
        assert!(release::newer("v0.2.0", "0.1.0"));
        assert!(release::newer("v0.10.0", "0.9.9"));
        assert!(!release::newer("v0.1.0", "0.1.0"));
        assert!(!release::newer("v0.0.9", "0.1.0"));
        assert!(release::newer("1.0.0", "0.99.0"));
    }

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
