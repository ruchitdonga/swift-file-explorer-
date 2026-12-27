//! Video for the Space preview through Windows' own player (Media
//! Foundation's media engine, the one behind the Films & TV app and web
//! pages). It decodes on the graphics card; each picture is scaled there to
//! the size a preview needs, and then handed to Swift, which draws it like
//! everything else. UI thread only.
//!
//! mfplat.dll is loaded when it is needed: some Windows editions ("N") come
//! without it, and linking to it would keep Swift from starting there.

use crate::video::{Frame, MAX_H, MAX_W, Sound, State};
use std::cell::Cell;
use std::ffi::c_void;
use std::path::Path;
use std::sync::atomic::{AtomicU32, Ordering::AcqRel, Ordering::Relaxed};
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{E_NOINTERFACE, HMODULE, RECT};
use windows::Win32::Graphics::Direct3D::{
    D3D_DRIVER_TYPE, D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_WARP,
};
use windows::Win32::Graphics::Direct3D11::{
    D3D11_BIND_RENDER_TARGET, D3D11_BIND_SHADER_RESOURCE, D3D11_CPU_ACCESS_READ,
    D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_CREATE_DEVICE_FLAG, D3D11_CREATE_DEVICE_VIDEO_SUPPORT,
    D3D11_MAP_READ, D3D11_MAPPED_SUBRESOURCE, D3D11_SDK_VERSION, D3D11_TEXTURE2D_DESC,
    D3D11_USAGE_DEFAULT, D3D11_USAGE_STAGING, D3D11CreateDevice, ID3D11Device, ID3D11DeviceContext,
    ID3D11Multithread, ID3D11Texture2D,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC};
use windows::Win32::Media::MediaFoundation::{
    CLSID_MFMediaEngineClassFactory, IMFAttributes, IMFDXGIDeviceManager, IMFMediaEngine,
    IMFMediaEngineClassFactory, IMFMediaEngineNotify, IMFMediaEngineNotify_Vtbl,
    MF_MEDIA_ENGINE_CALLBACK, MF_MEDIA_ENGINE_DXGI_MANAGER, MF_MEDIA_ENGINE_VIDEO_OUTPUT_FORMAT,
};
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance};
use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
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

/// `MFStartup` once; an empty attribute store and a device manager.
fn platform() -> Option<(IMFAttributes, IMFDXGIDeviceManager, u32)> {
    type Startup = unsafe extern "system" fn(u32, u32) -> HRESULT;
    type Create = unsafe extern "system" fn(*mut Option<IMFAttributes>, u32) -> HRESULT;
    type Manager =
        unsafe extern "system" fn(*mut u32, *mut Option<IMFDXGIDeviceManager>) -> HRESULT;
    const MF_VERSION: u32 = 0x0002_0070;
    // SAFETY: the three functions have these documented signatures; the
    // library stays loaded; the outputs are valid for the calls.
    unsafe {
        let lib = LoadLibraryW(w!("mfplat.dll")).ok()?;
        let startup: Startup = std::mem::transmute(GetProcAddress(lib, s!("MFStartup"))?);
        let create: Create = std::mem::transmute(GetProcAddress(lib, s!("MFCreateAttributes"))?);
        let manager: Manager =
            std::mem::transmute(GetProcAddress(lib, s!("MFCreateDXGIDeviceManager"))?);
        static STARTED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        if !*STARTED.get_or_init(|| startup(MF_VERSION, 0).is_ok()) {
            return None;
        }
        let (mut attr, mut man, mut token) = (None, None, 0u32);
        create(&mut attr, 3).ok().ok()?;
        manager(&mut token, &mut man).ok().ok()?;
        Some((attr?, man?, token))
    }
}

/// The graphics card, or Windows' software one where there is none.
fn device() -> Option<(ID3D11Device, ID3D11DeviceContext)> {
    let make = |kind: D3D_DRIVER_TYPE, flags: D3D11_CREATE_DEVICE_FLAG| {
        let (mut d, mut c) = (None, None);
        // SAFETY: both outputs are valid for the call.
        unsafe {
            D3D11CreateDevice(
                None,
                kind,
                HMODULE::default(),
                flags,
                None,
                D3D11_SDK_VERSION,
                Some(&mut d),
                None,
                Some(&mut c),
            )
            .ok()?;
        }
        Some((d?, c?))
    };
    let bgra = D3D11_CREATE_DEVICE_BGRA_SUPPORT;
    let (d, c) = make(
        D3D_DRIVER_TYPE_HARDWARE,
        bgra | D3D11_CREATE_DEVICE_VIDEO_SUPPORT,
    )
    .or_else(|| make(D3D_DRIVER_TYPE_WARP, bgra))?;
    // The engine uses it from threads of its own.
    let m: ID3D11Multithread = d.cast().ok()?;
    // SAFETY: plain call on our own device.
    unsafe {
        let _ = m.SetMultithreadProtected(true);
    }
    Some((d, c))
}

/// Where pictures land: one the engine draws into, one we may read.
struct Target {
    size: [u32; 2],
    draw: ID3D11Texture2D,
    read: ID3D11Texture2D,
}

fn target(d: &ID3D11Device, size: [u32; 2]) -> Option<Target> {
    let make = |read: bool| {
        let desc = D3D11_TEXTURE2D_DESC {
            Width: size[0],
            Height: size[1],
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Usage: if read {
                D3D11_USAGE_STAGING
            } else {
                D3D11_USAGE_DEFAULT
            },
            BindFlags: if read {
                0
            } else {
                (D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_SHADER_RESOURCE.0) as u32
            },
            CPUAccessFlags: if read {
                D3D11_CPU_ACCESS_READ.0 as u32
            } else {
                0
            },
            MiscFlags: 0,
        };
        let mut t = None;
        // SAFETY: desc and the output are valid for the call.
        unsafe { d.CreateTexture2D(&desc, None, Some(&mut t)).ok()? };
        t
    };
    Some(Target {
        size,
        draw: make(false)?,
        read: make(true)?,
    })
}

