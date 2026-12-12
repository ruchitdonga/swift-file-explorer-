//! Windows shell integration: system icons, the native context menu
//! ("Show more options"), the native Properties dialog, .lnk targets,
//! drag out to other apps, UNC share listing and network drive dialogs.

use super::wide;
use std::ffi::c_void;
use std::path::{Path, PathBuf};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, DIB_RGB_COLORS, DeleteObject, GetDC, GetDIBits, HGDIOBJ,
    ReleaseDC,
};
use windows::Win32::NetworkManagement::NetManagement::{MAX_PREFERRED_LENGTH, NetApiBufferFree};
use windows::Win32::NetworkManagement::WNet::{WNetConnectionDialog, WNetDisconnectDialog};
use windows::Win32::Storage::FileSystem::{NetShareEnum, SHARE_INFO_1};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
    CoTaskMemFree, IDataObject, IPersistFile, STGM_READ,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Ole::{DROPEFFECT_COPY, DROPEFFECT_LINK, DROPEFFECT_MOVE};
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::Shell::Common::ITEMIDLIST;
use windows::Win32::UI::Shell::{
    CMF_EXTENDEDVERBS, CMF_NORMAL, CMINVOKECOMMANDINFO, IContextMenu, IContextMenu2, IContextMenu3,
    IShellFolder, IShellLinkW, SHBindToParent, SHDoDragDrop, SHFILEINFOW, SHGFI_ICON,
    SHGFI_LARGEICON, SHGFI_SMALLICON, SHGFI_USEFILEATTRIBUTES, SHGetFileInfoW, SHOP_FILEPATH,
    SHObjectProperties, SHParseDisplayName, ShellLink,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyIcon, DestroyMenu, DestroyWindow,
    EnumThreadWindows, GetIconInfo, HICON, ICONINFO, IsWindowVisible, PostMessageW, RegisterClassW,
    SW_SHOWNORMAL, SetForegroundWindow, TPM_RETURNCMD, TPM_RIGHTBUTTON, TrackPopupMenuEx,
    WINDOW_EX_STYLE, WM_NULL, WNDCLASSW, WS_POPUP,
};
use windows::core::{Interface, PCSTR, PCWSTR};

const RESOURCETYPE_DISK: u32 = 1;
const FILE_ATTRIBUTE_NORMAL: u32 = 0x80;
const FILE_ATTRIBUTE_DIRECTORY: u32 = 0x10;

/// Initialise COM (STA) on the calling worker thread. Safe to repeat.
pub fn com_init() {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
    }
}

/// The app's main window: the visible top-level window of the UI thread.
/// Call on the UI thread.
pub fn main_window() -> isize {
    unsafe extern "system" fn cb(hwnd: HWND, out: LPARAM) -> windows::core::BOOL {
        unsafe {
            if IsWindowVisible(hwnd).as_bool() {
                *(out.0 as *mut isize) = hwnd.0 as isize;
                return false.into();
            }
        }
        true.into()
    }
    let mut found: isize = 0;
    unsafe {
        let _ = EnumThreadWindows(
            GetCurrentThreadId(),
            Some(cb),
            LPARAM(&mut found as *mut isize as isize),
        );
    }
    found
}

fn hwnd(h: isize) -> Option<HWND> {
    (h != 0).then_some(HWND(h as *mut c_void))
}

