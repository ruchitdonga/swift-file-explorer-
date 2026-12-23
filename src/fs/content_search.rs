//! Content search ("Search contents"). On Windows the Windows Search index
//! is asked first (see `platform::windows::search_index`); otherwise, or
//! for folders that are not indexed, a parallel grep runs over text files
//! under 10 MB. Cloud placeholders are never opened.

use crate::fs::search::{self, Hit, Query, SearchEvent, Stats};
use crate::jobs::Cancel;
use crate::model::{Kind, flags};
use grep_regex::RegexMatcherBuilder;
use grep_searcher::sinks::Bytes;
use grep_searcher::{BinaryDetection, Searcher, SearcherBuilder};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Instant;

pub const MAX_FILE: u64 = 10 * 1024 * 1024;

/// Worth grepping? Skips obvious binaries and large / cloud-only files.
pub fn should_grep(name: &str, size: u64, f: u8) -> bool {
    if f & (flags::DIR | flags::CLOUD | flags::ERR) != 0 || size == 0 || size > MAX_FILE {
        return false;
    }
    let ext = crate::model::ext_of(name).to_ascii_lowercase();
    match crate::model::kind_of_ext(&ext) {
        Kind::Image | Kind::Video | Kind::Audio | Kind::Archive | Kind::Executable => ext == "svg",
        Kind::Document => crate::model::is_text_ext(&ext),
        _ => !matches!(
            ext.as_str(),
            "pdb"
                | "obj"
                | "o"
                | "a"
                | "lib"
                | "so"
                | "class"
                | "pyc"
                | "bin"
                | "dat"
                | "db"
                | "sqlite"
        ),
    }
}

/// First matching line of `path` (trimmed, max 200 chars), if any.
pub fn first_match(
    searcher: &mut Searcher,
    matcher: &grep_regex::RegexMatcher,
    path: &Path,
) -> Option<(u64, Box<str>)> {
    let mut found = None;
    let _ = searcher.search_path(
        matcher,
        path,
        Bytes(|lnum, line| {
            let line = crate::util::decode_text(line).unwrap_or_default();
            let t: String = line.trim().chars().take(200).collect();
            found = Some((lnum, t.into_boxed_str()));
            Ok(false)
        }),
    );
    found
}

pub fn build_matcher(text: &str) -> Option<grep_regex::RegexMatcher> {
    RegexMatcherBuilder::new()
        .case_insensitive(true)
        .fixed_strings(true)
        .build(text.trim())
        .ok()
}

