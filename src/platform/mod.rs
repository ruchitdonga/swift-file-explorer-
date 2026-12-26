//! OS integration. Everything that blocks runs on worker threads.

pub mod clipboard;
#[cfg(target_os = "linux")]
pub mod linux;
#[cfg(windows)]
pub mod windows;

use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum DriveKind {
    Fixed,
    Removable,
    Network,
    Optical,
    /// Google Drive for desktop, rclone mounts, OneDrive...
    Cloud,
    /// A phone, camera or tablet (MTP) over USB or Wi-Fi.
    Phone,
    #[cfg_attr(not(windows), allow(dead_code))]
    Ram,
    #[cfg_attr(not(windows), allow(dead_code))]
    Unknown,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DriveInfo {
    pub root: PathBuf,
    pub label: String,
    pub kind: DriveKind,
    /// File system name (NTFS, ext4, fuse.rclone...).
    pub fs: String,
    pub total: u64,
    pub free: u64,
    /// Capacity has been fetched at least once.
    pub has_capacity: bool,
    /// Is this a Google Drive volume (desktop app or rclone)?
    pub google_drive: bool,
    /// Mounted disk image (ISO/VHD) that can be ejected.
    pub image: bool,
}

impl DriveInfo {
    pub fn new(root: PathBuf, label: String, kind: DriveKind, fs: String) -> Self {
        Self {
            root,
            label,
            kind,
            fs,
            total: 0,
            free: 0,
            has_capacity: false,
            google_drive: false,
            image: false,
        }
    }

    pub fn used_fraction(&self) -> f32 {
        if self.total == 0 {
            0.0
        } else {
            1.0 - self.free as f32 / self.total as f32
        }
    }

    /// Under 10% free (red). For cloud storage also under 50 GB free: a
    /// shared 100 TB plan with 9.8 TB left isn't running out.
    pub fn low_space(&self) -> bool {
        let low = self.total > 0 && (self.free as f64) < self.total as f64 * 0.10;
        if self.kind == DriveKind::Cloud || self.google_drive {
            low && self.free < 50 * 1024 * 1024 * 1024
        } else {
            low
        }
    }

    pub fn ejectable(&self) -> bool {
        self.kind == DriveKind::Removable || self.kind == DriveKind::Optical || self.image
    }

    /// A device storage only the Shell can open (Windows phones): it has no
    /// path Swift can list, so clicking it opens File Explorer there.
    pub fn shell_only(&self) -> bool {
        #[cfg(windows)]
        {
            windows::devices::is_device(&self.root)
        }
        #[cfg(not(windows))]
        {
            false
        }
    }
}

/// Enumerate drives / mount points. May block briefly: call on a worker.
pub fn list_drives() -> Vec<DriveInfo> {
    #[cfg(windows)]
    {
        windows::list_drives()
    }
    #[cfg(target_os = "linux")]
    {
        linux::list_drives()
    }
    #[cfg(not(any(windows, target_os = "linux")))]
    {
        vec![DriveInfo::new(
            PathBuf::from("/"),
            "File System".into(),
            DriveKind::Fixed,
            String::new(),
        )]
    }
}

/// (total, free) bytes. Can hang on dead network drives: worker only.
pub fn capacity(root: &Path) -> Option<(u64, u64)> {
    #[cfg(windows)]
    {
        windows::capacity(root)
    }
    #[cfg(target_os = "linux")]
    {
        linux::capacity(root)
    }
    #[cfg(not(any(windows, target_os = "linux")))]
    {
        let _ = root;
        None
    }
}

/// Well-known user folders.
#[derive(Clone, Debug, Default)]
pub struct UserFolders {
    pub desktop: Option<PathBuf>,
    pub downloads: Option<PathBuf>,
    pub documents: Option<PathBuf>,
    pub pictures: Option<PathBuf>,
    pub music: Option<PathBuf>,
    pub videos: Option<PathBuf>,
}

impl UserFolders {
    /// (name, path) for the folders that exist, in Explorer's order.
    pub fn list(&self) -> Vec<(&'static str, PathBuf)> {
        [
            ("Desktop", &self.desktop),
            ("Downloads", &self.downloads),
            ("Documents", &self.documents),
            ("Pictures", &self.pictures),
            ("Music", &self.music),
            ("Videos", &self.videos),
        ]
        .into_iter()
        .filter_map(|(n, p)| p.clone().map(|p| (n, p)))
        .collect()
    }
}

pub fn user_folders() -> UserFolders {
    let Some(u) = directories::UserDirs::new() else {
        return UserFolders::default();
    };
    let home = u.home_dir().to_path_buf();
    let or =
        |p: Option<&Path>, name: &str| Some(p.map(Path::to_path_buf).unwrap_or(home.join(name)));
    UserFolders {
        desktop: or(u.desktop_dir(), "Desktop"),
        downloads: or(u.download_dir(), "Downloads"),
        documents: or(u.document_dir(), "Documents"),
        pictures: or(u.picture_dir(), "Pictures"),
        music: or(u.audio_dir(), "Music"),
        videos: or(u.video_dir(), "Videos"),
    }
}

/// The user's Downloads folder (looked up once).
pub fn downloads_folder() -> Option<&'static Path> {
    static DIR: std::sync::OnceLock<Option<PathBuf>> = std::sync::OnceLock::new();
    DIR.get_or_init(|| user_folders().downloads).as_deref()
}