/// Icon for a file type (by extension, never touching the file) or for a
/// specific file (exe, ico, lnk carry their own icons). Worker only.
/// Returns RGBA pixels.
pub fn file_icon(
    path: &Path,
    by_ext: bool,
    is_dir: bool,
    large: bool,
) -> Option<(Vec<u8>, [usize; 2])> {
    if large && let Some(px) = jumbo_icon(path, by_ext, is_dir) {
        return Some(px);
    }
    let w = wide(path);
    let mut info = SHFILEINFOW::default();
    let mut flags = SHGFI_ICON
        | if large {
            SHGFI_LARGEICON
        } else {
            SHGFI_SMALLICON
        };
    if by_ext {
        flags |= SHGFI_USEFILEATTRIBUTES;
    }
    let attrs = if is_dir {
        FILE_ATTRIBUTE_DIRECTORY
    } else {
        FILE_ATTRIBUTE_NORMAL
    };
    let ok = unsafe {
        SHGetFileInfoW(
            PCWSTR(w.as_ptr()),
            windows::Win32::Storage::FileSystem::FILE_FLAGS_AND_ATTRIBUTES(attrs),
            Some(&mut info),
            std::mem::size_of::<SHFILEINFOW>() as u32,
            flags,
        )
    };
    if ok == 0 || info.hIcon.is_invalid() {
        return None;
    }
    let out = unsafe { hicon_to_rgba(info.hIcon) };
    unsafe {
        let _ = DestroyIcon(info.hIcon);
    }
    out
}

unsafe fn hicon_to_rgba(icon: HICON) -> Option<(Vec<u8>, [usize; 2])> {
    unsafe {
        let mut ii = ICONINFO::default();
        GetIconInfo(icon, &mut ii).ok()?;
        let color = ii.hbmColor;
        let mask = ii.hbmMask;
        let dc = GetDC(None);
        let mut bmi = BITMAPINFO::default();
        bmi.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
        // First call fills in the size.
        let res = if !color.is_invalid() {
            GetDIBits(dc, color, 0, 0, None, &mut bmi, DIB_RGB_COLORS)
        } else {
            0
        };
        let mut out = None;
        if res != 0 {
            let (w, h) = (bmi.bmiHeader.biWidth, bmi.bmiHeader.biHeight.abs());
            if w > 0 && h > 0 && w <= 256 && h <= 256 {
                bmi.bmiHeader.biBitCount = 32;
                bmi.bmiHeader.biCompression = BI_RGB.0;
                bmi.bmiHeader.biHeight = -h; // top-down
                let mut px = vec![0u8; (w * h * 4) as usize];
                if GetDIBits(
                    dc,
                    color,
                    0,
                    h as u32,
                    Some(px.as_mut_ptr() as *mut c_void),
                    &mut bmi,
                    DIB_RGB_COLORS,
                ) != 0
                {
                    let has_alpha = px.chunks_exact(4).any(|p| p[3] != 0);
                    for p in px.chunks_exact_mut(4) {
                        p.swap(0, 2); // BGRA -> RGBA
                        if !has_alpha && (p[0] | p[1] | p[2]) != 0 {
                            p[3] = 255;
                        }
                    }
                    out = Some((px, [w as usize, h as usize]));
                }
            }
        }
        ReleaseDC(None, dc);
        if !color.is_invalid() {
            let _ = DeleteObject(HGDIOBJ(color.0));
        }
        if !mask.is_invalid() {
            let _ = DeleteObject(HGDIOBJ(mask.0));
        }
        out
    }
}

/// The native Properties dialog (optionally on a named page, such as
/// "Previous Versions"). Returns immediately; the dialog is modeless.
pub fn properties_dialog(owner: isize, path: &Path, page: Option<&str>) -> bool {
    let w = wide(path);
    let p = page.map(wide);
    unsafe {
        SHObjectProperties(
            hwnd(owner),
            SHOP_FILEPATH,
            PCWSTR(w.as_ptr()),
            p.as_ref().map_or(PCWSTR::null(), |p| PCWSTR(p.as_ptr())),
        )
        .as_bool()
    }
}

/// Target of a .lnk shortcut (worker, COM initialised).
pub fn resolve_lnk(path: &Path) -> Option<PathBuf> {
    com_init();
    unsafe {
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).ok()?;
        let pf: IPersistFile = link.cast().ok()?;
        let w = wide(path);
        pf.Load(PCWSTR(w.as_ptr()), STGM_READ).ok()?;
        let mut buf = [0u16; 32768];
        link.GetPath(&mut buf, std::ptr::null_mut(), 0).ok()?;
        let s = super::from_wide(&buf);
        (!s.is_empty()).then(|| PathBuf::from(s))
    }
}

