//! "Preferred DropEffect" clipboard format, so Cut in Swift is a move in
//! Explorer and Cut in Explorer is a move in Swift.

use super::wide;
use windows::Win32::Foundation::{HANDLE, HGLOBAL};
use windows::Win32::System::DataExchange::{
    CloseClipboard, GetClipboardData, IsClipboardFormatAvailable, OpenClipboard,
    RegisterClipboardFormatW, SetClipboardData,
};
use windows::Win32::System::Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock};
use windows::core::PCWSTR;

const DROPEFFECT_COPY: u32 = 1;
const DROPEFFECT_MOVE: u32 = 2;

fn format() -> u32 {
    let name = wide("Preferred DropEffect");
    unsafe { RegisterClipboardFormatW(PCWSTR(name.as_ptr())) }
}

fn open() -> bool {
    for _ in 0..10 {
        if unsafe { OpenClipboard(None) }.is_ok() {
            return true;
        }
        std::thread::sleep(std::time::Duration::from_millis(15));
    }
    false
}

/// Add the drop effect to the files arboard just put on the clipboard.
pub fn set_drop_effect(cut: bool) {
    let fmt = format();
    if fmt == 0 || !open() {
        return;
    }
    unsafe {
        if let Ok(h) = GlobalAlloc(GMEM_MOVEABLE, 4) {
            let p = GlobalLock(h) as *mut u32;
            if !p.is_null() {
                p.write_unaligned(if cut {
                    DROPEFFECT_MOVE
                } else {
                    DROPEFFECT_COPY
                });
                let _ = GlobalUnlock(h);
                let _ = SetClipboardData(fmt, Some(HANDLE(h.0)));
            }
        }
        let _ = CloseClipboard();
    }
}

/// Was the file list on the clipboard cut (move) rather than copied?
/// `None` when the clipboard doesn't say.
pub fn is_cut() -> Option<bool> {
    let fmt = format();
    if fmt == 0 || unsafe { IsClipboardFormatAvailable(fmt) }.is_err() || !open() {
        return None;
    }
    let mut cut = None;
    unsafe {
        if let Ok(h) = GetClipboardData(fmt) {
            let g = HGLOBAL(h.0);
            let p = GlobalLock(g) as *const u32;
            if !p.is_null() {
                cut = Some(p.read_unaligned() & DROPEFFECT_MOVE != 0);
                let _ = GlobalUnlock(g);
            }
        }
        let _ = CloseClipboard();
    }
    cut
}
