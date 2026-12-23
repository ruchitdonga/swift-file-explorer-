//! Duplicate finder for files of every type and for whole folders: same
//! size, then same first 64 KB, then same BLAKE3 of the whole file. Folders
//! match when their names and file contents match. Only real byte-for-byte
//! duplicates are reported; online-only cloud files are never read.

use crate::jobs::Cancel;
use std::collections::HashMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

#[derive(Clone, Debug)]
pub struct DupSet {
    /// Size of one copy (a folder's total size for folder sets).
    pub size: u64,
    /// (path, modified unix seconds), oldest first.
    pub files: Vec<(PathBuf, i64)>,
    /// Whole folders with the same contents (names and bytes).
    pub folders: bool,
}

#[derive(Default)]
pub struct DupStats {
    pub scanned: AtomicU64,
    pub hashed: AtomicU64,
}

enum Child {
    File(usize),
    Dir(PathBuf),
}

#[derive(Default)]
struct DirInfo {
    kids: Vec<(String, Child)>,
    mtime: i64,
    depth: usize,
    /// Holds a cloud-only or unreadable file: never called a duplicate.
    incomplete: bool,
}

struct Tree {
    /// (path, size, mtime)
    files: Vec<(PathBuf, u64, i64)>,
    dirs: HashMap<PathBuf, DirInfo>,
}

/// Every file of any type, and every folder, under `root`. Online-only
/// cloud files are skipped (never read, so never downloaded); links too.
fn walk(root: &Path, cancel: &Cancel, stats: &DupStats) -> Tree {
    let mut t = Tree {
        files: Vec::new(),
        dirs: HashMap::new(),
    };
    t.dirs.insert(root.to_path_buf(), DirInfo::default());
    let mut stack = vec![(root.to_path_buf(), 0usize)];
    while let Some((d, depth)) = stack.pop() {
        if cancel.is_cancelled() {
            break;
        }
        let Ok(rd) = std::fs::read_dir(crate::fs::paths::long_path(&d)) else {
            if let Some(i) = t.dirs.get_mut(&d) {
                i.incomplete = true;
            }
            continue;
        };
        let mut kids = Vec::new();
        let mut incomplete = false;
        for e in rd {
            let Ok(e) = e else {
                incomplete = true;
                continue;
            };
            let Ok(ft) = e.file_type() else {
                incomplete = true;
                continue;
            };
            let name = e.file_name().to_string_lossy().into_owned();
            let path = e.path();
            if ft.is_symlink() {
                // Not compared, so its folder can't be called identical.
                incomplete = true;
                continue;
            }
            let Ok(md) = e.metadata() else {
                incomplete = true;
                continue;
            };
            if ft.is_dir() {
                t.dirs.insert(
                    path.clone(),
                    DirInfo {
                        mtime: crate::fs::list::mtime_of(&md),
                        depth: depth + 1,
                        ..DirInfo::default()
                    },
                );
                stack.push((path.clone(), depth + 1));
                kids.push((name, Child::Dir(path)));
            } else if ft.is_file() {
                let f = crate::fs::list::flags_from_meta(&name, &md, false);
                if f & crate::model::flags::CLOUD != 0 {
                    incomplete = true;
                    continue;
                }
                stats.scanned.fetch_add(1, Ordering::Relaxed);
                t.files
                    .push((path, md.len(), crate::fs::list::mtime_of(&md)));
                kids.push((name, Child::File(t.files.len() - 1)));
            }
        }
        if let Some(i) = t.dirs.get_mut(&d) {
            i.kids = kids;
            i.incomplete |= incomplete;
        }
    }
    t
}

/// Oldest first; of equally old copies, the one highest up first.
fn oldest_first(a: &(PathBuf, i64), b: &(PathBuf, i64)) -> std::cmp::Ordering {
    let depth = |p: &PathBuf| p.components().count();
    (a.1, depth(&a.0), &a.0).cmp(&(b.1, depth(&b.0), &b.0))
}

