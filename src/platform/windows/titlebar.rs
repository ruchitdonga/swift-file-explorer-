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
