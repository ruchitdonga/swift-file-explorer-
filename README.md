# Swift

A fast, low-RAM desktop file explorer written in Rust. It is built to replace
Windows Explorer on Windows 11 and also builds and runs on Linux.

- Starts in under 150 ms and idles in tens of megabytes.
- The UI thread never touches the disk. Listing, sorting, searching, copying,
  thumbnails and metadata all run on worker threads, so the window never
  freezes, even on a dead network drive.
- Del always goes to the Recycle Bin. Deleting permanently needs a
  confirmation dialog, every time.
- Search never downloads OneDrive or Google Drive online-only files.

## Download

**Windows:** get `Swift-Setup-<version>.exe` from the
[latest release](https://github.com/ruchitdonga/swift-file-explorer-/releases/latest)
and run it. Swift Setup installs Swift for your user (no admin needed) in
`%LOCALAPPDATA%\Programs\Swift`, adds it to the Start menu (and the desktop
if you tick it) and to Settings › Apps for uninstalling. There is only ever
one installed Swift: running a newer Setup closes Swift if it's open (it
waits if files are being copied or converted) and replaces it, and your
settings and tabs stay. If an automatic update ever fails, Settings ›
Updates offers **Download Setup**; run it and you're up to date.

Setup is Swift itself: the same program shows the installer when its file
name contains "setup" (or with `--setup`). `swift-windows-x86_64.exe` in the
release is the bare program the built-in updater downloads. It still runs on
its own, and Settings › Install Swift does the same as Setup.

**Linux:** get `swift-linux-x86_64` and run it, or run it with `--setup` to
install it to `~/.local/bin/swift` with an app menu entry and icon
(`swift --uninstall` removes them).

Windows SmartScreen may warn the first time because the file isn't
code-signed: click **More info › Run anyway**.

**Updates:** when a new release is out, an orange **Update** button appears
at the right of the tab bar (Swift asks GitHub at startup; turn that off in
Settings › Updates). Click it to download the new version (with `curl`,
built into Windows 10 and 11), then click **Restart to update**. Your tabs
come back. Nothing is downloaded until you click Update.

Releases are built by GitHub Actions (`.github/workflows/release.yml`)
whenever a version tag such as `v0.2.0` is pushed.

## Build

You need Rust 1.85 or newer (edition 2024): <https://rustup.rs>.

```sh
cargo build --release
# Windows: target\release\swift.exe
# Linux:   target/release/swift
```

On Linux you also need the usual X11/Wayland development packages, for
example on Ubuntu:

```sh
sudo apt install libx11-dev libxkbcommon-dev libwayland-dev libgl1-mesa-dev libasound2-dev
```

`libasound2-dev` is for audio playback in Quick Look. RAR support needs a
C++ compiler (MSVC on Windows, g++ on Linux). To build without RAR, use
`cargo build --release --no-default-features`.

Run it with an optional start folder: `swift [FOLDER]`.

### Updating a build from source

If you run Swift from the git clone you built it in, the Update button
updates the clone instead of downloading a release:

```sh
git clone https://github.com/ruchitdonga/swift-file-explorer-.git swift
cd swift
cargo build --release
```

When a new version is on GitHub, an **Update** button appears at the right
of the tab bar (Swift runs `git fetch` at startup; turn that off in
Settings › Updates). Clicking it runs `git pull --ff-only` and
`cargo build --release` in the background, then the button turns into
**Restart to update**. Your tabs come back after the restart. It needs Git
and Rust on the PATH, and it refuses to pull if you have changed files in
the clone. Nothing is downloaded or built until you click Update.

Settings are stored in `%APPDATA%\Swift\config\settings.toml` on Windows and
`~/.config/swift/settings.toml` on Linux. Set `SWIFT_CONFIG_DIR` to use another
folder.

Checks run at every commit:

```sh
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo clippy --all-targets --target x86_64-pc-windows-msvc --no-default-features -- -D warnings
cargo test
```

## Features

**Browsing**
- Tabs (Ctrl+T, Ctrl+W, Ctrl+Tab), dual pane (F3), back, forward, up and
  refresh (F5) buttons,
  clickable breadcrumbs, and a path bar (Ctrl+L) with autocomplete. It also
  takes `\\server` and `\\server\share`.
- Details, List and Grid views. Columns can be resized and chosen: Name, Date
  modified, Type, Size, Date created, Dimensions, Length, Authors, Tags, Date
  taken. Sort by any column with a natural order (file2 before file10),
  folders first. Group by type, date or size. Folders share one
  view or each remember their own.
- Virtualized lists: a 100,000-file folder scrolls as smoothly as a small one.
- Sidebar with Home, Gallery, Quick access (pin any folder), user folders,
  drives with capacity bars, network and cloud drives, and the Recycle Bin.
- **Home** shows Quick access tiles, recent folders and recent files.
  **Gallery** shows your Pictures as a thumbnail grid grouped by month.
- Preview pane (Alt+P) for images, text and folders. The Properties window
  (Alt+Enter) works out folder sizes on a worker thread.
- Type-ahead selection, rubber-band selection, Ctrl/Shift click, and
  Ctrl+Space.
- Online-only cloud files (OneDrive, Google Drive, rclone) get a cloud badge.
  Swift never reads them: no thumbnails, no metadata and no content search.
- Hidden files, file name extensions, theme (System, Light, Dark) and text
  size are all in Settings.

**Search**
- Filename search streams results as it scans: the first result usually
  appears in a few milliseconds. It supports substring, fuzzy and glob
  (`*.pdf`) matching, filters for kind, date and size, a "this folder only"
  scope, and Esc to stop.
- Content search uses the Windows Search index when the folder is indexed
  and otherwise falls back to a fast built-in grep. Matching lines appear
  under each result.

**File operations**
- Cut, Copy and Paste through the system clipboard, compatible with Explorer
  and other apps both ways. Copy and move run with a progress bar showing
  bytes, speed and ETA, and you can pause or cancel. Long paths and emoji
  names work.
- When a file already exists you choose Replace, Skip or Keep both, and can
  apply that to all. Replace sends the old file to the Recycle Bin. Folders
  merge.
- New folder and new text file open straight into inline rename. F2 renames
  in place. Batch rename (F2 with several selected) shows a live preview
  before anything changes. It takes patterns like `Photo_{n}`, `{n:3}`,
  `{name}` and `{ext}`, find and replace, and upper/lower/title case.
- Copies and moves queue up and run one at a time (Settings, on by
  default). Optional: verify copies by comparing BLAKE3 checksums.
- Undo and redo (Ctrl+Z, Ctrl+Y) for rename, move, copy, new, delete,
  restore and rotate, up to 50 steps.
- Drag and drop inside Swift and from other apps. On Windows you can also
  drag out to Explorer and other apps (Windows: drag files or folders past
  the edge of Swift's window; on Linux, dragging out of Swift isn't
  supported yet).
- Zip: Compress to ZIP and Extract all, with progress. Zip-slip archives are
  refused and timestamps are kept.
- Images: Rotate right and Rotate left. JPEG rotation is lossless (it changes
  the EXIF orientation); PNG and BMP are re-encoded losslessly. You can also
  set an image as the desktop background.
- Mount ISO and IMG files (VHD and VHDX on Windows).
- Recycle Bin view: restore (undoable), delete permanently or empty, always
  after a confirmation.

