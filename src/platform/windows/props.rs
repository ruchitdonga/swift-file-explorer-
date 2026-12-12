//! Shell property system reads for the metadata columns.

use crate::meta::Meta;
use std::path::Path;
use windows::Win32::Foundation::PROPERTYKEY;
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::System::Com::StructuredStorage::{
    PROPVARIANT, PropVariantClear, PropVariantToFileTime, PropVariantToStringAlloc,
    PropVariantToUInt64,
};
use windows::Win32::System::Variant::PSTF_UTC;
use windows::Win32::UI::Shell::PropertiesSystem::{
    GPS_BESTEFFORT, IPropertyStore, SHGetPropertyStoreFromParsingName,
};
use windows::core::{GUID, HSTRING};

const fn key(g: u128, pid: u32) -> PROPERTYKEY {
    PROPERTYKEY {
        fmtid: GUID::from_u128(g),
        pid,
    }
}
const PKEY_AUTHOR: PROPERTYKEY = key(0xf29f85e0_4ff9_1068_ab91_08002b27b3d9, 4);
const PKEY_KEYWORDS: PROPERTYKEY = key(0xf29f85e0_4ff9_1068_ab91_08002b27b3d9, 5);
const PKEY_DURATION: PROPERTYKEY = key(0x64440490_4c8b_11d1_8b70_080036b11a03, 3);
const PKEY_DATE_TAKEN: PROPERTYKEY = key(0x14b81da1_0135_4d31_96d9_6cbfc9671a99, 36867);
const PKEY_WIDTH: PROPERTYKEY = key(0x6444048f_4c8b_11d1_8b70_080036b11a03, 3);
const PKEY_HEIGHT: PROPERTYKEY = key(0x6444048f_4c8b_11d1_8b70_080036b11a03, 4);

/// Owned PROPVARIANT that is cleared on drop.
struct Pv(PROPVARIANT);
impl Drop for Pv {
    fn drop(&mut self) {
        // SAFETY: the value came from IPropertyStore::GetValue.
        let _ = unsafe { PropVariantClear(&mut self.0) };
    }
}

fn get(store: &IPropertyStore, k: &PROPERTYKEY) -> Option<Pv> {
    // SAFETY: k is a valid key; the returned value is owned by us.
    unsafe { store.GetValue(k).ok().map(Pv) }
}

fn string(store: &IPropertyStore, k: &PROPERTYKEY) -> Option<Box<str>> {
    let v = get(store, k)?;
    // SAFETY: PropVariantToStringAlloc returns a CoTaskMem string we free.
    unsafe {
        let p = PropVariantToStringAlloc(&v.0).ok()?;
        let s = p.to_string().ok();
        CoTaskMemFree(Some(p.0 as *const _));
        s.filter(|s| !s.is_empty()).map(String::into_boxed_str)
    }
}

fn uint(store: &IPropertyStore, k: &PROPERTYKEY) -> Option<u64> {
    let v = get(store, k)?;
    // SAFETY: reads a scalar out of a valid PROPVARIANT.
    unsafe { PropVariantToUInt64(&v.0).ok() }.filter(|n| *n > 0)
}

/// Fill what the shell knows about a local file. Online-only cloud files
/// never reach here (the caller skips them), and GPS_OPENSLOWITEM is not
/// passed, so offline items are not opened either.
pub fn fill(path: &Path, m: &mut Meta) {
    let wide = HSTRING::from(crate::fs::paths::long_path(path).as_os_str());
    // SAFETY: plain COM call; COM is initialised on the meta worker.
    let Ok(store) = (unsafe {
        SHGetPropertyStoreFromParsingName::<_, _, IPropertyStore>(&wide, None, GPS_BESTEFFORT)
    }) else {
        return;
    };
    m.authors = string(&store, &PKEY_AUTHOR);
    m.tags = string(&store, &PKEY_KEYWORDS);
    m.duration = uint(&store, &PKEY_DURATION).map(|hns| hns / 10_000_000);
    if m.dims.is_none()
        && let (Some(w), Some(h)) = (uint(&store, &PKEY_WIDTH), uint(&store, &PKEY_HEIGHT))
    {
        m.dims = Some((w as u32, h as u32));
    }
    if let Some(v) = get(&store, &PKEY_DATE_TAKEN) {
        // SAFETY: reads a FILETIME out of a valid PROPVARIANT.
        if let Ok(ft) = unsafe { PropVariantToFileTime(&v.0, PSTF_UTC) } {
            let t = ((ft.dwHighDateTime as u64) << 32) | ft.dwLowDateTime as u64;
            if t > 116_444_736_000_000_000 {
                m.taken = Some(((t - 116_444_736_000_000_000) / 10_000_000) as i64);
            }
        }
    }
}