/// Absolute PIDLs freed on drop.
struct Pidls(Vec<*mut ITEMIDLIST>);

impl Drop for Pidls {
    fn drop(&mut self) {
        for p in &self.0 {
            unsafe { CoTaskMemFree(Some(*p as *const c_void)) };
        }
    }
}

/// Parent folder + child ids for items that share one parent folder.
unsafe fn ui_object<T: Interface>(owner: Option<HWND>, paths: &[PathBuf]) -> Option<(T, Pidls)> {
    unsafe {
        let mut pidls = Pidls(Vec::new());
        for p in paths {
            let w = wide(p);
            let mut pidl: *mut ITEMIDLIST = std::ptr::null_mut();
            SHParseDisplayName(PCWSTR(w.as_ptr()), None, &mut pidl, 0, None).ok()?;
            pidls.0.push(pidl);
        }
        let mut parent: Option<IShellFolder> = None;
        let mut children: Vec<*const ITEMIDLIST> = Vec::new();
        for &pidl in &pidls.0 {
            let mut last: *mut ITEMIDLIST = std::ptr::null_mut();
            let folder: IShellFolder = SHBindToParent(pidl, Some(&mut last)).ok()?;
            parent.get_or_insert(folder);
            children.push(last as *const ITEMIDLIST);
        }
        let parent = parent?;
        let obj: T = parent
            .GetUIObjectOf(owner.unwrap_or_default(), &children, None)
            .ok()?;
        Some((obj, pidls))
    }
}

thread_local! {
    static MENU3: std::cell::RefCell<Option<IContextMenu3>> = const { std::cell::RefCell::new(None) };
    static MENU2: std::cell::RefCell<Option<IContextMenu2>> = const { std::cell::RefCell::new(None) };
}

unsafe extern "system" fn menu_wndproc(h: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        // Let "Send to" / "Open with" submenus fill themselves in.
        let mut result = LRESULT(0);
        let handled = MENU3.with(|m| {
            m.borrow()
                .as_ref()
                .is_some_and(|c| c.HandleMenuMsg2(msg, wp, lp, Some(&mut result)).is_ok())
        }) || MENU2.with(|m| {
            m.borrow()
                .as_ref()
                .is_some_and(|c| c.HandleMenuMsg(msg, wp, lp).is_ok())
        });
        if handled {
            return result;
        }
        DefWindowProcW(h, msg, wp, lp)
    }
}

/// Show Windows' own context menu for `paths` at screen pixel (x, y).
/// Blocks until the menu closes: run it on its own thread.
pub fn native_context_menu(
    paths: Vec<PathBuf>,
    x: i32,
    y: i32,
    extended: bool,
) -> Result<(), String> {
    com_init();
    unsafe {
        let inst = GetModuleHandleW(None).map_err(|e| e.to_string())?;
        let class = wide("SwiftShellMenu");
        let wc = WNDCLASSW {
            lpfnWndProc: Some(menu_wndproc),
            hInstance: inst.into(),
            lpszClassName: PCWSTR(class.as_ptr()),
            ..Default::default()
        };
        RegisterClassW(&wc); // fails harmlessly if already registered
        let win = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            PCWSTR(class.as_ptr()),
            PCWSTR::null(),
            WS_POPUP,
            x,
            y,
            1,
            1,
            None,
            None,
            Some(inst.into()),
            None,
        )
        .map_err(|e| e.to_string())?;
        let res = (|| {
            let (cm, _pidls) = ui_object::<IContextMenu>(Some(win), &paths)
                .ok_or_else(|| "Windows has no menu for these items".to_string())?;
            MENU3.with(|m| *m.borrow_mut() = cm.cast().ok());
            MENU2.with(|m| *m.borrow_mut() = cm.cast().ok());
            let menu = CreatePopupMenu().map_err(|e| e.to_string())?;
            let mut flags = CMF_NORMAL;
            if extended {
                flags |= CMF_EXTENDEDVERBS;
            }
            let shown = cm.QueryContextMenu(menu, 0, 1, 0x7FFF, flags).is_ok();
            let mut err = Ok(());
            if shown {
                let _ = SetForegroundWindow(win);
                let cmd =
                    TrackPopupMenuEx(menu, (TPM_RETURNCMD | TPM_RIGHTBUTTON).0, x, y, win, None);
                let _ = PostMessageW(Some(win), WM_NULL, WPARAM(0), LPARAM(0));
                let id = cmd.0 as u32;
                if id > 0 {
                    let info = CMINVOKECOMMANDINFO {
                        cbSize: std::mem::size_of::<CMINVOKECOMMANDINFO>() as u32,
                        hwnd: win,
                        lpVerb: PCSTR((id - 1) as usize as *const u8),
                        nShow: SW_SHOWNORMAL.0,
                        ..Default::default()
                    };
                    err = cm.InvokeCommand(&info).map_err(|e| e.to_string());
                }
            }
            let _ = DestroyMenu(menu);
            MENU3.with(|m| *m.borrow_mut() = None);
            MENU2.with(|m| *m.borrow_mut() = None);
            err
        })();
        let _ = DestroyWindow(win);
        res
    }
}

