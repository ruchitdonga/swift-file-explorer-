//! Folder sizes, computed in the background: one worker, newest request
//! first, results kept in an LRU and dropped when the folder changes.

use crate::util::Lru;
use crossbeam_channel::{Receiver, Sender, unbounded};
use std::collections::{HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};

const QUEUE_MAX: usize = 64;
const CACHE_ITEMS: usize = 4096;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Size {
    pub bytes: u64,
    pub files: u64,
}

/// Total size of everything under `dir` (not following links). Stops
/// early, returning `None`, when `stop` is set.
pub fn measure(dir: &Path, stop: &AtomicBool) -> Option<Size> {
    let mut total = Size { bytes: 0, files: 0 };
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        if stop.load(Ordering::Relaxed) {
            return None;
        }
        let Ok(rd) = std::fs::read_dir(crate::fs::paths::long_path(&d)) else {
            continue;
        };
        for e in rd.flatten() {
            let Ok(ft) = e.file_type() else { continue };
            if ft.is_dir() {
                stack.push(e.path());
            } else if ft.is_file()
                && let Ok(md) = e.metadata()
            {
                total.bytes += md.len();
                total.files += 1;
            }
        }
    }
    Some(total)
}

struct Queue {
    items: Mutex<(VecDeque<PathBuf>, bool)>,
    cv: Condvar,
}

pub struct DirSizes {
    cache: Lru<PathBuf, Size>,
    pending: HashSet<PathBuf>,
    queue: Arc<Queue>,
    tx: Sender<(PathBuf, Option<Size>)>,
    rx: Receiver<(PathBuf, Option<Size>)>,
    started: bool,
    stop: Arc<AtomicBool>,
}

impl Default for DirSizes {
    fn default() -> Self {
        let (tx, rx) = unbounded();
        Self {
            cache: Lru::new(CACHE_ITEMS),
            pending: HashSet::new(),
            queue: Arc::new(Queue {
                items: Mutex::new((VecDeque::new(), false)),
                cv: Condvar::new(),
            }),
            tx,
            rx,
            started: false,
            stop: Arc::new(AtomicBool::new(false)),
        }
    }
}

impl Drop for DirSizes {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Ok(mut q) = self.queue.items.lock() {
            q.1 = true;
        }
        self.queue.cv.notify_all();
    }
}

impl DirSizes {
    fn start(&mut self, ctx: &egui::Context) {
        self.started = true;
        let (q, tx, ctx, stop) = (
            self.queue.clone(),
            self.tx.clone(),
            ctx.clone(),
            self.stop.clone(),
        );
        let _ = std::thread::Builder::new()
            .name("dirsize".into())
            .spawn(move || {
                loop {
                    let dir = {
                        let Ok(mut g) = q.items.lock() else { return };
                        loop {
                            if g.1 {
                                return;
                            }
                            if let Some(d) = g.0.pop_front() {
                                break d;
                            }
                            g = match q.cv.wait(g) {
                                Ok(g) => g,
                                Err(_) => return,
                            };
                        }
                    };
                    let s = measure(&dir, &stop);
                    if tx.send((dir, s)).is_err() {
                        return;
                    }
                    ctx.request_repaint();
                }
            });
    }

    pub fn pump(&mut self) {
        while let Ok((d, s)) = self.rx.try_recv() {
            self.pending.remove(&d);
            if let Some(s) = s {
                self.cache.insert(d, s, 1);
            }
        }
    }

    /// Cached size, or queue the folder and return `None`.
    pub fn get(&mut self, ctx: &egui::Context, dir: &Path) -> Option<Size> {
        if let Some(s) = self.cache.get(&dir.to_path_buf()) {
            return Some(*s);
        }
        if self.pending.contains(dir) {
            return None;
        }
        if !self.started {
            self.start(ctx);
        }
        if let Ok(mut q) = self.queue.items.lock() {
            q.0.push_front(dir.to_path_buf());
            while q.0.len() > QUEUE_MAX {
                if let Some(old) = q.0.pop_back() {
                    self.pending.remove(&old);
                }
            }
        }
        self.pending.insert(dir.to_path_buf());
        self.queue.cv.notify_one();
        None
    }

    /// Something changed inside `dir`: forget it and every folder above.
    pub fn invalidate(&mut self, dir: &Path) {
        let mut p = Some(dir);
        while let Some(d) = p {
            self.cache.remove(&d.to_path_buf());
            p = d.parent();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn measures_trees() {
        let d = crate::fs::paths::test_dir("dirsize");
        std::fs::create_dir_all(d.join("a/b")).unwrap();
        std::fs::write(d.join("a/x"), vec![0u8; 100]).unwrap();
        std::fs::write(d.join("a/b/y"), vec![0u8; 50]).unwrap();
        let s = measure(&d, &AtomicBool::new(false)).unwrap();
        assert_eq!(
            s,
            Size {
                bytes: 150,
                files: 2
            }
        );
        assert!(measure(&d, &AtomicBool::new(true)).is_none());
        let _ = std::fs::remove_dir_all(&d);
    }
}
