//! Video for the Space preview through Windows' own player (Media
//! Foundation's media engine, the one behind the Films & TV app and web
//! pages). It decodes on the graphics card and draws into a child window.
//! UI thread only.
//!
//! mfplat.dll is loaded when it is needed: some Windows editions ("N") come
//! without it, and linking to it would keep Swift from starting there.

use crate::video::{Sound, State};
use std::ffi::c_void;
use std::path::Path;
use std::sync::atomic::{AtomicU32, Ordering::AcqRel, Ordering::Relaxed};
use windows::Win32::Foundation::{E_NOINTERFACE, HWND};
use windows::Win32::Media::MediaFoundation::{
    CLSID_MFMediaEngineClassFactory, IMFAttributes, IMFMediaEngine, IMFMediaEngineClassFactory,
    IMFMediaEngineEx, IMFMediaEngineNotify, IMFMediaEngineNotify_Vtbl, MF_MEDIA_ENGINE_CALLBACK,
    MF_MEDIA_ENGINE_PLAYBACK_HWND,
};
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance};
use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DestroyWindow, MoveWindow, SW_HIDE, SW_SHOWNA, ShowWindow, WINDOW_EX_STYLE,
    WS_CHILD, WS_CLIPSIBLINGS,
};
use windows::core::{BSTR, GUID, HRESULT, IUnknown, IUnknown_Vtbl, Interface, s, w};

/// The object the engine tells about its events: written out by hand, as
/// the usual macro would need one more library.
#[repr(C)]
struct Notify {
    vtbl: *const IMFMediaEngineNotify_Vtbl,
    refs: AtomicU32,
    wake: Box<dyn Fn() + Send + Sync>,
}

static NOTIFY: IMFMediaEngineNotify_Vtbl = IMFMediaEngineNotify_Vtbl {
    base__: IUnknown_Vtbl {
        QueryInterface: notify_query,
        AddRef: notify_add,
        Release: notify_release,
    },
    EventNotify: notify_event,
};

// SAFETY (all four): COM calls these with a pointer that `notify` made and
// that lives until its count is zero; `out` is a valid place for a pointer.
unsafe extern "system" fn notify_query(
    this: *mut c_void,
    iid: *const GUID,
    out: *mut *mut c_void,
) -> HRESULT {
    unsafe {
        if *iid == IUnknown::IID || *iid == IMFMediaEngineNotify::IID {
            notify_add(this);
            *out = this;
            HRESULT(0)
        } else {
            *out = std::ptr::null_mut();
            E_NOINTERFACE
        }
    }
}
unsafe extern "system" fn notify_add(this: *mut c_void) -> u32 {
    unsafe { (*this.cast::<Notify>()).refs.fetch_add(1, Relaxed) + 1 }
}
unsafe extern "system" fn notify_release(this: *mut c_void) -> u32 {
    unsafe {
        let left = (*this.cast::<Notify>()).refs.fetch_sub(1, AcqRel) - 1;
        if left == 0 {
            drop(Box::from_raw(this.cast::<Notify>()));
        }
        left
    }
}
/// Comes on the engine's threads; the window asks for the state itself.
unsafe extern "system" fn notify_event(this: *mut c_void, _: u32, _: usize, _: u32) -> HRESULT {
    unsafe { ((*this.cast::<Notify>()).wake)() };
    HRESULT(0)
}

fn notify(wake: impl Fn() + Send + Sync + 'static) -> IMFMediaEngineNotify {
    let n = Box::new(Notify {
        vtbl: &NOTIFY,
        refs: AtomicU32::new(1),
        wake: Box::new(wake),
    });
    // SAFETY: the layout of a COM object with one reference, which the
    // returned interface takes over.
    unsafe { IMFMediaEngineNotify::from_raw(Box::into_raw(n).cast()) }
}

/// `MFStartup` once, and an empty attribute store.
fn attributes() -> Option<IMFAttributes> {
    type Startup = unsafe extern "system" fn(u32, u32) -> HRESULT;
    type Create = unsafe extern "system" fn(*mut Option<IMFAttributes>, u32) -> HRESULT;
    const MF_VERSION: u32 = 0x0002_0070;
    // SAFETY: the two functions have these documented signatures; the
    // library stays loaded; `out` is valid for the call.
    unsafe {
        let lib = LoadLibraryW(w!("mfplat.dll")).ok()?;
        let startup: Startup = std::mem::transmute(GetProcAddress(lib, s!("MFStartup"))?);
        let create: Create = std::mem::transmute(GetProcAddress(lib, s!("MFCreateAttributes"))?);
        static STARTED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        if !*STARTED.get_or_init(|| startup(MF_VERSION, 0).is_ok()) {
            return None;
        }
        let mut out = None;
        create(&mut out, 2).ok().ok()?;
        out
    }
}

pub struct Player {
    engine: IMFMediaEngine,
    hwnd: HWND,
    /// Child window: place in the parent (physical pixels), shown?
    rect: [i32; 4],
    shown: bool,
}

