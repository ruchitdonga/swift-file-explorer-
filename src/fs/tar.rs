//! Reading .tar and .tar.gz: only what browsing and extracting need.
//! Links, devices and sparse files are reported, not followed: a link in
//! an archive could point anywhere on the disk.

use crate::jobs::Cancel;
use std::fs::File;
use std::io::{self, BufReader, Read, Seek, SeekFrom};
use std::path::Path;

/// One item met while reading.
pub struct Head {
    /// '/'-separated, without "./" and slashes at the ends.
    pub path: String,
    pub size: u64,
    pub mtime: i64,
    pub dir: bool,
    /// A link or something else that isn't extracted.
    pub other: bool,
}

const BLOCK: u64 = 512;
/// Longest name record that is believed.
const MAX_NAME: u64 = 1024 * 1024;

pub type Visit<'a> = dyn FnMut(&Head, &mut dyn Read) -> Result<(), String> + 'a;

/// Is this a gzipped tar, by name?
pub fn is_gz(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    n.ends_with(".tar.gz") || n.ends_with(".tgz")
}

/// Call `f` for every item, in the archive's order. `f` may leave the
/// contents unread. An error from `f`, or a cancel, stops.
pub fn walk(file: &Path, cancel: &Cancel, f: &mut Visit) -> Result<(), String> {
    let name = file.file_name().unwrap_or_default().to_string_lossy();
    let raw = File::open(crate::fs::paths::long_path(file)).map_err(|e| e.to_string())?;
    let len = raw.metadata().map_err(|e| e.to_string())?.len();
    let mut r = BufReader::with_capacity(128 * 1024, raw);
    if !is_gz(&name) {
        return items(&mut Src::Plain(r, len), cancel, f);
    }
    // Gzip is the same compression ZIP uses, so ZIP's reader does the
    // work: it gets the stream with a ZIP entry's header in front.
    let (start, crc, size) = gzip_frame(&mut r, len).map_err(|e| e.to_string())?;
    let packed = len - start - 8;
    let mut head = Vec::with_capacity(31);
    head.extend_from_slice(b"PK\x03\x04");
    head.extend_from_slice(&[20, 0, 0, 0, 8, 0, 0, 0, 0x21, 0]);
    head.extend_from_slice(&crc.to_le_bytes());
    head.extend_from_slice(&u32::try_from(packed).unwrap_or(0).to_le_bytes());
    head.extend_from_slice(&size.to_le_bytes());
    head.extend_from_slice(&[1, 0, 0, 0, b't']);
    if packed >= u64::from(u32::MAX) {
        return Err("Compressed TAR files over 4 GB can't be opened here".into());
    }
    let mut chained = io::Cursor::new(head).chain(r);
    let mut z = zip::read::read_zipfile_from_stream(&mut chained)
        .map_err(|e| e.to_string())?
        .ok_or("Not a gzip file")?;
    items(&mut Src::Packed(&mut z), cancel, f)
}

/// Where the compressed data starts, and the checksum and size (modulo
/// 4 GB) at the end. Leaves `r` at the start of the data.
fn gzip_frame(r: &mut BufReader<File>, len: u64) -> io::Result<(u64, u32, u32)> {
    let bad = |t: &str| io::Error::new(io::ErrorKind::InvalidData, t.to_string());
    let mut h = [0u8; 10];
    r.read_exact(&mut h)?;
    if h[..3] != [0x1f, 0x8b, 8] {
        return Err(bad("Not a gzip file"));
    }
    let flags = h[3];
    let mut at = 10u64;
    if flags & 4 != 0 {
        let mut n = [0u8; 2];
        r.read_exact(&mut n)?;
        let n = u16::from_le_bytes(n);
        io::copy(&mut r.by_ref().take(u64::from(n)), &mut io::sink())?;
        at += 2 + u64::from(n);
    }
    for text in [8, 16] {
        if flags & text != 0 {
            let mut b = [1u8];
            while b[0] != 0 {
                r.read_exact(&mut b)?;
                at += 1;
            }
        }
    }
    if flags & 2 != 0 {
        at += 2;
    }
    if len < at + 8 {
        return Err(bad("The file is cut off"));
    }
    r.seek(SeekFrom::Start(len - 8))?;
    let mut t = [0u8; 8];
    r.read_exact(&mut t)?;
    r.seek(SeekFrom::Start(at))?;
    let [a, b, c, d, e, f, g, i] = t;
    Ok((
        at,
        u32::from_le_bytes([a, b, c, d]),
        u32::from_le_bytes([e, f, g, i]),
    ))
}

enum Src<'a> {
    Plain(BufReader<File>, u64),
    Packed(&'a mut dyn Read),
}

impl Read for Src<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        match self {
            Src::Plain(r, _) => r.read(buf),
            Src::Packed(r) => r.read(buf),
        }
    }
}

