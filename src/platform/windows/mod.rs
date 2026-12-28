//! Windows integration (cfg(windows) only). All Win32 calls that can block
//! are invoked from worker threads by the callers.

pub mod clipboard;
pub mod default_fm;
pub mod devices;
pub mod dialogs;
pub mod explorer_catch;
pub mod helpers;
pub mod hotkey;
pub mod install;
pub mod memory;
pub mod mft;
pub mod place;
pub mod preview_host;
pub mod props;
pub mod quick;
pub mod search_index;
pub mod select_from;
pub mod shell;
pub mod titlebar;
pub mod video;

use super::{DriveInfo, DriveKind};
use crate::model::flags;
use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use windows::Win32::Foundation::{FILETIME, SYSTEMTIME};
use windows::Win32::Storage::FileSystem::{
    GetDiskFreeSpaceExW, GetDriveTypeW, GetLogicalDrives, GetVolumeInformationW,
};
use windows::core::PCWSTR;

/// NUL-terminated UTF-16 for Win32 calls.
pub fn wide(s: impl AsRef<OsStr>) -> Vec<u16> {
    s.as_ref().encode_wide().chain(std::iter::once(0)).collect()
}

pub fn from_wide(buf: &[u16]) -> String {
    let n = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..n])
}

pub const FILE_ATTRIBUTE_HIDDEN: u32 = 0x2;
pub const FILE_ATTRIBUTE_SYSTEM: u32 = 0x4;
pub const FILE_ATTRIBUTE_OFFLINE: u32 = 0x1000;
pub const FILE_ATTRIBUTE_RECALL_ON_OPEN: u32 = 0x4_0000;
pub const FILE_ATTRIBUTE_PINNED: u32 = 0x8_0000;
pub const FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS: u32 = 0x40_0000;

/// Is this file an online-only cloud placeholder (OneDrive, Dropbox,
/// Google Drive streaming...)? Opening it would download it.
pub fn is_online_only(attrs: u32) -> bool {
    attrs
        & (FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS
            | FILE_ATTRIBUTE_RECALL_ON_OPEN
            | FILE_ATTRIBUTE_OFFLINE)
        != 0
}

/// Map Win32 file attributes to our flag byte (hidden/system/cloud).
pub fn attr_flags(a: u32) -> u8 {
    let mut f = 0;
    if a & FILE_ATTRIBUTE_HIDDEN != 0 {
        f |= flags::HIDDEN;
    }
    if a & FILE_ATTRIBUTE_SYSTEM != 0 {
        f |= flags::SYSTEM | flags::HIDDEN;
    }
    if is_online_only(a) {
        f |= flags::CLOUD;
    }
    if a & FILE_ATTRIBUTE_PINNED != 0 {
        f |= flags::PINNED;
    }
    f
}

const EPOCH_DIFF_100NS: i64 = 116_444_736_000_000_000;

fn systemtime_to_secs(st: &SYSTEMTIME) -> i64 {
    let days = crate::util::days_from_civil(st.wYear as i64, st.wMonth as u32, st.wDay as u32);
    days * 86_400 + st.wHour as i64 * 3600 + st.wMinute as i64 * 60 + st.wSecond as i64
}

/// Local UTC offset at time `t` (unix secs), honouring the DST rules for
/// that date like Explorer does.
pub fn local_offset_secs(t: i64) -> i64 {
    use windows::Win32::System::Time::{FileTimeToSystemTime, SystemTimeToTzSpecificLocalTime};
    let ticks = t
        .saturating_mul(10_000_000)
        .saturating_add(EPOCH_DIFF_100NS);
    if ticks < 0 {
        return 0;
    }
    let ft = FILETIME {
        dwLowDateTime: ticks as u32,
        dwHighDateTime: (ticks >> 32) as u32,
    };
    let mut utc = SYSTEMTIME::default();
    let mut local = SYSTEMTIME::default();
    // SAFETY: all pointers reference valid stack values.
    unsafe {
        if FileTimeToSystemTime(&ft, &mut utc).is_err() {
            return 0;
        }
        if SystemTimeToTzSpecificLocalTime(None, &utc, &mut local).is_err() {
            return 0;
        }
    }
    systemtime_to_secs(&local) - systemtime_to_secs(&utc)
}

const DRIVE_REMOVABLE: u32 = 2;
const DRIVE_FIXED: u32 = 3;
const DRIVE_REMOTE: u32 = 4;
const DRIVE_CDROM: u32 = 5;
const DRIVE_RAMDISK: u32 = 6;

