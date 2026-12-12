//! Compare the two folders of a dual pane: each entry is marked as only on
//! this side (green), newer here (orange) or older here (blue). Identical
//! entries stay unmarked. "Copy differences" copies the only-here and
//! newer files to the other side.

use super::pane::Pane;
use super::{App, ToastKind};
use eframe::egui::Color32;
use std::collections::HashMap;
use std::path::PathBuf;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Diff {
    OnlyHere,
    Newer,
    Older,
}

pub struct Compare {
    left: u64,
    right: u64,
    stamp: (usize, usize, bool, bool),
    marks: HashMap<(u64, Box<str>), Diff>,
}

pub fn diff_color(d: Diff) -> Color32 {
    match d {
        Diff::OnlyHere => Color32::from_rgb(0x4C, 0xC3, 0x8A),
        Diff::Newer => Color32::from_rgb(0xF5, 0xA5, 0x24),
        Diff::Older => Color32::from_rgb(0x4C, 0x9A, 0xFF),
    }
}

/// Marks for both sides from two listings: name -> (size, mtime, is_dir).
pub fn diff_sides(
    a: &[(Box<str>, u64, i64, bool)],
    b: &[(Box<str>, u64, i64, bool)],
) -> (Vec<(Box<str>, Diff)>, Vec<(Box<str>, Diff)>) {
    let key = |n: &str| n.to_lowercase();
    let mb: HashMap<String, &(Box<str>, u64, i64, bool)> =
        b.iter().map(|e| (key(&e.0), e)).collect();
    let ma: HashMap<String, &(Box<str>, u64, i64, bool)> =
        a.iter().map(|e| (key(&e.0), e)).collect();
    let side = |x: &[(Box<str>, u64, i64, bool)],
                other: &HashMap<String, &(Box<str>, u64, i64, bool)>| {
        x.iter()
            .filter_map(|e| match other.get(&key(&e.0)) {
                None => Some((e.0.clone(), Diff::OnlyHere)),
                Some(o) if e.3 || o.3 => None, // folders: presence only
                // Two seconds of slack for FAT / zip timestamps.
                Some(o) if e.2 > o.2 + 2 => Some((e.0.clone(), Diff::Newer)),
                Some(o) if e.2 + 2 < o.2 => Some((e.0.clone(), Diff::Older)),
                Some(o) if e.1 != o.1 => Some((e.0.clone(), Diff::Newer)),
                _ => None,
            })
            .collect()
    };
    (side(a, &mb), side(b, &ma))
}

fn rows(p: &Pane) -> Vec<(Box<str>, u64, i64, bool)> {
    p.list
        .entries
        .iter()
        .map(|e| (e.name.clone(), e.size, e.mtime, e.is_dir()))
        .collect()
}

/// The mark for entry `i` of pane `p`, if compare mode is on.
pub fn compare_mark(c: &Option<Compare>, p: &Pane, i: u32) -> Option<Color32> {
    let c = c.as_ref()?;
    if p.id != c.left && p.id != c.right {
        return None;
    }
    let e = p.list.entries.get(i as usize)?;
    c.marks.get(&(p.id, e.name.clone())).map(|d| diff_color(*d))
}

impl App {
    pub(super) fn toggle_compare(&mut self) {
        if self.compare.is_some() {
            self.compare = None;
            return;
        }
        let t = self.tab();
        if t.panes.len() < 2 {
            self.toast(
                ToastKind::Info,
                "Open dual pane (F3) to compare two folders",
            );
            return;
        }
        self.compare = Some(Compare {
            left: t.panes[0].id,
            right: t.panes[1].id,
            stamp: (usize::MAX, 0, false, false),
            marks: HashMap::new(),
        });
    }

    /// Recompute marks when either listing changed. Call once per frame.
    pub(super) fn compare_tick(&mut self) {
        let Some(c) = &self.compare else { return };
        let t = &self.tabs[self.active];
        let (Some(l), Some(r)) = (
            t.panes.iter().find(|p| p.id == c.left),
            t.panes.iter().find(|p| p.id == c.right),
        ) else {
            self.compare = None;
            return;
        };
        let stamp = (l.list.len(), r.list.len(), l.loading, r.loading);
        if stamp == c.stamp {
            return;
        }
        let (a, b) = diff_sides(&rows(l), &rows(r));
        let mut marks = HashMap::new();
        for (n, d) in a {
            marks.insert((l.id, n), d);
        }
        for (n, d) in b {
            marks.insert((r.id, n), d);
        }
        let (lid, rid) = (l.id, r.id);
        if let Some(c) = &mut self.compare {
            c.marks = marks;
            c.stamp = stamp;
            let _ = (lid, rid);
        }
    }

    /// Counts for the header: (only here, newer here) on the focused side.
    pub(super) fn compare_counts(&self) -> Option<(usize, usize)> {
        let c = self.compare.as_ref()?;
        let id = self.pane().id;
        let mut only = 0;
        let mut newer = 0;
        for ((pid, _), d) in &c.marks {
            if *pid == id {
                match d {
                    Diff::OnlyHere => only += 1,
                    Diff::Newer => newer += 1,
                    Diff::Older => {}
                }
            }
        }
        Some((only, newer))
    }

    /// Copy what's only here or newer here to the other pane's folder.
    pub(super) fn copy_differences(&mut self) {
        let Some(c) = &self.compare else { return };
        let t = self.tab();
        let me = t.pane();
        let Some(other) = t.panes.iter().find(|p| p.id != me.id) else {
            return;
        };
        let (Some(src), Some(dest)) = (me.path(), other.path().map(PathBuf::from)) else {
            return;
        };
        let paths: Vec<PathBuf> = c
            .marks
            .iter()
            .filter(|((pid, _), d)| *pid == me.id && matches!(d, Diff::OnlyHere | Diff::Newer))
            .map(|((_, n), _)| src.join(&**n))
            .collect();
        if paths.is_empty() {
            self.toast(
                ToastKind::Info,
                "Nothing to copy: the other side has everything",
            );
            return;
        }
        self.transfer(paths, dest, super::ops_ui::DropMode::Copy);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn diffs() {
        let a: Vec<(Box<str>, u64, i64, bool)> = vec![
            ("same.txt".into(), 5, 100, false),
            ("new.txt".into(), 5, 900, false),
            ("only-a.txt".into(), 1, 1, false),
            ("Dir".into(), 0, 5, true),
        ];
        let b: Vec<(Box<str>, u64, i64, bool)> = vec![
            ("same.txt".into(), 5, 101, false),
            ("NEW.txt".into(), 5, 100, false),
            ("dir".into(), 0, 999, true),
        ];
        let (da, db) = diff_sides(&a, &b);
        assert!(da.contains(&("new.txt".into(), Diff::Newer)));
        assert!(da.contains(&("only-a.txt".into(), Diff::OnlyHere)));
        assert!(!da.iter().any(|(n, _)| &**n == "same.txt" || &**n == "Dir"));
        assert_eq!(db, vec![("NEW.txt".into(), Diff::Older)]);
    }
}
