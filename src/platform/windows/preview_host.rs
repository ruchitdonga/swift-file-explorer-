//! Hosts a Windows preview handler (the same plug-ins Explorer's preview
//! pane uses: Word, Excel, PowerPoint, Outlook, Visio...) in a child
//! window of Swift's main window. UI thread only (COM STA).

use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, CLSCTX_LOCAL_SERVER, CLSIDFromString, CoCreateInstance, STGM_READ,
};
use windows::Win32::UI::Shell::PropertiesSystem::{IInitializeWithFile, IInitializeWithStream};
use windows::Win32::UI::Shell::{
    ASSOCF_INIT_DEFAULTTOSTAR, ASSOCSTR_SHELLEXTENSION, AssocQueryStringW, IPreviewHandler,
    SHCreateStreamOnFileEx,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DestroyWindow, MoveWindow, WINDOW_EX_STYLE, WS_CHILD, WS_CLIPCHILDREN,
    WS_VISIBLE,
};
use windows::core::{GUID, Interface, PCWSTR, PWSTR, w};

/// Preview handler shell-extension id.
const PREVIEW_HANDLER: PCWSTR = w!("{8895b1c6-b41f-4c1c-a562-0d564250836f}");

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

/// The registered preview handler for `.ext`, if any.
pub fn handler_for(ext: &str) -> Option<GUID> {
    let assoc = wide(&format!(".{ext}"));
    let mut buf = [0u16; 64];
    let mut len = buf.len() as u32;
    // SAFETY: buffers are valid for the call; len is in characters.
    unsafe {
        AssocQueryStringW(
            ASSOCF_INIT_DEFAULTTOSTAR,
            ASSOCSTR_SHELLEXTENSION,
            PCWSTR(assoc.as_ptr()),
            PREVIEW_HANDLER,
            Some(PWSTR(buf.as_mut_ptr())),
            &mut len,
        )
        .ok()
        .ok()?;
        CLSIDFromString(PCWSTR(buf.as_ptr())).ok()
    }
}

/// A live preview in a child window.
pub struct Host {
    handler: IPreviewHandler,
    hwnd: HWND,
    rect: [i32; 4],
}

impl Host {
    /// Show `path` with `clsid` inside `parent` at `rect` (x, y, w, h in
    /// physical pixels of the parent's client area).
    pub fn open(
        parent: isize,
        clsid: &GUID,
        path: &std::path::Path,
        rect: [i32; 4],
    ) -> Option<Self> {
        let [x, y, w, h] = rect;
        let parent = HWND(parent as *mut core::ffi::c_void);
        // SAFETY: plain Win32/COM calls on the UI thread; every pointer
        // passed lives for the duration of its call.
        unsafe {
            super::shell::com_init();
            let handler: IPreviewHandler =
                CoCreateInstance(clsid, None, CLSCTX_INPROC_SERVER | CLSCTX_LOCAL_SERVER).ok()?;
            let p = wide(&path.to_string_lossy());
            let ok = if let Ok(f) = handler.cast::<IInitializeWithFile>() {
                f.Initialize(PCWSTR(p.as_ptr()), STGM_READ.0).is_ok()
            } else if let Ok(s) = handler.cast::<IInitializeWithStream>() {
                match SHCreateStreamOnFileEx(PCWSTR(p.as_ptr()), STGM_READ.0, 0, false, None) {
                    Ok(stream) => s.Initialize(&stream, STGM_READ.0).is_ok(),
                    Err(_) => false,
                }
            } else {
                false
            };
            if !ok {
                return None;
            }
            let hwnd = CreateWindowExW(
                WINDOW_EX_STYLE(0),
                w!("STATIC"),
                w!(""),
                WS_CHILD | WS_VISIBLE | WS_CLIPCHILDREN,
                x,
                y,
                w,
                h,
                Some(parent),
                None,
                None,
                None,
            )
            .ok()?;
            let r = RECT {
                left: 0,
                top: 0,
                right: w,
                bottom: h,
            };
            if handler.SetWindow(hwnd, &r).is_err() || handler.DoPreview().is_err() {
                let _ = handler.Unload();
                let _ = DestroyWindow(hwnd);
                return None;
            }
            Some(Self {
                handler,
                hwnd,
                rect,
            })
        }
    }

    /// Follow layout changes (window resize).
    pub fn set_rect(&mut self, rect: [i32; 4]) {
        if rect == self.rect {
            return;
        }
        self.rect = rect;
        let [x, y, w, h] = rect;
        let r = RECT {
            left: 0,
            top: 0,
            right: w,
            bottom: h,
        };
        // SAFETY: our own child window and handler.
        unsafe {
            let _ = MoveWindow(self.hwnd, x, y, w, h, true);
            let _ = self.handler.SetRect(&r);
        }
    }
}

impl Drop for Host {
    fn drop(&mut self) {
        // SAFETY: unload before destroying the window it draws into.
        unsafe {
            let _ = self.handler.Unload();
            let _ = DestroyWindow(self.hwnd);
        }
    }
}
