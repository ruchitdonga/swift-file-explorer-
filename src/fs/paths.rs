//! Path helpers: autocomplete, conflict naming, user-facing error text,
//! Windows long-path prefixes and breadcrumbs. Pure functions unless noted.

use crate::util::natural_cmp;
use std::io;
use std::path::{Component, Path, PathBuf};

#[cfg(windows)]
pub const SEPS: &[char] = &['\\', '/'];
#[cfg(not(windows))]
pub const SEPS: &[char] = &['/'];

#[cfg(windows)]
pub const SEP: char = '\\';
#[cfg(not(windows))]
pub const SEP: char = '/';

/// Split typed text into (directory part incl. trailing separator, partial name).
pub fn split_partial(input: &str) -> (&str, &str) {
    match input.rfind(SEPS) {
        Some(i) => (&input[..=i], &input[i + 1..]),
        None => ("", input),
    }
}

/// Tab completion for the path bar.
///
/// `candidates` are (name, is_dir) children of the directory part of `input`.
/// Returns the new text and whether it is a full match (as opposed to a
/// common-prefix extension). With several matches the common prefix is
/// filled first; pressing Tab again (`cycle` > 0) cycles through matches.
pub fn complete(
    input: &str,
    candidates: &[(String, bool)],
    cycle: usize,
) -> Option<(String, bool)> {
    let (dir, partial) = split_partial(input);
    let lower = partial.to_lowercase();
    let mut matches: Vec<&(String, bool)> = candidates
        .iter()
        .filter(|(n, _)| n.to_lowercase().starts_with(&lower))
        .collect();
    if matches.is_empty() {
        return None;
    }
    // Folders first, then natural order.
    matches.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| natural_cmp(&a.0, &b.0)));
    let with_sep = |m: &(String, bool)| {
        let mut s = format!("{dir}{}", m.0);
        if m.1 {
            s.push(SEP);
        }
        s
    };
    if matches.len() == 1 {
        return Some((with_sep(matches[0]), true));
    }
    if cycle == 0 {
        let prefix = common_prefix_ci(matches.iter().map(|m| m.0.as_str()));
        if prefix.chars().count() > partial.chars().count() {
            return Some((format!("{dir}{prefix}"), false));
        }
    }
    Some((with_sep(matches[cycle % matches.len()]), true))
}

fn common_prefix_ci<'a>(mut it: impl Iterator<Item = &'a str>) -> String {
    let Some(first) = it.next() else {
        return String::new();
    };
    let mut prefix: Vec<char> = first.chars().collect();
    for s in it {
        let n = prefix
            .iter()
            .zip(s.chars())
            .take_while(|(a, b)| a.to_lowercase().eq(b.to_lowercase()))
            .count();
        prefix.truncate(n);
    }
    prefix.into_iter().collect()
}

/// Worker side of completion: list the children of the typed directory.
pub fn completion_candidates(input: &str) -> Vec<(String, bool)> {
    let (dir, _) = split_partial(input);
    let dir = if dir.is_empty() { "." } else { dir };
    let dir = expand_user(dir);
    let Ok(rd) = std::fs::read_dir(&dir) else {
        return Vec::new();
    };
    rd.flatten()
        .take(20_000)
        .map(|d| {
            let is_dir = d.file_type().is_ok_and(|t| t.is_dir())
                || (d.file_type().is_ok_and(|t| t.is_symlink()) && d.path().is_dir());
            (d.file_name().to_string_lossy().into_owned(), is_dir)
        })
        .collect()
}

