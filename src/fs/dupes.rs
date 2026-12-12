//! Duplicate finder: same size, then same first 64 KB, then same BLAKE3
//! of the whole file. Only real byte-for-byte duplicates are reported.

use crate::jobs::Cancel;
use std::collections::HashMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

#[derive(Clone, Debug)]
pub struct DupSet {
    pub size: u64,
    /// (path, modified unix seconds), oldest first.
    pub files: Vec<(PathBuf, i64)>,
}

#[derive(Default)]
pub struct DupStats {
    pub scanned: AtomicU64,
    pub hashed: AtomicU64,
}

fn walk(root: &Path, cancel: &Cancel, stats: &DupStats, out: &mut Vec<(PathBuf, u64, i64)>) {
    let mut stack = vec![root.to_path_buf()];
    while let Some(d) = stack.pop() {
        if cancel.is_cancelled() {
            return;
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
                && md.len() > 0
            {
                stats.scanned.fetch_add(1, Ordering::Relaxed);
                out.push((e.path(), md.len(), crate::fs::list::mtime_of(&md)));
            }
        }
    }
}

fn head_hash(p: &Path) -> Option<blake3::Hash> {
    let f = std::fs::File::open(crate::fs::paths::long_path(p)).ok()?;
    let mut buf = Vec::with_capacity(64 * 1024);
    f.take(64 * 1024).read_to_end(&mut buf).ok()?;
    Some(blake3::hash(&buf))
}

/// Find duplicate files under `root` (worker only). Largest sets first.
pub fn find(root: &Path, cancel: &Cancel, stats: &Arc<DupStats>) -> Vec<DupSet> {
    let mut files = Vec::new();
    walk(root, cancel, stats, &mut files);
    let mut by_size: HashMap<u64, Vec<(PathBuf, i64)>> = HashMap::new();
    for (p, s, m) in files {
        by_size.entry(s).or_default().push((p, m));
    }
    let mut sets = Vec::new();
    for (size, group) in by_size.into_iter().filter(|(_, g)| g.len() > 1) {
        if cancel.is_cancelled() {
            return Vec::new();
        }
        let mut by_head: HashMap<blake3::Hash, Vec<(PathBuf, i64)>> = HashMap::new();
        for (p, m) in group {
            if let Some(h) = head_hash(&p) {
                by_head.entry(h).or_default().push((p, m));
            }
        }
        for (_, g) in by_head.into_iter().filter(|(_, g)| g.len() > 1) {
            // Files of 64 KB or less are fully compared already.
            let full: HashMap<blake3::Hash, Vec<(PathBuf, i64)>> = if size <= 64 * 1024 {
                let mut m = HashMap::new();
                m.insert(blake3::hash(b""), g);
                m
            } else {
                let mut m: HashMap<blake3::Hash, Vec<(PathBuf, i64)>> = HashMap::new();
                for (p, t) in g {
                    if cancel.is_cancelled() {
                        return Vec::new();
                    }
                    stats.hashed.fetch_add(1, Ordering::Relaxed);
                    if let Ok(h) = crate::fs::ops::hash_file(&p) {
                        m.entry(h).or_default().push((p, t));
                    }
                }
                m
            };
            for (_, mut fs) in full.into_iter().filter(|(_, g)| g.len() > 1) {
                fs.sort_by_key(|(_, t)| *t);
                sets.push(DupSet { size, files: fs });
            }
        }
    }
    sets.sort_by_key(|s| std::cmp::Reverse(s.size * (s.files.len() as u64 - 1)));
    sets
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_real_duplicates_only() {
        let d = crate::fs::paths::test_dir("dupes");
        std::fs::create_dir_all(d.join("sub")).unwrap();
        let big: Vec<u8> = (0..200_000u32).map(|i| (i % 251) as u8).collect();
        std::fs::write(d.join("a.bin"), &big).unwrap();
        std::fs::write(d.join("sub/b.bin"), &big).unwrap();
        let mut other = big.clone();
        other[150_000] ^= 1; // same size and head, different tail
        std::fs::write(d.join("c.bin"), &other).unwrap();
        std::fs::write(d.join("x.txt"), "same").unwrap();
        std::fs::write(d.join("sub/y.txt"), "same").unwrap();
        std::fs::write(d.join("z.txt"), "diff").unwrap();
        let sets = find(&d, &Cancel::new(), &Arc::new(DupStats::default()));
        assert_eq!(sets.len(), 2, "{sets:?}");
        assert!(sets.iter().all(|s| s.files.len() == 2));
        assert!(
            !sets
                .iter()
                .flat_map(|s| &s.files)
                .any(|(p, _)| p.ends_with("c.bin"))
        );
        let _ = std::fs::remove_dir_all(&d);
    }
}
