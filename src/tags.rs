//! Colour tags for files and folders, stored in `tags.toml` next to the
//! settings (path -> colour number).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

pub const COLORS: [(&str, [u8; 3]); 7] = [
    ("Red", [0xE5, 0x48, 0x4D]),
    ("Orange", [0xF5, 0x8A, 0x1F]),
    ("Yellow", [0xE8, 0xC5, 0x2E]),
    ("Green", [0x3F, 0xB9, 0x6E]),
    ("Blue", [0x3E, 0x8B, 0xF0]),
    ("Purple", [0x9B, 0x6B, 0xE8]),
    ("Gray", [0x8D, 0x8E, 0x91]),
];

pub fn color(tag: u8) -> egui::Color32 {
    let [r, g, b] = COLORS.get(tag as usize).map_or([0x88; 3], |c| c.1);
    egui::Color32::from_rgb(r, g, b)
}

pub fn name(tag: u8) -> &'static str {
    COLORS.get(tag as usize).map_or("Tag", |c| c.0)
}

#[derive(Default)]
pub struct Tags {
    map: BTreeMap<String, u8>,
    dirty: bool,
}

fn file() -> Option<PathBuf> {
    crate::settings::config_dir().map(|d| d.join("tags.toml"))
}

fn key(p: &Path) -> String {
    p.to_string_lossy().into_owned()
}

impl Tags {
    pub fn load() -> Self {
        let map = file()
            .and_then(|f| std::fs::read_to_string(f).ok())
            .and_then(|s| toml::from_str::<BTreeMap<String, u8>>(&s).ok())
            .unwrap_or_default();
        Self { map, dirty: false }
    }

    pub fn save(&mut self) {
        if !self.dirty {
            return;
        }
        self.dirty = false;
        let Some(f) = file() else { return };
        if let Some(d) = f.parent() {
            let _ = std::fs::create_dir_all(d);
        }
        if let Ok(s) = toml::to_string(&self.map) {
            let tmp = f.with_extension("toml.tmp");
            if std::fs::write(&tmp, s).is_ok() {
                let _ = std::fs::rename(&tmp, &f);
            }
        }
    }

    pub fn get(&self, p: &Path) -> Option<u8> {
        if self.map.is_empty() {
            return None;
        }
        self.map.get(&key(p)).copied()
    }

    pub fn set(&mut self, paths: &[PathBuf], tag: Option<u8>) {
        for p in paths {
            match tag {
                Some(t) => {
                    self.map.insert(key(p), t);
                }
                None => {
                    self.map.remove(&key(p));
                }
            }
        }
        self.dirty = true;
    }

    /// (tag, count) for tags in use.
    pub fn counts(&self) -> Vec<(u8, usize)> {
        let mut c = [0usize; 7];
        for t in self.map.values() {
            if let Some(x) = c.get_mut(*t as usize) {
                *x += 1;
            }
        }
        c.iter()
            .enumerate()
            .filter(|(_, n)| **n > 0)
            .map(|(t, n)| (t as u8, *n))
            .collect()
    }

    pub fn paths_with(&self, tag: u8) -> Vec<PathBuf> {
        self.map
            .iter()
            .filter(|(_, t)| **t == tag)
            .map(|(p, _)| PathBuf::from(p))
            .collect()
    }
}

// One store for the whole app (tiny, uncontended lock).
static STORE: std::sync::Mutex<Option<Tags>> = std::sync::Mutex::new(None);

fn with<R>(f: impl FnOnce(&mut Tags) -> R) -> Option<R> {
    let mut g = STORE.lock().ok()?;
    let t = g.get_or_insert_with(Tags::load);
    Some(f(t))
}

pub fn tag_of(p: &Path) -> Option<u8> {
    with(|t| t.get(p)).flatten()
}

pub fn set_tag(paths: &[PathBuf], tag: Option<u8>) {
    with(|t| {
        t.set(paths, tag);
        t.save();
    });
}

pub fn tag_counts() -> Vec<(u8, usize)> {
    with(|t| t.counts()).unwrap_or_default()
}

pub fn tagged(tag: u8) -> Vec<PathBuf> {
    with(|t| t.paths_with(tag)).unwrap_or_default()
}
