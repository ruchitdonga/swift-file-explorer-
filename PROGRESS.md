# Swift: progress

**Status:** M8 done (Google Drive). Starting M9 (measure, tune, README).

## Done
- [x] M1 Skeleton, worker listing, virtualized Details view, navigation, sidebar + capacity bars (92c04fa)
- [x] M2 Sorting, multi-select, keyboard shortcuts, opening files, status bar (c49c313)
- [x] M3 Streaming filename search (debounce, fuzzy, globs, filters, scope, cap, Esc) (6903260)
- [x] M4 File operations: system clipboard (Ctrl+C/X/V, Explorer-compatible cut), copy/move with progress (bytes, speed, ETA, pause, cancel), conflict dialog (Replace sends the old file to the Recycle Bin / Skip / Keep both / apply to all, folder merge), new folder/file into inline rename, F2 rename, batch rename (`Photo_{n}`, `{n:3}`, `{name}`, `{ext}`), Del to Recycle Bin, Shift+Del only after a confirm dialog, undo/redo journal (50), context menu, internal drag and drop, files dropped from other apps (863ca44)
- [x] M5 Details/List/Grid switcher (toolbar + Ctrl+Shift+6/5/2), Grid thumbnails (128 px, 2 decode workers, newest-first bounded queue, 32 MB texture LRU, never for cloud files), preview pane (Alt+P: images, text, folder counts), Properties window (Alt+Enter: size computed on a worker, dates, attributes), zip compress / Extract all (progress, cancel, zip-slip refused, timestamps kept, undoable), dual pane button (a742183)
- [x] M6 Recycle Bin view (list with original location / date deleted, restore (undoable), delete and empty only after confirmation; works on Linux Trash too, verified). Windows: system file-type icons (one lookup per extension, own icons for exe/ico/lnk), "Show more options" + Shift+right-click / Shift+F10 open the native shell menu (with Send to / Open with submenus), native Properties and Previous Versions pages, .lnk to folders navigates, drag out to Explorer/other apps (OLE), `\\server` lists shares, Map / Disconnect network drive dialogs (right-click "This PC"), OneDrive/online-only cloud badges via file attributes (6688322, b6a9bd1). **The Windows parts compile and pass clippy for x86_64-pc-windows-msvc but are not run-tested (no Windows here).**
- [x] M7 Home page (Quick access tiles, recent folders/files), Gallery (Pictures as a month-grouped thumbnail grid), Settings window (theme, text size, default view, files options, default file manager), View menu (sort key/direction, group by, hidden items, extensions), metadata columns (Dimensions from image headers on all platforms; Length / Authors / Tags / Date taken from the Windows property system; one lazy worker, 2 MB LRU, never for cloud files), image Rotate right/left (JPEG lossless via EXIF orientation, PNG/BMP/TIFF re-encoded losslessly; undoable; thumbnails honour orientation), Set as desktop background, Mount ISO/IMG (Windows Virtual Disk API, VHD/VHDX too; Linux udisksctl), Windows Search index for content search when the folder is indexed (OLE DB, falls back to grep), **default file manager: opt-in toggle in Settings, off by default, registry written only on click, original values backed up and restored on disable** (2f040c2)
- [x] M8 Google Drive: detects Google Drive for desktop (uses its drive directly; online-only files get the cloud badge and are never read by search) and otherwise walks through rclone: checks for rclone + WinFsp (Windows) / FUSE (Linux) and shows the install commands (Copy, or on Windows "Run in a terminal", which opens a *visible* winget window; nothing is installed silently), "Connect Google account…" runs `rclone config create gdrive drive` so sign-in happens on Google's page and the token stays in rclone's config (its output is discarded, never logged), Mount/Unmount (`G:` on Windows, `~/GoogleDrive` on Linux, cache limit, mount at startup), the exact command shown, random per-mount remote-control login passed through environment variables (never on the command line), status dot in the sidebar and Settings (grey / amber / green / red), auto-reconnect with backoff (2, 5, 15, 30, 60 s) and toasts. Unit tests use a mock rclone; the UI flow was checked end to end against a fake `rclone` script, never a real account (3c6a76f)
- [ ] M9 Measure and tune

## Numbers (Linux container, Xvfb + Mesa llvmpipe software GL; preliminary)
| Metric | Goal | Latest |
|---|---|---|
| Cold start (process start → first frame) | < 150 ms | ~85 ms in-process, ~130 ms wall incl. exit |
| Idle RAM, core features | < 40 MB | 38 MB private (RssAnon); 117 MB RSS incl. 75 MB of shared Mesa/LLVM libraries |
| Release binary | < 15 MB | 13.95 MB (image codecs, zip, Windows features; trimming in M9) |
| 100k-file folder listing | < 300 ms | ~195 ms warm (100 list + 90 sort), 430 ms on a cold cache |
| First search result (300k-file tree) | < 200 ms | 1–2 ms for common names; full scan 80–170 ms |
| Content search (grep fallback) | — | 150k text files in 2.5 s |

## NEEDS YOU
0. **Please run the Windows build once** (`cargo build --release` on Windows 11) and tell me what breaks. M6 shell code (icons, native menu, drag-out, map drive, Previous Versions) compiles and passes clippy for the MSVC target, but I can't run Windows here.
1. **Where should I push?** This repo has no remote and the cloud container is temporary, so commits exist only here. Give me a GitHub repo (or add one to this session) and I'll push every milestone.
2. FYI: CJK / Arabic / Indic filenames use my own lazy font loader (reads an OS font file only when a listed name needs it) instead of eframe's `system_fonts` feature, which would add new crates. Say if you'd rather have the feature.
3. FYI: `egui` is listed directly in Cargo.toml only to turn on its bundled monochrome emoji fonts (same crate eframe already uses; no new crates).

4. FYI (M4): on Linux there is no standard "cut" marker arboard can write, so a cut is a move only when pasted in Swift (other file managers see a copy). On Windows, cut/copy set Explorer's "Preferred DropEffect", so cut in Swift moves in Explorer and the other way round. Clipboard paste interop is verified on Linux/X11; the Windows code compiles and passes clippy for x86_64-pc-windows-msvc but I can't run it here.

5. FYI (M7): "Set as desktop background" calls Windows' SystemParametersInfo, which itself stores the path in `HKCU\Control Panel\Desktop\Wallpaper`. That only happens when you click the menu item, and the README lists it with the other keys. Mounting a VHD/VHDX needs administrator rights (ISO does not).

6. FYI (M8): when you want Google Drive through rclone, you'll install rclone (and WinFsp on Windows) yourself from the commands shown in Settings, then click "Connect Google account…" and sign in on Google's page. I could only test this against a fake rclone here.

## Next
- M9: benchmarks (bench/README.md), binary size and RAM tuning, full README (build, features, shortcuts, Google Drive setup, registry keys, benchmark results), remove the crate-wide dead_code allowance.
