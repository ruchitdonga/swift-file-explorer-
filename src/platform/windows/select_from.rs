//! "Open file location" with Swift as the default file manager.
//!
//! Windows' own search, browsers and other apps show a file with
//! SHOpenFolderAndSelectItems. It opens the folder with the default file
//! manager, passing only the folder, then looks for the window of that
//! folder in the ShellWindows list and tells it which items to select. So a
//! Swift that was started with a folder lists itself there for a few
//! seconds and listens for that. Nothing is left behind afterwards.

use std::ffi::c_void;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{E_NOTIMPL, HWND, LPARAM, LRESULT, RECT, S_FALSE, WPARAM};
use windows::Win32::System::Com::{
    CLSCTX_ALL, CoCreateInstance, CoTaskMemFree, DISPATCH_FLAGS, DISPPARAMS, EXCEPINFO, IDispatch,
    IDispatch_Impl, IServiceProvider, IServiceProvider_Impl, IStream, ITypeInfo,
};
use windows::Win32::System::Ole::{IOleWindow_Impl, OLEMENUGROUPWIDTHS};
use windows::Win32::System::Variant::{InitVariantFromBuffer, VARIANT};
use windows::Win32::UI::Controls::{LPFNSVADDPROPSHEETPAGE, TBBUTTON};
use windows::Win32::UI::Shell::Common::ITEMIDLIST;
use windows::Win32::UI::Shell::{
    _SVGIO, FOLDERSETTINGS, ILCombine, ILFree, ILGetSize, IShellBrowser, IShellBrowser_Impl,
    IShellView, IShellView_Impl, IShellWindows, SHGetNameFromIDList, SHParseDisplayName,
    SIGDN_FILESYSPATH, SVSI_SELECT, SWC_EXPLORER, ShellWindows,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DestroyWindow, DispatchMessageW, HMENU, MSG, MWMO_INPUTAVAILABLE,
    MsgWaitForMultipleObjectsEx, PM_REMOVE, PeekMessageW, QS_ALLINPUT, TranslateMessage,
    WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_POPUP,
};
use windows::core::{
    BOOL, GUID, HRESULT, IUnknown, IUnknownImpl, Interface, PCWSTR, Ref, implement, w,
};

/// How long after the start someone may still name the items.
const LISTEN: Duration = Duration::from_secs(6);
/// Several items arrive one by one: wait this long for the next one.
const MORE: Duration = Duration::from_millis(250);

/// Tests set SWIFT_SELECT_LOG to see what Windows asks for.
fn log(text: &str) {
    #[cfg(debug_assertions)]
    if let Some(f) = std::env::var_os("SWIFT_SELECT_LOG") {
        use std::io::Write;
        if let Ok(mut f) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(f)
        {
            let _ = writeln!(f, "{text}");
        }
    }
    let _ = text;
}

/// An item list from the shell, freed when dropped.
struct Pidl(*mut ITEMIDLIST);

impl Drop for Pidl {
    fn drop(&mut self) {
        // SAFETY: allocated by the shell and owned here.
        unsafe { ILFree(Some(self.0)) }
    }
}

// SAFETY: a plain block of memory that is only read.
unsafe impl Send for Pidl {}
// SAFETY: as above.
unsafe impl Sync for Pidl {}

/// The items named so far.
#[derive(Default)]
struct Asked(Mutex<Vec<PathBuf>>);

impl Asked {
    fn get(&self) -> Vec<PathBuf> {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }
    fn add(&self, p: PathBuf) {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(p);
    }
}

/// Listen on a thread of its own; `found` gets the items to select, once.
pub fn listen(folder: PathBuf, found: impl FnOnce(Vec<PathBuf>) + Send + 'static) {
    let _ = std::thread::Builder::new()
        .name("select-from".into())
        .spawn(move || {
            super::shell::com_init();
            match run(&folder) {
                Ok(v) if !v.is_empty() => found(v),
                Ok(_) => log("nothing asked"),
                Err(e) => log(&format!("error {e}")),
            }
        });
}

