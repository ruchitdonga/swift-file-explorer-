//! System file-type icons (Windows), fetched on one worker thread by
//! extension, so a folder of 100k ".jpg" files costs one lookup. Files
//! with their own icons (exe, ico, lnk) are fetched per path. Other
//! platforms keep the painted icons.

use crate::model::Entry;
use crate::util::Lru;
use crossbeam_channel::{Receiver, Sender, unbounded};
use std::collections::HashSet;
use std::path::PathBuf;

const CACHE_BYTES: usize = 10 * 1024 * 1024;

type Px = (Vec<u8>, [usize; 2]);

pub struct SysIcons {
    /// Swift's own icons are used, but for programs and shortcuts.
    pub own: bool,
    cache: Lru<String, egui::TextureHandle>,
    failed: HashSet<String>,
    pending: HashSet<String>,
    req: Option<Sender<(String, PathBuf, bool, bool)>>,
    rx: Option<Receiver<(String, Option<Px>)>>,
}

impl Default for SysIcons {
    fn default() -> Self {
        Self {
            own: false,
            cache: Lru::new(CACHE_BYTES),
            failed: HashSet::new(),
            pending: HashSet::new(),
            req: None,
            rx: None,
        }
    }
}

/// Files with an icon of their own.
pub fn unique(e: &Entry) -> bool {
    let ext = e.ext().to_ascii_lowercase();
    !e.is_dir() && matches!(ext.as_str(), "exe" | "ico" | "lnk" | "url" | "msc" | "cpl")
}

/// Cache key and whether to look up by extension only.
fn key_for(e: &Entry, path: &std::path::Path, large: bool) -> (String, bool) {
    let size = if large { "L" } else { "S" };
    if e.is_dir() {
        return (format!("{size}<dir>"), true);
    }
    let ext = e.ext().to_ascii_lowercase();
    if unique(e) {
        (format!("{size}{}", path.display()), false)
    } else {
        (format!("{size}.{ext}"), true)
    }
}

impl SysIcons {
    /// Supported on this platform?
    pub const ENABLED: bool = cfg!(windows);

    fn start(&mut self, ctx: &egui::Context) {
        let (tx, rx) = unbounded::<(String, PathBuf, bool, bool)>();
        let (otx, orx) = unbounded();
        let ctx = ctx.clone();
        let _ = std::thread::Builder::new()
            .name("sysicons".into())
            .spawn(move || {
                crate::platform::com_init();
                for (key, path, by_ext, is_dir) in rx {
                    let large = key.starts_with('L');
                    let px = crate::platform::file_icon(&path, by_ext, is_dir, large);
                    if otx.send((key, px)).is_err() {
                        return;
                    }
                    ctx.request_repaint();
                }
            });
        self.req = Some(tx);
        self.rx = Some(orx);
    }

    pub fn pump(&mut self, ctx: &egui::Context) {
        let Some(rx) = &self.rx else { return };
        while let Ok((key, px)) = rx.try_recv() {
            self.pending.remove(&key);
            match px {
                Some((rgba, size)) => {
                    let tex = ctx.load_texture(
                        format!("icon:{key}"),
                        egui::ColorImage::from_rgba_unmultiplied(size, &rgba),
                        crate::thumbs::SMOOTH,
                    );
                    self.cache.insert(key, tex, rgba.len());
                }
                None => {
                    self.failed.insert(key);
                }
            }
        }
    }

    pub fn get(
        &mut self,
        ctx: &egui::Context,
        e: &Entry,
        path: &std::path::Path,
        large: bool,
    ) -> Option<egui::TextureHandle> {
        if !Self::ENABLED {
            return None;
        }
        let (key, by_ext) = key_for(e, path, large);
        if let Some(t) = self.cache.get(&key) {
            return Some(t.clone());
        }
        if self.failed.contains(&key) || self.pending.contains(&key) {
            return None;
        }
        if self.req.is_none() {
            self.start(ctx);
        }
        if let Some(tx) = &self.req {
            // By-extension lookups never touch the file; give a fake name.
            let p = if by_ext && !e.is_dir() {
                PathBuf::from(format!("x.{}", e.ext()))
            } else if by_ext {
                PathBuf::from("folder")
            } else {
                path.to_path_buf()
            };
            if tx.send((key.clone(), p, by_ext, e.is_dir())).is_ok() {
                self.pending.insert(key);
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::flags;

    #[test]
    fn icon_keys_share_by_extension() {
        let e = |n: &str, f: u8| Entry {
            name: n.into(),
            size: 0,
            mtime: 0,
            dir: 0,
            flags: f,
        };
        let p = std::path::Path::new;
        assert_eq!(
            key_for(&e("a.JPG", 0), p("/x/a.JPG"), false),
            ("S.jpg".into(), true)
        );
        assert_eq!(key_for(&e("b.jpg", 0), p("/y/b.jpg"), false).0, "S.jpg");
        assert_eq!(
            key_for(&e("d", flags::DIR), p("/d"), true),
            ("L<dir>".into(), true)
        );
        assert!(!key_for(&e("app.exe", 0), p("/a/app.exe"), false).1);
    }
}