/// "Select duplicates (keep oldest)": everything but the oldest copy of
/// each set. The sets overlap (a file can be in a duplicate folder and also
/// have a copy elsewhere), so what one set keeps must survive the others:
/// at least one copy of everything is always left.
pub fn keep_oldest(sets: &[DupSet]) -> std::collections::HashSet<PathBuf> {
    let mut order: Vec<&DupSet> = sets.iter().collect();
    // Folders first, outermost first; then files.
    order.sort_by_key(|s| {
        let depth = s.files.iter().map(|(p, _)| p.components().count()).min();
        (!s.folders, std::cmp::Reverse(s.size), depth)
    });
    let mut out: std::collections::HashSet<PathBuf> = std::collections::HashSet::new();
    let mut kept: Vec<&Path> = Vec::new();
    for s in order {
        // Copies not already going with a folder.
        let left: Vec<&Path> = s
            .files
            .iter()
            .map(|(p, _)| p.as_path())
            .filter(|p| !p.ancestors().any(|a| out.contains(a)))
            .collect();
        let holds_kept = |p: &Path| s.folders && kept.iter().any(|k| k.starts_with(p));
        let Some(keep) = left
            .iter()
            .copied()
            .find(|p| holds_kept(p))
            .or(left.first().copied())
        else {
            continue;
        };
        for p in &left {
            if *p != keep && !holds_kept(p) {
                out.insert(p.to_path_buf());
            }
        }
        kept.push(keep);
    }
    out
}

fn head_hash(p: &Path) -> Option<blake3::Hash> {
    let f = std::fs::File::open(crate::fs::paths::long_path(p)).ok()?;
    let mut buf = Vec::with_capacity(64 * 1024);
    f.take(64 * 1024).read_to_end(&mut buf).ok()?;
    Some(blake3::hash(&buf))
}

/// Content id of a file: BLAKE3 of all of it (cached).
fn content_id(
    p: &Path,
    size: u64,
    cache: &mut HashMap<PathBuf, blake3::Hash>,
    stats: &DupStats,
) -> Option<blake3::Hash> {
    if let Some(h) = cache.get(p) {
        return Some(*h);
    }
    let h = if size <= 64 * 1024 {
        head_hash(p)?
    } else {
        stats.hashed.fetch_add(1, Ordering::Relaxed);
        crate::fs::ops::hash_file(p).ok()?
    };
    cache.insert(p.to_path_buf(), h);
    Some(h)
}