/// Drag `paths` out to Explorer / other apps (OLE drag and drop).
/// Runs a modal loop: call on the UI thread. Returns true if dropped.
pub fn drag_out(owner: isize, paths: &[PathBuf]) -> bool {
    unsafe {
        let Some((data, _pidls)) = ui_object::<IDataObject>(hwnd(owner), paths) else {
            return false;
        };
        SHDoDragDrop(
            hwnd(owner),
            &data,
            None,
            DROPEFFECT_COPY | DROPEFFECT_MOVE | DROPEFFECT_LINK,
        )
        .is_ok()
    }
}

/// Disk shares of `\\server` (worker only).
pub fn list_shares(server: &str) -> Result<Vec<String>, String> {
    let w = wide(server);
    let mut buf: *mut u8 = std::ptr::null_mut();
    let (mut read, mut total) = (0u32, 0u32);
    let rc = unsafe {
        NetShareEnum(
            PCWSTR(w.as_ptr()),
            1,
            &mut buf,
            MAX_PREFERRED_LENGTH,
            &mut read,
            &mut total,
            None,
        )
    };
    if rc != 0 {
        return Err(format!("Can't list shares on {server} (error {rc})"));
    }
    let mut out = Vec::new();
    unsafe {
        let items = std::slice::from_raw_parts(buf as *const SHARE_INFO_1, read as usize);
        for it in items {
            // STYPE_DISKTREE = 0; skip special/admin shares (C$, IPC$).
            let t = it.shi1_type.0;
            if t & 0xFF == 0 && t & 0x8000_0000 == 0 {
                let name = it.shi1_netname.to_string().unwrap_or_default();
                if !name.is_empty() && !name.ends_with('$') {
                    out.push(name);
                }
            }
        }
        NetApiBufferFree(Some(buf as *const c_void));
    }
    out.sort_by(|a, b| crate::util::natural_cmp(a, b));
    Ok(out)
}

/// Windows' "Map Network Drive" dialog. Blocks: run on a worker.
pub fn map_drive_dialog(owner: isize) -> Result<(), String> {
    let rc = unsafe { WNetConnectionDialog(hwnd(owner).unwrap_or_default(), RESOURCETYPE_DISK) }.0;
    match rc {
        0 | 0xFFFF_FFFF => Ok(()), // done / cancelled
        e => Err(format!("Could not map the drive (error {e})")),
    }
}

/// Windows' "Disconnect Network Drives" dialog. Blocks: run on a worker.
pub fn disconnect_drive_dialog(owner: isize) -> Result<(), String> {
    let rc = unsafe { WNetDisconnectDialog(hwnd(owner), RESOURCETYPE_DISK) }.0;
    match rc {
        0 | 0xFFFF_FFFF => Ok(()),
        e => Err(format!("Could not disconnect (error {e})")),
    }
}

