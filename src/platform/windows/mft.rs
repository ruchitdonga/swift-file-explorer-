//! Instant whole-drive filename search on NTFS: read the volume's file
//! table through the change journal (FSCTL_ENUM_USN_DATA), keep a compact
//! in-memory index of names and parents, and match against it. Opening the
//! volume needs administrator rights; without them `search` returns `None`
//! and the normal directory walk is used.

use crate::fs::search::{Hit, Query, SearchEvent, Stats};
use crate::jobs::Cancel;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{CloseHandle, GENERIC_READ, HANDLE};
use windows::Win32::Storage::FileSystem::{
    BY_HANDLE_FILE_INFORMATION, CreateFileW, FILE_FLAG_BACKUP_SEMANTICS, FILE_SHARE_DELETE,
    FILE_SHARE_READ, FILE_SHARE_WRITE, GetFileInformationByHandle, OPEN_EXISTING,
};
use windows::Win32::System::IO::DeviceIoControl;
use windows::Win32::System::Ioctl::{
    FSCTL_ENUM_USN_DATA, FSCTL_QUERY_USN_JOURNAL, MFT_ENUM_DATA_V0, USN_JOURNAL_DATA_V0,
};
use windows::core::PCWSTR;

const ATTR_HIDDEN: u32 = 0x2;
const ATTR_SYSTEM: u32 = 0x4;
const ATTR_DIR: u32 = 0x10;
/// Reuse an index for this long before reading the volume again.
const FRESH: Duration = Duration::from_secs(120);

struct Rec {
    frn: u64,
    parent: u64,
    name_off: u32,
    name_len: u16,
    attrs: u16,
}

pub struct Index {
    root: PathBuf,
    root_frn: u64,
    names: String,
    recs: Vec<Rec>,
    built: Instant,
}

static CACHE: Mutex<Option<Arc<Index>>> = Mutex::new(None);

/// Drop the cached index (setting turned off).
pub fn clear() {
    if let Ok(mut c) = CACHE.lock() {
        *c = None;
    }
}

struct Handle(HANDLE);
impl Drop for Handle {
    fn drop(&mut self) {
        // SAFETY: we own the handle.
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}

fn open(
    path: &str,
    flags: windows::Win32::Storage::FileSystem::FILE_FLAGS_AND_ATTRIBUTES,
) -> Option<Handle> {
    let w: Vec<u16> = path.encode_utf16().chain(Some(0)).collect();
    // SAFETY: valid NUL-terminated path.
    unsafe {
        CreateFileW(
            PCWSTR(w.as_ptr()),
            GENERIC_READ.0,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            None,
            OPEN_EXISTING,
            flags,
            None,
        )
        .ok()
        .map(Handle)
    }
}

fn build(root: &Path, cancel: &Cancel) -> Option<Index> {
    let s = root.to_string_lossy();
    let letter = s.chars().next().filter(char::is_ascii_alphabetic)?;
    if !s[1..].starts_with(":") {
        return None;
    }
    let vol = open(&format!(r"\\.\{letter}:"), Default::default())?;
    let dir = open(&format!("{letter}:\\"), FILE_FLAG_BACKUP_SEMANTICS)?;
    // SAFETY: plain ioctls into buffers we own; record parsing is bounds-checked.
    unsafe {
        let mut info = BY_HANDLE_FILE_INFORMATION::default();
        GetFileInformationByHandle(dir.0, &mut info).ok()?;
        let root_frn = ((info.nFileIndexHigh as u64) << 32) | info.nFileIndexLow as u64;
        let mut jd = USN_JOURNAL_DATA_V0::default();
        let mut got = 0u32;
        DeviceIoControl(
            vol.0,
            FSCTL_QUERY_USN_JOURNAL,
            None,
            0,
            Some(&mut jd as *mut _ as *mut _),
            std::mem::size_of::<USN_JOURNAL_DATA_V0>() as u32,
            Some(&mut got),
            None,
        )
        .ok()?;
        let mut med = MFT_ENUM_DATA_V0 {
            StartFileReferenceNumber: 0,
            LowUsn: 0,
            HighUsn: jd.NextUsn,
        };
        let mut buf = vec![0u8; 1 << 20];
        let mut names = String::new();
        let mut recs = Vec::new();
        loop {
            if cancel.is_cancelled() {
                return None;
            }
            let mut got = 0u32;
            let ok = DeviceIoControl(
                vol.0,
                FSCTL_ENUM_USN_DATA,
                Some(&med as *const _ as *const _),
                std::mem::size_of::<MFT_ENUM_DATA_V0>() as u32,
                Some(buf.as_mut_ptr() as *mut _),
                buf.len() as u32,
                Some(&mut got),
                None,
            );
            if ok.is_err() || got <= 8 {
                break; // ERROR_HANDLE_EOF ends the enumeration
            }
            let got = got as usize;
            med.StartFileReferenceNumber = u64::from_le_bytes(buf[0..8].try_into().ok()?);
            let mut off = 8;
            while off + 60 <= got {
                let rd = |o: usize, n: usize| &buf[off + o..off + o + n];
                let len = u32::from_le_bytes(rd(0, 4).try_into().ok()?) as usize;
                if len < 60 || off + len > got {
                    break;
                }
                let major = u16::from_le_bytes(rd(4, 2).try_into().ok()?);
                if major == 2 {
                    let frn = u64::from_le_bytes(rd(8, 8).try_into().ok()?);
                    let parent = u64::from_le_bytes(rd(16, 8).try_into().ok()?);
                    let attrs = u32::from_le_bytes(rd(52, 4).try_into().ok()?);
                    let name_len = u16::from_le_bytes(rd(56, 2).try_into().ok()?) as usize;
                    let name_off = u16::from_le_bytes(rd(58, 2).try_into().ok()?) as usize;
                    if name_off + name_len <= len {
                        let wide: Vec<u16> = buf[off + name_off..off + name_off + name_len]
                            .chunks_exact(2)
                            .map(|c| u16::from_le_bytes([c[0], c[1]]))
                            .collect();
                        let name = String::from_utf16_lossy(&wide);
                        let start = names.len() as u32;
                        names.push_str(&name);
                        recs.push(Rec {
                            frn,
                            parent,
                            name_off: start,
                            name_len: name.len().min(u16::MAX as usize) as u16,
                            attrs: (attrs & 0xFFFF) as u16,
                        });
                    }
                }
                off += len;
            }
        }
        recs.sort_by_key(|r| r.frn);
        Some(Index {
            root: PathBuf::from(format!("{letter}:\\")),
            root_frn,
            names,
            recs,
            built: Instant::now(),
        })
    }
}

impl Index {
    fn name(&self, r: &Rec) -> &str {
        let a = r.name_off as usize;
        self.names.get(a..a + r.name_len as usize).unwrap_or("")
    }