/// Find duplicate files and folders under `root` (worker only). Largest
/// savings first. With `focus`, only sets that include a focused item (or
/// something inside a focused folder) are kept.
pub fn find(root: &Path, focus: &[PathBuf], cancel: &Cancel, stats: &Arc<DupStats>) -> Vec<DupSet> {
    let tree = walk(root, cancel, stats);
    if cancel.is_cancelled() {
        return Vec::new();
    }
    let mut cache: HashMap<PathBuf, blake3::Hash> = HashMap::new();

    // Files: same size, then same first 64 KB, then same whole content.
    let mut by_size: HashMap<u64, Vec<usize>> = HashMap::new();
    for (i, (_, s, _)) in tree.files.iter().enumerate() {
        if *s > 0 {
            by_size.entry(*s).or_default().push(i);
        }
    }
    let mut sets = Vec::new();
    for (size, group) in by_size.into_iter().filter(|(_, g)| g.len() > 1) {
        if cancel.is_cancelled() {
            return Vec::new();
        }
        let mut by_head: HashMap<blake3::Hash, Vec<usize>> = HashMap::new();
        for i in group {
            if let Some(h) = head_hash(&tree.files[i].0) {
                if size <= 64 * 1024 {
                    cache.insert(tree.files[i].0.clone(), h);
                }
                by_head.entry(h).or_default().push(i);
            }
        }
        for (_, g) in by_head.into_iter().filter(|(_, g)| g.len() > 1) {
            let mut full: HashMap<blake3::Hash, Vec<(PathBuf, i64)>> = HashMap::new();
            for i in g {
                if cancel.is_cancelled() {
                    return Vec::new();
                }
                let (p, s, t) = &tree.files[i];
                if let Some(h) = content_id(p, *s, &mut cache, stats) {
                    full.entry(h).or_default().push((p.clone(), *t));
                }
            }
            for (_, mut fs) in full.into_iter().filter(|(_, g)| g.len() > 1) {
                fs.sort_by(oldest_first);
                sets.push(DupSet {
                    size,
                    files: fs,
                    folders: false,
                });
            }
        }
    }

    // Folders: first the same shape (names and sizes), then the same bytes.
    let mut order: Vec<&PathBuf> = tree.dirs.keys().collect();
    order.sort_by_key(|p| std::cmp::Reverse(tree.dirs[*p].depth));
    // path -> (shape hash, total size, file count, incomplete)
    let mut shape: HashMap<&PathBuf, (blake3::Hash, u64, u64, bool)> = HashMap::new();
    for d in &order {
        let info = &tree.dirs[*d];
        let mut kids: Vec<(&str, blake3::Hash, u64, u64, bool)> = Vec::new();
        for (name, c) in &info.kids {
            match c {
                Child::File(i) => {
                    let s = tree.files[*i].1;
                    let h = blake3::hash(&s.to_le_bytes());
                    kids.push((name, h, s, 1, false));
                }
                Child::Dir(p) => {
                    if let Some((h, s, n, inc)) = shape.get(p) {
                        kids.push((name, *h, *s, *n, *inc));
                    }
                }
            }
        }
        kids.sort_by(|a, b| a.0.cmp(b.0));
        let mut h = blake3::Hasher::new();
        let (mut total, mut count, mut inc) = (0u64, 0u64, info.incomplete);
        for (name, kh, s, n, i) in &kids {
            h.update(name.as_bytes());
            h.update(&[0]);
            h.update(kh.as_bytes());
            total += s;
            count += n;
            inc |= i;
        }
        shape.insert(*d, (h.finalize(), total, count, inc));
    }
    let mut by_shape: HashMap<blake3::Hash, Vec<&PathBuf>> = HashMap::new();
    for (p, (h, total, count, inc)) in &shape {
        if *p != root && !inc && *total > 0 && *count > 0 {
            by_shape.entry(*h).or_default().push(*p);
        }
    }
    let mut folder_sets: Vec<DupSet> = Vec::new();
    for (_, group) in by_shape.into_iter().filter(|(_, g)| g.len() > 1) {
        let mut by_content: HashMap<blake3::Hash, Vec<(PathBuf, i64)>> = HashMap::new();
        for d in group {
            if cancel.is_cancelled() {
                return Vec::new();
            }
            if let Some(h) = folder_content(d, &tree, &mut cache, stats) {
                by_content
                    .entry(h)
                    .or_default()
                    .push((d.clone(), tree.dirs[d].mtime));
            }
        }
        for (_, mut ds) in by_content.into_iter().filter(|(_, g)| g.len() > 1) {
            ds.sort_by(oldest_first);
            let size = shape.get(&ds[0].0).map_or(0, |s| s.1);
            folder_sets.push(DupSet {
                size,
                files: ds,
                folders: true,
            });
        }
    }
    // Only the outermost duplicate folders: drop a set when every member's
    // parent is itself in a duplicate folder set.
    let dup_dirs: std::collections::HashSet<PathBuf> = folder_sets
        .iter()
        .flat_map(|s| s.files.iter().map(|(p, _)| p.clone()))
        .collect();
    folder_sets.retain(|s| {
        !s.files
            .iter()
            .all(|(p, _)| p.parent().is_some_and(|q| dup_dirs.contains(q)))
    });
    let top: Vec<PathBuf> = folder_sets
        .iter()
        .flat_map(|s| s.files.iter().map(|(p, _)| p.clone()))
        .collect();
    // Files already covered by a duplicate folder aren't listed again.
    sets.retain(|s| {
        !s.files
            .iter()
            .all(|(p, _)| top.iter().any(|d| p.starts_with(d)))
    });
    sets.extend(folder_sets);
    if !focus.is_empty() {
        sets.retain(|s| {
            s.files.iter().any(|(p, _)| {
                focus
                    .iter()
                    .any(|f| crate::fs::paths::same_path(p, f) || p.starts_with(f))
            })
        });
    }
    sets.sort_by_key(|s| std::cmp::Reverse(s.size * (s.files.len() as u64 - 1)));
    sets
}