/// Set the desktop wallpaper (an explicit menu click only). Windows
/// stores the choice under HKCU\Control Panel\Desktop\Wallpaper itself.
pub fn set_wallpaper(file: &Path) -> Result<(), String> {
    use windows::Win32::UI::WindowsAndMessaging::{
        SPI_SETDESKWALLPAPER, SPIF_SENDCHANGE, SPIF_UPDATEINIFILE, SystemParametersInfoW,
    };
    let s = file.to_string_lossy();
    let plain = s.strip_prefix(r"\\?\").unwrap_or(&s);
    let mut wide: Vec<u16> = plain.encode_utf16().chain(Some(0)).collect();
    // SAFETY: `wide` is a NUL-terminated buffer that outlives the call.
    unsafe {
        SystemParametersInfoW(
            SPI_SETDESKWALLPAPER,
            0,
            Some(wide.as_mut_ptr().cast()),
            SPIF_UPDATEINIFILE | SPIF_SENDCHANGE,
        )
    }
    .map_err(|e| e.message())
}

/// Mount an ISO (read-only) or VHD/VHDX like Explorer's "Mount". Returns
/// the new drive root when one appears within a few seconds.
pub fn mount_image(file: &Path) -> Result<Option<PathBuf>, String> {
    use windows::Win32::Foundation::{CloseHandle, HANDLE};
    use windows::Win32::Storage::FileSystem::GetLogicalDrives;
    use windows::Win32::Storage::Vhd::{
        ATTACH_VIRTUAL_DISK_FLAG_PERMANENT_LIFETIME, ATTACH_VIRTUAL_DISK_FLAG_READ_ONLY,
        AttachVirtualDisk, OPEN_VIRTUAL_DISK_FLAG_NONE, OpenVirtualDisk,
        VIRTUAL_DISK_ACCESS_ATTACH_RO, VIRTUAL_DISK_ACCESS_ATTACH_RW, VIRTUAL_DISK_ACCESS_GET_INFO,
        VIRTUAL_STORAGE_TYPE, VIRTUAL_STORAGE_TYPE_DEVICE_ISO, VIRTUAL_STORAGE_TYPE_DEVICE_VHD,
        VIRTUAL_STORAGE_TYPE_DEVICE_VHDX, VIRTUAL_STORAGE_TYPE_VENDOR_MICROSOFT,
    };
    let ext = file
        .extension()
        .map(|e| e.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    let (dev, iso) = match ext.as_str() {
        "iso" | "img" => (VIRTUAL_STORAGE_TYPE_DEVICE_ISO, true),
        "vhd" => (VIRTUAL_STORAGE_TYPE_DEVICE_VHD, false),
        "vhdx" => (VIRTUAL_STORAGE_TYPE_DEVICE_VHDX, false),
        _ => return Err("Not a disk image".into()),
    };
    let vst = VIRTUAL_STORAGE_TYPE {
        DeviceId: dev,
        VendorId: VIRTUAL_STORAGE_TYPE_VENDOR_MICROSOFT,
    };
    let path = windows::core::HSTRING::from(file.as_os_str());
    let access = if iso {
        VIRTUAL_DISK_ACCESS_ATTACH_RO
    } else {
        VIRTUAL_DISK_ACCESS_ATTACH_RW
    };
    // SAFETY: plain Win32 calls; the handle is closed on every path.
    unsafe {
        let before = GetLogicalDrives();
        let mut h = HANDLE::default();
        let r = OpenVirtualDisk(
            &vst,
            &path,
            access | VIRTUAL_DISK_ACCESS_GET_INFO,
            OPEN_VIRTUAL_DISK_FLAG_NONE,
            None,
            &mut h,
        );
        if r.0 != 0 {
            return Err(windows::core::Error::from(r.to_hresult()).message());
        }
        let mut flags = ATTACH_VIRTUAL_DISK_FLAG_PERMANENT_LIFETIME;
        if iso {
            flags |= ATTACH_VIRTUAL_DISK_FLAG_READ_ONLY;
        }
        let r = AttachVirtualDisk(h, None, flags, 0, None, None);
        let _ = CloseHandle(h);
        if r.0 != 0 {
            let msg = windows::core::Error::from(r.to_hresult()).message();
            return Err(if iso {
                msg
            } else {
                format!("{msg} (mounting a VHD needs administrator rights)")
            });
        }
        // The volume shows up asynchronously.
        for _ in 0..30 {
            let new = GetLogicalDrives() & !before;
            if new != 0 {
                let letter = (b'A' + new.trailing_zeros() as u8) as char;
                return Ok(Some(PathBuf::from(format!("{letter}:\\"))));
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        Ok(None)
    }
}

/// The file type's big icon from the shell's jumbo image list (up to
/// 256 px: WinRAR, 7-Zip, Office… icons as Explorer shows them), trimmed
/// of transparent padding and scaled to at most 96 px.
fn jumbo_icon(path: &Path, by_ext: bool, is_dir: bool) -> Option<(Vec<u8>, [usize; 2])> {
    use windows::Win32::UI::Controls::{IImageList, ILD_TRANSPARENT};
    use windows::Win32::UI::Shell::{SHGFI_SYSICONINDEX, SHGetImageList, SHIL_JUMBO};
    let w = wide(path);
    let mut info = SHFILEINFOW::default();
    let mut flags = SHGFI_SYSICONINDEX;
    if by_ext {
        flags |= SHGFI_USEFILEATTRIBUTES;
    }
    let attrs = if is_dir {
        FILE_ATTRIBUTE_DIRECTORY
    } else {
        FILE_ATTRIBUTE_NORMAL
    };
    // SAFETY: valid NUL-terminated path and out struct; the icon handle we
    // get from the image list is destroyed below.
    unsafe {
        let ok = SHGetFileInfoW(
            PCWSTR(w.as_ptr()),
            windows::Win32::Storage::FileSystem::FILE_FLAGS_AND_ATTRIBUTES(attrs),
            Some(&mut info),
            std::mem::size_of::<SHFILEINFOW>() as u32,
            flags,
        );
        if ok == 0 {
            return None;
        }
        let list: IImageList = SHGetImageList(SHIL_JUMBO as i32).ok()?;
        let icon = list.GetIcon(info.iIcon, ILD_TRANSPARENT.0).ok()?;
        let out = hicon_to_rgba(icon);
        let _ = DestroyIcon(icon);
        let (px, size) = out?;
        Some(trim_and_fit(px, size, 96))
    }
}

/// Crop transparent borders (types without a 256 px icon come back as a
/// small icon in the corner of a 256 px canvas), then shrink to `max`.
fn trim_and_fit(px: Vec<u8>, size: [usize; 2], max: u32) -> (Vec<u8>, [usize; 2]) {
    let [w, h] = size;
    let (mut x0, mut y0, mut x1, mut y1) = (w, h, 0, 0);
    for y in 0..h {
        for x in 0..w {
            if px.get((y * w + x) * 4 + 3).copied().unwrap_or(0) > 8 {
                x0 = x0.min(x);
                y0 = y0.min(y);
                x1 = x1.max(x + 1);
                y1 = y1.max(y + 1);
            }
        }
    }
    if x1 <= x0 || y1 <= y0 {
        return (px, size);
    }
    // Keep it square around the content.
    let side = (x1 - x0).max(y1 - y0);
    let cx = (x0 + x1) / 2;
    let cy = (y0 + y1) / 2;
    let sx = cx.saturating_sub(side / 2).min(w.saturating_sub(side));
    let sy = cy.saturating_sub(side / 2).min(h.saturating_sub(side));
    let Some(img) = image::RgbaImage::from_raw(w as u32, h as u32, px.clone()) else {
        return (px, size);
    };
    let crop =
        image::imageops::crop_imm(&img, sx as u32, sy as u32, side as u32, side as u32).to_image();
    let out = if side as u32 > max {
        image::imageops::resize(&crop, max, max, image::imageops::FilterType::Triangle)
    } else {
        crop
    };
    let s = [out.width() as usize, out.height() as usize];
    (out.into_raw(), s)
}
