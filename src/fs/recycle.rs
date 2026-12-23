//! Recycle Bin / freedesktop Trash: list, restore, delete permanently.
//! Worker only. Permanent deletion is only called after the user confirms.

use crate::model::{Entry, flags};
use std::collections::HashMap;
use trash::TrashItem;

/// A Recycle Bin listing: entries with their original folders as `dirs`,
/// and the trash items in the same order as `entries`.
#[derive(Default)]
pub struct Listing {
    pub entries: Vec<Entry>,
    pub dirs: Vec<Box<str>>,
    pub items: Vec<TrashItem>,
}

/// Build the listing from trash items and their sizes (`None` = folder).
pub fn build(items: Vec<(TrashItem, Option<u64>)>) -> Listing {
    let mut out = Listing::default();
    let mut index: HashMap<Box<str>, u32> = HashMap::new();
    for (item, size) in items {
        let parent: Box<str> = item.original_parent.to_string_lossy().into();
        let dir = *index.entry(parent.clone()).or_insert_with(|| {
            out.dirs.push(parent);
            (out.dirs.len() - 1) as u32
        });
        let name: Box<str> = item.name.to_string_lossy().into();
        let mut f = 0;
        if size.is_none() {
            f |= flags::DIR;
        }
        out.entries.push(Entry {
            name,
            size: size.unwrap_or(0),
            mtime: item.time_deleted,
            dir,
            flags: f,
        });
        out.items.push(item);
    }
    out
}

#[cfg(any(
    windows,
    all(unix, not(target_os = "macos"), not(target_os = "android"))
))]
mod imp {
    use super::*;

    pub fn list() -> Result<Listing, String> {
        let items = trash::os_limited::list().map_err(|e| crate::fs::ops::trash_error(&e))?;
        let with_size = items
            .into_iter()
            .map(|it| {
                let size = match trash::os_limited::metadata(&it).map(|m| m.size) {
                    Ok(trash::TrashItemSize::Bytes(b)) => Some(b),
                    Ok(trash::TrashItemSize::Entries(_)) => None,
                    Err(_) => Some(0),
                };
                (it, size)
            })
            .collect();
        Ok(build(with_size))
    }

    pub fn restore(items: Vec<TrashItem>) -> Result<(), String> {
        trash::os_limited::restore_all(items).map_err(|e| match e {
            trash::Error::RestoreCollision { path, .. } => format!(
                "Can't restore: {} already exists",
                crate::fs::paths::display(&path)
            ),
            other => other.to_string(),
        })
    }

    /// Permanently delete. Only after the user confirmed in a dialog.
    pub fn purge(items: Vec<TrashItem>) -> Result<(), String> {
        trash::os_limited::purge_all(items).map_err(|e| crate::fs::ops::trash_error(&e))
    }
}

#[cfg(not(any(
    windows,
    all(unix, not(target_os = "macos"), not(target_os = "android"))
)))]
mod imp {
    use super::*;
    pub fn list() -> Result<Listing, String> {
        Err("The Recycle Bin can't be browsed on this platform".into())
    }
    pub fn restore(_: Vec<TrashItem>) -> Result<(), String> {
        Err("not supported".into())
    }
    pub fn purge(_: Vec<TrashItem>) -> Result<(), String> {
        Err("not supported".into())
    }
}

pub use imp::{list, purge, restore};

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn item(name: &str, parent: &str, t: i64) -> TrashItem {
        TrashItem {
            id: format!("{parent}/{name}").into(),
            name: name.into(),
            original_parent: PathBuf::from(parent),
            time_deleted: t,
        }
    }

    #[test]
    fn builds_listing_with_original_folders() {
        // Pure conversion: never touches the real Recycle Bin.
        let l = build(vec![
            (item("a.txt", "/home/u/docs", 100), Some(12)),
            (item("photos", "/home/u", 200), None),
            (item("b.txt", "/home/u/docs", 300), Some(5)),
        ]);
        assert_eq!(l.entries.len(), 3);
        assert_eq!(l.dirs.len(), 2);
        assert_eq!(l.entries[0].dir, l.entries[2].dir);
        assert!(l.entries[1].is_dir());
        assert_eq!(l.entries[2].mtime, 300);
        assert_eq!(&*l.items[1].name.to_string_lossy(), "photos");
    }
}