pub struct Player {
    engine: IMFMediaEngine,
    device: ID3D11Device,
    context: ID3D11DeviceContext,
    target: Option<Target>,
    /// Time of the picture last taken.
    last: i64,
    /// The last play, jump or opening: its picture comes a moment later.
    touched: Cell<Instant>,
}

impl Player {
    pub fn open(
        path: &Path,
        sound: Sound,
        wake: impl Fn() + Send + Sync + 'static,
    ) -> Option<Self> {
        super::shell::com_init();
        let (attr, manager, token) = platform()?;
        let (device, context) = device()?;
        let notify = notify(wake);
        // SAFETY: plain COM calls on the UI thread; every pointer passed
        // lives for the duration of its call.
        let engine = unsafe {
            manager.ResetDevice(&device, token).ok()?;
            let factory: IMFMediaEngineClassFactory =
                CoCreateInstance(&CLSID_MFMediaEngineClassFactory, None, CLSCTX_INPROC_SERVER)
                    .ok()?;
            attr.SetUnknown(&MF_MEDIA_ENGINE_CALLBACK, &notify).ok()?;
            attr.SetUnknown(&MF_MEDIA_ENGINE_DXGI_MANAGER, &manager)
                .ok()?;
            attr.SetUINT32(
                &MF_MEDIA_ENGINE_VIDEO_OUTPUT_FORMAT,
                DXGI_FORMAT_B8G8R8A8_UNORM.0 as u32,
            )
            .ok()?;
            factory.CreateInstance(0, &attr).ok()?
        };
        let p = Self {
            engine,
            device,
            context,
            target: None,
            last: i64::MIN,
            touched: Cell::new(Instant::now()),
        };
        // SAFETY: as above; `p` shuts the engine down if one of them fails.
        unsafe {
            p.engine.SetVolume(f64::from(sound.level())).ok()?;
            p.engine.SetAutoPlay(true).ok()?;
            p.engine
                .SetSource(&BSTR::from(path.to_string_lossy().as_ref()))
                .ok()?;
        }
        Some(p)
    }

    /// Size for the picture: its own, or what fits a preview.
    fn size(&self) -> Option<[u32; 2]> {
        let (mut w, mut h) = (0u32, 0u32);
        let (mut ax, mut ay) = (0u32, 0u32);
        // SAFETY: the outputs are valid for the calls.
        unsafe {
            self.engine
                .GetNativeVideoSize(Some(&mut w), Some(&mut h))
                .ok()?;
            let _ = self
                .engine
                .GetVideoAspectRatio(Some(&mut ax), Some(&mut ay));
        }
        if w == 0 || h == 0 {
            return None;
        }
        // Some videos have pixels that aren't square.
        let (h, w) = (f64::from(h), f64::from(w));
        let w = if ax > 0 && ay > 0 {
            h * f64::from(ax) / f64::from(ay)
        } else {
            w
        };
        let k = (f64::from(MAX_W) / w).min(f64::from(MAX_H) / h).min(1.0);
        Some([w, h].map(|v| (v * k).round().max(2.0) as u32))
    }

    /// The newest picture, once.
    pub fn frame(&mut self) -> Option<Frame> {
        // SAFETY: plain calls on our own engine, device and textures; the
        // mapped memory is `RowPitch * height` bytes and is only read
        // before Unmap.
        unsafe {
            // Also "fine" when there is nothing new: the time tells.
            let at = self.engine.OnVideoStreamTick().ok()?;
            if at == self.last {
                return None;
            }
            let size = self.size()?;
            if self.target.as_ref().is_none_or(|t| t.size != size) {
                self.target = target(&self.device, size);
            }
            let t = self.target.as_ref()?;
            let [w, h] = size;
            let all = RECT {
                left: 0,
                top: 0,
                right: w as i32,
                bottom: h as i32,
            };
            self.engine
                .TransferVideoFrame(&t.draw, None, &all, None)
                .ok()?;
            self.last = at;
            self.context.CopyResource(&t.read, &t.draw);
            let mut m = D3D11_MAPPED_SUBRESOURCE::default();
            self.context
                .Map(&t.read, 0, D3D11_MAP_READ, 0, Some(&mut m))
                .ok()?;
            let (w, h) = (w as usize, h as usize);
            let mut rgba = Vec::with_capacity(w * h * 4);
            for y in 0..h {
                let row = m.pData.cast::<u8>().add(y * m.RowPitch as usize);
                let row = std::slice::from_raw_parts(row, w * 4);
                rgba.extend(
                    row.as_chunks::<4>()
                        .0
                        .iter()
                        .flat_map(|p| [p[2], p[1], p[0], 255]),
                );
            }
            self.context.Unmap(&t.read, 0);
            Some(Frame { rgba, size: [w, h] })
        }
    }

    /// A picture may come any moment, although nothing plays.
    pub fn expects(&self) -> bool {
        self.touched.get().elapsed() < Duration::from_millis(1500)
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

    pub fn play(&self, on: bool) {
        self.touched.set(Instant::now());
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
        self.touched.set(Instant::now());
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
}

impl Drop for Player {
    fn drop(&mut self) {
        // SAFETY: the engine is ours and not used afterwards.
        unsafe {
            let _ = self.engine.Shutdown();
        }
    }
}
