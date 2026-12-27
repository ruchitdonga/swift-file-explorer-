//! Thumbnails kept on disk, so a folder of pictures shows at once the next
//! time. One small JPEG (PNG if it is see-through) per thumbnail, named after
//! the picture's path, date, size and the thumbnail's size: a changed picture
//! simply gets a new one, and the oldest go when the folder grows too big.
//! Worker threads only.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime};

/// Follows the setting.
pub static ON: AtomicBool = AtomicBool::new(true);
/// The most the saved thumbnails may take, and what trimming leaves.
const MAX_BYTES: u64 = 200 * 1024 * 1024;
const KEEP_BYTES: u64 = 150 * 1024 * 1024;
/// Written since the last trim.
static WRITTEN: AtomicU64 = AtomicU64::new(0);
const TRIM_EVERY: u64 = 20 * 1024 * 1024;
/// Quicker than this and saving it would gain nothing.
const WORTH: Duration = Duration::from_millis(6);

type Pixels = (Vec<u8>, [usize; 2]);

/// The folder: beside the settings for a portable or test Swift, else the
/// user's cache folder.
fn dir() -> Option<PathBuf> {
    if let Some(d) = std::env::var_os("SWIFT_CONFIG_DIR") {
        return Some(PathBuf::from(d).join("thumbs"));
    }
    if let Some(d) = crate::settings::portable_dir() {
        return Some(d.join("thumbs"));
    }
    directories::ProjectDirs::from("", "", "Swift").map(|p| p.cache_dir().join("thumbs"))
}

fn name(path: &Path, px: u32) -> Option<String> {
    let md = std::fs::metadata(crate::fs::paths::long_path(path)).ok()?;
    let at = md
        .modified()
        .ok()?
        .duration_since(SystemTime::UNIX_EPOCH)
        .ok()?
        .as_nanos();
    let mut h = blake3::Hasher::new();
    h.update(path.as_os_str().as_encoded_bytes());
    h.update(&at.to_le_bytes());
    h.update(&md.len().to_le_bytes());
    h.update(&px.to_le_bytes());
    Some(h.finalize().to_hex()[..32].to_string())
}

/// The saved thumbnail of `path`, or `make` one and save it.
pub fn get(path: &Path, px: u32, make: impl FnOnce() -> Option<Pixels>) -> Option<Pixels> {
    let slot = if ON.load(Ordering::Relaxed) {
        dir().zip(name(path, px))
    } else {
        None
    };
    let Some((dir, name)) = slot else {
        return make();
    };
    if let Some(p) = read(&dir.join(&name)) {
        return Some(p);
    }
    let t = Instant::now();
    let made = make()?;
    if t.elapsed() >= WORTH {
        write(&dir, &name, &made);
    }
    Some(made)
}

fn read(p: &Path) -> Option<Pixels> {
    let data = std::fs::read(p).ok()?;
    let img = image::load_from_memory(&data).ok()?.into_rgba8();
    let size = [img.width() as usize, img.height() as usize];
    Some((img.into_raw(), size))
}

fn encode((rgba, size): &Pixels) -> Option<Vec<u8>> {
    let (w, h) = (u32::try_from(size[0]).ok()?, u32::try_from(size[1]).ok()?);
    let mut out = std::io::Cursor::new(Vec::new());
    let (px, rest) = rgba.as_chunks::<4>();
    if !rest.is_empty() || px.len() != size[0] * size[1] || px.is_empty() {
        return None;
    }
    if px.iter().all(|p| p[3] == 255) {
        let rgb: Vec<u8> = px.iter().flat_map(|p| [p[0], p[1], p[2]]).collect();
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 88)
            .encode(&rgb, w, h, image::ExtendedColorType::Rgb8)
            .ok()?;
    } else {
        image::RgbaImage::from_raw(w, h, rgba.clone())?
            .write_to(&mut out, image::ImageFormat::Png)
            .ok()?;
    }
    Some(out.into_inner())
}

