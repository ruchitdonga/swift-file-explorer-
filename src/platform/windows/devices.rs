//! Phones, cameras and other portable devices (MTP) connected over USB or
//! Wi-Fi. They have no drive letter: Windows shows them in "This PC"
//! through the Shell, so they are read the same way, with each storage
//! ("Internal shared storage", "SD card") and its capacity.

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::PROPERTYKEY;
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::System::SystemServices::{SFGAO_FILESYSTEM, SFGAO_FOLDER};
use windows::Win32::UI::Shell::{
    BHID_EnumItems, FOLDERID_ComputerFolder, IEnumShellItems, IShellItem, IShellItem2,
    KF_FLAG_DEFAULT, SHCreateItemFromParsingName, SHGetKnownFolderItem,
    SIGDN_DESKTOPABSOLUTEPARSING, SIGDN_NORMALDISPLAY,
};
use windows::core::{GUID, HSTRING};

use crate::platform::{DriveInfo, DriveKind};

/// System.Capacity and System.FreeSpace.
const FMTID_VOLUME: GUID = GUID::from_u128(0x9b174b35_40ff_11d2_a27e_00c04fc30871);
const PKEY_CAPACITY: PROPERTYKEY = PROPERTYKEY {
    fmtid: FMTID_VOLUME,
    pid: 3,
};
const PKEY_FREE: PROPERTYKEY = PROPERTYKEY {
    fmtid: FMTID_VOLUME,
    pid: 2,
};

/// Device lists are cached a few seconds: asking a phone is slow.
static CACHE: Mutex<Option<(Instant, Vec<DriveInfo>)>> = Mutex::new(None);

/// Is this a device storage (a Shell parsing name, not a path)?
pub fn is_device(root: &Path) -> bool {
    root.as_os_str()
        .to_string_lossy()
        .starts_with("::{20D04FE0-3AEA-1069-A2D8-08002B30309D}\\\\?\\")
}

/// Device storages as drives (kind Phone). Never panics; empty on error.
pub fn list() -> Vec<DriveInfo> {
    if let Ok(c) = CACHE.lock()
        && let Some((t, v)) = c.as_ref()
        && t.elapsed() < Duration::from_secs(8)
    {
        return v.clone();
    }
    super::shell::com_init();
    let v = enumerate().unwrap_or_default();
    if let Ok(mut c) = CACHE.lock() {
        *c = Some((Instant::now(), v.clone()));
    }
    v
}

fn name(item: &IShellItem, how: windows::Win32::UI::Shell::SIGDN) -> Option<String> {
    // SAFETY: the returned string is owned by us and freed right after.
    unsafe {
        let p = item.GetDisplayName(how).ok()?;
        let s = p.to_string().ok();
        CoTaskMemFree(Some(p.0 as *const _));
        s
    }
}

fn children(item: &IShellItem) -> Vec<IShellItem> {
    let mut out = Vec::new();
    // SAFETY: plain COM calls on a live item; the buffer outlives each call.
    unsafe {
        let Ok(en) = item.BindToHandler::<_, IEnumShellItems>(None, &BHID_EnumItems) else {
            return out;
        };
        loop {
            let mut buf = [None];
            let mut got = 0u32;
            if en.Next(&mut buf, Some(&mut got)).is_err() || got == 0 {
                break;
            }
            if let Some(i) = buf[0].take() {
                out.push(i);
            }
            if out.len() > 64 {
                break;
            }
        }
    }
    out
}

