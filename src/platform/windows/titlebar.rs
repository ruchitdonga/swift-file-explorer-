//! Swift draws its own title bar (tabs in it, like File Explorer). Windows
//! 11 still rounds the corners of such a window when asked.

use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Dwm::{
    DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND, DwmSetWindowAttribute,
};

/// Rounded window corners (Windows 11; older Windows ignores it).
pub fn round_corners(hwnd: isize) {
    if hwnd == 0 {
        return;
    }
    let pref = DWMWCP_ROUND;
    // SAFETY: a window of this process; the value outlives the call and its
    // size is passed.
    unsafe {
        let _ = DwmSetWindowAttribute(
            HWND(hwnd as *mut _),
            DWMWA_WINDOW_CORNER_PREFERENCE,
            &pref as *const _ as *const _,
            std::mem::size_of_val(&pref) as u32,
        );
    }
}

/// No frame at all, for a see-through window that draws its own shape. The
/// window library keeps the frame's styles and only hides it: Windows 11
/// still draws a thin edge then, and a window that is cut to a shape gets
/// the old frame. Showing the window sets the styles again, so call this
/// often; it does nothing when they are gone.
pub fn plain(hwnd: isize) {
    use windows::Win32::UI::WindowsAndMessaging::{
        GWL_STYLE, GetWindowLongPtrW, SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE,
        SWP_NOZORDER, SetWindowLongPtrW, SetWindowPos, WS_CAPTION, WS_MAXIMIZEBOX, WS_MINIMIZEBOX,
        WS_POPUP, WS_SYSMENU, WS_THICKFRAME,
    };
    let frame = WS_CAPTION | WS_THICKFRAME | WS_SYSMENU | WS_MINIMIZEBOX | WS_MAXIMIZEBOX;
    let h = HWND(hwnd as *mut _);
    // SAFETY: a window of this process, on its own thread.
    unsafe {
        let old = GetWindowLongPtrW(h, GWL_STYLE);
        if old == 0 || old & frame.0 as isize == 0 {
            return;
        }
        SetWindowLongPtrW(
            h,
            GWL_STYLE,
            (old & !(frame.0 as isize)) | WS_POPUP.0 as isize,
        );
        let _ = SetWindowPos(
            h,
            None,
            0,
            0,
            0,
            0,
            SWP_FRAMECHANGED | SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER,
        );
    }
}

/// Dark or light Windows menus (the native right-click menu, "Show more
/// options") to match Swift's theme. Uses the same uxtheme entry points
/// File Explorer uses (Windows 10 1903+); older Windows keeps light menus.
static DARK: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
static APPLIED: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);

pub fn menu_theme(dark: bool) {
    use std::sync::atomic::Ordering;
    use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
    use windows::core::{PCSTR, w};
    DARK.store(dark, Ordering::Relaxed);
    // Only when it changes (called every frame from the app).
    let want = if dark { 2 } else { 1 };
    if APPLIED.swap(want, Ordering::Relaxed) == want {
        return;
    }
    // SAFETY: uxtheme.dll is a system library; ordinals 135
    // (SetPreferredAppMode) and 136 (FlushMenuThemes) are only called when
    // present, with the signatures they have had since 1903.
    unsafe {
        let Ok(ux) = LoadLibraryW(w!("uxtheme.dll")) else {
            return;
        };
        let set = GetProcAddress(ux, PCSTR(135usize as *const u8));
        let flush = GetProcAddress(ux, PCSTR(136usize as *const u8));
        if let Some(set) = set {
            let set: extern "system" fn(i32) -> i32 = std::mem::transmute(set);
            // 2 = force dark, 3 = force light.
            set(if dark { 2 } else { 3 });
        }
        if let Some(flush) = flush {
            let flush: extern "system" fn() = std::mem::transmute(flush);
            flush();
        }
    }
}

/// Lets a window (the native menu's owner) use dark menus when Swift is
/// dark (uxtheme AllowDarkModeForWindow, ordinal 133).
pub fn allow_dark(hwnd: isize) {
    use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
    use windows::core::{PCSTR, w};
    let dark = DARK.load(std::sync::atomic::Ordering::Relaxed);
    // SAFETY: as in menu_theme; the window belongs to this process.
    unsafe {
        let Ok(ux) = LoadLibraryW(w!("uxtheme.dll")) else {
            return;
        };
        if let Some(f) = GetProcAddress(ux, PCSTR(133usize as *const u8)) {
            let f: extern "system" fn(isize, i32) -> i32 = std::mem::transmute(f);
            f(hwnd, dark as i32);
        }
    }
}