/// Save it; a full or read-only disk only means there is none next time.
fn write(dir: &Path, name: &str, made: &Pixels) {
    let Some(data) = encode(made) else { return };
    if std::fs::create_dir_all(dir).is_err() {
        return;
    }
    // Complete under another name first: two Swifts may be at it.
    let tmp = dir.join(format!("{name}.{}.tmp", std::process::id()));
    if std::fs::write(&tmp, &data).is_err() || std::fs::rename(&tmp, dir.join(name)).is_err() {
        let _ = std::fs::remove_file(&tmp);
        return;
    }
    let n = data.len() as u64;
    if WRITTEN.fetch_add(n, Ordering::Relaxed) + n > TRIM_EVERY {
        WRITTEN.store(0, Ordering::Relaxed);
        trim(dir, MAX_BYTES, KEEP_BYTES);
    }
}

/// Only files named the way `write` names them.
fn ours(dir: &Path) -> Vec<(SystemTime, u64, PathBuf)> {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    rd.flatten()
        .filter(|e| {
            let n = e.file_name();
            let n = n.to_string_lossy();
            let hash = n.split('.').next().unwrap_or("");
            hash.len() == 32
                && hash.bytes().all(|b| b.is_ascii_hexdigit())
                && (hash.len() == n.len() || n.ends_with(".tmp"))
        })
        .filter_map(|e| {
            let md = e.metadata().ok().filter(|m| m.is_file())?;
            Some((md.modified().ok()?, md.len(), e.path()))
        })
        .collect()
}

/// Over `max`: the oldest go until `keep` is left.
fn trim(dir: &Path, max: u64, keep: u64) {
    let mut v = ours(dir);
    let mut total: u64 = v.iter().map(|f| f.1).sum();
    if total <= max {
        return;
    }
    v.sort();
    for (_, n, p) in v {
        if total <= keep {
            break;
        }
        if std::fs::remove_file(p).is_ok() {
            total -= n;
        }
    }
}

/// Remove all of them; how many bytes that freed.
pub fn clear() -> u64 {
    let Some(d) = dir() else { return 0 };
    let freed = ours(&d)
        .into_iter()
        .filter(|f| std::fs::remove_file(&f.2).is_ok())
        .map(|f| f.1)
        .sum();
    let _ = std::fs::remove_dir(d); // only if nothing else is in it
    freed
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saved_and_read_back() {
        let d = crate::fs::paths::test_dir("thumbstore");
        let solid: Pixels = ([200, 30, 40, 255].repeat(64 * 32), [64, 32]);
        let glass: Pixels = ([200, 30, 40, 90].repeat(8 * 8), [8, 8]);
        let (a, b) = ("a".repeat(32), "b".repeat(32));
        write(&d, &a, &solid);
        write(&d, &b, &glass);
        let back = read(&d.join(&a)).unwrap();
        assert_eq!(back.1, [64, 32]);
        assert!(back.0[0].abs_diff(200) < 6 && back.0[3] == 255);
        assert_eq!(read(&d.join(&b)).unwrap(), glass);
        // A damaged one counts as missing.
        std::fs::write(d.join(&a), b"\xff\xd8 broken").unwrap();
        assert!(read(&d.join(&a)).is_none());
        // Trimming removes the oldest, and never anyone else's file.
        std::fs::write(d.join("mine.txt"), vec![0; 5000]).unwrap();
        let old = std::fs::OpenOptions::new()
            .write(true)
            .open(d.join(&b))
            .unwrap();
        old.set_modified(SystemTime::UNIX_EPOCH).unwrap();
        trim(&d, 10, 13);
        assert!(d.join(&a).exists() && !d.join(&b).exists());
        assert!(d.join("mine.txt").exists());
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn a_changed_picture_gets_a_new_name() {
        let d = crate::fs::paths::test_dir("thumbname");
        let p = d.join("x.png");
        std::fs::write(&p, b"one").unwrap();
        let a = name(&p, 128).unwrap();
        assert_eq!(a, name(&p, 128).unwrap());
        assert_ne!(a, name(&p, 256).unwrap());
        std::fs::write(&p, b"longer").unwrap();
        assert_ne!(a, name(&p, 128).unwrap());
        assert!(name(&d.join("gone.png"), 128).is_none());
        std::fs::remove_dir_all(&d).unwrap();
    }
}
