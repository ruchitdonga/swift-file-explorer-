# Swift: progress

**Status:** M1–M9 done, plus a UI redesign (Workbench, rounded, animated) and 17 extra features (batches A–E). The Windows build has been run by you (it starts; icons and the right-click menu work).

## Done
- [x] M1 Skeleton, worker listing, virtualized Details view, navigation, sidebar + capacity bars (92c04fa)
- [x] M2 Sorting, multi-select, keyboard shortcuts, opening files, status bar (c49c313)
- [x] M3 Streaming filename search (debounce, fuzzy, globs, filters, scope, cap, Esc) (6903260)
- [x] M4 File operations: system clipboard (Ctrl+C/X/V, Explorer-compatible cut), copy/move with progress (bytes, speed, ETA, pause, cancel), conflict dialog (Replace sends the old file to the Recycle Bin / Skip / Keep both / apply to all, folder merge), new folder/file into inline rename, F2 rename, batch rename (`Photo_{n}`, `{n:3}`, `{name}`, `{ext}`), Del to Recycle Bin, Shift+Del only after a confirm dialog, undo/redo journal (50), context menu, internal drag and drop, files dropped from other apps (863ca44)
- [x] M5 Details/List/Grid switcher (toolbar + Ctrl+Shift+6/5/2), Grid thumbnails (128 px, 2 decode workers, newest-first bounded queue, 32 MB texture LRU, never for cloud files), preview pane (Alt+P: images, text, folder counts), Properties window (Alt+Enter: size computed on a worker, dates, attributes), zip compress / Extract all (progress, cancel, zip-slip refused, timestamps kept, undoable), dual pane button (a742183)
- [x] M6 Recycle Bin view (list with original location / date deleted, restore (undoable), delete and empty only after confirmation; works on Linux Trash too, verified). Windows: system file-type icons (one lookup per extension, own icons for exe/ico/lnk), "Show more options" + Shift+right-click / Shift+F10 open the native shell menu (with Send to / Open with submenus), native Properties and Previous Versions pages, .lnk to folders navigates, drag out to Explorer/other apps (OLE), `\\server` lists shares, Map / Disconnect network drive dialogs (right-click "This PC"), OneDrive/online-only cloud badges via file attributes (6688322, b6a9bd1). **The Windows parts compile and pass clippy for x86_64-pc-windows-msvc but are not run-tested (no Windows here).**
- [x] M7 Home page (Quick access tiles, recent folders/files), Gallery (Pictures as a month-grouped thumbnail grid), Settings window (theme, text size, default view, files options, default file manager), View menu (sort key/direction, group by, hidden items, extensions), metadata columns (Dimensions from image headers on all platforms; Length / Authors / Tags / Date taken from the Windows property system; one lazy worker, 2 MB LRU, never for cloud files), image Rotate right/left (JPEG lossless via EXIF orientation, PNG/BMP/TIFF re-encoded losslessly; undoable; thumbnails honour orientation), Set as desktop background, Mount ISO/IMG (Windows Virtual Disk API, VHD/VHDX too; Linux udisksctl), Windows Search index for content search when the folder is indexed (OLE DB, falls back to grep), **default file manager: opt-in toggle in Settings, off by default, registry written only on click, original values backed up and restored on disable** (2f040c2)
- [x] M8 Google Drive: detects Google Drive for desktop (uses its drive directly; online-only files get the cloud badge and are never read by search) and otherwise walks through rclone: checks for rclone + WinFsp (Windows) / FUSE (Linux) and shows the install commands (Copy, or on Windows "Run in a terminal", which opens a *visible* winget window; nothing is installed silently), "Connect Google account…" runs `rclone config create gdrive drive` so sign-in happens on Google's page and the token stays in rclone's config (its output is discarded, never logged), Mount/Unmount (`G:` on Windows, `~/GoogleDrive` on Linux, cache limit, mount at startup), the exact command shown, random per-mount remote-control login passed through environment variables (never on the command line), status dot in the sidebar and Settings (grey / amber / green / red), auto-reconnect with backoff (2, 5, 15, 30, 60 s) and toasts. Unit tests use a mock rclone; the UI flow was checked end to end against a fake `rclone` script, never a real account (3c6a76f)
- [x] M9 Measure and tune: parallel natural sort without allocations (100k sort 95 → 45 ms), 2048 px font atlas instead of a 16384 px strip, fixed glibc mmap threshold (all features 62 → 40 MB), TIFF dropped (−0.4 MB), dead code removed, README + bench/README.md with results (c14ce0b, b89202e)