/// Hash of a folder's names and file contents, recursively.
fn folder_content(
    d: &Path,
    tree: &Tree,
    cache: &mut HashMap<PathBuf, blake3::Hash>,
    stats: &DupStats,
) -> Option<blake3::Hash> {
    let info = tree.dirs.get(d)?;
    let mut kids: Vec<(&str, blake3::Hash)> = Vec::new();
    for (name, c) in &info.kids {
        let h = match c {
            Child::File(i) => {
                let (p, s, _) = &tree.files[*i];
                content_id(p, *s, cache, stats)?
            }
            Child::Dir(p) => folder_content(p, tree, cache, stats)?,
        };
        kids.push((name, h));
    }
    kids.sort_by(|a, b| a.0.cmp(b.0));
    let mut h = blake3::Hasher::new();
    for (name, kh) in kids {
        h.update(name.as_bytes());
        h.update(&[0]);
        h.update(kh.as_bytes());
    }
    Some(h.finalize())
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
        let sets = find(&d, &[], &Cancel::new(), &Arc::new(DupStats::default()));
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

    #[test]
    fn finds_duplicate_folders_and_focus() {
        let d = crate::fs::paths::test_dir("dupes-dirs");
        for top in ["A", "B", "C"] {
            std::fs::create_dir_all(d.join(top).join("inner")).unwrap();
            std::fs::write(d.join(top).join("one.pdf"), b"pdf bytes").unwrap();
            std::fs::write(d.join(top).join("inner/two.mp3"), b"mp3 bytes").unwrap();
        }
        // C has the same names and sizes but different bytes.
        std::fs::write(d.join("C/inner/two.mp3"), b"mp3 BYTES").unwrap();
        std::fs::write(d.join("x.docx"), b"doc").unwrap();
        std::fs::write(d.join("y.docx"), b"doc").unwrap();
        let st = Arc::new(DupStats::default());
        let sets = find(&d, &[], &Cancel::new(), &st);
        let folders: Vec<_> = sets.iter().filter(|s| s.folders).collect();
        assert_eq!(folders.len(), 1, "{sets:?}");
        let names: Vec<_> = folders[0].files.iter().map(|(p, _)| p.clone()).collect();
        assert!(names.contains(&d.join("A")) && names.contains(&d.join("B")));
        // A/inner vs B/inner is covered by A vs B; C/one.pdf still matches.
        assert!(
            !sets
                .iter()
                .any(|s| s.folders && s.files.iter().any(|(p, _)| p.ends_with("inner")))
        );
        assert!(
            sets.iter()
                .any(|s| !s.folders && s.files.iter().any(|(p, _)| p.ends_with("x.docx")))
        );
        // Focus on one file: only its set.
        let only = find(&d, &[d.join("x.docx")], &Cancel::new(), &st);
        assert_eq!(only.len(), 1, "{only:?}");
        assert_eq!(only[0].files.len(), 2);
        let _ = std::fs::remove_dir_all(&d);
    }

    /// Folder B goes as a copy of A, while the file set's oldest copy is
    /// the one inside B: some copy must stay all the same.
    #[test]
    fn keep_oldest_always_leaves_a_copy() {
        let set = |folders, size, files: &[&str]| DupSet {
            size,
            folders,
            files: files.iter().map(|p| (PathBuf::from(p), 0)).collect(),
        };
        let sets = [
            set(false, 5, &["/r/B/x", "/r/A/x", "/r/C/x"]),
            set(true, 9, &["/r/A", "/r/B"]),
        ];
        let out = keep_oldest(&sets);
        assert!(out.contains(Path::new("/r/B")) && !out.contains(Path::new("/r/A")));
        let left = ["/r/A/x", "/r/B/x", "/r/C/x"]
            .iter()
            .filter(|p| !Path::new(p).ancestors().any(|a| out.contains(a)))
            .count();
        assert_eq!(left, 1);
        // Plain sets: all but the first.
        assert_eq!(keep_oldest(&[set(false, 1, &["/a", "/b", "/c"])]).len(), 2);
    }
}