/// Expand `~` and environment variables (`%VAR%` on Windows, `$VAR` on unix)
/// and strip surrounding quotes from typed paths.
pub fn expand_user(input: &str) -> PathBuf {
    let s = input.trim().trim_matches('"');
    let mut out = String::new();
    if let Some(rest) = s.strip_prefix('~')
        && (rest.is_empty() || rest.starts_with(SEPS))
        && let Some(h) = directories::UserDirs::new()
    {
        out.push_str(&h.home_dir().to_string_lossy());
        out.push_str(rest);
        return PathBuf::from(out);
    }
    #[cfg(windows)]
    {
        let mut rest = s;
        while let Some(i) = rest.find('%') {
            out.push_str(&rest[..i]);
            let tail = &rest[i + 1..];
            match tail.find('%') {
                Some(j) => {
                    let var = &tail[..j];
                    match std::env::var(var) {
                        Ok(v) if !var.is_empty() => out.push_str(&v),
                        _ => {
                            out.push('%');
                            out.push_str(var);
                            out.push('%');
                        }
                    }
                    rest = &tail[j + 1..];
                }
                None => {
                    out.push('%');
                    rest = tail;
                }
            }
        }
        out.push_str(rest);
    }
    #[cfg(not(windows))]
    {
        let mut chars = s.char_indices().peekable();
        while let Some((i, c)) = chars.next() {
            if c == '$' {
                let start = i + 1;
                let mut end = start;
                while let Some(&(j, c2)) = chars.peek() {
                    if c2.is_ascii_alphanumeric() || c2 == '_' {
                        end = j + c2.len_utf8();
                        chars.next();
                    } else {
                        break;
                    }
                }
                let var = &s[start..end];
                match std::env::var(var) {
                    Ok(v) if !var.is_empty() => out.push_str(&v),
                    _ => {
                        out.push('$');
                        out.push_str(var);
                    }
                }
            } else {
                out.push(c);
            }
        }
    }
    PathBuf::from(out)
}

/// Pick a free name in `dir`: "file.txt" -> "file (2).txt" -> "file (3).txt".
/// `exists` lets tests run without touching the disk.
pub fn unique_name(name: &str, exists: impl Fn(&str) -> bool) -> String {
    if !exists(name) {
        return name.to_string();
    }
    let (stem, ext) = split_name_for_copy(name);
    numbered(stem, ext, exists)
}

/// Like `unique_name` for a folder, whose dots aren't an extension.
pub fn unique_folder_name(name: &str, exists: impl Fn(&str) -> bool) -> String {
    if !exists(name) {
        return name.to_string();
    }
    numbered(name, "", exists)
}

fn numbered(stem: &str, ext: &str, exists: impl Fn(&str) -> bool) -> String {
    // "photo (2)" -> base "photo", start at 3.
    let (base, start) = match stem.rfind(" (") {
        Some(i) if stem.ends_with(')') => match stem[i + 2..stem.len() - 1].parse::<u32>() {
            Ok(n) if n >= 1 => (&stem[..i], n + 1),
            _ => (stem, 2),
        },
        _ => (stem, 2),
    };
    for n in start..u32::MAX {
        let candidate = format!("{base} ({n}){ext}");
        if !exists(&candidate) {
            return candidate;
        }
    }
    format!("{base} (copy){ext}")
}

/// Split into (stem, ".ext") keeping multi-part archive extensions together.
fn split_name_for_copy(name: &str) -> (&str, &str) {
    let lower = name.to_ascii_lowercase();
    for multi in [".tar.gz", ".tar.bz2", ".tar.xz", ".tar.zst"] {
        if lower.ends_with(multi) && lower.len() > multi.len() {
            let i = name.len() - multi.len();
            return (&name[..i], &name[i..]);
        }
    }
    match name.rfind('.') {
        Some(0) | None => (name, ""),
        Some(i) => (&name[..i], &name[i..]),
    }
}

/// Unique path inside `dir` for `name` (touches the disk: worker only).
pub fn unique_path(dir: &Path, name: &str) -> PathBuf {
    dir.join(unique_name(name, |n| {
        dir.join(n).symlink_metadata().is_ok()
    }))
}

/// Human readable message for an IO error, as shown in toasts.
pub fn describe_io_error(e: &io::Error, path: &Path) -> String {
    let p = path.display();
    if let Some(code) = e.raw_os_error() {
        #[cfg(windows)]
        match code {
            5 => return format!("Access denied: {p}"),
            21 => return format!("The drive is not ready: {p}"),
            32 | 33 => return format!("The file is in use by another program: {p}"),
            53 | 64 | 67 | 1222 | 1231 => return format!("Network location unavailable: {p}"),
            206 | 111 => return format!("Path too long: {p}"),
            362 | 388 | 389 | 390 | 391 | 392 => {
                return format!("Cloud provider is offline or not running: {p}");
            }
            1920 | 1921 => return format!("Cannot follow link: {p}"),
            _ => {}
        }
        #[cfg(unix)]
        match code {
            36 => return format!("Path too long: {p}"),
            16 | 26 => return format!("The file is in use: {p}"),
            107 | 112 | 113 | 116 => return format!("Network location unavailable: {p}"),
            _ => {}
        }
        #[cfg(not(any(windows, unix)))]
        let _ = code;
    }
    match e.kind() {
        io::ErrorKind::PermissionDenied => format!("Access denied: {p}"),
        io::ErrorKind::NotFound => format!("Not found (missing drive or deleted?): {p}"),
        io::ErrorKind::AlreadyExists => format!("Already exists: {p}"),
        io::ErrorKind::TimedOut => format!("Timed out: {p}"),
        io::ErrorKind::NotADirectory => format!("Not a folder: {p}"),
        io::ErrorKind::DirectoryNotEmpty => format!("Folder is not empty: {p}"),
        io::ErrorKind::StorageFull => format!("Not enough free space: {p}"),
        io::ErrorKind::ReadOnlyFilesystem => format!("Drive is read-only: {p}"),
        _ => format!("{e}: {p}"),
    }
}