/// Volume label and file system name. Can block on optical / network
/// drives, so it is skipped for those.
pub fn volume_info(root: &Path) -> Option<(String, String)> {
    let w = wide(root);
    let mut name = [0u16; 261];
    let mut fs = [0u16; 261];
    // SAFETY: buffers are valid for their full length.
    unsafe {
        GetVolumeInformationW(
            PCWSTR(w.as_ptr()),
            Some(&mut name),
            None,
            None,
            None,
            Some(&mut fs),
        )
        .ok()?;
    }
    Some((from_wide(&name), from_wide(&fs)))
}

/// "\\server\share" for a mapped drive letter.
pub fn remote_name(letter: char) -> Option<String> {
    use windows::Win32::NetworkManagement::WNet::WNetGetConnectionW;
    let local = wide(format!("{letter}:"));
    let mut buf = [0u16; 1024];
    let mut len = buf.len() as u32;
    // SAFETY: buffer and length are valid.
    let r = unsafe {
        WNetGetConnectionW(
            PCWSTR(local.as_ptr()),
            Some(windows::core::PWSTR(buf.as_mut_ptr())),
            &mut len,
        )
    };
    (r.0 == 0).then(|| from_wide(&buf))
}

/// A plain error message (Swift's own window can't be shown).
pub fn error_box(text: &str) {
    use windows::Win32::UI::WindowsAndMessaging::{MB_ICONERROR, MB_OK, MessageBoxW};
    let (t, c) = (wide(text), wide("Swift"));
    // SAFETY: valid NUL-terminated strings.
    unsafe {
        MessageBoxW(
            None,
            PCWSTR(t.as_ptr()),
            PCWSTR(c.as_ptr()),
            MB_OK | MB_ICONERROR,
        );
    }
}

/// End `child` when this process ends, however it ends.
pub fn end_with_us(child: &std::process::Child) {
    use std::os::windows::io::AsRawHandle;
    use windows::Win32::Foundation::HANDLE;
    use windows::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
        JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
        SetInformationJobObject,
    };
    // One job for all of them; Windows closes it (and so ends them) with us.
    static JOB: std::sync::OnceLock<isize> = std::sync::OnceLock::new();
    // SAFETY: plain calls on handles we own and a struct of the right size.
    unsafe {
        let job = *JOB.get_or_init(|| {
            let Ok(j) = CreateJobObjectW(None, PCWSTR::null()) else {
                return 0;
            };
            let mut info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
            info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            let _ = SetInformationJobObject(
                j,
                JobObjectExtendedLimitInformation,
                &info as *const _ as *const _,
                std::mem::size_of_val(&info) as u32,
            );
            j.0 as isize
        });
        if job != 0 {
            let _ = AssignProcessToJobObject(HANDLE(job as *mut _), HANDLE(child.as_raw_handle()));
        }
    }
}

/// Holes in the file take no time to write (best effort): a download fills
/// it from several places at once.
pub fn make_sparse(f: &std::fs::File) {
    use std::os::windows::io::AsRawHandle;
    use windows::Win32::Foundation::HANDLE;
    use windows::Win32::System::IO::DeviceIoControl;
    use windows::Win32::System::Ioctl::FSCTL_SET_SPARSE;
    let mut n = 0u32;
    // SAFETY: our open file; this control code takes no buffers.
    unsafe {
        let _ = DeviceIoControl(
            HANDLE(f.as_raw_handle()),
            FSCTL_SET_SPARSE,
            None,
            0,
            None,
            0,
            Some(&mut n),
            None,
        );
    }
}

/// Mark a finished download as coming from the internet, as browsers do, so
/// Windows warns before running it.
pub fn mark_from_internet(file: &Path) {
    let mut s = file.as_os_str().to_owned();
    s.push(":Zone.Identifier");
    let _ = std::fs::write(s, "[ZoneTransfer]\r\nZoneId=3\r\n");
}

/// Drive types without a Recycle Bin: removable, network, CD.
pub fn no_recycle_bin(root: &Path) -> bool {
    let w = wide(root);
    // SAFETY: valid NUL-terminated string.
    let t = unsafe { GetDriveTypeW(PCWSTR(w.as_ptr())) };
    matches!(t, DRIVE_REMOVABLE | DRIVE_REMOTE | DRIVE_CDROM)
}

/// Set a file's or folder's attribute flags (best effort).
pub fn set_attributes(path: &Path, attributes: u32) {
    use windows::Win32::Storage::FileSystem::{FILE_FLAGS_AND_ATTRIBUTES, SetFileAttributesW};
    let w = wide(path);
    // SAFETY: valid NUL-terminated string.
    unsafe {
        let _ = SetFileAttributesW(PCWSTR(w.as_ptr()), FILE_FLAGS_AND_ATTRIBUTES(attributes));
    }
}

