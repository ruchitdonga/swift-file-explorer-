# Benchmarks

Every benchmark runs on generated test folders and never touches your own
files.

## Test data

```sh
python3 bench/make_testdata.py bench/testdata
```

This creates the following (git-ignored):

- `flat100k/`: 100,000 small files in one folder. Names mix ASCII, accents,
  CJK and emoji.
- `tree/`: about 300,000 files in 1,500 folders. Every 50th file contains
  the word `needle`, for content search.
- `copy/`: 200 files of 5 MB and one 1 GB file, for manual copy tests.

## Headless benchmarks (no window)

```sh
B=target/release/swift
$B --bench-list   bench/testdata/flat100k            # list + sort
$B --bench-search bench/testdata/tree report          # filename search
$B --bench-search bench/testdata/tree needle --contents   # content search
```

`--bench-list` prints `list_ms` (reading the folder and its metadata on
the worker), `sort_ms` (natural name sort, folders first) and their total.
`--bench-search` prints the time to the first result batch (`first_ms`) and
to the end of the scan.

For a cold-cache listing on Linux (needs root), run
`sync; echo 3 > /proc/sys/vm/drop_caches` first.

## Startup

```sh
$B --bench-startup SOME_FOLDER
```

This prints `FIRST_FRAME_MS`, the time from `main()` to the second
presented frame (the first one with the folder listed), and then quits.
Wall-clock time including process start and exit was measured with
`date +%s%N` around the command.

## Memory

Memory is the process's **private** resident memory: `RssAnon` in
`/proc/PID/status`. Shared libraries (`RssFile`) are left out because they
are shared with every other GL program. On this machine the Mesa/LLVM
software renderer alone maps about 75 MB of shared libraries, and 6.7 MB of
its relocated data counts as private.

- **Core idle**: a small ASCII folder in Details view, 4 s after start.
- **All features**: a 60-photo folder in Grid view with thumbnails, preview
  pane open with an image, dual pane, a second tab, and a finished search.
- **100k folder**: `flat100k` open in Details view.

File names in CJK scripts make Swift load a system CJK font the first time
one is shown. That adds about 16 MB, the size of the font file
(`NotoSansCJK` here, `msyh.ttc` on Windows).

## Environment for the published numbers

These numbers come from a 4-core cloud container running Linux 6.18, with
Xvfb 1280x800 and Mesa 25.2 llvmpipe (software OpenGL). The release
profile is opt-level 3, fat LTO, 1 codegen unit, panic=abort, stripped. On
a real GPU, startup and rendering should be faster and private memory
lower, because textures live in video memory. Windows numbers have not been
measured yet.

## Results

| Metric | Goal | Result |
|---|---|---|
| Cold start (`main()` to first frame with the folder listed) | < 150 ms | 87–104 ms (median 100 ms); 152–186 ms wall clock including process start and exit |
| Idle RAM, core features (private) | < 40 MB | **36.4 MB** |
| Idle RAM, everything on (thumbnails, preview, dual pane, 2 tabs, search) | < 60 MB | **41.8 MB** |
| RAM with the 100k-file folder open | — | 61 MB (includes ~16 MB for the CJK font its names need) |
| Release binary (Linux x86-64) | < 15 MB | 13.6 MB |
| List + sort a 100,000-file folder, warm cache | < 300 ms | 187–213 ms (list ~150 ms, sort ~45 ms) |
| Same, cold cache | — | 626 ms; rows stream in while it reads, so the first screen shows much sooner |
| First filename search result, 300k-file tree | < 200 ms | 1–1.5 ms (full scan 95–150 ms) |
| Content search, 150k text files (built-in grep fallback) | — | 0.34–0.44 s warm, first match in 2 ms |

These are Linux numbers from a cloud container with software OpenGL. The
Windows build compiles and passes clippy, but has not been benchmarked yet.
