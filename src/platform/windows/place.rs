//! Where Swift's picker window goes: over the program that asked, and
//! wholly on its screen (its buttons are at the bottom).

use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GetWindowRect, IsIconic, IsWindowVisible, SWP_NOACTIVATE, SWP_NOZORDER, SetWindowPos,
};

/// `[left, top, right, bottom]` of a `size` window in the middle of `over`,
/// moved and if need be shrunk to lie inside `work`.
fn place(size: [i32; 2], over: [i32; 4], work: [i32; 4]) -> [i32; 4] {
    let one = |i: usize| {
        let n = size[i].min(work[i + 2] - work[i]);
        let at = i32::midpoint(over[i], over[i + 2]) - n / 2;
        let at = at.clamp(work[i], work[i + 2] - n);
        (at, at + n)
    };
    let (x, y) = (one(0), one(1));
    [x.0, y.0, x.1, y.1]
}

/// Put the window `me` over `owner` (0 = none).
pub fn over(me: isize, owner: isize) {
    let (me, owner) = (HWND(me as *mut _), HWND(owner as *mut _));
    let list = |r: RECT| [r.left, r.top, r.right, r.bottom];
    // SAFETY: plain window queries and one move of our own window; every
    // output lives for its call.
    unsafe {
        let usable =
            !owner.is_invalid() && IsWindowVisible(owner).as_bool() && !IsIconic(owner).as_bool();
        let near = if usable { owner } else { me };
        let mut m = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        let (mut a, mut b) = (RECT::default(), RECT::default());
        if !GetMonitorInfoW(MonitorFromWindow(near, MONITOR_DEFAULTTONEAREST), &mut m).as_bool()
            || GetWindowRect(me, &mut a).is_err()
        {
            return;
        }
        let work = list(m.rcWork);
        let on = if usable && GetWindowRect(near, &mut b).is_ok() {
            list(b)
        } else {
            work
        };
        let [l, t, r, d] = place([a.right - a.left, a.bottom - a.top], on, work);
        let how = SWP_NOZORDER | SWP_NOACTIVATE;
        let _ = SetWindowPos(me, None, l, t, r - l, d - t, how);
    }
}

#[test]
fn on_the_screen() {
    let work = [0, 0, 1024, 728];
    assert_eq!(place([800, 600], work, work), [112, 64, 912, 664]);
    // Near the edge, too large, and on a screen to the left.
    assert_eq!(
        place([800, 600], [900, 600, 1000, 700], work),
        [224, 128, 1024, 728]
    );
    assert_eq!(place([1200, 900], work, work), work);
    let left = [-1920, 0, 0, 1040];
    assert_eq!(
        place([800, 600], [-1900, 10, -1800, 50], left),
        [-1920, 0, -1120, 600]
    );
}