impl Src<'_> {
    fn skip(&mut self, n: u64, cancel: &Cancel) -> Result<(), String> {
        match self {
            Src::Plain(r, len) => {
                let at = r.stream_position().map_err(|e| e.to_string())?;
                let to = at.checked_add(n).filter(|t| t <= len).ok_or(CUT)?;
                let _ = to;
                r.seek_relative(n as i64).map_err(|e| e.to_string())
            }
            Src::Packed(r) => {
                let mut left = n;
                let mut buf = vec![0u8; 64 * 1024];
                while left > 0 {
                    if cancel.is_cancelled() {
                        return Err("stopped".into());
                    }
                    let k = buf.len().min(left as usize);
                    match r.read(&mut buf[..k]).map_err(|e| gz_error(&e))? {
                        0 => return Err(CUT.into()),
                        k => left -= k as u64,
                    }
                }
                Ok(())
            }
        }
    }
}

const CUT: &str = "The archive is cut off or damaged";

fn gz_error(e: &io::Error) -> String {
    if e.to_string().to_lowercase().contains("checksum") {
        // Also what a file of several gzip parts looks like.
        return CUT.into();
    }
    e.to_string()
}

fn items(r: &mut Src, cancel: &Cancel, f: &mut Visit) -> Result<(), String> {
    let mut long: Option<String> = None;
    let mut pax: (Option<String>, Option<u64>, Option<i64>) = (None, None, None);
    let mut first = true;
    loop {
        if cancel.is_cancelled() {
            return Err("stopped".into());
        }
        let mut b = [0u8; BLOCK as usize];
        let mut got = 0;
        while got < b.len() {
            match r.read(&mut b[got..]).map_err(|e| gz_error(&e))? {
                0 => break,
                n => got += n,
            }
        }
        if got == 0 && !first {
            return Ok(()); // some writers leave out the end mark
        }
        if got < b.len() {
            return Err(if first { "Not a TAR file" } else { CUT }.into());
        }
        if b.iter().all(|&x| x == 0) {
            return Ok(());
        }
        let sum: u64 = b
            .iter()
            .enumerate()
            .map(|(i, &x)| u64::from(if (148..156).contains(&i) { b' ' } else { x }))
            .sum();
        if number(&b[148..156]) != Some(sum) {
            return Err(if first { "Not a TAR file" } else { CUT }.into());
        }
        first = false;
        let size = number(&b[124..136]).ok_or(CUT)?;
        let kind = b[156];
        if matches!(kind, b'L' | b'K' | b'x' | b'g') {
            // A record about the next item: its long name.
            if size > MAX_NAME {
                return Err(CUT.into());
            }
            let mut data = vec![0u8; size as usize];
            r.read_exact(&mut data).map_err(|_| CUT)?;
            r.skip(pad(size), cancel)?;
            match kind {
                b'L' => long = Some(text(&data)),
                b'x' => pax = pax_fields(&data),
                _ => {}
            }
            continue;
        }
        let (pax_path, pax_size, pax_time) = std::mem::take(&mut pax);
        let name = pax_path.or(long.take()).unwrap_or_else(|| {
            let name = text(&b[..100]);
            let prefix = text(&b[345..500]);
            if &b[257..263] == b"ustar\0" && !prefix.is_empty() {
                format!("{prefix}/{name}")
            } else {
                name
            }
        });
        // Links and devices have no contents, whatever their size says.
        let size = match kind {
            b'1'..=b'6' => 0,
            _ => pax_size.unwrap_or(size),
        };
        let file = matches!(kind, 0 | b'0' | b'7');
        let head = Head {
            dir: kind == b'5' || (file && name.ends_with('/')),
            path: clean(&name),
            size,
            mtime: pax_time.unwrap_or_else(|| {
                number(&b[136..148]).map_or(i64::MIN, |n| n.min(i64::MAX as u64) as i64)
            }),
            other: !file && kind != b'5',
        };
        let mut data = r.take(size);
        if !head.path.is_empty() {
            f(&head, &mut data)?;
        }
        let left = data.limit();
        r.skip(left.checked_add(pad(size)).ok_or(CUT)?, cancel)?;
    }
}

fn pad(size: u64) -> u64 {
    (BLOCK - size % BLOCK) % BLOCK
}

/// Up to the first zero byte.
fn text(b: &[u8]) -> String {
    let end = b.iter().position(|&x| x == 0).unwrap_or(b.len());
    String::from_utf8_lossy(&b[..end]).into_owned()
}

fn clean(name: &str) -> String {
    name.split('/')
        .filter(|p| !p.is_empty() && *p != ".")
        .collect::<Vec<_>>()
        .join("/")
}