**Windows integration**
- System file icons, the native context menu ("Show more options",
  Shift+right-click or Shift+F10, including Send to and Open with), native
  Properties and Previous Versions pages, and `.lnk` shortcuts to folders.
  The native menu follows Swift's theme (dark menus in dark mode, through
  the same uxtheme setting File Explorer uses).
- Map and disconnect network drives (right-click "This PC").
- Optional: make Swift the default for opening folders (see
  [Registry keys](#registry-keys)).

**Power tools**
- **Command palette** (Ctrl+K or Ctrl+Shift+P): fuzzy search over every
  command, view, setting, tab and pinned folder.
- **Quick Look** (Space): a large preview of images, PDFs and other
  shell-previewable files, text and folders. Arrow keys move to the next
  file, Enter opens it, P plays or pauses audio (mp3, wav, flac, ogg).
- **Videos in Quick Look**: Space plays a video right there, with a seek
  bar, time, volume, mute, speed (0.5× to 2×), repeat and full screen. **P**
  or **K** plays and pauses, **Shift+←/→** jumps 5 seconds, **J**/**L** 10,
  **M** mutes, **F** is full screen; ←/→ still go to the next file. Windows'
  own player does the work (on the graphics card); for formats it doesn't
  know, and on Linux, Swift uses ffmpeg if it is there.
- **Live updates**: the folder refreshes by itself when files change
  outside Swift.
- **Quick search anywhere** (Settings › Integration, off by default): press
  Alt+Space in any program and type to find apps, files, folders and Windows
  settings. Enter opens, Ctrl+Enter shows the file in Swift. It looks at file
  names in your own folders and on your other local drives (up to 400,000,
  nearest folders first; hidden items, `Windows` and `Program Files` are left
  out) and never opens a file, so cloud files stay online. The window is a
  program of its own that ends when it closes; only a small helper that waits
  for the hotkey stays. Another program may already use Alt+Space (PowerToys
  Run does): pick Ctrl+Alt+Space or Ctrl+Shift+Space instead. On Linux, add a
  keyboard shortcut in your desktop's settings that runs `swift --quick-search`.
  The last 30 things you opened are kept in `quick-recent.txt` in Swift's
  settings folder, to show them first.
- **Folder rules** (right-click an empty spot › Folder rules…, or Settings ›
  Files & folders): "PDFs in Downloads go to Documents". Choose files by type,
  ending, words in the name, size or age, and move them (also into folders
  named after `{year}`, `{month}`, `{type}` or `{ext}`), rename them
  (`{date} {name}`, `{n:3}`) or send them to the Recycle Bin. "See what they
  would do" lists every file first. Nothing is ever replaced (a taken name gets
  a number) or deleted for good, and Ctrl+Z undoes it (Recycle Bin and moves are two steps). Unfinished downloads, hidden
  files, links and online-only files are left alone. Rules can run by
  themselves while Swift is open; that is off until you switch it on per rule,
  and a file must be unchanged for 5 seconds first.
- **Photos view** (View › Photos, Ctrl+Shift+9): pictures keep their own shape
  and fill the width. **Columns view** (View › Columns, Ctrl+Shift+0): folders
  side by side like Finder; Left and Right move between them.
- **Git status** in code folders: changed, new and ignored files are marked and
  the branch is in the status bar. Swift reads the repository itself and never
  runs Git. Changes that are already staged count as unchanged.
- **Paste as a file**: Ctrl+V with a picture or text on the clipboard makes a
  file of it in the open folder.
- **Saved thumbnails**: kept in Swift's cache folder (200 MB at most, the
  oldest go first), so a folder of pictures shows at once the next time. Turn
  it off or clear them in Settings.
- **Archives as folders**: open .zip, .7z, .rar, .tar, .tar.gz and .tgz like
  folders, preview files inside them, and extract the selection. Opening a file
  inside an archive extracts just that file to a temp folder. **Inside a ZIP**
  you can also add, rename and delete files and make folders. After a delete
  the ZIP as it was before is in the Recycle Bin, and Ctrl+Z works. Not for
  ZIPs with a password. A .tar.gz can't be larger than 4 GB, and links inside a
  TAR are skipped (Swift says so).
- **Folder sizes** in the Size column, worked out in the background, with
  a bar showing each item's share.
- **Disk usage map**: a treemap of what fills a folder. Click a block to go
  into it.
- **Compare folders**: in dual pane, Compare marks files that exist only on
  one side (green), are newer (blue) or are older (orange). "Copy N →"
  copies the differences across.
- **Duplicate finder**: groups identical files of every type (size, then
  hash) and identical folders (same names and same bytes inside), and can
  tick every copy except the oldest. Right-click empty space › *Find
  duplicates here* for the whole folder, a folder › *Find duplicates* for
  that folder, or any files and folders › *Find duplicates* to look for
  copies of just those under the current folder. Online-only cloud files
  are skipped, never downloaded. Deleting sends them to the Recycle Bin.
- **Phones over Wi-Fi, OneDrive and Linux**: phones connected wirelessly
  through Windows 11's "Mobile devices" / Phone Link (shown in Explorer as
  "Connected › Ruchit's S24 Ultra"), OneDrive and other cloud folders that
  sync through Windows' cloud files API, and WSL Linux distributions show
  up in the sidebar and This PC, and open right in Swift. Online-only files
  keep the cloud badge and are never downloaded by search.
- **Fast uploads to cloud drives**: copying or moving files onto one of
  Swift's rclone drives (Google Drive, OneDrive, Dropbox…) uploads them
  straight to the account with rclone (`copyto`/`moveto`), at your full
  upload speed, instead of writing through the mounted drive, which can
  crawl at a few KB/s on Windows. The file appears on the drive within
  about 15 seconds. A name that already exists there goes through the
  normal copy, which asks before replacing anything.
- **Honest time left**: the transfer speed is measured over the last few
  seconds of real copying (not counting files, waiting in the queue or
  pauses), and the time left reads "3 h 20 min" or "2 days 4 h".
- **Open folders from other apps in Swift** (opt-in, Settings ›
  Integration): many apps skip Windows' default-folder setting ("Show in
  folder" in browsers, "Reveal in File Explorer" in editors, Discord…)
  and start File Explorer directly. With this on, a small sign-in helper
  watches Explorer's list of windows; when a new one opens on a folder, it
  closes it and opens that folder in Swift with the same file selected.
  Nothing is injected into Explorer. Explorer windows that were already
  open, and Home, This PC, phones and Control Panel, stay in Explorer.
- **"Open file location" selects the file**: with Swift as the default file
  manager, Windows' search, browsers and other apps open the folder in Swift
  with their file (or files) selected.
- **This PC and Network**, like File Explorer: *This PC* (sidebar) shows
  your folders, every drive and device with how full it is, and network
  locations. *Network* lists network drives and the computers and devices
  Windows finds on your network (network discovery must be on); a computer
  opens as its list of shares (`\\NAME`), other devices open in File
  Explorer. Type `\\server` or `\\server\share` at the top to go there,
  or map a network drive. On Linux it lists the shares your desktop
  mounted (smb, sftp, WebDAV via gvfs).
- **Memory cleaner** (This PC › Memory, the … menu, or "Clean memory now" in
  the command palette): shows how full the RAM is and which apps use the most.
  *Clean now* (Windows) asks Windows to take back memory that isn't being
  used: idle apps, the system file cache, waiting file changes, modified
  pages, cached files, duplicate memory and the registry cache. Nothing is
  closed. System areas need an administrator, so Windows asks each time;
  cleaning only apps doesn't. Automatic cleaning (off by default; when free
  memory is low, or on a timer) runs while Swift is open, cleans only apps
  and skips the one in front. Apps can be switched off so they are never
  touched. No registry keys are changed. On Linux the page only shows usage.
- **Phones, USB drives and SSDs in the sidebar**: every drive letter
  (internal disks, USB sticks, SD cards, external SSDs and hard disks) shows
  its free space; drives on USB get the USB icon and Eject. Phones, tablets
  and cameras connected over USB or Wi-Fi (MTP) show each storage
  ("Internal shared storage", "SD card") with its free space too. On
  Windows the phone shows its own picture (often with its wallpaper), the
  same one File Explorer shows in "This PC", when the phone provides one. On
  Windows they are read through the Shell like Explorer's "This PC" and
  open in File Explorer when clicked (Swift can't list their files yet); on
  Linux, phones the desktop mounted (gvfs) open right in Swift.
- **Sidebar drives expand like File Explorer**: the arrow next to a drive
  shows its folders (folders only), nested as deep as you like; they are
  read on a worker so a slow drive never freezes the window. Drag files
  onto any sidebar folder or drive (or a folder in the tree) to move them
  there (Ctrl copies); holding over a closed folder opens it. While
  dragging, *Drop here to pin* and *Drop to put on shelf* float at the
  bottom of the sidebar, so the rows don't jump.
- **Colour tags**: tag files and folders with one of 7 colours (right-click
  › Tag). Each tag gets a sidebar entry listing everything tagged with it.
  Tags are stored in `tags.toml` next to `settings.toml`; files themselves
  are not changed.
- **Instant whole-drive search** (Windows, optional): reads the NTFS file
  index, like the Everything app. It needs Swift to run as administrator;
  otherwise Swift scans folders as usual.
- **More from apps** (Windows): commands that other apps add to Explorer's
  menu (7-Zip, WinRAR, Git, your own tools) are listed in Swift's own
  right-click menu. The thumbnails other apps register are shown too.
- **Tabs**: right-click a tab to pin it (pinned tabs stay first, stay narrow,
  ignore Ctrl+W and come back on restart), duplicate it or close the
  others. Drag tabs to reorder them. Drag a folder onto Quick access to pin
  it.

**For other apps** (launchers, ShiftDial, scripts)
- Swift answers on a local channel: the named pipe `\\.\pipe\swift-explorer`
  on Windows, the Unix socket `$XDG_RUNTIME_DIR/swift-explorer.sock` on
  Linux (owner-only). Write one line, read one line of JSON:
  `ping`, `state` (current folder, focused item, selected paths, window
  handle), `open <absolute path>` and `newtab <absolute path>` (a file is
  shown selected in its folder), and `quit` (Swift Setup uses it; refused
  with `busy` while files are being copied, moved or converted). Nothing on
  this channel changes files.
  See [docs/shiftdial-prompt.md](docs/shiftdial-prompt.md) for the details
  and a PowerShell test.

**Handy tools**
- **What's using this?** (right-click): lists the programs that have a
  file, or anything in a folder, open, and can ask them to close (they get
  the normal "please close" request, so unsaved work prompts you). When a
  copy, move or delete fails because a file is in use, the error points
  here. Windows uses the Restart Manager API; Linux reads `/proc`.
- **Checksums** (right-click a file): SHA-256, MD5 and BLAKE3 in one pass,
  with a box to paste the checksum from a download page and check it.
- **Portable mode**: put an empty `portable.txt` next to `swift.exe` (or
  click Settings › Portable mode) and settings, tags, workspaces,
  downloads and pinned folders live in a `SwiftData` folder beside it.
- **Taskbar progress** (Windows): the taskbar button fills up during copies
  and moves.
- **Office previews** (Windows): Quick Look (Space) shows Word, Excel,
  PowerPoint, Outlook, Visio and OpenDocument files with the same preview
  handlers Explorer's preview pane uses (installed by Office and other apps).
- **Ctrl+1 … Ctrl+9** jump to the first nine Quick access folders.
- **Workspaces**: sets of tabs, for example "Work" and "Photos". The grid
  button next to + in the tab bar makes one (empty, or with a copy of the
  tabs you have open), switches, renames and deletes. The open one's name is
  on the button, and it follows what you do: switch away and back, or
  restart Swift, and its tabs are as you left them, split tabs and places
  like This PC included. "Default" is always there, and pinned tabs show in
  every workspace. Also in the command palette. Kept in `workspaces.toml`
  beside the settings.
- **Search filters**: type `ext:pdf,docx`, `type:image` (folder, file,
  image, video, audio, doc, code, archive), `size:>100MB` or
  `size:10MB..1GB`, `modified:today` / `week` / `month` / `year` or
  `modified:>2024-01-01` alongside the name. Save a search (filter menu ›
  Save search) to keep it in the sidebar.
- **Shelf**: right-click › Add to shelf, or drag items onto the sidebar,
  from as many folders as you like; then Copy or Move them all into the
  current folder.
- **Image viewer** in Quick Look: mouse wheel zooms, drag pans,
  double-click toggles fit / 100 %, F full screen, R rotate, Del sends to
  the Recycle Bin and shows the next picture.
- **Compress to 7z** next to Compress to ZIP (7-Zip, WinRAR and Windows 11
  open it).
- **More cloud accounts**: Settings › Cloud drives › Other cloud drives
  mounts any rclone remote (OneDrive, Dropbox, Box, SFTP, S3…) and has
  one-click Connect for more Google Drive accounts, OneDrive, Dropbox, Box
  and pCloud. Connect as many accounts as you like, even several of the
  same kind: type a name (for example `work`) or Swift picks a free one
  (`gdrive2`, `onedrive2`…). Each account has its own Mount, an
  *At startup* checkbox and Sign out…. Google often limits rclone's shared sign-in
  for a second account ("Error 403: rate_limit_exceeded"), so *Google
  Drive…* first offers to use your own free client ID (steps shown).
  OneDrive's follow-up questions (which drive) are answered for you, and
  each new account is checked before it is listed. Like Google Drive, search never downloads
  their files.
- **Address bar commands**: like Explorer, type `cmd`, `powershell`, `wt`,
  `code .` or any program in the address bar to run it in the current
  folder. Web addresses open in your browser; folder names relative to the
  current folder work too.
- **Commander tools** (Double Commander / Total Commander style): in dual
  pane, a bar under the panes has F3 View, F4 Edit, F5 Copy and F6 Move to
  the other pane, F7 New folder, F8 Delete. (That button bar can be
  switched off in Settings.) Settings › Commander keys makes
  those keys (and Tab to switch panes) work from the keyboard; refresh moves
  to Ctrl+R and dual pane to Ctrl+F3.
- **Explorer-style menus**: View has Extra large / Large / Medium / Small
  icons, List, Details, Compact view, and Show › Navigation pane, Details
  pane, Item check boxes, File name extensions, Hidden items. The "…" menu
  has Undo, Redo, Pin to Quick access, Open in new window (Ctrl+N), Select
  all, Select none, Invert selection, Properties and Options. Right-click ›
  Create shortcut and (Windows) Share, which opens the Windows share panel.
  Settings: single-click to open.
- **Tiles and Content layouts** (View menu), like Explorer's.
- **Protected operating system files** (View › Show, Windows): files marked
  hidden and system (desktop.ini, pagefile.sys…) stay hidden unless you
  turn this on, even when Hidden items is on.
- **One view everywhere**: changing the layout, sort or grouping applies
  to every folder (turn on View › Remember view per folder for Explorer's
  per-folder behaviour). Only the Downloads folder always keeps its own view,
  and starts with the newest files first, grouped by date.
- **Drag and drop, like File Explorer**: the icon or name drags a file, a
  selected item drags from anywhere, and blank space (also on a row, next
  to the name or in the other columns) draws a selection box. Ctrl flips
  the items the box touches, Shift adds them. Settings › Files & folders
  can make the whole row drag instead. While dragging, a preview shows the item's icon or thumbnail, a
  stack with a count badge for several items, and what the drop will do.
- **Two folders side by side**: click a pane to make it the active one (the
  sidebar, address bar and keys act on it). Right-click a folder in the
  sidebar or the file list › Open in other pane (or Open in dual pane) to show
  it on the other side. The second pane reopens where it was last time.
- **Dual pane options** (right-click the divider, Settings › Dual pane, or
  the command palette): side by side or one above the other, drag the
  divider to resize (double-click: equal sizes), swap panes (Ctrl+U), same
  folder in the other pane, synchronous browsing (open or leave a folder
  in one pane and the other follows when it has a folder of that name),
  show or hide the function-key bar, start in dual pane.
- **Check for updates** at the top of Settings, next to the version.
- **Sync folders**: after Compare, Sync copies what's only on one side, or
  newer on one side, to the other (both ways).
- **Compare contents**: select two text files (or one in each pane) ›
  right-click › Compare contents for a side-by-side diff with line numbers
  and "Next change".
- **Convert dial** (from Shiftdial): while dragging files in Swift, press
  **Shift** (or F8) and a dial of formats opens under the cursor; **Ctrl+Shift**
  (or F9) opens tools. Drop on a wedge and the dial shows the progress; the
  result lands next to the original (never overwriting: `photo (1).png`).
  The same is in the right-click menu: **Convert to ›** and **Tools ›**.
  - Images: PNG, JPG, WEBP, GIF, BMP, ICO, PDF (all pictures in one file),
    plus AVIF and TIFF when ffmpeg is there; resize, compress, rotate, crop,
    grayscale, strip EXIF (JPEGs losslessly). HEIC, AVIF, TIFF, TGA, PSD,
    QOI, DDS and JPEG 2000 are read through ffmpeg (HEIC from iPhones needs
    ffmpeg 7.1 or newer); camera RAW files use the full-size JPEG preview
    the camera stores inside them.
  - Video and audio (needs ffmpeg next to swift.exe or on PATH): MP4, HEVC,
    AV1, WEBM, MKV, MOV, AVI, GIF, APNG, MP3, M4A, AAC, OPUS, OGG, FLAC, WAV,
    AIFF, ALAC, WMA; trim, speed, resize, mute, frame, crop, subtitles,
    compress (by quality or to a size); normalize, mono, stereo.
  - Subtitles: SRT, ASS, VTT. Any file: SHA-256 (copied too), Same?, In use
    by, Rename; ZIP / 7Z; extract archives.
  - Data: JSON, YAML, TOML, XML, JSON Lines into each other, and tables as
    CSV or XLSX (XML is read without expanding entities).
  - Word, Excel, PowerPoint and OpenDocument files: PDF and each other, CSV,
    TSV and JSON from sheets, one picture per slide. Uses the Microsoft
    Office you have (hidden, read-only) or LibreOffice; CSV/TSV to JSON,
    XLSX and TSV need neither.
  - PDF: pages to PNG, JPG or SVG, the text to TXT, a CBZ comic, or DOCX
    (through LibreOffice); merge, split, rotate, delete pages, compress
    (rewrites the file compactly; pictures are not downscaled), lock with a
    password (AES-256) and unlock. Rendering and editing are pure Rust
    (hayro and lopdf, MIT/Apache).
  - Formats that need libraries Swift doesn't include (e-books, fonts, 3D,
    CAD, OCR, background removal) don't appear on the dial.
  Each wedge names the format and what it's good for ("WEBP · small,
  web"), the hovered wedge pops out, the middle says what letting go will
  do ("Convert to JPG"), and a hint under the ring lists the keys. The
  format the files already have isn't offered.
- **Settings** (gear button): pages on the left (General, Appearance, Files &
  folders, Dual pane, Keyboard, Integration, Browser uploads, Downloads,
  Cloud drives),
  each setting on one row with a short explanation and a switch or choice.
- **Address bar**: click it to type a path, web address or command; right-click
  it for Copy address and Edit address (right-click one folder in the path to
  copy just that folder's path).
- **Win+E and "Open in Swift"** (Windows, Settings, both off by default):
  make Win+E open Swift, and/or add "Open in Swift" to Explorer's
  right-click menu. See [Registry keys](#registry-keys).
- **Browser uploads through Swift** (Chrome, Edge, Firefox; Settings ›
  Browser uploads, off until you set it up): upload buttons on web pages
  open Swift instead of the system file dialog. Pick files, click Upload,
  and the page gets them as if chosen in the dialog. Shift+click an upload
  button for the usual dialog. See [Browser uploads](#browser-uploads).
- **Download manager** (Settings › Downloads, off by default): paste links and
  Swift gets each file over several connections, with pause, resume (also
  after a restart) and a speed limit. It can take over big downloads from
  the browser, and get torrents. See [Download manager](#download-manager).
- **Swift for file dialogs in other apps** (Windows, Settings ›
  Integration, off by default): when any app shows Windows' Open, Save or
  Select Folder dialog (Claude, Chrome, WhatsApp, Discord, Office…),
  Swift's picker opens instead, in the same folder and with the same file
  types. Swift types your choice into the app's own dialog and presses its
  button, so the app gets it as usual. Before a file is replaced, Windows
  asks. Cancel cancels; "Windows' dialog", or holding **Shift** while the
  dialog opens, gets you the usual one. See
  [File dialogs in other apps](#file-dialogs-in-other-apps).
- **Send to another PC** over Wi-Fi or cable, like AirDrop (right-click ›
  "Send to another PC…", or Ctrl+K, "send"): PCs with Swift in your network
  are found by themselves, files go straight there, encrypted, without
  internet or account. Receiving is off by default (Settings › Send over
  Wi-Fi). See [Sending to other PCs](#sending-to-other-pcs).
- **Ctrl+G in file dialogs** (Windows, Settings, off by default): in a
  standard Open or Save dialog, such as a browser's upload picker, Ctrl+G
  goes to the folder open in Swift and types the names of the files
  selected there; you press Open. See [File dialogs](#file-dialogs).

**Look and feel**
- Look: "Graphite" in dark mode, the default (a crisp pro-tool style:
  rounded panels with an even 8 px gap on a darker background, the folder path as clickable pieces with the
  current folder as a pill, small uppercase labels, an orange bar on the
  selected row) and "Clean" in light mode (Windows 11 whites). Sidebar
  places sit on coloured icon tiles; Grid view items lift on hover, with an
  orange ring for the selection. Line icons
  throughout.
- **Selection bar**: select files and a floating bar slides up with Copy,
  Cut, Rename, Convert and Delete (to the Recycle Bin). Off in Settings ›
  Appearance.
- **Designs**: five layouts, with previews, in Settings › Appearance (or
  Ctrl+K, "design"). They change shapes, not only colours: *Swift* (floating
  rounded panels), *File Explorer* (edge to edge, tabs joined to the bar, like
  Windows 11), *Glass* (see-through panels, outline icons, the commands inside
  the file panel), *Bubble* (big round shapes, tile icons) and *Studio*
  (square, dense, striped rows). Every design works with every colour theme.
- **Icons**: Swift's own coloured icons for places, drives and file types,
  painted for your screen's exact size. On Windows files keep the system's
  icons unless you turn on "Swift's file icons" in Settings › Appearance.
- **Themes**: 16 colour themes to choose from, with previews, in Settings ›
  Appearance: Swift, OLED black, Ocean, Nord, Dracula, Catppuccin, Tokyo
  Night, Rosé Pine, Gruvbox, Everforest, Solarized, One, GitHub, Kanagawa,
  Monokai and High contrast. All but OLED black and Monokai have a dark and a
  light side. See [Your own themes](#your-own-themes).
- 8 accent colours and 3 row densities (Compact, Comfortable, Roomy).
- Motion: the active tab and the sidebar highlight slide, the Details /
  List / Grid switch slides, grid items lift on hover, selections fade in,
  panels slide open and closed. Turn it all off under Settings ›
  Animations.
- **Custom shortcuts**: Settings › Keyboard shortcuts lets you rebind 23
  actions or clear them. Conflicts are refused. Menus still show the
  default keys.

**Google Drive**: see [Google Drive setup](#google-drive-setup).

## Keyboard shortcuts

| Keys | Action |
|---|---|
| Enter | Open (folders navigate, files open in their app) |
| Backspace / Alt+Up | Up one folder |
| Alt+Left / Alt+Right | Back / Forward |
| Ctrl+L | Edit the path |
| Ctrl+F | Search |
| Esc | Stop search, close menu or dialog, clear selection |
| F5 | Refresh |
| Ctrl+T / Ctrl+W | New tab / Close tab |
| Ctrl+Shift+T | Open the last closed tab again |
| Ctrl+Tab / Ctrl+Shift+Tab | Next / previous tab |
| F3 | Dual pane on/off |
| Alt+P | Preview pane on/off |
| Alt+Enter | Properties |
| Ctrl+K / Ctrl+Shift+P | Command palette |
| Space | Quick Look (arrows browse, Enter opens, P plays audio, Esc closes) |
| Ctrl+Shift+6 / 5 / 2 | Details / List / Grid view |
| Ctrl+Shift+9 / 0 | Photos / Columns view |
| Ctrl+D | Duplicate the selection |
| Shift+click a column header | Sort by a second column |
| Alt+Space (any program; off by default) | Quick search |
| Arrows, PgUp, PgDn, Home, End | Move (Shift extends the selection) |
| Ctrl+A | Select all |
| Ctrl+Space | Toggle selection of the focused item |
| Letters | Jump to the first name starting with what you type |
| F2 | Rename (batch rename when several are selected) |
| Ctrl+C / Ctrl+X / Ctrl+V | Copy / Cut / Paste (also Ctrl+Insert, Shift+Insert) |
| Ctrl+Shift+C | Copy as path |
| Ctrl+Shift+N | New folder |
| Del | Delete to the Recycle Bin |
| Shift+Del | Delete permanently, only after a confirmation dialog |
| Ctrl+Z / Ctrl+Y (Ctrl+Shift+Z) | Undo / Redo |
| Shift+F10, Shift+right-click | Windows context menu (Windows) |

## Google Drive setup

Swift never sees or stores your Google password. No tokens go into Swift's
settings or logs, and Swift never downloads or installs anything by itself.

**If you use Google Drive for desktop**, there is nothing to set up. Swift
finds its drive (for example `G:`), shows it in the sidebar with a green
dot, and treats it as a cloud drive. Online-only files get the cloud badge,
and search never opens them.

**Otherwise Swift can mount Google Drive with [rclone](https://rclone.org).**
Open Settings (the gear button), then go to *Google Drive*:

1. **Install rclone**, and on Windows also **WinFsp** (rclone needs it to
   show a drive letter). On Linux, install FUSE instead. Settings shows the
   command for anything missing, with a *Copy* button. On Windows you can
   also click *Run in a terminal*, which opens a visible terminal running
   winget so you see every prompt:

   ```
   winget install --id Rclone.Rclone -e
   winget install --id WinFsp.WinFsp -e
   ```

   On Linux: `sudo apt install rclone fuse3`. Then press *Re-check*.
2. **Connect your Google account.** Click *Connect Google account…*. Swift
   runs `rclone config create gdrive drive scope=drive`. rclone opens
   Google's own sign-in page in your browser, and the token is stored in
   rclone's own config file. Swift discards that command's output.
   If Google says "limit reached" or "Access blocked", rclone's shared
   sign-in app has hit Google's cap: make your own free client ID (Swift
   shows the five steps and opens Google Cloud Console) and paste it in
   before clicking Connect.
   *Cancel* stops waiting for Google. If the sign-in fails or is cancelled,
   Swift removes the half-made remote (`rclone config delete gdrive`), so it
   never shows as connected. Swift also checks the sign-in with a read-only
   `rclone about gdrive:`: a remote whose sign-in Google refuses shows
   "Google sign-in didn't finish", with *Sign in again* and *Remove*.
   *Sign out…* (after you confirm) unmounts and runs
   `rclone config delete gdrive`, which removes rclone's saved sign-in on
   this PC. Your files stay in Google Drive.
3. **Mount.** Pick a drive letter (Windows, default `G:`) or a folder (Linux,
   default `~/GoogleDrive`), and a cache limit (default 2G). Then click
   *Mount*. Tick *Mount when Swift starts* if you like. *Command Swift runs*
   shows the exact command:

   ```
   rclone mount gdrive: G: --vfs-cache-mode full --vfs-cache-max-size 2G \
     --dir-cache-time 1000h --poll-interval 15s --rc --rc-addr 127.0.0.1:5572 \
     --volname \\rclone\GoogleDrive --network-mode
   ```

   The remote-control login is random for every mount, kept in memory only,
   and passed to rclone through environment variables, never on the command
   line.

The coloured dot in the sidebar and in Settings means:

- grey: not connected
- amber: connecting or reconnecting
- green: connected
- red: gave up

If the mount drops, Swift shows a toast and reconnects after 2, 5, 15, 30
and 60 seconds. It shows another toast when the drive is back.

Unmount stops rclone cleanly: it asks rclone to quit, and on Linux also runs
`fusermount -u`. Closing Swift also unmounts.

## Registry keys

Swift writes to the registry only when you click a button for it. Nothing
here happens at install, at startup, or during tests.

**"Make Swift the default"** (Settings, *Default file manager*: off by
default). These keys are written under `HKEY_CURRENT_USER` only, so no admin
rights are needed. *Use Explorer again* puts back the previous values from
the backup and removes Swift's keys.

| Key | What Swift does |
|---|---|
| `HKCU\Software\Classes\Directory\shell` | sets the default value to `SwiftOpen` |
| `HKCU\Software\Classes\Directory\shell\SwiftOpen` | creates it ("Open in Swift") |
| `HKCU\Software\Classes\Directory\shell\SwiftOpen\command` | `"…\swift.exe" "%1"` |
| `HKCU\Software\Classes\Drive\shell` | sets the default value to `SwiftOpen` |
| `HKCU\Software\Classes\Drive\shell\SwiftOpen` | creates it |
| `HKCU\Software\Classes\Drive\shell\SwiftOpen\command` | `"…\swift.exe" "%1"` |
| `HKCU\Software\Swift\Backup` | previous default values; removed when you switch back |

**"Add "Open in Swift" to Explorer's right-click menu"** (Settings, off by
default). Adds the entry to folders, drives and the empty space inside a
folder, without changing Explorer's default. Unticking removes it (the
folder and drive entries stay only while Swift is the default file manager).

| Key | What Swift does |
|---|---|
| `HKCU\Software\Classes\Directory\shell\SwiftOpen` (+ `\command`) | "Open in Swift" on folders, `"…\swift.exe" "%1"` |
| `HKCU\Software\Classes\Drive\shell\SwiftOpen` (+ `\command`) | same for drives |
| `HKCU\Software\Classes\Directory\Background\shell\SwiftOpen` (+ `\command`) | right-click inside a folder, `"…\swift.exe" "%V"` |
| `HKCU\Software\Swift` value `OpenInSwiftMenu` | remembers that you asked for the entry |

**"Win+E opens Swift"** (Settings, off by default). Unticking deletes the
keys and Win+E opens Explorer again. If another app already uses the
`opennewwindow` keys, Swift refuses rather than overwriting them.

Newer Windows 11 builds handle Win+E inside Explorer and ignore the
`opennewwindow` keys. So Swift also takes the hotkey itself. Ticking the
box starts a small windowless helper (`swift.exe --win-e-agent`, a few MB
of RAM; it wakes every 5 seconds to check that the setting is still on).
It runs at sign-in and registers
Win+E with `RegisterHotKey`, without hooks. On Win+E it opens a Home tab
in the running Swift, or starts Swift. Explorer gives up Win+E only after
it restarts: sign out and back in once, or click **Restart Explorer** in
Settings (this closes open Explorer windows). Settings shows "Active" once
the helper holds Win+E.

| Key | What Swift does |
|---|---|
| `HKCU\Software\Classes\CLSID\{52205fd8-5dfb-447d-801a-d0b52f2e83e1}\shell\opennewwindow\command` | Quick access (Windows 10): default value `"…\swift.exe"`, `DelegateExecute` = empty |
| `HKCU\Software\Classes\CLSID\{f874310e-b6b7-47dc-bc84-b9e6b38f5903}\shell\opennewwindow\command` | Home (Windows 11), same values |
| `HKCU\Software\Classes\CLSID\{20d04fe0-3aea-1069-a2d8-08002b30309d}\shell\opennewwindow\command` | This PC, same values |
| `HKCU\Software\Microsoft\Windows\CurrentVersion\Explorer\Advanced` value `DisabledHotkeys` | adds the letter `E`, so Explorer leaves Win+E to Swift (only if no `E` is there yet; an unreadable value is left alone) |
| `HKCU\Software\Swift` value `WinEHotkeyAdded` | remembers that Swift added that `E` |
| `HKCU\Software\Microsoft\Windows\CurrentVersion\Run` value `SwiftWinE` | `"…\swift.exe" --win-e-agent`: starts the helper at sign-in |

Turning it off deletes these `opennewwindow` keys and any parent key Swift
created that is left empty. It also deletes the `SwiftWinE` sign-in entry
(the helper quits within 5 seconds) and removes the `E` from
`DisabledHotkeys`, but only if Swift added it. Explorer takes Win+E back
at its next restart.

### File dialogs in other apps

**"Use Swift for file dialogs in other apps"** (Settings › Integration,
Windows, off by default). A small background helper (`swift.exe
--dialog-agent`, no window) is told by Windows when another window comes to
the front. When it's a standard Windows Open, Save or Select Folder dialog
(recognised by its name box, whatever its button says), the helper hides it
and opens Swift's picker in the folder the dialog shows.

- **Open**: only files of the types the dialog asks for are listed; the box
  at the bottom has the dialog's other types, and "Every file". Several
  files have to be in one folder.
- **Save**: the name the app suggests is ready to be typed over, and the
  dialog's file types are there. A new type changes the name's ending. A
  typed folder name goes there. If the file exists the button says
  "Replace…", and Windows' own question comes before anything is replaced;
  "No" brings you back to Swift.
- **Select Folder**: takes the selected folder, or the one that is open.

Swift types the answer into the dialog's name box and presses its button.
Cancel presses the dialog's Cancel. If the dialog refuses the answer (an app
that takes one file, say), or Swift can't open, the Windows dialog comes
back. "Windows' dialog" in the picker does that too, and holding Shift while
the dialog opens keeps it from the start. Dialogs of programs that run as
administrator are left alone, and so is the old tree-style folder dialog.

Nothing is injected into other programs and the system dialog isn't
replaced: the app still gets its answer from its own dialog, through
standard window messages. Apps that draw their own picker instead of
Windows' aren't covered.

| Key | What Swift does |
|---|---|
| `HKCU\Software\Microsoft\Windows\CurrentVersion\Run` value `SwiftOpenDialogs` | `"…\swift.exe" --dialog-agent`: starts the helper at sign-in |

Turning it off deletes that value; the helper notices within 3 seconds and
quits. Uninstalling Swift removes it too.

Swift keeps its helpers (this one, Win+E and "Open folders from other apps
in Swift") current: after an update they restart on the new version, and
starting Swift starts any that are switched on but not running. Settings ›
Integration shows "Running" next to the switch, or a Start button.

This covers upload buttons in browsers too, since they show the same
Windows dialog. The browser extension below is only needed on Linux, or if
you want uploads without the Windows dialog in between.

### Sending to other PCs

Both PCs need Swift and the same network. On the receiving one, switch on
**Receive files** (Settings › Send over Wi-Fi, off by default); it works while
Swift is open. On the other, select files or folders, right-click, "Send to
another PC…" and click the PC. If it isn't found (some guest networks keep
devices apart), type its address (like `192.168.1.20`).

- Both screens show a **six-digit code**. If it is the same, nobody is in
  between. The names of your files are sent only after you say so, and the
  files only after "Accept" on the other PC.
- **Remember this PC**, ticked on both sides, skips the code next time; the
  PCs then prove to each other who they are. "Accept from remembered devices
  without asking" is a switch of its own, off by default. *Forget* removes one.
- Files arrive in **Downloads**, and only when all of them have come. Nothing
  that exists is replaced: a second `a.txt` gets another name. On Windows they
  are marked as coming from another computer, as a browser does.
- Links are not followed, and files that can't be read are left out and
  counted. Up to 100,000 files at once.

How it is protected: a fresh key for each connection (ECDH, P-256), AES-256-GCM
for everything after it, and the code is fixed before either side can see the
other's key, so a PC in between has one guess in a million. Windows' own
encryption is used there, `ring` on Linux. Only addresses of local networks
are answered. A PC you decline can't ask again for a while. This is Swift's own
protocol; no one outside has examined it.

It uses UDP and TCP port 47821, only while receiving is on (sending opens no
port for others). Windows' firewall may ask once: allow *private networks*. No
registry key is touched. The remembered PCs are in `nearby.json` next to the
settings, encrypted for your Windows account (on Linux readable by you only).

#### From an Android phone

`Swift-Phone.apk` on the [releases page](https://github.com/ruchitdonga/swift-file-explorer-/releases/latest)
is a small app (Android 8 or newer) that sends to Swift in the same way. Open
that page on the phone, download the app and open it; Android asks once whether
your browser may install apps. Then share photos, videos, files or links to
**Send to PC** from any app, or open Swift and choose them there. It goes on
with the screen off.

- It only sends. It can read nothing but the files you share or choose, has no
  ads, tracking or account, and talks only to addresses in your own network.
- Receiving on the PC must be on, and both must be in the same Wi-Fi (or the PC
  in the phone's hotspot). Settings › Send over Wi-Fi shows the PC's address in
  case it isn't found.
- The remembered PCs' secrets stay in the app's private storage and are left
  out of backups.

The source is in `android/`: plain Java without libraries, built by
`android/build.sh` with Android's own tools. Android's own encryption is used.

### Browser uploads

The "Swift file picker" extension (folder [`extension/`](extension)) makes
upload buttons open Swift. It uses the browser's own native-messaging API,
so no hooks and nothing is injected into the browser.

- **Set up:** Settings › Browser uploads › "Set up browser uploads". Swift
  writes the extension folder and a small host file into its settings
  folder. Then load the extension once: in Chrome or Edge, open
  `chrome://extensions` (`edge://extensions`), turn on Developer mode,
  click Load unpacked and choose the folder Settings shows. In Firefox
  (128 or newer), open `about:debugging` › This Firefox › Load Temporary
  Add-on. Firefox keeps unsigned add-ons only until it restarts.
- **Use:** click any upload button. A Swift window opens ("Upload to
  example.com") at your last folder. Select files and click Upload, or
  double-click a file. Cancel leaves the page as it was.
- **What it does:**
  - Catches clicks on file inputs. It also catches pages that open the
    dialog from script (`input.click()` or `showPicker()`), even on an
    input that isn't in the page.
  - Hands the files to the input with the same `change` event the dialog
    would fire.
  - The browser starts `swift` for each pick, and Swift quits when you're
    done or the tab closes. Swift sends the files to the browser in pieces
    of 512 KB. They go only to that tab: the extension stores nothing and
    sends nothing to the internet.
- **Speed:** Swift itself encodes 100 MB in about 0.1 s. The handoff is
  limited by the browser's message channel: 100 MB took about 2 s in a
  test (a slow 4-core cloud machine; a desktop PC is likely faster). Photos
  and documents arrive in a blink. The upload to the website over your
  internet connection usually takes far longer than this handoff.
- **Limits:**
  - 1 GB per upload (larger uploads: Shift+click for the usual dialog).
  - Folder uploads (`webkitdirectory`) and the newer
    `showOpenFilePicker()` API keep the usual dialog.
  - A page that checks `event.isTrusted` on `change` could ignore the files.
- **If Swift isn't set up** or fails to start, the usual dialog opens.
- **Remove:** Settings › Remove (deletes the files and keys below), then
  remove the extension in the browser. Uninstalling Swift also removes
  them.

| Written on click | What it is |
|---|---|
| `<settings folder>/browser-extension/` | the extension to load (`manifest.json`, `background.js`, `content.js`, `page.js`) |
| `<settings folder>/native-host/com.swift.picker.json` (+ `.firefox.json`) | tells the browser where `swift` is and which extension may start it |
| Windows: `HKCU\Software\Google\Chrome\NativeMessagingHosts\com.swift.picker` | default value = path of that file |
| Windows: `HKCU\Software\Microsoft\Edge\NativeMessagingHosts\com.swift.picker` | same |
| Windows: `HKCU\Software\Mozilla\NativeMessagingHosts\com.swift.picker` | same, Firefox's file |
| Linux: `~/.config/<browser>/NativeMessagingHosts/com.swift.picker.json` | for each installed Chrome, Chromium, Edge, Brave, Vivaldi |
| Linux: `~/.mozilla/native-messaging-hosts/com.swift.picker.json` | Firefox |

### Download manager

Off until you switch it on (Settings › Downloads, or … › Download manager).
Then it's in the sidebar. Paste links into its box, or press Ctrl+V on the
page; several links at once work too.

- **Several connections:** 8 per file (1 to 16). When one part is done, its
  connection takes over half of the biggest part that's left. Sites that
  allow fewer connections get fewer.
- **Pause and resume** work when the site can send parts of a file (most
  can), also after closing Swift. If the file changed on the site meanwhile,
  Swift says so and starts over instead of mixing two versions.
- An unfinished file is called `name.swiftpart`. Removing an unfinished
  download deletes that file; finished files are never touched.
- On Windows a finished file is marked as coming from the internet, as
  browsers do, so Windows still warns about unknown programs.
- **From the browser:** switch on "Take over downloads from the browser" and
  load the extension from [Browser uploads](#browser-uploads) (if you had it
  before version 0.11: "Set up again", then its reload button). Swift takes
  files over 1 MB, but only if it can get the same file itself. Downloads
  that need you to be signed in, small files and private windows stay in the
  browser. The extension passes on the link and the size, never cookies. A
  link's right-click menu also gets "Download with Swift".
- **Not included:** saving videos from streaming sites.

**Torrents:** press "Torrent file…" and choose a `.torrent` file, drop one on
the page, or open one in Swift. Or paste a magnet link or a link to a
`.torrent` file, or right-click a magnet link in the browser and choose
"Download with Swift" (needs the extension).

- Before it starts, Swift shows what's in it: choose the files and the
  folder (can be switched off). "Files" changes the choice later.
- "More" has its details (people, sent, trackers…), "Copy magnet link",
  "Save .torrent file" and "Check files again", which gets missing or
  damaged parts again, also of a finished torrent. If you changed a finished
  file yourself, that puts the original back.
- While it downloads, a torrent also uploads parts to others, at most
  512 KB/s (Settings › Downloads). Uploading stops when the download is
  done, unless you switch on "Keep sharing when finished", if you like only
  until 1, 2 or 5 times its size was sent.
- Settings › Downloads also has a download limit for torrents, the number of
  connections, and extra trackers (never used for private torrents).
- Removing an unfinished torrent puts what's there in the Recycle Bin.
- Others in a torrent can see your internet address, as with every torrent
  program. Only download what you're allowed to.
- Torrents run in a second small Swift process, only while there is
  something to do. If it ever crashes, Swift stays open.
- Swift only makes outgoing connections, so Windows doesn't ask about the
  firewall. "Let others connect to you" (off) also accepts incoming ones,
  which can be faster when few people have a torrent: Windows then asks about
  the firewall, and Swift asks your router to open a port. Torrents need IPv6 switched on in the
  system (it is by default); your internet connection doesn't need it.
- Only version 1 torrents (nearly all of them, including hybrid ones).
- A torrent with file names Windows can't use is refused.

The transfers are done by `curl`, which comes with Windows 10 and 11, and
torrents by [librqbit](https://github.com/ikatson/rqbit) (Apache-2.0). The
list, with its links, is kept in `downloads.json` in Swift's settings folder,
and what torrents need to go on in the folder `torrents` next to it.
No registry keys.

### File dialogs

Swift can answer other programs' file dialogs for you, see [File dialogs in
other apps](#file-dialogs-in-other-apps). Without that switch:

- **Drag and drop**: drag files from Swift onto the page or the dialog.
- **Copy as path** (Ctrl+Shift+C), then paste into the dialog's File name
  box and press Enter.
- **Ctrl+G** (Settings › "Ctrl+G in Open/Save dialogs", off by default).
  While Swift runs, Ctrl+G in a standard Open or Save dialog sends the
  dialog to the folder open in Swift. If files are selected in Swift, it
  also types their names. You press Open yourself, so a Save dialog never
  overwrites anything on its own. It works by setting the text of the
  dialog's File name box and pressing its Open button (window messages
  only). Swift registers Ctrl+G only while such a dialog is in front, so
  Ctrl+G works as usual in every other program (to know that, it checks
  the front window 4 times a second while the option is on). No registry
  changes.
  Programs that draw their own picker, not the Windows one, aren't
  covered.

**"Install Swift"** (Settings, Windows). Copies `swift.exe` to
`%LOCALAPPDATA%\Programs\Swift`, adds `Swift.lnk` to the Start menu (and the
desktop if ticked), and registers the uninstaller. Uninstall (Settings ›
Apps, or Settings › Install) removes all of that and Swift's other registry
entries; your Swift settings are kept.

| Key | What Swift does |
|---|---|
| `HKCU\Software\Microsoft\Windows\CurrentVersion\Uninstall\Swift` | DisplayName, DisplayVersion, Publisher, DisplayIcon, InstallLocation, UninstallString (`"…\swift.exe" --uninstall`), NoModify, NoRepair, EstimatedSize |

**"Set as desktop background"** (image context menu) calls Windows'
`SystemParametersInfo(SPI_SETDESKWALLPAPER)`. Windows itself then stores
the path in `HKCU\Control Panel\Desktop\Wallpaper`.

Swift reads (never writes) these keys to check the state above.

**"Open folders from other apps in Swift"** (Settings › Integration, off by
default). One value, written when you turn it on and removed when you turn
it off or uninstall:

- `HKEY_CURRENT_USER\Software\Microsoft\Windows\CurrentVersion\Run`, value
  `SwiftExplorerCatch` = `"swift.exe" --explorer-agent` (starts the small
  helper at sign-in).

**Quick search anywhere** (Windows, Settings › Integration, off by default).
One value, written when you turn it on or choose another hotkey, and removed
when you turn it off or uninstall:

- `HKEY_CURRENT_USER\Software\Microsoft\Windows\CurrentVersion\Run`, value
  `SwiftQuickSearch` = `"swift.exe" --quick-agent --key=alt` (starts the small
  helper at sign-in).

**Read only, never written** (to fill the sidebar like File Explorer):

- `HKEY_LOCAL_MACHINE\SOFTWARE\Microsoft\Windows\CurrentVersion\Explorer\SyncRootManager`:
  the folders apps sync through Windows' cloud files API: OneDrive, phones
  connected wirelessly ("Mobile devices" / Phone Link), Dropbox, iCloud…
- `HKEY_CURRENT_USER\Software\Microsoft\Windows\CurrentVersion\Lxss`: the
  names of installed WSL Linux distributions (`\\wsl.localhost\<name>`).

## Benchmarks

Measured on Linux in a 4-core cloud container with software OpenGL (Mesa
llvmpipe under Xvfb). How to reproduce them is in [bench/README.md](bench/README.md).

| Metric | Goal | Result |
|---|---|---|
| Cold start (`main()` to first frame with the folder listed) | < 150 ms | 89–111 ms (median 99 ms); 142–173 ms wall clock including process start and exit |
| Idle RAM, core features (private) | < 40 MB | **37.6 MB** |
| Idle RAM, everything on (thumbnails, preview, dual pane, 2 tabs, search) | < 60 MB | **43.6 MB** |
| RAM with the 100k-file folder open | — | 61 MB (includes ~16 MB for the CJK font its names need) |
| Release binary (Linux x86-64) | < 21 MB (was 15 MB before the Shiftdial merge) | 20.90 MB on Linux at 0.7.0 (with the convert dial: PDF renderer and editor, image codecs, audio, 7z and RAR; cold-path libraries are size-optimised). Windows with torrents: 22,098,944 bytes at 0.11.1, 22,323,712 at 0.12.0, about 22,970,000 (21.9 MiB) at 0.13.0 |
| List + sort a 100,000-file folder, warm cache | < 300 ms | 187–213 ms (list ~150 ms, sort ~45 ms) |
| Same, cold cache | — | 626 ms; rows stream in while it reads, so the first screen shows much sooner |
| First filename search result, 300k-file tree | < 200 ms | 1–1.5 ms (full scan 95–150 ms) |
| Content search, 150k text files (built-in grep fallback) | — | 0.34–0.44 s warm, first match in 2 ms |

These are Linux numbers from a cloud container with software OpenGL. The
Windows build compiles and passes clippy, but has not been benchmarked yet.

## Project layout

```
src/main.rs            entry point, headless benchmark modes
src/app/               UI: panes, views, toolbar, sidebar, search, file ops, settings, Google Drive
src/fs/                workers: listing, search, content search, file ops + undo, zip, recycle bin, image rotate
src/platform/          OS integration (Windows shell/registry/clipboard/search index, Linux)
src/gdrive.rs          Google Drive detection, rclone flow, mount manager (mockable runner)
src/thumbs.rs          thumbnail workers and LRU
src/audio.rs           Quick Look audio player (rodio)
src/dirsize.rs         background folder sizes
src/tags.rs            colour tags store
src/ipc.rs             local control channel for other apps (pipe / socket)
src/setup.rs           Swift Setup (install / replace the one installed copy); window in src/app/setup_ui.rs
src/convert/           the convert dial's engines (from Shiftdial)
src/meta.rs            metadata column reader and LRU
bench/                 test-data generator and benchmark notes
```

## Your own themes

Settings › Appearance › Your themes: "Make my own" copies the current colours
to a file and opens it in an editor. While that page is open, Swift shows
what you save. "Add theme file…" copies a `theme.toml` you have into
the folder `themes` in Swift's settings folder.

The format is the one of
[RustyFiles](https://github.com/gelenmedya/rustyfiles/blob/main/docs/themes.md),
so its themes work in Swift:

```toml
[dark]
window_bg = "#2E3440"    # behind everything, tabs and toolbar
sidebar_bg = "#2E3440"   # sidebar, menus and windows
content_bg = "#3B4252"   # the files
text = "#ECEFF4"
accent = "#88C0D0"

[light]
accent = "#5E81AC"
```

Also: `address_bar_bg`, `tab_active`, `border`, `divider`, `text_secondary`,
`text_tertiary`, `accent_text`, `hover`, `pressed`, `selection`, `danger`.
A colour that is left out follows from the others. Text that would be hard to
read is made clearer. A theme's fonts, icons and file name colours are not
used.

The colours of Nord, Dracula, Catppuccin, Tokyo Night, Rosé Pine, Gruvbox,
Everforest, Solarized, One, GitHub, Kanagawa and Monokai follow the well-known
themes of those names, adjusted for Swift; they are not made by or connected to their authors.

## License

MIT (see `LICENSE`). The convert dial is ported from Shiftdial, which was
AGPL; its author (the same as Swift's) relicensed the ported code under MIT
for Swift. RAR reading uses the `unrar` crate, which bundles RARLAB's unrar
source. Its licence allows extracting RAR files but not creating them,
which is all Swift does. Build with `--no-default-features` to leave it out.