/// Find an executable on PATH (plus extra well-known directories).
pub fn which(name: &str, extra_dirs: &[PathBuf]) -> Option<PathBuf> {
    let exts: &[&str] = if cfg!(windows) {
        &[".exe", ".cmd", ".bat", ""]
    } else {
        &[""]
    };
    let path = std::env::var_os("PATH").unwrap_or_default();
    std::env::split_paths(&path)
        .chain(extra_dirs.iter().cloned())
        .flat_map(|d| exts.iter().map(move |e| d.join(format!("{name}{e}"))))
        .find(|p| p.is_file())
}

/// Spawn a command without a console window (Windows) and without waiting.
pub fn spawn_detached(cmd: &mut std::process::Command) -> std::io::Result<std::process::Child> {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    cmd.stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
}

/// Run a command hidden and capture its output.
#[cfg_attr(windows, allow(dead_code))]
pub fn run_hidden(cmd: &mut std::process::Command) -> std::io::Result<std::process::Output> {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    cmd.stdin(std::process::Stdio::null()).output()
}

/// Eject a removable drive / unmount a disk image. Worker only.
pub fn eject(root: &Path) -> Result<(), String> {
    #[cfg(windows)]
    {
        windows::eject(root)
    }
    #[cfg(target_os = "linux")]
    {
        linux::eject(root)
    }
    #[cfg(not(any(windows, target_os = "linux")))]
    {
        let _ = root;
        Err("not supported on this platform".into())
    }
}

/// Explorer's "Create shortcut": a shortcut to `target` next to it
/// ("name - Shortcut.lnk" on Windows, a "name (link).ext" symlink on Linux).
pub fn create_shortcut(target: &Path) -> std::io::Result<PathBuf> {
    let dir = target
        .parent()
        .ok_or_else(|| std::io::Error::other("no parent folder"))?;
    let name = target
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    #[cfg(windows)]
    {
        let link = crate::fs::paths::unique_path(dir, &format!("{name} - Shortcut.lnk"));
        windows::install::shortcut(&link, target)?;
        Ok(link)
    }
    #[cfg(unix)]
    {
        // Keep the extension last ("a (link).txt") so the link keeps its
        // type and icon; folders and extensionless files get " (link)".
        let link_name = match (target.is_dir(), name.rfind('.')) {
            (false, Some(i)) if i > 0 => format!("{} (link){}", &name[..i], &name[i..]),
            _ => format!("{name} (link)"),
        };
        let link = crate::fs::paths::unique_path(dir, &link_name);
        std::os::unix::fs::symlink(target, &link)?;
        Ok(link)
    }
}

/// Open a terminal in `dir`. Worker only.
pub fn open_terminal(dir: &Path) -> std::io::Result<()> {
    #[cfg(windows)]
    {
        use std::process::Command;
        // Windows Terminal if installed, else the classic console.
        if which("wt", &[]).is_some() {
            spawn_detached(Command::new("wt.exe").arg("-d").arg(dir)).map(|_| ())
        } else {
            spawn_detached(
                Command::new("cmd.exe")
                    .args(["/c", "start", "", "cmd.exe"])
                    .current_dir(dir),
            )
            .map(|_| ())
        }
    }
    #[cfg(target_os = "linux")]
    {
        linux::open_terminal(dir)
    }
    #[cfg(not(any(windows, target_os = "linux")))]
    {
        let _ = dir;
        Err(std::io::Error::other("not supported"))
    }
}

/// Per-thread COM setup for shell calls (no-op off Windows).
pub fn com_init() {
    #[cfg(windows)]
    windows::shell::com_init();
}