fn enumerate() -> Option<Vec<DriveInfo>> {
    // SAFETY: COM is initialised on this thread (com_init).
    let pc: IShellItem =
        unsafe { SHGetKnownFolderItem(&FOLDERID_ComputerFolder, KF_FLAG_DEFAULT, None).ok()? };
    let mut out = Vec::new();
    for dev in children(&pc) {
        // SAFETY: live item.
        let attrs = unsafe { dev.GetAttributes(SFGAO_FILESYSTEM | SFGAO_FOLDER) }.ok()?;
        if attrs.contains(SFGAO_FILESYSTEM) || !attrs.contains(SFGAO_FOLDER) {
            continue; // drive letters are listed already
        }
        let Some(parse) = name(&dev, SIGDN_DESKTOPABSOLUTEPARSING) else {
            continue;
        };
        if !is_device(Path::new(&parse)) {
            continue; // not a portable device (e.g. a media server)
        }
        let dev_name = name(&dev, SIGDN_NORMALDISPLAY).unwrap_or_else(|| "Phone".into());
        let storages = children(&dev);
        let several = storages.len() > 1;
        for st in storages {
            let Some(sp) = name(&st, SIGDN_DESKTOPABSOLUTEPARSING) else {
                continue;
            };
            let st_name = name(&st, SIGDN_NORMALDISPLAY).unwrap_or_default();
            let label = if several || !st_name.is_empty() {
                format!("{dev_name} · {st_name}")
            } else {
                dev_name.clone()
            };
            let mut d = DriveInfo::new(PathBuf::from(sp), label, DriveKind::Phone, "MTP".into());
            if let Some((t, f)) = storage_capacity(&st) {
                d.total = t;
                d.free = f;
                d.has_capacity = true;
            }
            out.push(d);
        }
        if out.len() > 32 {
            break;
        }
    }
    Some(out)
}

fn storage_capacity(st: &IShellItem) -> Option<(u64, u64)> {
    use windows::core::Interface;
    let st2: IShellItem2 = st.cast().ok()?;
    // SAFETY: live item, keys are valid constants.
    let total = unsafe { st2.GetUInt64(&PKEY_CAPACITY) }.ok()?;
    let free = unsafe { st2.GetUInt64(&PKEY_FREE) }.unwrap_or(0);
    (total > 0).then_some((total, free.min(total)))
}

/// Capacity of a device storage by its parsing name.
pub fn capacity(root: &Path) -> Option<(u64, u64)> {
    super::shell::com_init();
    let h = HSTRING::from(root.as_os_str());
    // SAFETY: valid string; COM initialised.
    let item: IShellItem = unsafe { SHCreateItemFromParsingName(&h, None).ok()? };
    storage_capacity(&item)
}

/// Opens a device storage in File Explorer (Swift lists drive paths only).
pub fn open(root: &Path) -> Result<(), String> {
    std::process::Command::new("explorer.exe")
        .arg(root.as_os_str())
        .spawn()
        .map(|_| ())
        .map_err(|e| format!("Could not open the device: {e}"))
}

/// The phone's own picture (as in "This PC"), for a storage of it.
/// Worker only. `None` when Windows has none.
pub fn device_image(storage: &Path, px: u32) -> Option<(Vec<u8>, [usize; 2])> {
    super::shell::com_init();
    // The storage's parsing name is the device's plus "\\SID-{…}".
    let dev = storage.parent().filter(|d| is_device(d))?;
    let img = super::shell::shell_image(dev, px)?;
    // A fully transparent result means "no picture".
    img.0.chunks(4).any(|p| p[3] > 0).then_some(img)
}

/// Computers and devices in File Explorer's "Network" (needs network
/// discovery on): (name, parsing name). Computers come as `\\NAME`, which
/// Swift lists as shares; the rest open in Explorer. Worker only; slow.
pub fn network() -> Vec<(String, PathBuf)> {
    use windows::Win32::UI::Shell::FOLDERID_NetworkFolder;
    super::shell::com_init();
    // SAFETY: COM is initialised on this thread.
    let Ok(net) = (unsafe {
        SHGetKnownFolderItem::<IShellItem>(&FOLDERID_NetworkFolder, KF_FLAG_DEFAULT, None)
    }) else {
        return Vec::new();
    };
    children(&net)
        .iter()
        .filter_map(|i| {
            let parse = name(i, SIGDN_DESKTOPABSOLUTEPARSING)?;
            let shown = name(i, SIGDN_NORMALDISPLAY).unwrap_or_else(|| parse.clone());
            Some((shown, PathBuf::from(parse)))
        })
        .collect()
}
