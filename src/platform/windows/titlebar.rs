//! The window's title bar, File Explorer style: no "Swift" text or icon
//! drawn in it (the name still shows in the taskbar and Alt+Tab), and its
//! colour matched to Swift's top row so the two read as one bar. Windows'
//! own buttons, snap layouts and dragging stay as they are.

use windows::Win32::Foundation::{COLORREF, HWND};
use windows::Win32::Graphics::Dwm::{
    DWMWA_CAPTION_COLOR, DWMWA_USE_IMMERSIVE_DARK_MODE, DwmSetWindowAttribute,
};
use windows::Win32::UI::Controls::{
    SetWindowThemeAttribute, WTA_NONCLIENT, WTA_OPTIONS, WTNCA_NODRAWCAPTION, WTNCA_NODRAWICON,
};

/// Hide the caption text and icon; dark or light frame; caption colour
/// `rgb` (Windows 11; older Windows ignores the colour).
pub fn apply(hwnd: isize, dark: bool, rgb: [u8; 3]) {
    if hwnd == 0 {
        return;
    }
    let h = HWND(hwnd as *mut _);
    let opts = WTA_OPTIONS {
        dwFlags: WTNCA_NODRAWCAPTION | WTNCA_NODRAWICON,
        dwMask: WTNCA_NODRAWCAPTION | WTNCA_NODRAWICON,
    };
    let dark_v: i32 = dark as i32;
    // COLORREF is 0x00BBGGRR.
    let color = COLORREF(rgb[0] as u32 | (rgb[1] as u32) << 8 | (rgb[2] as u32) << 16);
    // SAFETY: a window of this process; each value outlives its call and its
    // size is passed. Failures (older Windows) just leave the default.
    unsafe {
        let _ = SetWindowThemeAttribute(
            h,
            WTA_NONCLIENT,
            &opts as *const WTA_OPTIONS as *const _,
            std::mem::size_of::<WTA_OPTIONS>() as u32,
        );
        let _ = DwmSetWindowAttribute(
            h,
            DWMWA_USE_IMMERSIVE_DARK_MODE,
            &dark_v as *const i32 as *const _,
            std::mem::size_of::<i32>() as u32,
        );
        let _ = DwmSetWindowAttribute(
            h,
            DWMWA_CAPTION_COLOR,
            &color as *const COLORREF as *const _,
            std::mem::size_of::<COLORREF>() as u32,
        );
    }
}
