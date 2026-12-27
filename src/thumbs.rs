//! Thumbnails: decoded on worker threads, uploaded as textures on the UI
//! thread, kept in a 32 MB LRU. Requests are newest-first and the queue is
//! bounded, so scrolling quickly never builds a backlog. Cloud
//! (online-only) files are never read.

use crate::util::Lru;
use crossbeam_channel::{Receiver, Sender, unbounded};
use std::collections::{HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex};

#[cfg_attr(not(test), allow(dead_code))]
pub const THUMB_PX: u32 = 128;

/// Linear filtering with mipmaps: pictures stay smooth when drawn smaller
/// than their pixels (no shimmering or jagged edges).
pub const SMOOTH: egui::TextureOptions = egui::TextureOptions {
    mipmap_mode: Some(egui::TextureFilter::Linear),
    ..egui::TextureOptions::LINEAR
};
pub const CACHE_BYTES: usize = 32 * 1024 * 1024;
/// Don't decode images larger than this (keeps worker RAM bounded).
pub const MAX_FILE: u64 = 64 * 1024 * 1024;
const QUEUE_MAX: usize = 256;
const WORKERS: usize = 2;

pub type Key = (PathBuf, i64, u32);

/// Decoded RGBA pixels.
pub struct Decoded {
    pub key: Key,
    pub size: [usize; 2],
    pub rgba: Option<Vec<u8>>,
}

/// Formats the `image` crate was built with.
pub fn can_thumb(ext: &str) -> bool {
    matches!(
        ext.to_ascii_lowercase().as_str(),
        "jpg" | "jpeg" | "jfif" | "png" | "gif" | "bmp" | "webp" | "ico"
    )
}

/// Types Windows can thumbnail through the shell (PDF pages, video
/// frames, Office documents, album art, camera RAW…).
pub fn can_shell_thumb(ext: &str) -> bool {
    cfg!(windows)
        && matches!(
            ext.to_ascii_lowercase().as_str(),
            "pdf"
                | "mp4"
                | "mkv"
                | "mov"
                | "avi"
                | "wmv"
                | "webm"
                | "m4v"
                | "mpg"
                | "mpeg"
                | "docx"
                | "xlsx"
                | "pptx"
                | "doc"
                | "xls"
                | "ppt"
                | "heic"
                | "heif"
                | "avif"
                | "tif"
                | "tiff"
                | "mp3"
                | "flac"
                | "m4a"
                | "wma"
                | "epub"
                | "cr2"
                | "cr3"
                | "nef"
                | "arw"
                | "dng"
                | "orf"
                | "rw2"
                | "svg"
                | "psd"
                | "jxl"
        )
}

/// Thumbnail for any supported file: our own decoder for common images,
/// the Windows shell for everything else (worker only).
pub fn thumbnail(path: &Path, px: u32) -> Option<(Vec<u8>, [usize; 2])> {
    let ext = path
        .extension()
        .map(|e| e.to_string_lossy().into_owned())
        .unwrap_or_default();
    if can_thumb(&ext)
        && let Some(t) = decode(path, px)
    {
        return Some(t);
    }
    #[cfg(windows)]
    if can_shell_thumb(&ext) || can_thumb(&ext) {
        return crate::platform::windows::shell::shell_thumbnail(path, px);
    }
    None
}

/// Decode `path` and scale it to fit `px` x `px` (worker only).
pub fn decode(path: &Path, px: u32) -> Option<(Vec<u8>, [usize; 2])> {
    let md = std::fs::metadata(crate::fs::paths::long_path(path)).ok()?;
    if md.len() > MAX_FILE || md.len() == 0 {
        return None;
    }
    let reader = image::ImageReader::open(crate::fs::paths::long_path(path))
        .ok()?
        .with_guessed_format()
        .ok()?;
    let mut limits = image::Limits::default();
    limits.max_alloc = Some(256 * 1024 * 1024);
    let mut reader = reader;
    reader.limits(limits);
    // Honour the EXIF orientation (also what lossless JPEG rotate writes).
    use image::ImageDecoder;
    let mut dec = reader.into_decoder().ok()?;
    let o = dec
        .orientation()
        .unwrap_or(image::metadata::Orientation::NoTransforms);
    let mut img = image::DynamicImage::from_decoder(dec).ok()?;
    img.apply_orientation(o);
    let t = if img.width() > px || img.height() > px {
        img.thumbnail(px, px)
    } else {
        img
    };
    let rgba = t.to_rgba8();
    let size = [rgba.width() as usize, rgba.height() as usize];
    Some((rgba.into_raw(), size))
}

struct Queue {
    items: Mutex<(VecDeque<Key>, bool)>,
    cv: Condvar,
}

/// Thumbnail cache owned by the UI thread.
pub struct Thumbs {
    cache: Lru<Key, egui::TextureHandle>,
    failed: HashSet<Key>,
    pending: HashSet<Key>,
    queue: Arc<Queue>,
    rx: Receiver<Decoded>,
    tx: Sender<Decoded>,
    started: bool,
}