/// System icon as RGBA (Windows only; `None` elsewhere). Worker only.
pub fn file_icon(
    path: &Path,
    by_ext: bool,
    is_dir: bool,
    large: bool,
) -> Option<(Vec<u8>, [usize; 2])> {
    #[cfg(windows)]
    {
        windows::shell::file_icon(path, by_ext, is_dir, large)
    }
    #[cfg(not(windows))]
    {
        let _ = (path, by_ext, is_dir, large);
        None
    }
}

/// Mount a disk image (ISO/IMG, and VHD/VHDX on Windows). Worker only.
/// Returns the mount point when it is known.
pub fn mount_image(file: &Path) -> Result<Option<std::path::PathBuf>, String> {
    #[cfg(windows)]
    {
        windows::shell::mount_image(file)
    }
    #[cfg(target_os = "linux")]
    {
        linux::mount_image(file).map(Some)
    }
    #[cfg(not(any(windows, target_os = "linux")))]
    {
        let _ = file;
        Err("not supported".into())
    }
}

/// Extensions `mount_image` accepts on this platform.
pub fn is_disk_image(ext: &str) -> bool {
    let e = ext.to_ascii_lowercase();
    matches!(e.as_str(), "iso" | "img") || (cfg!(windows) && matches!(e.as_str(), "vhd" | "vhdx"))
}

/// Set the desktop background. Worker only; explicit click only.
pub fn set_wallpaper(file: &Path) -> Result<(), String> {
    #[cfg(windows)]
    {
        windows::shell::set_wallpaper(file)
    }
    #[cfg(target_os = "linux")]
    {
        linux::set_wallpaper(file)
    }
    #[cfg(not(any(windows, target_os = "linux")))]
    {
        let _ = file;
        Err("not supported".into())
    }
}

/// The user's home folder.
pub fn home_dir() -> Option<std::path::PathBuf> {
    directories::UserDirs::new().map(|u| u.home_dir().to_path_buf())
}

/// Allocator tuning, called first thing in `main`. glibc raises its mmap
/// threshold as big blocks are freed, after which large buffers (decoded
/// images, listings) come from per-thread arenas and stay resident after
/// they are freed. A fixed 256 KB threshold sends them to mmap, so freeing
/// them returns the memory to the OS (measured: 62 MB -> 40 MB with
/// thumbnails, preview, dual pane and search open). Windows' heap already
/// releases large blocks.
pub fn tune_allocator() {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    {
        const M_MMAP_THRESHOLD: i32 = -3;
        unsafe extern "C" {
            fn mallopt(param: i32, value: i32) -> i32;
        }
        // SAFETY: glibc function; called before any other thread exists.
        unsafe {
            mallopt(M_MMAP_THRESHOLD, 256 * 1024);
        }
    }
}

/// Dragging out (Windows): hand the drag to the system only while a mouse
/// button is held and the pointer is over no window or another process's
/// window. Over any of Swift's own windows the drag stays inside Swift and
/// shows its own preview.
#[cfg_attr(not(windows), allow(dead_code))]
pub fn drag_leaves(held: bool, owner_pid: Option<u32>, my_pid: u32) -> bool {
    held && owner_pid.is_none_or(|p| p != 0 && p != my_pid)
}

#[cfg(test)]
mod drag_tests {
    use super::drag_leaves;

    #[test]
    fn drag_stays_over_own_windows() {
        let me = 42;
        // Over Swift itself: never leaves (the preview must show).
        assert!(!drag_leaves(true, Some(me), me));
        // Button released: never leaves.
        assert!(!drag_leaves(false, Some(7), me));
        assert!(!drag_leaves(false, None, me));
        // Over another app or the desktop: hands off.
        assert!(drag_leaves(true, Some(7), me));
        assert!(drag_leaves(true, None, me));
        // Unknown owner (0): stay, to be safe.
        assert!(!drag_leaves(true, Some(0), me));
    }
}

#[cfg(test)]
mod low_space_tests {
    use super::*;

    #[test]
    fn cloud_with_terabytes_free_is_not_low() {
        const TB: u64 = 1 << 40;
        const GB: u64 = 1 << 30;
        let mut d = DriveInfo::new("Z:".into(), "gdrive2".into(), DriveKind::Cloud, "".into());
        (d.total, d.free) = (100 * TB, 98 * TB / 10);
        assert!(!d.low_space(), "9.8 TB free of 100 TB");
        (d.total, d.free) = (2 * TB, 20 * GB);
        assert!(d.low_space());
        let mut c = DriveInfo::new("C:".into(), "OS".into(), DriveKind::Fixed, "".into());
        (c.total, c.free) = (2 * TB, 150 * GB);
        assert!(c.low_space(), "local disks keep Explorer's 10% rule");
    }
}