    fn find(&self, frn: u64) -> Option<&Rec> {
        self.recs
            .binary_search_by_key(&frn, |r| r.frn)
            .ok()
            .map(|i| &self.recs[i])
    }

    /// Parent folder of `r`, or `None` for orphans (deleted / system).
    fn parent_path(&self, r: &Rec) -> Option<PathBuf> {
        let mut parts: Vec<&str> = Vec::new();
        let mut cur = r.parent;
        for _ in 0..256 {
            if cur == self.root_frn {
                let mut p = self.root.clone();
                for s in parts.iter().rev() {
                    p.push(s);
                }
                return Some(p);
            }
            let rec = self.find(cur)?;
            parts.push(self.name(rec));
            cur = rec.parent;
        }
        None
    }
}

fn index_for(root: &Path, cancel: &Cancel) -> Option<Arc<Index>> {
    if let Ok(c) = CACHE.lock()
        && let Some(i) = c.as_ref()
        && i.root.as_path() == root
        && i.built.elapsed() < FRESH
    {
        return Some(i.clone());
    }
    let idx = Arc::new(build(root, cancel)?);
    if let Ok(mut c) = CACHE.lock() {
        *c = Some(idx.clone());
    }
    Some(idx)
}

/// Search the whole volume at `root` through the index. `None` = not
/// available (not NTFS, not elevated): use the normal walk instead.
pub fn search(
    root: &Path,
    q: &Query,
    matcher: &crate::fs::search::Matcher,
    cancel: &Cancel,
    stats: &Arc<Stats>,
    send: &(dyn Fn(SearchEvent) -> bool + Send + Sync),
) -> Option<()> {
    let idx = index_for(root, cancel)?;
    let since = q.date.since(crate::util::now_secs());
    let mut batch: Vec<Hit> = Vec::new();
    let mut last = Instant::now();
    for r in &idx.recs {
        if cancel.is_cancelled() {
            return Some(());
        }
        stats.scanned.fetch_add(1, Ordering::Relaxed);
        let attrs = r.attrs as u32;
        if !q.include_hidden && attrs & (ATTR_HIDDEN | ATTR_SYSTEM) != 0 {
            continue;
        }
        let name = idx.name(r);
        let Some(score) = matcher.score(name) else {
            continue;
        };
        let Some(parent) = idx.parent_path(r) else {
            continue;
        };
        let path = parent.join(name);
        // Size and dates come from the file itself (matches only).
        let entry = match std::fs::symlink_metadata(crate::fs::paths::long_path(&path)) {
            Ok(md) => crate::model::Entry {
                size: if attrs & ATTR_DIR != 0 { 0 } else { md.len() },
                mtime: crate::fs::list::mtime_of(&md),
                name: name.into(),
                dir: 0,
                flags: crate::fs::list::flags_from_meta(name, &md, false),
            },
            Err(_) => continue,
        };
        if !q.accepts(&entry, since) {
            continue;
        }
        let n = stats.matches.fetch_add(1, Ordering::Relaxed) + 1;
        if n > crate::fs::search::MAX_RESULTS {
            stats.truncated.store(true, Ordering::Relaxed);
            stats
                .matches
                .store(crate::fs::search::MAX_RESULTS, Ordering::Relaxed);
            break;
        }
        batch.push(Hit {
            parent: parent.to_string_lossy().into_owned().into_boxed_str(),
            entry,
            score,
            line: None,
        });
        if batch.len() >= 256 || last.elapsed() > Duration::from_millis(50) {
            if !send(SearchEvent::Batch(std::mem::take(&mut batch))) {
                return Some(());
            }
            last = Instant::now();
        }
    }
    if !batch.is_empty() {
        send(SearchEvent::Batch(batch));
    }
    Some(())
}
