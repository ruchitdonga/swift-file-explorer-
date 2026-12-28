//! "Open file location" with Swift as the default file manager.
//!
//! Windows' own search, browsers and other apps show a file with
//! SHOpenFolderAndSelectItems. It opens the folder with the default file
//! manager, passing only the folder, then looks for the window of that
//! folder in the ShellWindows list (for 20 seconds) and tells it which items
//! to select. So a Swift that was started with a folder lists itself there
//! for a few seconds and listens for that. Nothing is left behind afterwards.
//!
//! What Windows 11 does (tests/windows/select.ps1 checks it): it finds the
//! window by its folder, takes its `Document`, asks that for the folder view
//! service as an IShellView and calls `SelectItem` for every item.
//!
//! The same folder can have several item lists ("Documents" is one place in
//! the user's folder and another one on the desktop), and Windows only finds
//! the window by the one the app used. So Swift is listed once under each.

use std::ffi::c_void;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{
    E_NOTIMPL, HWND, LPARAM, LRESULT, RECT, S_FALSE, SHANDLE_PTR, VARIANT_BOOL, WPARAM,
};
use windows::Win32::System::Com::{
    CLSCTX_ALL, CoCreateInstance, CoTaskMemFree, DISPATCH_FLAGS, DISPPARAMS, EXCEPINFO, IDispatch,
    IDispatch_Impl, IServiceProvider, IServiceProvider_Impl, IStream, ITypeInfo,
};
use windows::Win32::System::Ole::{IOleWindow_Impl, OLEMENUGROUPWIDTHS};
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::System::Variant::{InitVariantFromBuffer, VARIANT};
use windows::Win32::UI::Controls::{LPFNSVADDPROPSHEETPAGE, TBBUTTON};
use windows::Win32::UI::Shell::Common::ITEMIDLIST;
use windows::Win32::UI::Shell::{
    _SVGIO, FFFP_EXACTMATCH, FOLDERSETTINGS, IKnownFolderManager, ILCombine, ILFree, ILGetSize,
    ILRemoveLastID, IShellBrowser, IShellBrowser_Impl, IShellFolder, IShellView, IShellView_Impl,
    IShellWindows, IWebBrowser_Impl, IWebBrowserApp, IWebBrowserApp_Impl, KF_FLAG_ALIAS_ONLY,
    KF_FLAG_DEFAULT, KF_FLAG_NO_ALIAS, KnownFolderManager, SHBindToObject, SHGetNameFromIDList,
    SHParseDisplayName, SIGDN_FILESYSPATH, SVSI_SELECT, SWC_BROWSER, ShellWindows,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DestroyWindow, DispatchMessageW, HMENU, MSG, MWMO_INPUTAVAILABLE,
    MsgWaitForMultipleObjectsEx, PM_REMOVE, PeekMessageW, QS_ALLINPUT, TranslateMessage,
    WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_POPUP,
};
use windows::core::{
    BOOL, BSTR, GUID, HRESULT, IUnknown, IUnknownImpl, Interface, PCWSTR, Ref, implement, w,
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

impl Pidl {
    fn bytes(&self) -> &[u8] {
        // SAFETY: a valid item list of that size that lives as long as us.
        unsafe { std::slice::from_raw_parts(self.0 as *const u8, ILGetSize(Some(self.0)) as usize) }
    }
}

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

fn parse(path: &Path) -> Option<Pidl> {
    let wide = super::wide(path);
    let mut pidl = std::ptr::null_mut();
    // SAFETY: `wide` is null-terminated and outlives the call.
    unsafe { SHParseDisplayName(PCWSTR(wide.as_ptr()), None, &mut pidl, 0, None).ok()? };
    (!pidl.is_null()).then_some(Pidl(pidl))
}

/// Every item list Windows may use for `folder`.
fn places(folder: &Path) -> Vec<Pidl> {
    let mut all: Vec<Pidl> = Vec::new();
    let mut add = |p: Option<Pidl>| {
        if let Some(p) = p
            && !all.iter().any(|q| q.bytes() == p.bytes())
        {
            all.push(p);
        }
    };
    add(parse(folder));
    // As the parent of a file in it.
    let child = std::fs::read_dir(folder)
        .ok()
        .and_then(|mut d| d.next())
        .and_then(Result::ok);
    add(child.and_then(|c| parse(&c.path())).filter(|p| {
        // SAFETY: our own item list.
        unsafe { ILRemoveLastID(Some(p.0)).as_bool() }
    }));
    // Through a known folder (Documents, Downloads, OneDrive…).
    // SAFETY: plain COM call.
    let known: windows::core::Result<IKnownFolderManager> =
        unsafe { CoCreateInstance(&KnownFolderManager, None, CLSCTX_ALL) };
    if let Ok(known) = known {
        for above in folder.ancestors() {
            let wide = super::wide(above);
            // SAFETY: `wide` is null-terminated and outlives the call.
            let Ok(k) =
                (unsafe { known.FindFolderFromPath(PCWSTR(wide.as_ptr()), FFFP_EXACTMATCH) })
            else {
                continue;
            };
            let rest = folder.strip_prefix(above).unwrap_or(Path::new(""));
            for how in [KF_FLAG_DEFAULT, KF_FLAG_ALIAS_ONLY, KF_FLAG_NO_ALIAS] {
                // SAFETY: plain COM call; the item list is ours to free.
                if let Ok(p) = unsafe { k.GetIDList(how.0 as u32) }
                    && !p.is_null()
                {
                    add(below(Pidl(p), rest));
                }
            }
        }
    }
    all
}

/// The item list of `rest` inside `top`.
fn below(top: Pidl, rest: &Path) -> Option<Pidl> {
    if rest.as_os_str().is_empty() {
        return Some(top);
    }
    let wide = super::wide(rest);
    let mut inner = std::ptr::null_mut();
    // SAFETY: `top` and `wide` outlive the calls; `inner` and the result are
    // ours to free.
    unsafe {
        let f: IShellFolder = SHBindToObject(None, top.0, None).ok()?;
        f.ParseDisplayName(
            HWND::default(),
            None,
            PCWSTR(wide.as_ptr()),
            None,
            &mut inner,
            std::ptr::null_mut(),
        )
        .ok()?;
        if inner.is_null() {
            return None;
        }
        let inner = Pidl(inner);
        let full = ILCombine(Some(top.0), Some(inner.0));
        (!full.is_null()).then_some(Pidl(full))
    }
}

/// One place of the folder in Windows' list; gone when dropped.
struct Entry {
    windows: IShellWindows,
    cookie: i32,
    hwnd: HWND,
}

impl Drop for Entry {
    fn drop(&mut self) {
        // SAFETY: both were made by `Entry::add` on this thread.
        unsafe {
            let _ = self.windows.Revoke(self.cookie);
            let _ = DestroyWindow(self.hwnd);
        }
    }
}

impl Entry {
    fn add(windows: &IShellWindows, pidl: Pidl, asked: &Arc<Asked>) -> windows::core::Result<Self> {
        // SAFETY: plain COM calls with valid arguments; a hidden window of a
        // system class, destroyed with the entry.
        unsafe {
            let place = InitVariantFromBuffer(pidl.0 as *const c_void, ILGetSize(Some(pidl.0)))?;
            let hwnd = CreateWindowExW(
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
            )?;
            // Windows waits for a "browser" window, and looks once when it is
            // added: so its place is announced first.
            let thread = GetCurrentThreadId() as i32;
            let pending = windows.RegisterPending(thread, &place, &VARIANT::default(), SWC_BROWSER);
            let cookie = match pending {
                Ok(c) => c,
                Err(e) => {
                    let _ = DestroyWindow(hwnd);
                    return Err(e);
                }
            };
            let entry = Entry {
                windows: windows.clone(),
                cookie,
                hwnd,
            };
            let us: IWebBrowserApp = Listed {
                folder: Arc::new(pidl),
                hwnd: hwnd.0 as isize,
                asked: asked.clone(),
            }
            .into();
            let c = windows.Register(&us, hwnd.0 as i32, SWC_BROWSER)?;
            windows.OnNavigate(c, &place)?;
            Ok(entry)
        }
    }
}

fn run(folder: &Path) -> windows::core::Result<Vec<PathBuf>> {
    let start = Instant::now();
    // SAFETY: plain COM call.
    let windows: IShellWindows = unsafe { CoCreateInstance(&ShellWindows, None, CLSCTX_ALL)? };
    let asked = Arc::new(Asked::default());
    let mut entries = Vec::new();
    for p in places(folder) {
        match Entry::add(&windows, p, &asked) {
            Ok(e) => entries.push(e),
            Err(e) => log(&format!("not listed: {e}")),
        }
    }
    log(&format!(
        "listed {} in {:?}",
        entries.len(),
        start.elapsed()
    ));
    if entries.is_empty() {
        return Ok(Vec::new());
    }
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
    drop(entries);
    Ok(asked.get())
}

/// Our entry in the list of folder windows. It is its own browser and view.
#[implement(IWebBrowserApp, IServiceProvider, IShellBrowser, IShellView)]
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
            let us: IUnknown = self.to_interface::<IWebBrowserApp>().cast()?;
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

// Only `Document` is used.
#[allow(non_snake_case)]
impl IWebBrowser_Impl for Listed_Impl {
    fn GoBack(&self) -> Res<()> {
        no("GoBack")
    }
    fn GoForward(&self) -> Res<()> {
        no("GoForward")
    }
    fn GoHome(&self) -> Res<()> {
        no("GoHome")
    }
    fn GoSearch(&self) -> Res<()> {
        no("GoSearch")
    }
    fn Navigate(
        &self,
        _: &BSTR,
        _: *const VARIANT,
        _: *const VARIANT,
        _: *const VARIANT,
        _: *const VARIANT,
    ) -> Res<()> {
        no("Navigate")
    }
    fn Refresh(&self) -> Res<()> {
        no("Refresh")
    }
    fn Refresh2(&self, _: *const VARIANT) -> Res<()> {
        no("Refresh2")
    }
    fn Stop(&self) -> Res<()> {
        no("Stop")
    }
    fn Application(&self) -> Res<IDispatch> {
        no("Application")
    }
    fn Parent(&self) -> Res<IDispatch> {
        no("Parent")
    }
    fn Container(&self) -> Res<IDispatch> {
        no("Container")
    }
    fn Document(&self) -> Res<IDispatch> {
        log("Document");
        self.to_interface::<IWebBrowserApp>().cast()
    }
    fn TopLevelContainer(&self) -> Res<VARIANT_BOOL> {
        no("TopLevelContainer")
    }
    fn Type(&self) -> Res<BSTR> {
        no("Type")
    }
    fn Left(&self) -> Res<i32> {
        no("Left")
    }
    fn SetLeft(&self, _: i32) -> Res<()> {
        no("SetLeft")
    }
    fn Top(&self) -> Res<i32> {
        no("Top")
    }
    fn SetTop(&self, _: i32) -> Res<()> {
        no("SetTop")
    }
    fn Width(&self) -> Res<i32> {
        no("Width")
    }
    fn SetWidth(&self, _: i32) -> Res<()> {
        no("SetWidth")
    }
    fn Height(&self) -> Res<i32> {
        no("Height")
    }
    fn SetHeight(&self, _: i32) -> Res<()> {
        no("SetHeight")
    }
    fn LocationName(&self) -> Res<BSTR> {
        no("LocationName")
    }
    fn LocationURL(&self) -> Res<BSTR> {
        no("LocationURL")
    }
    fn Busy(&self) -> Res<VARIANT_BOOL> {
        Ok(VARIANT_BOOL(0))
    }
}

#[allow(non_snake_case)]
impl IWebBrowserApp_Impl for Listed_Impl {
    fn Quit(&self) -> Res<()> {
        no("Quit")
    }
    fn ClientToWindow(&self, _: *mut i32, _: *mut i32) -> Res<()> {
        no("ClientToWindow")
    }
    fn PutProperty(&self, _: &BSTR, _: &VARIANT) -> Res<()> {
        no("PutProperty")
    }
    fn GetProperty(&self, _: &BSTR) -> Res<VARIANT> {
        no("GetProperty")
    }
    fn Name(&self) -> Res<BSTR> {
        no("Name")
    }
    fn HWND(&self) -> Res<SHANDLE_PTR> {
        Ok(SHANDLE_PTR(self.hwnd))
    }
    fn FullName(&self) -> Res<BSTR> {
        no("FullName")
    }
    fn Path(&self) -> Res<BSTR> {
        no("Path")
    }
    fn Visible(&self) -> Res<VARIANT_BOOL> {
        Ok(VARIANT_BOOL(-1))
    }
    fn SetVisible(&self, _: VARIANT_BOOL) -> Res<()> {
        no("SetVisible")
    }
    fn StatusBar(&self) -> Res<VARIANT_BOOL> {
        no("StatusBar")
    }
    fn SetStatusBar(&self, _: VARIANT_BOOL) -> Res<()> {
        no("SetStatusBar")
    }
    fn StatusText(&self) -> Res<BSTR> {
        no("StatusText")
    }
    fn SetStatusText(&self, _: &BSTR) -> Res<()> {
        no("SetStatusText")
    }
    fn ToolBar(&self) -> Res<i32> {
        no("ToolBar")
    }
    fn SetToolBar(&self, _: i32) -> Res<()> {
        no("SetToolBar")
    }
    fn MenuBar(&self) -> Res<VARIANT_BOOL> {
        no("MenuBar")
    }
    fn SetMenuBar(&self, _: VARIANT_BOOL) -> Res<()> {
        no("SetMenuBar")
    }
    fn FullScreen(&self) -> Res<VARIANT_BOOL> {
        no("FullScreen")
    }
    fn SetFullScreen(&self, _: VARIANT_BOOL) -> Res<()> {
        no("SetFullScreen")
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