fn run(folder: &Path) -> windows::core::Result<Vec<PathBuf>> {
    let wide = super::wide(folder);
    let mut pidl = std::ptr::null_mut();
    // SAFETY: `wide` is null-terminated and outlives the call.
    unsafe { SHParseDisplayName(PCWSTR(wide.as_ptr()), None, &mut pidl, 0, None)? };
    let pidl = Arc::new(Pidl(pidl));
    let asked = Arc::new(Asked::default());
    // SAFETY: a hidden window of a system class, destroyed below.
    let hwnd = unsafe {
        CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            w!("STATIC"),
            None,
            WS_POPUP,
            0,
            0,
            0,
            0,
            None,
            None,
            None,
            None,
        )?
    };
    let us: IDispatch = Listed {
        folder: pidl.clone(),
        hwnd: hwnd.0 as isize,
        asked: asked.clone(),
    }
    .into();
    let r = listed(&us, &pidl, hwnd, &asked);
    // SAFETY: created above on this thread.
    let _ = unsafe { DestroyWindow(hwnd) };
    r?;
    let v = asked.get();
    Ok(v)
}

fn listed(us: &IDispatch, pidl: &Pidl, hwnd: HWND, asked: &Asked) -> windows::core::Result<()> {
    // SAFETY: plain COM calls; `pidl` is a valid item list of that size.
    let (windows, cookie) = unsafe {
        let windows: IShellWindows = CoCreateInstance(&ShellWindows, None, CLSCTX_ALL)?;
        let place = InitVariantFromBuffer(pidl.0 as *const c_void, ILGetSize(Some(pidl.0)))?;
        let cookie = windows.Register(us, hwnd.0 as i32, SWC_EXPLORER)?;
        if let Err(e) = windows.OnNavigate(cookie, &place) {
            let _ = windows.Revoke(cookie);
            return Err(e);
        }
        (windows, cookie)
    };
    log("listed");
    let mut until = Instant::now() + LISTEN;
    let mut count = 0;
    loop {
        let left = until.saturating_duration_since(Instant::now());
        if left.is_zero() {
            break;
        }
        // SAFETY: the usual message loop; COM calls us through it.
        unsafe {
            let ms = left.as_millis().clamp(1, 1000) as u32;
            MsgWaitForMultipleObjectsEx(None, ms, QS_ALLINPUT, MWMO_INPUTAVAILABLE);
            let mut m = MSG::default();
            while PeekMessageW(&mut m, None, 0, 0, PM_REMOVE).as_bool() {
                let _ = TranslateMessage(&m);
                DispatchMessageW(&m);
            }
        }
        let n = asked.get().len();
        if n > count {
            count = n;
            until = Instant::now() + MORE;
        }
    }
    // SAFETY: plain COM call.
    unsafe { windows.Revoke(cookie) }
}

/// Our entry in the list of folder windows. It is its own browser and view.
#[implement(IDispatch, IServiceProvider, IShellBrowser, IShellView)]
struct Listed {
    folder: Arc<Pidl>,
    hwnd: isize,
    asked: Arc<Asked>,
}

type Res<T> = windows::core::Result<T>;

fn no<T>(what: &str) -> Res<T> {
    log(&format!("not here: {what}"));
    Err(E_NOTIMPL.into())
}

#[allow(non_snake_case)]
impl IServiceProvider_Impl for Listed_Impl {
    fn QueryService(&self, sid: *const GUID, iid: *const GUID, out: *mut *mut c_void) -> Res<()> {
        // SAFETY: pointers from COM; `query` fills `out` or clears it.
        unsafe {
            let us: IUnknown = self.to_interface::<IDispatch>().cast()?;
            let hr: HRESULT = us.query(iid, out);
            log(&format!("service {:?} {:?} {hr:?}", *sid, *iid));
            hr.ok()
        }
    }
}

#[allow(non_snake_case)]
impl IDispatch_Impl for Listed_Impl {
    fn GetTypeInfoCount(&self) -> Res<u32> {
        Ok(0)
    }
    fn GetTypeInfo(&self, _: u32, _: u32) -> Res<ITypeInfo> {
        no("GetTypeInfo")
    }
    fn GetIDsOfNames(
        &self,
        _: *const GUID,
        _: *const PCWSTR,
        _: u32,
        _: u32,
        _: *mut i32,
    ) -> Res<()> {
        no("GetIDsOfNames")
    }
    fn Invoke(
        &self,
        id: i32,
        _: *const GUID,
        _: u32,
        _: DISPATCH_FLAGS,
        _: *const DISPPARAMS,
        _: *mut VARIANT,
        _: *mut EXCEPINFO,
        _: *mut u32,
    ) -> Res<()> {
        no(&format!("Invoke {id}"))
    }
}

