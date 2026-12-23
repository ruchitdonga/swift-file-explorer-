//! File metadata for the optional columns (Dimensions, Length, Authors,
//! Tags, Date taken). Read lazily on one worker, only for rows that are on
//! screen while such a column is visible, and kept in a small LRU.
//! Dimensions come from the image header on every platform; the rest come
//! from the Windows property system. Cloud (online-only) files are never
//! read.

use crate::settings::Column;
use crate::util::Lru;
use crossbeam_channel::{Receiver, Sender, unbounded};
use std::collections::{HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex};

const CACHE_BYTES: usize = 2 * 1024 * 1024;
const QUEUE_MAX: usize = 256;

pub type Key = (PathBuf, i64);

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Meta {
    pub dims: Option<(u32, u32)>,
    /// Seconds.
    pub duration: Option<u64>,
    pub authors: Option<Box<str>>,
    pub tags: Option<Box<str>>,
    /// Unix seconds.
    pub taken: Option<i64>,
}

impl Meta {
    pub fn text(&self, col: Column) -> Option<String> {
        match col {
            Column::Dimensions => self.dims.map(|(w, h)| format!("{w} x {h}")),
            Column::Duration => self.duration.map(fmt_duration),
            Column::Author => self.authors.as_deref().map(str::to_owned),
            Column::Tags => self.tags.as_deref().map(str::to_owned),
            Column::DateTaken => self.taken.map(crate::util::fmt_time),
            _ => None,
        }
    }
    fn cost(&self) -> usize {
        64 + self.authors.as_deref().map_or(0, str::len) + self.tags.as_deref().map_or(0, str::len)
    }
}

pub fn fmt_duration(s: u64) -> String {
    let (h, m, s) = (s / 3600, (s / 60) % 60, s % 60);
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m:02}:{s:02}")
    }
}

/// Read metadata for one local file (worker only).
pub fn read(path: &Path) -> Meta {
    let lp = crate::fs::paths::long_path(path);
    let ext = path
        .extension()
        .map(|e| e.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    let mut m = Meta {
        // Header only: no full decode.
        dims: crate::thumbs::can_thumb(&ext)
            .then(|| image::image_dimensions(&lp).ok())
            .flatten(),
        ..Default::default()
    };
    if crate::fs::image_ops::swaps_dims(path) {
        m.dims = m.dims.map(|(w, h)| (h, w));
    }
    #[cfg(windows)]
    crate::platform::windows::props::fill(path, &mut m);
    m
}

struct Queue {
    items: Mutex<(VecDeque<Key>, bool)>,
    cv: Condvar,
}

/// Metadata cache owned by the UI thread.
pub struct MetaCache {
    cache: Lru<Key, Meta>,
    pending: HashSet<Key>,
    queue: Arc<Queue>,
    rx: Receiver<(Key, Meta)>,
    tx: Sender<(Key, Meta)>,
    started: bool,
}

impl Default for MetaCache {
    fn default() -> Self {
        let (tx, rx) = unbounded();
        Self {
            cache: Lru::new(CACHE_BYTES),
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

impl Drop for MetaCache {
    fn drop(&mut self) {
        if let Ok(mut q) = self.queue.items.lock() {
            q.1 = true;
        }
        self.queue.cv.notify_all();
    }
}

fn worker(q: Arc<Queue>, tx: Sender<(Key, Meta)>, ctx: egui::Context) {
    let _ = std::thread::Builder::new()
        .name("meta".into())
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
                // Tripped up by a damaged file: no details for it, and a new
                // worker takes over from this one.
                let (q2, tx2, ctx2, k2) = (q.clone(), tx.clone(), ctx.clone(), key.clone());
                let failed = move || {
                    let _ = tx2.send((k2, Meta::default()));
                    ctx2.request_repaint();
                    worker(q2, tx2, ctx2);
                };
                let m = crate::jobs::guard(|| read(&key.0), failed);
                if tx.send((key, m)).is_err() {
                    return;
                }
                ctx.request_repaint();
            }
        });
}

impl MetaCache {
    fn start(&mut self, ctx: &egui::Context) {
        self.started = true;
        let q = self.queue.clone();
        let tx = self.tx.clone();
        let ctx = ctx.clone();
        worker(q, tx, ctx);
    }

    /// Store finished reads. Call once per frame.
    pub fn pump(&mut self) {
        while let Ok((k, m)) = self.rx.try_recv() {
            self.pending.remove(&k);
            let c = m.cost();
            self.cache.insert(k, m, c);
        }
    }

    /// Cached metadata, or queue a read (newest first) and return `None`.
    pub fn get(&mut self, ctx: &egui::Context, path: &Path, mtime: i64) -> Option<&Meta> {
        let key = (path.to_path_buf(), mtime);
        if self.cache.peek(&key).is_some() {
            return self.cache.get(&key);
        }
        if self.pending.contains(&key) {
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
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn durations_and_dims() {
        assert_eq!(fmt_duration(59), "00:59");
        assert_eq!(fmt_duration(3725), "1:02:05");
        let d = std::env::temp_dir().join(format!("swift-meta-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&d);
        let p = d.join("a.png");
        image::RgbImage::new(7, 3).save(&p).unwrap();
        let m = read(&p);
        assert_eq!(m.dims, Some((7, 3)));
        assert_eq!(m.text(Column::Dimensions).as_deref(), Some("7 x 3"));
        let _ = std::fs::remove_dir_all(&d);
    }
}