pub fn run<F>(root: &Path, q: &Query, cancel: &Cancel, stats: &Arc<Stats>, send: F)
where
    F: Fn(SearchEvent) -> bool + Send + Sync + 'static,
{
    let t0 = Instant::now();
    let Some(matcher) = build_matcher(&q.text) else {
        send(SearchEvent::Done {
            ms: 0,
            error: Some("Invalid search text".into()),
        });
        return;
    };
    let send = Arc::new(send);

    // Windows Search index first: instant results for indexed folders.
    #[cfg(windows)]
    if !q.cloud_volume
        && let Some(paths) = crate::platform::windows::search_index::query(root, &q.text, cancel)
    {
        let mut searcher = SearcherBuilder::new()
            .binary_detection(BinaryDetection::quit(0))
            .line_number(true)
            .build();
        let mut batch = Vec::new();
        for p in paths {
            if cancel.is_cancelled() {
                return;
            }
            stats.scanned.fetch_add(1, Ordering::Relaxed);
            let Ok(md) = std::fs::symlink_metadata(&p) else {
                continue;
            };
            let name = p
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            let f = crate::fs::list::flags_from_meta(&name, &md, false);
            let entry = crate::model::Entry {
                size: md.len(),
                mtime: crate::fs::list::mtime_of(&md),
                name: name.clone().into_boxed_str(),
                dir: 0,
                flags: f,
            };
            if !q.accepts(&entry, q.date.since(crate::util::now_secs())) {
                continue;
            }
            // Show the matching line when the file is local and small.
            let line = should_grep(&name, md.len(), f)
                .then(|| first_match(&mut searcher, &matcher, &p))
                .flatten()
                .map(|(n, l)| format!("{n}: {l}").into_boxed_str());
            stats.matches.fetch_add(1, Ordering::Relaxed);
            batch.push(Hit {
                parent: p
                    .parent()
                    .map(|x| x.to_string_lossy().into_owned())
                    .unwrap_or_default()
                    .into_boxed_str(),
                entry,
                score: 100,
                line,
            });
            if batch.len() >= 64 {
                send(SearchEvent::Batch(std::mem::take(&mut batch)));
            }
        }
        if !batch.is_empty() {
            send(SearchEvent::Batch(batch));
        }
        send(SearchEvent::Done {
            ms: t0.elapsed().as_millis() as u64,
            error: None,
        });
        return;
    }

    let since = q.date.since(crate::util::now_secs());
    let q = Arc::new(q.clone());
    let matcher = Arc::new(matcher);
    search::walker(root, q.include_hidden).run(|| {
        let mut searcher = SearcherBuilder::new()
            .binary_detection(BinaryDetection::quit(0))
            .line_number(true)
            .build();
        let mut buf = search::Buf::new(Arc::clone(&send));
        let matcher = Arc::clone(&matcher);
        let stats = Arc::clone(stats);
        let cancel = cancel.clone();
        let q = Arc::clone(&q);
        Box::new(move |res| {
            if cancel.is_cancelled() {
                return ignore::WalkState::Quit;
            }
            let Ok(de) = res else {
                return ignore::WalkState::Continue;
            };
            if de.file_type().is_some_and(|t| t.is_dir()) {
                return ignore::WalkState::Continue;
            }
            let Some(entry) = search::entry_from(&de, q.cloud_volume) else {
                return ignore::WalkState::Continue;
            };
            if !should_grep(&entry.name, entry.size, entry.flags) || !q.accepts(&entry, since) {
                return ignore::WalkState::Continue;
            }
            stats.scanned.fetch_add(1, Ordering::Relaxed);
            if let Some((lnum, line)) = first_match(&mut searcher, &matcher, de.path()) {
                let n = stats.matches.fetch_add(1, Ordering::Relaxed) + 1;
                if n > search::MAX_RESULTS {
                    stats.truncated.store(true, Ordering::Relaxed);
                    stats.matches.store(search::MAX_RESULTS, Ordering::Relaxed);
                    return ignore::WalkState::Quit;
                }
                buf.push(Hit {
                    parent: de
                        .path()
                        .parent()
                        .map(|p| p.to_string_lossy().into_owned())
                        .unwrap_or_default()
                        .into_boxed_str(),
                    entry,
                    score: 100,
                    line: Some(format!("{lnum}: {line}").into_boxed_str()),
                });
            }
            ignore::WalkState::Continue
        })
    });
    if !cancel.is_cancelled() {
        send(SearchEvent::Done {
            ms: t0.elapsed().as_millis() as u64,
            error: None,
        });
    }
}

pub fn spawn<F>(root: PathBuf, q: Query, cancel: Cancel, stats: Arc<Stats>, send: F)
where
    F: Fn(SearchEvent) -> bool + Send + Sync + 'static,
{
    let _ = std::thread::Builder::new()
        .name("content-search".into())
        .spawn(move || run(&root, &q, &cancel, &stats, send));
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    #[test]
    fn greps_text_files_only() {
        let d = crate::fs::paths::test_dir("grep");
        std::fs::write(d.join("a.txt"), "hello\nthe Needle is here\n").unwrap();
        std::fs::write(d.join("b.rs"), "fn main() { /* needle */ }").unwrap();
        std::fs::write(d.join("c.png"), "needle in an image?").unwrap();
        std::fs::write(d.join("d.bin"), b"needle\0\0binary").unwrap();
        std::fs::write(d.join("e.txt"), "nothing").unwrap();
        let got = Arc::new(Mutex::new(Vec::new()));
        let g = got.clone();
        run(
            &d,
            &Query::new("needle"),
            &Cancel::new(),
            &Arc::new(Stats::default()),
            move |ev| {
                if let SearchEvent::Batch(b) = ev {
                    g.lock().unwrap().extend(b.into_iter().map(|h| {
                        (
                            h.entry.name.to_string(),
                            h.line.unwrap_or_default().to_string(),
                        )
                    }));
                }
                true
            },
        );
        let mut v = got.lock().unwrap().clone();
        v.sort();
        assert_eq!(v.len(), 2, "{v:?}");
        assert_eq!(v[0].0, "a.txt");
        assert_eq!(v[0].1, "2: the Needle is here");
        assert_eq!(v[1].0, "b.rs");
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn cloud_files_are_never_grepped() {
        assert!(!should_grep("notes.txt", 10, flags::CLOUD));
        assert!(!should_grep("big.log", MAX_FILE + 1, 0));
        assert!(should_grep("notes.txt", 10, 0));
        assert!(!should_grep("x.jpg", 10, 0));
    }
}
