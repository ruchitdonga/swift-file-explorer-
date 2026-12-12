# Swift: progress

**Status:** M1 done (skeleton, worker-thread listing, virtualized Details view, navigation, sidebar with capacity bars). Starting M2.

## Done
- [x] M1 Skeleton, worker listing, virtualized Details view, navigation, sidebar + capacity bars (commit: see `git log --grep M1`)
- [ ] M2 Sorting, multi-select, keyboard shortcuts, opening files, status bar
- [ ] M3 Streaming filename search
- [ ] M4 File operations
- [ ] M5 Tabs, dual pane, List/Grid, thumbnails, preview, properties, zip
- [ ] M6 Windows integration
- [ ] M7 Explorer extras
- [ ] M8 Google Drive
- [ ] M9 Measure and tune

## Numbers (Linux container, Xvfb + Mesa llvmpipe software GL; preliminary)
| Metric | Goal | Latest |
|---|---|---|
| Cold start (process start → first frame) | < 150 ms | ~85 ms in-process, ~130 ms wall incl. exit |
| Idle RAM, core features | < 40 MB | 38 MB private (RssAnon); 117 MB RSS incl. 75 MB of shared Mesa/LLVM libraries |
| Release binary | < 15 MB | 9.0 MB |
| 100k-file folder listing | < 300 ms | not measured yet (M9) |
| First search result | < 200 ms | n/a until M3 |

## NEEDS YOU
1. **Where should I push?** This repo has no remote and the cloud container is temporary, so commits exist only here. Give me a GitHub repo (or add one to this session) and I'll push every milestone.
2. *(Optional)* eframe's `system_fonts` feature loads OS fonts on demand for CJK, Arabic, Devanagari and similar filenames. It pulls in new transitive crates (fontique, skrifa, poll-promise), so I haven't enabled it. I'm writing a small lazy loader instead that reads an OS font file only when a listed name needs it. Say if you'd rather use eframe's feature.
3. FYI: `egui` is listed directly in Cargo.toml only to turn on its bundled monochrome emoji fonts (same crate eframe already uses; no new crates).

## Next
- M2: header sorting, Ctrl/Shift/rubber-band selection polish, full keyboard map, open files, status bar.