/// Add the `\\?\` prefix on Windows so Win32 calls accept paths longer than
/// MAX_PATH. A no-op elsewhere and for already-verbatim paths.
pub fn long_path(p: &Path) -> PathBuf {
    #[cfg(windows)]
    {
        let s = p.as_os_str().to_string_lossy();
        if s.len() < 240 || s.starts_with(r"\\?\") || !p.is_absolute() {
            return p.to_path_buf();
        }
        if let Some(unc) = s.strip_prefix(r"\\") {
            return PathBuf::from(format!(r"\\?\UNC\{unc}"));
        }
        PathBuf::from(format!(r"\\?\{s}"))
    }
    #[cfg(not(windows))]
    p.to_path_buf()
}

/// Strip a `\\?\` prefix for display.
pub fn display(p: &Path) -> String {
    let s = p.to_string_lossy();
    if let Some(rest) = s.strip_prefix(r"\\?\UNC\") {
        return format!(r"\\{rest}");
    }
    if let Some(rest) = s.strip_prefix(r"\\?\") {
        return rest.to_string();
    }
    s.into_owned()
}

/// Breadcrumb segments: (label, full path), root first.
pub fn breadcrumbs(p: &Path) -> Vec<(String, PathBuf)> {
    let mut out = Vec::new();
    let mut acc = PathBuf::new();
    for c in p.components() {
        acc.push(c.as_os_str());
        let label = match c {
            Component::Prefix(pre) => pre.as_os_str().to_string_lossy().into_owned(),
            Component::RootDir => {
                if out.is_empty() {
                    "/".to_string()
                } else {
                    continue;
                }
            }
            Component::Normal(n) => n.to_string_lossy().into_owned(),
            Component::CurDir | Component::ParentDir => continue,
        };
        out.push((label, acc.clone()));
    }
    // On Windows "C:" + "\" should be one crumb pointing at "C:\".
    #[cfg(windows)]
    if let Some(first) = out.first_mut()
        && p.has_root()
        && first.1.parent().is_none()
    {
        let mut s = std::mem::take(&mut first.1).into_os_string();
        if !s.to_string_lossy().ends_with('\\') {
            s.push("\\");
        }
        first.1 = PathBuf::from(s);
    }
    out
}

/// Is `child` inside (or equal to) `parent`? Case-insensitive on Windows.
pub fn is_within(child: &Path, parent: &Path) -> bool {
    #[cfg(windows)]
    {
        let c = child.to_string_lossy().to_lowercase();
        let p = parent.to_string_lossy().to_lowercase();
        Path::new(&c).starts_with(Path::new(&p))
    }
    #[cfg(not(windows))]
    child.starts_with(parent)
}

pub fn same_path(a: &Path, b: &Path) -> bool {
    #[cfg(windows)]
    {
        a.to_string_lossy()
            .trim_end_matches('\\')
            .eq_ignore_ascii_case(b.to_string_lossy().trim_end_matches('\\'))
    }
    #[cfg(not(windows))]
    {
        a == b
    }
}

/// Root of the volume containing `p` (drive letter on Windows, mount point
/// on Linux is resolved elsewhere).
pub fn volume_root(p: &Path) -> PathBuf {
    let mut acc = PathBuf::new();
    for c in p.components() {
        match c {
            Component::Prefix(_) | Component::RootDir => acc.push(c.as_os_str()),
            _ => break,
        }
    }
    if acc.as_os_str().is_empty() {
        PathBuf::from("/")
    } else {
        acc
    }
}

