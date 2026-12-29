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
    /// Tags of items deleted this session, given back when they return.
    gone: BTreeMap<String, u8>,
    dirty: bool,
}

fn file() -> Option<PathBuf> {
    crate::settings::config_dir().map(|d| d.join("tags.toml"))
}

fn key(p: &Path) -> String {
    p.to_string_lossy().into_owned()
}

static FILE: crate::keep::Shared = crate::keep::Shared::new();

fn from_table(t: &toml::Table) -> BTreeMap<String, u8> {
    t.iter()
        .filter_map(|(k, v)| Some((k.clone(), v.as_integer()?.try_into().ok()?)))
        .collect()
}

impl Tags {
    pub fn load() -> Self {
        let t: toml::Table = file()
            .and_then(|f| crate::keep::read(&f).ok().flatten())
            .and_then(|s| s.parse().ok())
            .unwrap_or_default();
        let map = from_table(&t);
        FILE.saw(t.clone(), &t);
        Self {
            map,
            ..Default::default()
        }
    }

    pub fn save(&mut self) {
        if !self.dirty {
            return;
        }
        self.dirty = false;
        let Some(f) = file() else { return };
        let ours = self.map.iter().map(|(k, t)| (k.clone(), (*t).into()));
        // Another window's new tags come along.
        if let Ok(t) = FILE.save(&f, ours.collect(), 0) {
            self.map = from_table(&t);
            FILE.saw(t.clone(), &t);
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

    /// `from` is now called `to`: its tag, and those of everything inside
    /// it, go along.
    pub fn moved(&mut self, from: &Path, to: &Path) {
        for (p, tag) in take_within(&mut self.map, from) {
            let new = match Path::new(&p).strip_prefix(from) {
                Ok(rest) if !rest.as_os_str().is_empty() => to.join(rest),
                _ => to.to_path_buf(),
            };
            self.map.insert(key(&new), tag);
            self.dirty = true;
        }
    }

    pub fn deleted(&mut self, p: &Path) {
        let v = take_within(&mut self.map, p);
        self.dirty |= !v.is_empty();
        self.gone.extend(v);
    }

    pub fn restored(&mut self, p: &Path) {
        let v = take_within(&mut self.gone, p);
        self.dirty |= !v.is_empty();
        self.map.extend(v);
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

/// Take out the tags of `p` and of everything inside it.
fn take_within(map: &mut BTreeMap<String, u8>, p: &Path) -> Vec<(String, u8)> {
    let keys: Vec<String> = map
        .keys()
        .filter(|k| Path::new(k).starts_with(p))
        .cloned()
        .collect();
    keys.into_iter()
        .filter_map(|k| map.remove_entry(&k))
        .collect()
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

/// Keep tags on their files after a finished file operation.
pub fn follow(done: &crate::fs::ops::Undo) {
    use crate::fs::ops::Undo;
    with(|t| {
        match done {
            Undo::Rename(v) | Undo::Move(v) => {
                // Two steps, so files that swap names keep their own tags.
                let taken: Vec<Tags> = v
                    .iter()
                    .map(|(from, _)| Tags {
                        map: take_within(&mut t.map, from).into_iter().collect(),
                        ..Default::default()
                    })
                    .collect();
                for ((from, to), mut one) in v.iter().zip(taken) {
                    one.moved(from, to);
                    t.dirty |= !one.map.is_empty();
                    t.map.extend(one.map);
                }
            }
            Undo::Trash { paths, .. } => paths.iter().for_each(|p| t.deleted(p)),
            Undo::Restore(paths) => paths.iter().for_each(|p| t.restored(p)),
            _ => {}
        }
        t.save();
    });
}

pub fn tag_counts() -> Vec<(u8, usize)> {
    with(|t| t.counts()).unwrap_or_default()
}

pub fn tagged(tag: u8) -> Vec<PathBuf> {
    with(|t| t.paths_with(tag)).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tags_go_with_their_files() {
        let d = Path::new("/t");
        let mut t = Tags::default();
        t.set(
            &[d.join("a"), d.join("a").join("in").join("x"), d.join("ab")],
            Some(1),
        );
        t.moved(&d.join("a"), &d.join("b"));
        assert_eq!(t.get(&d.join("b")), Some(1));
        assert_eq!(t.get(&d.join("b").join("in").join("x")), Some(1));
        assert_eq!(t.get(&d.join("a")), None);
        assert_eq!(t.get(&d.join("ab")), Some(1), "only a similar name");
        t.deleted(&d.join("b"));
        assert_eq!(t.counts(), vec![(1, 1)]);
        t.restored(&d.join("b"));
        assert_eq!(t.counts(), vec![(1, 3)]);
    }
}