impl Player {
    pub fn open(
        parent: isize,
        path: &Path,
        sound: Sound,
        wake: impl Fn() + Send + Sync + 'static,
    ) -> Option<Self> {
        super::shell::com_init();
        let attr = attributes()?;
        let notify = notify(wake);
        // SAFETY: plain Win32/COM calls on the UI thread; every pointer
        // passed lives for the duration of its call.
        unsafe {
            let factory: IMFMediaEngineClassFactory =
                CoCreateInstance(&CLSID_MFMediaEngineClassFactory, None, CLSCTX_INPROC_SERVER)
                    .ok()?;
            // A static control lets clicks through to Swift's window.
            let hwnd = CreateWindowExW(
                WINDOW_EX_STYLE(0),
                w!("STATIC"),
                w!(""),
                WS_CHILD | WS_CLIPSIBLINGS,
                0,
                0,
                16,
                16,
                Some(HWND(parent as *mut _)),
                None,
                None,
                None,
            )
            .ok()?;
            let engine = (|| {
                attr.SetUnknown(&MF_MEDIA_ENGINE_CALLBACK, &notify).ok()?;
                attr.SetUINT64(&MF_MEDIA_ENGINE_PLAYBACK_HWND, hwnd.0 as u64)
                    .ok()?;
                let e = factory.CreateInstance(0, &attr).ok()?;
                e.SetVolume(f64::from(sound.level())).ok()?;
                e.SetAutoPlay(true).ok()?;
                e.SetSource(&BSTR::from(path.to_string_lossy().as_ref()))
                    .ok()?;
                Some(e)
            })();
            let Some(engine) = engine else {
                let _ = DestroyWindow(hwnd);
                return None;
            };
            Some(Self {
                engine,
                hwnd,
                rect: [0, 0, 16, 16],
                shown: false,
            })
        }
    }

    pub fn state(&self) -> State {
        // SAFETY: plain queries on our own engine.
        unsafe {
            let known = |v: f64| if v.is_finite() { v.max(0.0) } else { 0.0 };
            let ended = self.engine.IsEnded().as_bool();
            State {
                // HAVE_CURRENT_DATA: there is a picture.
                ready: self.engine.GetReadyState() >= 2 && self.engine.HasVideo().as_bool(),
                playing: !self.engine.IsPaused().as_bool() && !ended,
                ended,
                pos: known(self.engine.GetCurrentTime()),
                total: known(self.engine.GetDuration()),
                error: match self.engine.GetError() {
                    Ok(_) => Some("Windows can't play this kind of video".into()),
                    // Loaded, but it only has sound (or an unknown picture).
                    Err(_)
                        if self.engine.GetReadyState() >= 1
                            && !self.engine.HasVideo().as_bool() =>
                    {
                        Some("Windows can't show this kind of picture".into())
                    }
                    Err(_) => None,
                },
            }
        }
    }

    /// Width / height of the picture.
    pub fn aspect(&self) -> Option<f32> {
        let (mut w, mut h) = (0u32, 0u32);
        // SAFETY: both outputs are valid for the call.
        unsafe {
            self.engine
                .GetVideoAspectRatio(Some(&mut w), Some(&mut h))
                .ok()?;
        }
        (w > 0 && h > 0).then(|| w as f32 / h as f32)
    }

    pub fn play(&self, on: bool) {
        // SAFETY: plain calls on our own engine.
        unsafe {
            if on {
                if self.engine.IsEnded().as_bool() {
                    let _ = self.engine.SetCurrentTime(0.0);
                }
                let _ = self.engine.Play();
            } else {
                let _ = self.engine.Pause();
            }
        }
    }
    pub fn seek(&self, to: f64) {
        // SAFETY: as above.
        unsafe {
            let _ = self.engine.SetCurrentTime(to);
        }
    }
    pub fn sound(&self, s: Sound) {
        // SAFETY: as above.
        unsafe {
            let _ = self.engine.SetVolume(f64::from(s.level()));
        }
    }
    pub fn speed(&self, v: f64) {
        // SAFETY: as above.
        unsafe {
            let _ = self.engine.SetPlaybackRate(v);
        }
    }
    pub fn repeat(&self, on: bool) {
        // SAFETY: as above.
        unsafe {
            let _ = self.engine.SetLoop(on);
        }
    }

    /// Put the picture at `rect` (x, y, w, h in the parent's physical
    /// pixels), or hide it.
    pub fn place(&mut self, rect: Option<[i32; 4]>) {
        // SAFETY: our own child window and engine; r outlives the call.
        unsafe {
            if let Some(rect) = rect
                && rect != self.rect
            {
                self.rect = rect;
                let [x, y, w, h] = rect;
                let _ = MoveWindow(self.hwnd, x, y, w, h, true);
                if let Ok(ex) = self.engine.cast::<IMFMediaEngineEx>() {
                    let r = windows::Win32::Foundation::RECT {
                        left: 0,
                        top: 0,
                        right: w,
                        bottom: h,
                    };
                    let _ = ex.UpdateVideoStream(None, Some(&r), None);
                }
            }
            if rect.is_some() != self.shown {
                self.shown = rect.is_some();
                let _ = ShowWindow(self.hwnd, if self.shown { SW_SHOWNA } else { SW_HIDE });
            }
        }
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        // SAFETY: stop the engine before its window goes.
        unsafe {
            let _ = self.engine.Shutdown();
            let _ = DestroyWindow(self.hwnd);
        }
    }
}