/// Drive letters in use right now. Instant: never touches the drives.
pub fn used_letters() -> Vec<char> {
    // SAFETY: no arguments.
    let mask = unsafe { GetLogicalDrives() };
    (0..26u32)
        .filter(|i| mask & (1 << i) != 0)
        .map(|i| (b'A' + i as u8) as char)
        .collect()
}

pub fn list_drives() -> Vec<DriveInfo> {
    // SAFETY: no arguments.
    let mask = unsafe { GetLogicalDrives() };
    let mut out = Vec::new();
    for i in 0..26u32 {
        if mask & (1 << i) == 0 {
            continue;
        }
        let letter = (b'A' + i as u8) as char;
        let root = PathBuf::from(format!("{letter}:\\"));
        let w = wide(&root);
        // SAFETY: valid NUL-terminated string.
        let t = unsafe { GetDriveTypeW(PCWSTR(w.as_ptr())) };
        let mut kind = match t {
            DRIVE_REMOVABLE => DriveKind::Removable,
            DRIVE_FIXED => DriveKind::Fixed,
            DRIVE_REMOTE => DriveKind::Network,
            DRIVE_CDROM => DriveKind::Optical,
            DRIVE_RAMDISK => DriveKind::Ram,
            _ => DriveKind::Unknown,
        };
        let (mut label, mut fs) = (String::new(), String::new());
        let mut google = false;
        match kind {
            DriveKind::Network => {
                if let Some(r) = remote_name(letter) {
                    let r2 = r.trim_start_matches('\\');
                    let mut parts = r2.splitn(2, '\\');
                    let server = parts.next().unwrap_or("");
                    let share = parts.next().unwrap_or(server);
                    label = format!("{share} (\\\\{server})");
                    if r.to_ascii_lowercase().contains("rclone")
                        || share.eq_ignore_ascii_case("gdrive")
                    {
                        kind = DriveKind::Cloud;
                    }
                    // Swift's own rclone mount (see gdrive::mount_args).
                    if share.eq_ignore_ascii_case("GoogleDrive")
                        || share.eq_ignore_ascii_case("gdrive")
                    {
                        google = true;
                        label = "Google Drive".into();
                        // Tells it apart from Google Drive for desktop.
                        fs = "rclone".into();
                    }
                }
            }
            DriveKind::Fixed | DriveKind::Removable | DriveKind::Ram => {
                if let Some((l, f)) = volume_info(&root) {
                    label = l;
                    fs = f;
                }
            }
            _ => {}
        }
        if label == "Google Drive" || label.starts_with("Google Drive") {
            google = true;
            kind = DriveKind::Cloud;
        }
        if label.is_empty() {
            label = match kind {
                DriveKind::Fixed => "Local Disk",
                DriveKind::Removable => "USB Drive",
                DriveKind::Network => "Network Drive",
                DriveKind::Optical => "DVD Drive",
                DriveKind::Ram => "RAM Disk",
                DriveKind::Cloud => "Cloud Drive",
                DriveKind::Phone => "Phone",
                DriveKind::Unknown => "Drive",
            }
            .into();
        }
        // External SSDs and hard disks on USB report "fixed": show them as
        // removable (USB icon, Eject), like Explorer's tray does.
        if kind == DriveKind::Fixed && letter != system_letter() && on_usb(letter) {
            kind = DriveKind::Removable;
        }
        let mut d = DriveInfo::new(root, format!("{label} ({letter}:)"), kind, fs);
        d.google_drive = google;
        out.push(d);
    }
    out.extend(devices::list());
    for d in devices::sync_roots()
        .into_iter()
        .chain(devices::wsl_distros())
    {
        if !out.iter().any(|o| o.root == d.root) {
            out.push(d);
        }
    }
    out
}

fn system_letter() -> char {
    std::env::var("SystemDrive")
        .ok()
        .and_then(|s| s.chars().next())
        .map_or('C', |c| c.to_ascii_uppercase())
}

