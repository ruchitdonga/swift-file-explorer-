//! Windows 11's Mica window backdrop: the desktop's colours, softly
//! blurred, behind Swift's sidebar, tabs and status bar. Drawn by Windows
//! itself (DWM), so it costs Swift nothing. Needs Windows 11 22H2 (build
//! 22621) or newer; elsewhere Swift paints its own solid backdrop.

use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Dwm::{
    DWMSBT_MAINWINDOW, DWMWA_SYSTEMBACKDROP_TYPE, DWMWA_USE_IMMERSIVE_DARK_MODE,
    DwmExtendFrameIntoClientArea, DwmSetWindowAttribute,
};
use windows::Win32::UI::Controls::MARGINS;

/// Windows build number (e.g. 22631), from the registry.
fn build() -> u32 {
    winreg::RegKey::predef(winreg::enums::HKEY_LOCAL_MACHINE)
        .open_subkey(r"SOFTWARE\Microsoft\Windows NT\CurrentVersion")
        .and_then(|k| k.get_value::<String, _>("CurrentBuildNumber"))
        .ok()
        .and_then(|v| v.trim().parse().ok())
        .unwrap_or(0)
}

/// Can this Windows draw Mica behind a window?
pub fn supported() -> bool {
    build() >= 22621
}

/// Put Mica behind `hwnd` and match the title bar to the theme. Returns
/// false if Windows refused (then Swift keeps its solid backdrop).
pub fn apply(hwnd: isize, dark: bool) -> bool {
    if hwnd == 0 {
        return false;
    }
    let h = HWND(hwnd as *mut _);
    let dark_v: i32 = dark as i32;
    let backdrop = DWMSBT_MAINWINDOW;
    // SAFETY: valid window handle from this process; the values outlive the
    // calls and their sizes are passed.
    unsafe {
        let _ = DwmSetWindowAttribute(
            h,
            DWMWA_USE_IMMERSIVE_DARK_MODE,
            &dark_v as *const i32 as *const _,
            std::mem::size_of::<i32>() as u32,
        );
        // The backdrop shows through the whole client area.
        let m = MARGINS {
            cxLeftWidth: -1,
            cxRightWidth: -1,
            cyTopHeight: -1,
            cyBottomHeight: -1,
        };
        let _ = DwmExtendFrameIntoClientArea(h, &m);
        DwmSetWindowAttribute(
            h,
            DWMWA_SYSTEMBACKDROP_TYPE,
            &backdrop as *const _ as *const _,
            std::mem::size_of_val(&backdrop) as u32,
        )
        .is_ok()
    }
}
