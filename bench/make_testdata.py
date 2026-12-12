#!/usr/bin/env python3
"""Generate benchmark folders (never touches real files).

usage: make_testdata.py OUT_DIR
  OUT_DIR/flat100k   100,000 empty-ish files in one folder
  OUT_DIR/tree       ~300,000 files in a nested tree (search benchmark)
  OUT_DIR/copy       200 files x 5 MB + one 1 GB file (copy benchmark)
"""
import os, sys, random

out = sys.argv[1] if len(sys.argv) > 1 else "bench/testdata"
random.seed(42)
words = ["report", "budget", "photo", "notes", "invoice", "draft", "final", "image", "data", "backup",
         "summary", "plan", "letter", "music", "video", "scan", "résumé", "日本", "überblick", "😀"]
exts = ["txt", "pdf", "jpg", "png", "docx", "xlsx", "rs", "py", "md", "mp4", "zip", "log", "csv", "json"]

def name(i):
    return f"{random.choice(words)}_{i}_{random.choice(words)}.{random.choice(exts)}"

flat = os.path.join(out, "flat100k")
if not os.path.isdir(flat):
    os.makedirs(flat)
    for i in range(100_000):
        with open(os.path.join(flat, name(i)), "wb") as f:
            f.write(b"x" * (i % 64))
    print("made", flat)

tree = os.path.join(out, "tree")
if not os.path.isdir(tree):
    n = 0
    for a in range(30):
        for b in range(50):
            d = os.path.join(tree, f"{random.choice(words)}_{a}", f"sub_{b}")
            os.makedirs(d, exist_ok=True)
            for c in range(200):
                p = os.path.join(d, name(n))
                with open(p, "w") as f:
                    if n % 50 == 0:
                        f.write("hello world\nthe quick brown fox needle jumps\n")
                    else:
                        f.write("lorem ipsum dolor sit amet\n")
                n += 1
    with open(os.path.join(tree, "zz_rare", "unique_target_file.txt") if os.makedirs(os.path.join(tree, "zz_rare"), exist_ok=True) is None else "", "w") as f:
        f.write("needle\n")
    print("made", tree, n, "files")

copy = os.path.join(out, "copy")
if not os.path.isdir(copy):
    os.makedirs(copy)
    blob = os.urandom(5 * 1024 * 1024)
    for i in range(200):
        with open(os.path.join(copy, f"file_{i}.bin"), "wb") as f:
            f.write(blob)
    with open(os.path.join(copy, "big_1gb.bin"), "wb") as f:
        chunk = os.urandom(16 * 1024 * 1024)
        for _ in range(64):
            f.write(chunk)
    print("made", copy)