/// Is the volume on a USB bus? Asks the storage driver; false on any error.
fn on_usb(letter: char) -> bool {
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::Storage::FileSystem::{
        CreateFileW, FILE_FLAGS_AND_ATTRIBUTES, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
    };
    use windows::Win32::System::IO::DeviceIoControl;
    use windows::Win32::System::Ioctl::{
        IOCTL_STORAGE_QUERY_PROPERTY, PropertyStandardQuery, STORAGE_DEVICE_DESCRIPTOR,
        STORAGE_PROPERTY_QUERY, StorageDeviceProperty,
    };
    let path = wide(format!("\\\\.\\{letter}:"));
    // SAFETY: valid string; no access rights needed for this query; the
    // handle is closed below; buffers are sized for the call.
    unsafe {
        let Ok(h) = CreateFileW(
            PCWSTR(path.as_ptr()),
            0,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            None,
            OPEN_EXISTING,
            FILE_FLAGS_AND_ATTRIBUTES(0),
            None,
        ) else {
            return false;
        };
        let q = STORAGE_PROPERTY_QUERY {
            PropertyId: StorageDeviceProperty,
            QueryType: PropertyStandardQuery,
            AdditionalParameters: [0],
        };
        let mut desc = STORAGE_DEVICE_DESCRIPTOR::default();
        let mut got = 0u32;
        let ok = DeviceIoControl(
            h,
            IOCTL_STORAGE_QUERY_PROPERTY,
            Some(&q as *const _ as *const _),
            std::mem::size_of_val(&q) as u32,
            Some(&mut desc as *mut _ as *mut _),
            std::mem::size_of_val(&desc) as u32,
            Some(&mut got),
            None,
        )
        .is_ok();
        let _ = CloseHandle(h);
        // BusTypeUsb = 7
        ok && desc.BusType.0 == 7
    }
}

pub fn capacity(root: &Path) -> Option<(u64, u64)> {
    if devices::is_device(root) {
        return devices::capacity(root);
    }
    // WSL and sync roots: the free space would be the host disk's, which
    // is shown on that disk already.
    let s = root.to_string_lossy();
    if s.starts_with(r"\\wsl") || devices::is_sync_root(root) {
        return None;
    }
    let w = wide(root);
    let (mut avail, mut total, mut free) = (0u64, 0u64, 0u64);
    // SAFETY: out pointers are valid.
    unsafe {
        GetDiskFreeSpaceExW(
            PCWSTR(w.as_ptr()),
            Some(&mut avail),
            Some(&mut total),
            Some(&mut free),
        )
        .ok()?;
    }
    Some((total, avail))
}

/// Eject removable media: lock, dismount, allow removal, eject.
pub fn eject(root: &Path) -> Result<(), String> {
    use windows::Win32::Foundation::{CloseHandle, GENERIC_READ, GENERIC_WRITE};
    use windows::Win32::Storage::FileSystem::{
        CreateFileW, FILE_ATTRIBUTE_NORMAL, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
    };
    use windows::Win32::System::IO::DeviceIoControl;
    use windows::Win32::System::Ioctl::{
        FSCTL_DISMOUNT_VOLUME, FSCTL_LOCK_VOLUME, IOCTL_STORAGE_EJECT_MEDIA,
        IOCTL_STORAGE_MEDIA_REMOVAL, PREVENT_MEDIA_REMOVAL,
    };
    let s = root.to_string_lossy();
    let letter = s
        .chars()
        .next()
        .filter(|c| c.is_ascii_alphabetic())
        .ok_or("not a drive letter")?;
    let dev = wide(format!("\\\\.\\{letter}:"));
    // SAFETY: standard volume handle sequence; handle closed below.
    unsafe {
        let h = CreateFileW(
            PCWSTR(dev.as_ptr()),
            (GENERIC_READ | GENERIC_WRITE).0,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            None,
            OPEN_EXISTING,
            FILE_ATTRIBUTE_NORMAL,
            None,
        )
        .map_err(|e| e.message())?;
        let mut ret = 0u32;
        let r = (|| -> windows::core::Result<()> {
            DeviceIoControl(h, FSCTL_LOCK_VOLUME, None, 0, None, 0, Some(&mut ret), None)?;
            DeviceIoControl(
                h,
                FSCTL_DISMOUNT_VOLUME,
                None,
                0,
                None,
                0,
                Some(&mut ret),
                None,
            )?;
            let pmr = PREVENT_MEDIA_REMOVAL {
                PreventMediaRemoval: false.into(),
            };
            DeviceIoControl(
                h,
                IOCTL_STORAGE_MEDIA_REMOVAL,
                Some(&pmr as *const _ as *const _),
                std::mem::size_of::<PREVENT_MEDIA_REMOVAL>() as u32,
                None,
                0,
                Some(&mut ret),
                None,
            )?;
            DeviceIoControl(
                h,
                IOCTL_STORAGE_EJECT_MEDIA,
                None,
                0,
                None,
                0,
                Some(&mut ret),
                None,
            )?;
            Ok(())
        })();
        let _ = CloseHandle(h);
        r.map_err(|e| {
            if e.code().0 as u32 == 0x8007_0005 {
                "the drive is in use; close open files and try again".to_string()
            } else {
                e.message()
            }
        })
    }
}