- [x] UI redesign: Workbench theme (design option F), icons, rounded panels, animations (524965e, 2a75092, b0cc1cd)
- [x] Batch A: live folder updates (notify), shell thumbnails from other apps, "More from apps" menu, command palette (1b14241)
- [x] Batch B: browse zip/7z/rar as folders, Quick Look with audio (rodio), instant whole-drive search via the NTFS index (fdc4cc5)
- [x] Batch C: batch rename with live preview, folder sizes, folder compare (4d14381); disk usage treemap (e6c4efa)
- [x] Batch D: transfer queue, BLAKE3-verified copies, colour tags, duplicate finder (cd9cd15)
- [x] Batch E: accent colours, row density, custom shortcuts, pinned and draggable tabs, drop to pin (01831a9)

- [x] Batch F: what's using this file, checksums, portable mode, taskbar progress (dac3603)
- [x] Google Drive: own client ID when rclone's shared one is rate-limited (919f35e)
- [x] Batch G: Ctrl+1–9, workspaces, Open in Swift / Win+E (opt-in), Office previews in Quick Look
- [x] Batch H: search filter words + saved searches, shelf, image viewer, 7z creation, other rclone remotes
- [x] 0.4.1: Win+E for Windows 11 start pages, app icon, per-user install/uninstall
- [x] 0.5.0: path bar fits long paths; address bar runs commands (cmd, powershell…), web addresses, relative paths; commander tools (F-key bar, F5/F6 to other pane, commander keys, Tab); two-way folder sync; compare file contents (Myers diff); bug fixes (search leaking into the next place, views leaking between places, tab overflow)
- [x] 0.5.1–0.5.2: Explorer parity (… menu, universal view, icon sizes, check boxes, Tiles/Content, Share, protected OS files), drag from anywhere with a preview, dual pane options, About card
- [x] 0.5.3: Win+E through a small sign-in helper (RegisterHotKey plus Explorer's DisabledHotkeys) for Windows 11 builds that ignore the opennewwindow keys; Ctrl+G in Open/Save dialogs jumps to Swift's folder (no hooks); fixes: Linux links keep their extension ("a (link).txt"), the View menu closes after picking a layout. **Windows parts compile and pass clippy but are not run-tested.**
- [x] 0.6.0: browser uploads through Swift: "Swift file picker" extension (Chrome, Edge, Firefox) + Swift as its native-messaging host in a pick-mode window; set up from Settings. Tested end to end in Chromium on Linux (multi-file, 1.5 MB file in chunks with matching hashes, script-opened detached input, accept hint, Cancel, Shift+click and not-set-up fallbacks, picker quits with the browser). **Not run on Windows or in Firefox yet.**
- [x] 0.6.0 also: faster upload decoding in the extension (built-in base64 decoder, ~5x less work in the page); drag out of Swift on Windows now checks the real cursor position and mouse button (egui keeps the last position inside the window, which could stop the hand-off to Windows), works for search results from several folders, and shows an error instead of doing nothing. **Drag-out fix not run on Windows yet.**
- [x] 0.6.1: copying text works again everywhere (Ctrl+C in the address bar and other text boxes, Settings and other Copy buttons: eframe is built without its clipboard feature, so egui's copies now go through Swift's own clipboard); address bar right-click menu (Copy address, Edit address); dual pane: a left click anywhere in a pane focuses it (it only worked with right-click), so the sidebar, address bar and keys act on the pane you clicked; "Open in other pane" / "Open in dual pane" on sidebar folders and on folders in the list; the second pane reopens where it was last time
- [x] 0.6.2: Settings redesigned (pages on the left: General, Appearance, Files & folders, Dual pane, Keyboard, Integration, Browser uploads, Cloud drives; cards with switches and segmented buttons; fits small windows). Fixes: drag preview on Windows (the "pointer left the window" check now asks which process owns the window under the pointer, so a wrong window handle can't hand every drag to Windows at once; drag data for one folder built as before 0.6.0; test added); the name box of a new folder closed by itself when the folder list refreshed (and F2 could too); recording a shortcut could leave the keyboard dead after closing Settings; the Settings button fell off the toolbar in narrow windows. Release binary 15.02 MB on Linux (17 KB over the goal, accepted). **Windows drag fix not run on Windows.**
- [x] 0.7.0: Shiftdial merged in, phase 1 (no new dependencies): `src/convert/` (format/tool registry, safe output naming, job queue with progress and cancel), engines for images (image crate), video/audio/subtitles (ffmpeg as an external program) and file tools; the dial inside Swift (Shift / Ctrl+Shift / F8 / F9 while dragging), progress gauge and cards, tool settings windows, Convert to / Tools in the right-click menu. Release binary 15.40 MB on Linux (the image encoders the dial uses; the 15 MB goal needs a decision for the combined app). Tested in the app on Linux (WEBP from the menu, MP3 from the dial, Trim 5–35 s from the tools dial: exactly 30 s) and by 18 new tests (one runs real ffmpeg). **Next phases need dependency approval** (PDF, HEIC/AVIF, Office, e-books, data formats, fonts, 3D, DXF, RAW, SVG tracing, OCR, background removal) plus the global dial for Explorer drags and the combined Store package.
- [x] 0.7.0, phase 2 (libraries approved: data files and Office first): data engine (serde_json, serde_yaml_ng, quick-xml; CSV and a small XLSX writer of our own), Office engine (Shiftdial's PowerShell/COM script for Microsoft Office, LibreOffice otherwise). Tested: data round trips, XLSX read back by openpyxl, DOCX → PDF/TXT/ODT and XLSX → JSON through a real LibreOffice. **Microsoft Office path not run (Windows).**
- [x] Releases: GitHub Actions builds swift-windows-x86_64.exe on version tags; the Update button installs them

## Numbers (M9, Linux container, software GL; details in bench/README.md)
| Metric | Goal | Result |
|---|---|---|
| Cold start (`main()` to first frame with the folder listed) | < 150 ms | 89–111 ms (median 99 ms); 142–173 ms wall clock including process start and exit |
| Idle RAM, core features (private) | < 40 MB | **37.6 MB** |
| Idle RAM, everything on (thumbnails, preview, dual pane, 2 tabs, search) | < 60 MB | **43.6 MB** |
| RAM with the 100k-file folder open | — | 61 MB (includes ~16 MB for the CJK font its names need) |
| Release binary (Linux x86-64) | < 15 MB | 14.9 MB on Linux, 12.4 MB on Windows (with audio, 7z and RAR; cold-path libraries are size-optimised) |
| List + sort a 100,000-file folder, warm cache | < 300 ms | 187–213 ms (list ~150 ms, sort ~45 ms) |
| Same, cold cache | — | 626 ms; rows stream in while it reads, so the first screen shows much sooner |
| First filename search result, 300k-file tree | < 200 ms | 1–1.5 ms (full scan 95–150 ms) |
| Content search, 150k text files (built-in grep fallback) | — | 0.34–0.44 s warm, first match in 2 ms |

These are Linux numbers from a cloud container with software OpenGL. The
Windows build compiles and passes clippy, but has not been benchmarked yet.

## NEEDS YOU
0. **Please try the new Windows-only parts**: thumbnails from other apps, "More from apps", instant drive search (run as administrator), and RAR (needs the MSVC C++ build tools, which Rust on Windows already uses). They compile and pass clippy for the MSVC target, but I can't run Windows here.
1. **Where should I push?** This repo has no remote and the cloud container is temporary, so commits exist only here. Give me a GitHub repo (or add one to this session) and I'll push every milestone.
2. FYI: CJK / Arabic / Indic filenames use my own lazy font loader (reads an OS font file only when a listed name needs it) instead of eframe's `system_fonts` feature, which would add new crates. Say if you'd rather have the feature.
3. FYI: `egui` is listed directly in Cargo.toml only to turn on its bundled monochrome emoji fonts (same crate eframe already uses; no new crates).

4. FYI (M4): on Linux there is no standard "cut" marker arboard can write, so a cut is a move only when pasted in Swift (other file managers see a copy). On Windows, cut/copy set Explorer's "Preferred DropEffect", so cut in Swift moves in Explorer and the other way round. Clipboard paste interop is verified on Linux/X11; the Windows code compiles and passes clippy for x86_64-pc-windows-msvc but I can't run it here.

5. FYI (M7): "Set as desktop background" calls Windows' SystemParametersInfo, which itself stores the path in `HKCU\Control Panel\Desktop\Wallpaper`. That only happens when you click the menu item, and the README lists it with the other keys. Mounting a VHD/VHDX needs administrator rights (ISO does not).

6. FYI (M8): when you want Google Drive through rclone, you'll install rclone (and WinFsp on Windows) yourself from the commands shown in Settings, then click "Connect Google account…" and sign in on Google's page. I could only test this against a fake rclone here.

7. **ShiftDial**: tell me how ShiftDial gets its files (command line, drag and drop, clipboard, a shell menu entry?) and I'll make sure Swift hands them over the same way.

## Next
- Optional M10 ideas: a real Windows run and benchmarks once you've tried the build, a portable installer, and Windows Search index integration for filename search.