impl Default for Thumbs {
    fn default() -> Self {
        let (tx, rx) = unbounded();
        Self {
            cache: Lru::new(CACHE_BYTES),
            failed: HashSet::new(),
            pending: HashSet::new(),
            queue: Arc::new(Queue {
                items: Mutex::new((VecDeque::new(), false)),
                cv: Condvar::new(),
            }),
            rx,
            tx,
            started: false,
        }
    }
}

impl Drop for Thumbs {
    fn drop(&mut self) {
        if let Ok(mut q) = self.queue.items.lock() {
            q.1 = true;
        }
        self.queue.cv.notify_all();
    }
}

fn worker(q: Arc<Queue>, tx: Sender<Decoded>, ctx: egui::Context, n: usize) {
    let _ = std::thread::Builder::new()
        .name(format!("thumbs{n}"))
        .spawn(move || {
            crate::platform::com_init();
            loop {
                let key = {
                    let Ok(mut g) = q.items.lock() else { return };
                    loop {
                        if g.1 {
                            return;
                        }
                        if let Some(k) = g.0.pop_front() {
                            break k;
                        }
                        g = match q.cv.wait(g) {
                            Ok(g) => g,
                            Err(_) => return,
                        };
                    }
                };
                // A file that trips up a decoder gets no thumbnail, and a
                // new worker takes over from this one.
                let (q2, tx2, ctx2, k2) = (q.clone(), tx.clone(), ctx.clone(), key.clone());
                let failed = move || {
                    let _ = tx2.send(Decoded {
                        key: k2,
                        size: [0, 0],
                        rgba: None,
                    });
                    ctx2.request_repaint();
                    worker(q2, tx2, ctx2, n);
                };
                let (rgba, size) = match crate::jobs::guard(
                    || crate::thumbstore::get(&key.0, key.2, || thumbnail(&key.0, key.2)),
                    failed,
                ) {
                    Some((r, s)) => (Some(r), s),
                    None => (None, [0, 0]),
                };
                if tx.send(Decoded { key, size, rgba }).is_err() {
                    return;
                }
                ctx.request_repaint();
            }
        });
}

impl Thumbs {
    fn start(&mut self, ctx: &egui::Context) {
        self.started = true;
        for n in 0..WORKERS {
            let q = self.queue.clone();
            let tx = self.tx.clone();
            let ctx = ctx.clone();
            worker(q, tx, ctx, n);
        }
    }

    /// Upload finished decodes. Call once per frame before drawing.
    pub fn pump(&mut self, ctx: &egui::Context) {
        while let Ok(d) = self.rx.try_recv() {
            self.pending.remove(&d.key);
            match d.rgba {
                Some(rgba) if d.size[0] > 0 => {
                    let img = egui::ColorImage::from_rgba_unmultiplied(d.size, &rgba);
                    let cost = rgba.len();
                    let tex = ctx.load_texture(format!("thumb:{}", d.key.0.display()), img, SMOOTH);
                    self.cache.insert(d.key, tex, cost);
                }
                _ => {
                    if self.failed.len() > 4096 {
                        self.failed.clear();
                    }
                    self.failed.insert(d.key);
                }
            }
        }
    }

    /// Texture for `path` if ready; otherwise queue it (newest first).
    pub fn get(
        &mut self,
        ctx: &egui::Context,
        path: &Path,
        mtime: i64,
        px: u32,
    ) -> Option<egui::TextureHandle> {
        let key = (path.to_path_buf(), mtime, px);
        if let Some(t) = self.cache.get(&key) {
            return Some(t.clone());
        }
        if self.failed.contains(&key) || self.pending.contains(&key) {
            return None;
        }
        if !self.started {
            self.start(ctx);
        }
        if let Ok(mut q) = self.queue.items.lock() {
            q.0.push_front(key.clone());
            while q.0.len() > QUEUE_MAX {
                if let Some(old) = q.0.pop_back() {
                    self.pending.remove(&old);
                }
            }
        }
        self.pending.insert(key);
        self.queue.cv.notify_one();
        None
    }

    /// Keep at least this many bytes of pictures (big ones in the Photos
    /// view): with less than a screenful they would load over and over.
    pub fn set_room(&mut self, bytes: usize) {
        self.cache
            .set_limit(bytes.clamp(CACHE_BYTES, 4 * CACHE_BYTES));
    }

    /// Forget queued work (e.g. after navigating away).
    pub fn clear_queue(&mut self) {
        if let Ok(mut q) = self.queue.items.lock() {
            for k in q.0.drain(..) {
                self.pending.remove(&k);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_and_scales_generated_png() {
        let d = crate::fs::paths::test_dir("thumb");
        let p = d.join("big.png");
        let img = image::RgbaImage::from_pixel(400, 200, image::Rgba([10, 20, 30, 255]));
        img.save(&p).unwrap();
        let (rgba, size) = decode(&p, THUMB_PX).unwrap();
        assert_eq!(size, [128, 64]);
        assert_eq!(rgba.len(), 128 * 64 * 4);
        std::fs::write(d.join("bad.png"), b"not a png").unwrap();
        assert!(decode(&d.join("bad.png"), THUMB_PX).is_none());
        assert!(can_thumb("JPG") && !can_thumb("psd"));
        std::fs::remove_dir_all(&d).unwrap();
    }
}
