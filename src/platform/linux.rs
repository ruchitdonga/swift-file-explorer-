//! Linux integration: mounts from /proc, statvfs, desktop helpers.

use super::{DriveInfo, DriveKind};
use std::path::{Path, PathBuf};

/// Pseudo file systems that never show up as drives.
const SKIP_FS: &[&str] = &[
    "proc",
    "sysfs",
    "tmpfs",
    "devtmpfs",
    "devpts",
    "cgroup",
    "cgroup2",
    "securityfs",
    "pstore",
    "bpf",
    "tracefs",
    "debugfs",
    "mqueue",
    "hugetlbfs",
    "fusectl",
    "configfs",
    "autofs",
    "binfmt_misc",
    "squashfs",
    "nsfs",
    "ramfs",
    "efivarfs",
    "overlay",
    "rpc_pipefs",
    "selinuxfs",
    "fuse.portal",
    "fuse.gvfsd-fuse",
    "fuse.lxcfs",
];

const NETWORK_FS: &[&str] = &["nfs", "nfs4", "cifs", "smb3", "smbfs", "fuse.sshfs", "9p"];

/// Decode the octal escapes /proc/mounts uses for spaces etc.
pub fn unescape_mount(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'\\'
            && i + 3 < b.len()
            && b[i + 1..i + 4].iter().all(|c| (b'0'..=b'7').contains(c))
        {
            let v = (b[i + 1] - b'0') * 64 + (b[i + 2] - b'0') * 8 + (b[i + 3] - b'0');
            out.push(v);
            i += 4;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Parse /proc/mounts content into drives (pure, for tests).
pub fn parse_mounts(content: &str, home: Option<&Path>) -> Vec<DriveInfo> {
    let mut out: Vec<DriveInfo> = Vec::new();
    for line in content.lines() {
        let mut it = line.split_whitespace();
        let (Some(dev), Some(mp), Some(fs)) = (it.next(), it.next(), it.next()) else {
            continue;
        };
        let mp = unescape_mount(mp);
        let is_root = mp == "/";
        if !is_root && SKIP_FS.contains(&fs) {
            continue;
        }
        let user_visible = is_root
            || mp.starts_with("/media/")
            || mp.starts_with("/run/media/")
            || mp.starts_with("/mnt/")
            || mp == "/home"
            || home.is_some_and(|h| Path::new(&mp).starts_with(h) && Path::new(&mp) != h);
        let network = NETWORK_FS.contains(&fs);
        let rclone = fs == "fuse.rclone";
        if !user_visible && !network && !rclone {
            continue;
        }
        if out.iter().any(|d| d.root == Path::new(&mp)) {
            continue;
        }
        let kind = if rclone {
            DriveKind::Cloud
        } else if network {
            DriveKind::Network
        } else if mp.starts_with("/media/") || mp.starts_with("/run/media/") {
            if fs == "iso9660" || fs == "udf" {
                DriveKind::Optical
            } else {
                DriveKind::Removable
            }
        } else {
            DriveKind::Fixed
        };
        let label = if is_root {
            "File System".to_string()
        } else {
            Path::new(&mp)
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| mp.clone())
        };
        let mut d = DriveInfo::new(PathBuf::from(&mp), label, kind, fs.to_string());
        d.google_drive =
            rclone && (dev.to_ascii_lowercase().contains("drive") || mp.contains("GoogleDrive"));
        d.image = dev.starts_with("/dev/loop") && kind != DriveKind::Fixed;
        out.push(d);
    }
    out
}

pub fn list_drives() -> Vec<DriveInfo> {
    let content = std::fs::read_to_string("/proc/self/mounts").unwrap_or_default();
    let home = directories::UserDirs::new().map(|u| u.home_dir().to_path_buf());
    let mut v = parse_mounts(&content, home.as_deref());
    v.extend(gvfs_devices());
    if v.is_empty() {
        v.push(DriveInfo::new(
            PathBuf::from("/"),
            "File System".into(),
            DriveKind::Fixed,
            String::new(),
        ));
    }
    v
}

/// Phones and cameras the desktop mounted through gvfs (MTP, PTP, iPhone),
/// one entry per storage, e.g. "Pixel 8 · Internal shared storage".
fn gvfs_devices() -> Vec<DriveInfo> {
    let Some(run) = std::env::var_os("XDG_RUNTIME_DIR") else {
        return Vec::new();
    };
    let Ok(rd) = std::fs::read_dir(Path::new(&run).join("gvfs")) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for e in rd.flatten() {
        let n = e.file_name().to_string_lossy().into_owned();
        let Some(dev) = device_label(&n) else {
            continue;
        };
        let storages: Vec<_> = std::fs::read_dir(e.path())
            .map(|r| r.flatten().filter(|s| s.path().is_dir()).collect())
            .unwrap_or_default();
        if storages.is_empty() || n.starts_with("gphoto2:") {
            out.push(DriveInfo::new(
                e.path(),
                dev,
                DriveKind::Phone,
                "gvfs".into(),
            ));
            continue;
        }
        for s in storages {
            let label = format!("{dev} · {}", s.file_name().to_string_lossy());
            out.push(DriveInfo::new(
                s.path(),
                label,
                DriveKind::Phone,
                "gvfs".into(),
            ));
        }
    }
    out
}

/// Network shares the desktop mounted through gvfs (smb, sftp, WebDAV,
/// FTP): (label, path). Swift lists them like folders.
pub fn gvfs_network() -> Vec<(String, PathBuf)> {
    let Some(run) = std::env::var_os("XDG_RUNTIME_DIR") else {
        return Vec::new();
    };
    let Ok(rd) = std::fs::read_dir(Path::new(&run).join("gvfs")) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for e in rd.flatten() {
        let n = e.file_name().to_string_lossy().into_owned();
        if let Some(label) = share_label(&n) {
            out.push((label, e.path()));
        }
    }
    out
}

/// "smb-share:server=nas,share=photos" -> "photos on nas".
fn share_label(gvfs_name: &str) -> Option<String> {
    let (scheme, rest) = gvfs_name.split_once(':')?;
    if ![
        "smb-share",
        "sftp",
        "dav",
        "davs",
        "ftp",
        "afp-volume",
        "nfs",
    ]
    .contains(&scheme)
    {
        return None;
    }
    let mut server = "";
    let mut share = "";
    for kv in rest.split(',') {
        match kv.split_once('=') {
            Some(("server" | "host", v)) => server = v,
            Some(("share" | "volume", v)) => share = v,
            _ => {}
        }
    }
    Some(match (share.is_empty(), server.is_empty()) {
        (false, false) => format!("{share} on {server}"),
        (true, false) => server.to_string(),
        _ => gvfs_name.to_string(),
    })
}

/// "mtp:host=SAMSUNG_Android_R58N" -> "SAMSUNG Android". None if not a device.
fn device_label(gvfs_name: &str) -> Option<String> {
    let rest = ["mtp:host=", "gphoto2:host=", "afc:host="]
        .iter()
        .find_map(|p| gvfs_name.strip_prefix(p))?;
    let rest = rest.split(',').next().unwrap_or(rest);
    let mut words: Vec<&str> = rest.split('_').filter(|w| !w.is_empty()).collect();
    // Drop a trailing serial number (long, has digits).
    if words.len() > 1
        && words
            .last()
            .is_some_and(|w| w.len() >= 8 && w.chars().any(|c| c.is_ascii_digit()))
    {
        words.pop();
    }
    let s = words.join(" ");
    Some(if s.is_empty() { "Phone".into() } else { s })
}

#[repr(C)]
struct StatVfs {
    f_bsize: u64,
    f_frsize: u64,
    f_blocks: u64,
    f_bfree: u64,
    f_bavail: u64,
    f_files: u64,
    f_ffree: u64,
    f_favail: u64,
    f_fsid: u64,
    f_flag: u64,
    f_namemax: u64,
    spare: [i32; 6],
}

unsafe extern "C" {
    fn statvfs(path: *const std::ffi::c_char, buf: *mut StatVfs) -> i32;
}

#[cfg(target_pointer_width = "64")]
pub fn capacity(root: &Path) -> Option<(u64, u64)> {
    use std::os::unix::ffi::OsStrExt;
    let c = std::ffi::CString::new(root.as_os_str().as_bytes()).ok()?;
    // SAFETY: zero-initialised POD struct matching glibc's 64-bit layout.
    let mut s: StatVfs = unsafe { std::mem::zeroed() };
    // SAFETY: c is a valid NUL-terminated string, s is a valid out pointer.
    let r = unsafe { statvfs(c.as_ptr(), &mut s) };
    if r != 0 {
        return None;
    }
    let frsize = if s.f_frsize > 0 {
        s.f_frsize
    } else {
        s.f_bsize
    };
    Some((s.f_blocks * frsize, s.f_bavail * frsize))
}

#[cfg(not(target_pointer_width = "64"))]
pub fn capacity(_root: &Path) -> Option<(u64, u64)> {
    None
}

/// Open a terminal in `dir`, trying common emulators.
pub fn open_terminal(dir: &Path) -> std::io::Result<()> {
    use std::process::Command;
    let d = dir.as_os_str();
    let attempts: Vec<(&str, Vec<&std::ffi::OsStr>)> = vec![
        ("x-terminal-emulator", vec![]),
        ("gnome-terminal", vec!["--working-directory".as_ref(), d]),
        ("konsole", vec!["--workdir".as_ref(), d]),
        ("xfce4-terminal", vec!["--working-directory".as_ref(), d]),
        ("alacritty", vec!["--working-directory".as_ref(), d]),
        ("kitty", vec!["--directory".as_ref(), d]),
        ("foot", vec![]),
        ("xterm", vec![]),
    ];
    let mut last = std::io::Error::new(std::io::ErrorKind::NotFound, "no terminal emulator found");
    for (prog, args) in attempts {
        if super::which(prog, &[]).is_none() {
            continue;
        }
        match super::spawn_detached(Command::new(prog).args(args).current_dir(dir)) {
            Ok(_) => return Ok(()),
            Err(e) => last = e,
        }
    }
    Err(last)
}

/// Unmount / power off a removable mount, or detach a loop-mounted image.
pub fn eject(root: &Path) -> Result<(), String> {
    use std::process::Command;
    let try_cmd = |c: &mut Command| -> Result<(), String> {
        match super::run_hidden(c) {
            Ok(o) if o.status.success() => Ok(()),
            Ok(o) => Err(String::from_utf8_lossy(&o.stderr).trim().to_string()),
            Err(e) => Err(e.to_string()),
        }
    };
    if super::which("gio", &[]).is_some()
        && try_cmd(Command::new("gio").args(["mount", "-e"]).arg(root)).is_ok()
    {
        return Ok(());
    }
    if super::which("udisksctl", &[]).is_some() {
        // Find the block device for this mount point.
        let mounts = std::fs::read_to_string("/proc/self/mounts").unwrap_or_default();
        let dev = mounts.lines().find_map(|l| {
            let mut it = l.split_whitespace();
            let dev = it.next()?;
            let mp = unescape_mount(it.next()?);
            (Path::new(&mp) == root).then(|| dev.to_string())
        });
        if let Some(dev) = dev {
            try_cmd(Command::new("udisksctl").args(["unmount", "-b", &dev]))?;
            if dev.starts_with("/dev/loop") {
                return try_cmd(Command::new("udisksctl").args(["loop-delete", "-b", &dev]));
            }
            let _ = try_cmd(Command::new("udisksctl").args(["power-off", "-b", &dev]));
            return Ok(());
        }
    }
    try_cmd(Command::new("umount").arg(root))
}

/// Mount an ISO/IMG through udisks (loop device). Returns the mount point.
pub fn mount_image(file: &Path) -> Result<PathBuf, String> {
    use std::process::Command;
    if super::which("udisksctl", &[]).is_none() {
        return Err("udisksctl is not installed (package: udisks2)".into());
    }
    let o = super::run_hidden(
        Command::new("udisksctl")
            .args(["loop-setup", "-r", "-f"])
            .arg(file),
    )
    .map_err(|e| e.to_string())?;
    let out = String::from_utf8_lossy(&o.stdout);
    if !o.status.success() {
        return Err(String::from_utf8_lossy(&o.stderr).trim().to_string());
    }
    // "Mapped file X as /dev/loop7."
    let dev = out
        .split_whitespace()
        .find(|w| w.starts_with("/dev/loop"))
        .map(|w| w.trim_end_matches('.').to_string())
        .ok_or("could not parse udisksctl output")?;
    // Desktop environments usually auto-mount; try explicitly anyway.
    let o = super::run_hidden(Command::new("udisksctl").args(["mount", "-b", &dev]))
        .map_err(|e| e.to_string())?;
    let out = String::from_utf8_lossy(&o.stdout);
    // "Mounted /dev/loop7 at /media/user/ISO."
    if let Some(i) = out.find(" at ") {
        return Ok(PathBuf::from(out[i + 4..].trim().trim_end_matches('.')));
    }
    Err(format!("mapped to {dev}; mount it from the sidebar"))
}

pub fn set_wallpaper(file: &Path) -> Result<(), String> {
    use std::process::Command;
    let uri = format!("file://{}", file.display());
    let mut ok = false;
    for key in ["picture-uri", "picture-uri-dark"] {
        if let Ok(o) = super::run_hidden(Command::new("gsettings").args([
            "set",
            "org.gnome.desktop.background",
            key,
            &uri,
        ])) {
            ok |= o.status.success();
        }
    }
    if ok {
        Ok(())
    } else {
        Err("could not set wallpaper (gsettings / GNOME not available)".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_mounts() {
        let m = "\
/dev/sda1 / ext4 rw 0 0
proc /proc proc rw 0 0
tmpfs /run tmpfs rw 0 0
/dev/sdb1 /media/u/USB\\040STICK vfat rw 0 0
gdrive: /home/u/GoogleDrive fuse.rclone rw 0 0
//srv/share /mnt/share cifs rw 0 0
/dev/loop3 /snap/core/1 squashfs ro 0 0
";
        let d = parse_mounts(m, Some(Path::new("/home/u")));
        let roots: Vec<_> = d
            .iter()
            .map(|d| d.root.to_string_lossy().into_owned())
            .collect();
        assert_eq!(
            roots,
            [
                "/",
                "/media/u/USB STICK",
                "/home/u/GoogleDrive",
                "/mnt/share"
            ]
        );
        assert_eq!(d[1].kind, DriveKind::Removable);
        assert_eq!(d[1].label, "USB STICK");
        assert_eq!(d[2].kind, DriveKind::Cloud);
        assert!(d[2].google_drive);
        assert_eq!(d[3].kind, DriveKind::Network);
    }

    #[test]
    fn statvfs_root() {
        let (total, free) = capacity(Path::new("/")).unwrap();
        assert!(total > 0 && free <= total);
    }
}

/// Per-user install for Linux (Swift Setup): `~/.local/bin/swift`, an app
/// menu entry and its icon. No root, nothing outside the home folder.
pub mod install {
    use std::path::{Path, PathBuf};

    fn home() -> Option<PathBuf> {
        directories::BaseDirs::new().map(|b| b.home_dir().to_path_buf())
    }

    pub fn install_dir() -> Option<PathBuf> {
        home().map(|h| h.join(".local").join("bin"))
    }

    fn data_dir() -> Option<PathBuf> {
        home().map(|h| h.join(".local").join("share"))
    }

    fn menu_entry() -> Option<PathBuf> {
        data_dir().map(|d| d.join("applications").join("swift.desktop"))
    }

    fn icon() -> Option<PathBuf> {
        data_dir().map(|d| d.join("icons/hicolor/256x256/apps/swift.png"))
    }

    fn desktop_link() -> Option<PathBuf> {
        directories::UserDirs::new()
            .and_then(|u| u.desktop_dir().map(Path::to_path_buf))
            .map(|d| d.join("swift.desktop"))
    }

    fn entry(exe: &Path) -> String {
        format!(
            "[Desktop Entry]\nType=Application\nName=Swift\nComment=A fast file explorer\n\
             Exec=\"{}\" %F\nIcon=swift\nTerminal=false\nCategories=System;FileManager;Utility;\n",
            exe.display()
        )
    }

    /// `swift --version` of the installed copy.
    pub fn installed_version() -> Option<String> {
        let exe = install_dir()?.join("swift");
        let out = std::process::Command::new(exe)
            .arg("--version")
            .stdin(std::process::Stdio::null())
            .output()
            .ok()?;
        let v = String::from_utf8_lossy(&out.stdout);
        let v = v.trim().trim_start_matches("swift").trim();
        (!v.is_empty()).then(|| v.to_string())
    }

    fn write_new(path: &Path, data: &[u8]) -> std::io::Result<()> {
        if let Some(d) = path.parent() {
            std::fs::create_dir_all(d)?;
        }
        // Write next to it, then rename: a running copy keeps its old file.
        let mut tmp = path.as_os_str().to_owned();
        tmp.push(".new");
        let tmp = PathBuf::from(tmp);
        std::fs::write(&tmp, data)?;
        std::fs::rename(&tmp, path).inspect_err(|_| {
            let _ = std::fs::remove_file(&tmp);
        })
    }

    pub fn install(desktop: bool) -> std::io::Result<PathBuf> {
        use std::os::unix::fs::PermissionsExt;
        let dir = install_dir().ok_or_else(|| std::io::Error::other("no home folder"))?;
        let exe = dir.join("swift");
        let cur = std::env::current_exe()?;
        if !crate::fs::paths::same_path(&cur, &exe) {
            write_new(&exe, &std::fs::read(&cur)?)?;
            std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755))?;
        }
        if let Some(p) = icon() {
            let im = image::RgbaImage::from_raw(256, 256, crate::icon_art::icon_rgba(256))
                .ok_or_else(|| std::io::Error::other("icon"))?;
            let mut png = std::io::Cursor::new(Vec::new());
            im.write_to(&mut png, image::ImageFormat::Png)
                .map_err(std::io::Error::other)?;
            write_new(&p, png.get_ref())?;
        }
        if let Some(p) = menu_entry() {
            write_new(&p, entry(&exe).as_bytes())?;
        }
        if desktop && let Some(p) = desktop_link() {
            write_new(&p, entry(&exe).as_bytes())?;
            std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755))?;
        }
        Ok(exe)
    }

    /// `swift --uninstall`: remove what `install` added (settings stay).
    pub fn uninstall() -> std::io::Result<()> {
        crate::thumbstore::clear();
        let exe = install_dir().map(|d| d.join("swift"));
        for p in [exe, menu_entry(), icon(), desktop_link()]
            .into_iter()
            .flatten()
        {
            match std::fs::remove_file(&p) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e),
                _ => {}
            }
        }
        Ok(())
    }

    #[test]
    fn phone_labels() {
        use crate::platform::linux::device_label;
        assert_eq!(
            device_label("mtp:host=SAMSUNG_Android_R58N1234ABC").as_deref(),
            Some("SAMSUNG Android")
        );
        assert_eq!(
            device_label("mtp:host=Google_Pixel_8").as_deref(),
            Some("Google Pixel 8")
        );
        assert_eq!(device_label("smb-share:server=x,share=y"), None);
    }
}