/// Does the drive holding `p` have a Recycle Bin? Network shares, mounted
/// cloud drives and USB sticks don't: Windows deletes for good there.
pub fn has_recycle_bin(p: &Path) -> bool {
    #[cfg(windows)]
    {
        let root = volume_root(p);
        !root.to_string_lossy().starts_with(r"\\")
            && !crate::platform::windows::no_recycle_bin(&root)
    }
    #[cfg(not(windows))]
    {
        let _ = p;
        true
    }
}

#[cfg(test)]
/// A fresh temp directory for tests and benchmarks (never user files).
pub fn test_dir(tag: &str) -> PathBuf {
    use std::sync::atomic::{AtomicU32, Ordering};
    static N: AtomicU32 = AtomicU32::new(0);
    let d = std::env::temp_dir().join(format!(
        "swift-test-{tag}-{}-{}",
        std::process::id(),
        N.fetch_add(1, Ordering::Relaxed)
    ));
    let _ = std::fs::remove_dir_all(&d);
    if let Err(e) = std::fs::create_dir_all(&d) {
        panic!("cannot create test dir {}: {e}", d.display());
    }
    d
}

#[cfg(test)]
mod tests {
    use super::*;

    fn c(names: &[(&str, bool)]) -> Vec<(String, bool)> {
        names.iter().map(|(n, d)| (n.to_string(), *d)).collect()
    }

    #[test]
    fn autocomplete_single_and_common_prefix() {
        let s = SEP;
        let cands = c(&[("Documents", true), ("Downloads", true), ("Desktop", true)]);
        let input = format!("{s}home{s}u{s}Doc");
        assert_eq!(
            complete(&input, &cands, 0).unwrap(),
            (format!("{s}home{s}u{s}Documents{s}"), true)
        );
        // "do" -> common prefix "Do" doesn't extend -> first match, then cycle.
        let input = format!("{s}home{s}u{s}do");
        let first = complete(&input, &cands, 0).unwrap();
        assert_eq!(first.0, format!("{s}home{s}u{s}Documents{s}"));
        assert_eq!(
            complete(&input, &cands, 1).unwrap().0,
            format!("{s}home{s}u{s}Downloads{s}")
        );
        assert_eq!(
            complete(&input, &cands, 2).unwrap().0,
            format!("{s}home{s}u{s}Documents{s}")
        );
        // Common prefix extension (not a full match).
        let cands = c(&[("report-2024.txt", false), ("report-2025.txt", false)]);
        assert_eq!(
            complete("re", &cands, 0).unwrap(),
            ("report-202".to_string(), false)
        );
        assert!(complete("zz", &cands, 0).is_none());
    }

    #[test]
    fn conflict_names() {
        let existing = [
            "file.txt",
            "file (2).txt",
            "photo (2).jpg",
            "dir",
            "a.tar.gz",
        ];
        let ex = |n: &str| existing.contains(&n);
        assert_eq!(unique_name("new.txt", ex), "new.txt");
        assert_eq!(unique_name("file.txt", ex), "file (3).txt");
        assert_eq!(unique_name("photo (2).jpg", ex), "photo (3).jpg");
        assert_eq!(unique_name("dir", ex), "dir (2)");
        assert_eq!(unique_name("a.tar.gz", ex), "a (2).tar.gz");
        assert_eq!(unique_name(".bashrc", |n| n == ".bashrc"), ".bashrc (2)");
    }

    #[test]
    fn unique_path_on_disk() {
        let d = test_dir("uniq");
        std::fs::write(d.join("x.txt"), "").unwrap();
        assert_eq!(unique_path(&d, "x.txt"), d.join("x (2).txt"));
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn crumbs() {
        #[cfg(unix)]
        {
            let b = breadcrumbs(Path::new("/home/user/Docs"));
            let labels: Vec<_> = b.iter().map(|x| x.0.as_str()).collect();
            assert_eq!(labels, ["/", "home", "user", "Docs"]);
            assert_eq!(b[2].1, PathBuf::from("/home/user"));
        }
    }

    #[test]
    fn expand_home() {
        if let Some(h) = directories::UserDirs::new() {
            let p = expand_user(&format!("~{SEP}x"));
            assert_eq!(p, h.home_dir().join("x"));
        }
        assert_eq!(expand_user("\"/tmp\""), PathBuf::from("/tmp"));
    }
}