#[allow(non_snake_case)]
impl IOleWindow_Impl for Listed_Impl {
    fn GetWindow(&self) -> Res<HWND> {
        Ok(HWND(self.hwnd as *mut c_void))
    }
    fn ContextSensitiveHelp(&self, _: BOOL) -> Res<()> {
        no("ContextSensitiveHelp")
    }
}

#[allow(non_snake_case)]
impl IShellBrowser_Impl for Listed_Impl {
    fn InsertMenusSB(&self, _: HMENU, _: *mut OLEMENUGROUPWIDTHS) -> Res<()> {
        no("InsertMenusSB")
    }
    fn SetMenuSB(&self, _: HMENU, _: isize, _: HWND) -> Res<()> {
        no("SetMenuSB")
    }
    fn RemoveMenusSB(&self, _: HMENU) -> Res<()> {
        no("RemoveMenusSB")
    }
    fn SetStatusTextSB(&self, _: &PCWSTR) -> Res<()> {
        Ok(())
    }
    fn EnableModelessSB(&self, _: BOOL) -> Res<()> {
        Ok(())
    }
    fn TranslateAcceleratorSB(&self, _: *const MSG, _: u16) -> Res<()> {
        no("TranslateAcceleratorSB")
    }
    fn BrowseObject(&self, _: *const ITEMIDLIST, _: u32) -> Res<()> {
        no("BrowseObject")
    }
    fn GetViewStateStream(&self, _: u32) -> Res<IStream> {
        no("GetViewStateStream")
    }
    fn GetControlWindow(&self, _: u32) -> Res<HWND> {
        no("GetControlWindow")
    }
    fn SendControlMsg(&self, _: u32, _: u32, _: WPARAM, _: LPARAM, _: *mut LRESULT) -> Res<()> {
        no("SendControlMsg")
    }
    fn QueryActiveShellView(&self) -> Res<IShellView> {
        log("QueryActiveShellView");
        Ok(self.to_interface())
    }
    fn OnViewWindowActive(&self, _: Ref<IShellView>) -> Res<()> {
        Ok(())
    }
    fn SetToolbarItems(&self, _: *const TBBUTTON, _: u32, _: u32) -> Res<()> {
        no("SetToolbarItems")
    }
}

#[allow(non_snake_case)]
impl IShellView_Impl for Listed_Impl {
    fn TranslateAccelerator(&self, _: *const MSG) -> HRESULT {
        S_FALSE
    }
    fn EnableModeless(&self, _: BOOL) -> Res<()> {
        Ok(())
    }
    fn UIActivate(&self, _: u32) -> Res<()> {
        Ok(())
    }
    fn Refresh(&self) -> Res<()> {
        Ok(())
    }
    fn CreateViewWindow(
        &self,
        _: Ref<IShellView>,
        _: *const FOLDERSETTINGS,
        _: Ref<IShellBrowser>,
        _: *const RECT,
    ) -> Res<HWND> {
        no("CreateViewWindow")
    }
    fn DestroyViewWindow(&self) -> Res<()> {
        no("DestroyViewWindow")
    }
    fn GetCurrentInfo(&self) -> Res<FOLDERSETTINGS> {
        no("GetCurrentInfo")
    }
    fn AddPropertySheetPages(&self, _: u32, _: LPFNSVADDPROPSHEETPAGE, _: LPARAM) -> Res<()> {
        no("AddPropertySheetPages")
    }
    fn SaveViewState(&self) -> Res<()> {
        Ok(())
    }
    fn SelectItem(&self, item: *const ITEMIDLIST, flags: u32) -> Res<()> {
        // No item: only "clear the selection".
        if item.is_null() || flags & SVSI_SELECT.0 as u32 == 0 {
            return Ok(());
        }
        // SAFETY: `item` is one item of the folder `self.folder`, valid
        // during the call; the name is freed after copying it.
        unsafe {
            let full = Pidl(ILCombine(Some(self.folder.0), Some(item)));
            let name = SHGetNameFromIDList(full.0, SIGDN_FILESYSPATH)?;
            let path = name.to_string().map(PathBuf::from);
            CoTaskMemFree(Some(name.0 as *const c_void));
            log(&format!("select {path:?} {flags:#x}"));
            if let Ok(p) = path {
                self.asked.add(p);
            }
        }
        Ok(())
    }
    fn GetItemObject(&self, _: &_SVGIO, _: *const GUID, _: *mut *mut c_void) -> Res<()> {
        no("GetItemObject")
    }
}