/// Octal digits, or for large numbers a marked binary one.
fn number(b: &[u8]) -> Option<u64> {
    if b[0] & 0x80 != 0 {
        if b[0] != 0x80 {
            return None; // negative, or absurd
        }
        return b[1..]
            .iter()
            .try_fold(0u64, |n, &x| n.checked_mul(256)?.checked_add(x.into()));
    }
    let s = text(b);
    let s = s.trim();
    if s.is_empty() {
        return Some(0);
    }
    u64::from_str_radix(s, 8).ok()
}

/// "27 path=some/long/name\n" records.
fn pax_fields(mut b: &[u8]) -> (Option<String>, Option<u64>, Option<i64>) {
    let mut out = (None, None, None);
    while let Some(sp) = b.iter().position(|&x| x == b' ') {
        let n = std::str::from_utf8(&b[..sp])
            .ok()
            .and_then(|s| s.parse::<usize>().ok());
        let Some(n) = n.filter(|n| *n > sp + 1 && *n <= b.len()) else {
            break;
        };
        let rec = String::from_utf8_lossy(&b[sp + 1..n - 1]).into_owned();
        match rec.split_once('=') {
            Some(("path", v)) => out.0 = Some(v.to_string()),
            Some(("size", v)) => out.1 = v.parse().ok(),
            Some(("mtime", v)) => out.2 = v.split('.').next().and_then(|v| v.parse().ok()),
            _ => {}
        }
        b = &b[n..];
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_and_names() {
        assert_eq!(number(b"0000644\0"), Some(0o644));
        assert_eq!(number(b"        "), Some(0));
        assert_eq!(number(&[0x80, 0, 0, 0, 1, 0, 0, 0, 0]), Some(1 << 32));
        assert_eq!(number(b"9999"), None);
        assert_eq!(clean("./a//b/"), "a/b");
        let p = pax_fields(b"14 path=a/b c\n20 mtime=1700000.52\n");
        assert_eq!(p.0.as_deref(), Some("a/b c"));
        assert_eq!(pax_fields(b"99 path=x\n"), (None, None, None));
    }

    /// Archives made by the system's own tar, where there is one.
    #[test]
    fn real_archives() {
        let d = crate::fs::paths::test_dir("tar");
        let long = format!("{}/{}.txt", "folder".repeat(20), "n".repeat(120));
        let w = |p: &str, t: &[u8]| {
            let p = d.join("in").join(p);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, t).unwrap();
        };
        let big: Vec<u8> = (0..300_000u32)
            .map(|i| (i.wrapping_mul(i) >> 7) as u8)
            .collect();
        w("a.txt", b"hello");
        w("empty.txt", b"");
        w("sub/big.bin", &big);
        w(&long, b"long");
        #[cfg(unix)]
        std::os::unix::fs::symlink("/etc", d.join("in/sub/link")).unwrap();
        for (name, flag, format) in [
            ("g.tar", "-cf", "gnu"),
            ("p.tar", "-cf", "pax"),
            ("g.tar.gz", "-czf", "gnu"),
            ("p.tgz", "-czf", "pax"),
        ] {
            let ok = std::process::Command::new("tar")
                .args([flag, name, "--format", format, "-C", "in", "."])
                .current_dir(&d)
                .output()
                .is_ok_and(|o| o.status.success());
            if !ok {
                eprintln!("skipped {name}: no such tar here");
                continue;
            }
            let f = d.join(name);
            let items = crate::fs::archive_view::read_items(&f).unwrap();
            let find = |p: &str| items.iter().find(|i| i.path == p).map(|i| (i.size, i.dir));
            assert_eq!(find("a.txt"), Some((5, false)), "{name}");
            assert_eq!(find("sub"), Some((0, true)));
            assert_eq!(find("sub/big.bin"), Some((300_000, false)));
            assert_eq!(find(&long), Some((4, false)));
            assert_eq!(find("sub/link"), None);
            let out = d.join(format!("out-{name}"));
            std::fs::create_dir(&out).unwrap();
            let r = crate::fs::archive_view::extract(
                &f,
                "sub",
                &["big.bin".into(), "link".into()],
                &out,
                &Default::default(),
                &Cancel::new(),
            );
            assert_eq!(r.errors.len(), usize::from(cfg!(unix)), "{:?}", r.errors);
            assert_eq!(std::fs::read(out.join("big.bin")).unwrap(), big);
            assert_eq!(std::fs::read_dir(&out).unwrap().count(), 1);

            // Cut off in the middle: an error, not half a list.
            let whole = std::fs::read(&f).unwrap();
            let cut = d.join(format!("cut-{name}"));
            std::fs::write(&cut, &whole[..whole.len() / 2]).unwrap();
            assert!(crate::fs::archive_view::read_items(&cut).is_err(), "{name}");
        }
        std::fs::write(d.join("x.tar"), b"not a tar at all").unwrap();
        assert!(crate::fs::archive_view::read_items(&d.join("x.tar")).is_err());
        std::fs::remove_dir_all(&d).unwrap();
    }
}
