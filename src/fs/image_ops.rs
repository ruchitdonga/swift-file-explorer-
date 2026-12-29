//! Image rotation.
//!
//! JPEGs are rotated losslessly by changing the EXIF Orientation tag (no
//! pixels are re-encoded, the way Explorer does it). PNG, BMP and TIFF are
//! re-encoded, which is lossless for those formats. Rotation is always
//! undone by rotating the other way.

use std::io;
use std::path::Path;

/// Formats `rotate` handles.
pub fn can_rotate(ext: &str) -> bool {
    matches!(
        ext.to_ascii_lowercase().as_str(),
        "jpg" | "jpeg" | "jfif" | "png" | "bmp"
    )
}

fn is_jpeg(path: &Path) -> bool {
    path.extension()
        .map(|e| e.to_string_lossy().to_ascii_lowercase())
        .is_some_and(|e| matches!(e.as_str(), "jpg" | "jpeg" | "jfif"))
}

/// EXIF orientation after one more quarter turn.
pub fn turn(o: u16, clockwise: bool) -> u16 {
    const CW: [u16; 9] = [6, 6, 7, 8, 5, 2, 3, 4, 1];
    const CCW: [u16; 9] = [8, 8, 5, 6, 7, 4, 1, 2, 3];
    let o = if (1..=8).contains(&o) { o as usize } else { 1 };
    if clockwise { CW[o] } else { CCW[o] }
}

/// True when a JPEG's EXIF orientation swaps width and height. Reads
/// only the first 64 KB (the header).
pub fn swaps_dims(path: &Path) -> bool {
    use std::io::Read;
    if !is_jpeg(path) {
        return false;
    }
    let mut head = Vec::new();
    let ok = std::fs::File::open(crate::fs::paths::long_path(path))
        .and_then(|f| f.take(64 * 1024).read_to_end(&mut head))
        .is_ok();
    ok && (5..=8).contains(&jpeg_orientation(&head))
}

/// Rotate `path` a quarter turn in place.
pub fn rotate(path: &Path, clockwise: bool) -> io::Result<()> {
    let lp = crate::fs::paths::long_path(path);
    if is_jpeg(path) {
        let data = std::fs::read(&lp)?;
        let out = jpeg_rotate(&data, clockwise)?;
        return write_replace(&lp, &out);
    }
    let img = image::open(&lp).map_err(io::Error::other)?;
    let img = if clockwise {
        img.rotate90()
    } else {
        img.rotate270()
    };
    let fmt = image::ImageFormat::from_path(&lp).map_err(io::Error::other)?;
    let mut buf = io::Cursor::new(Vec::new());
    img.write_to(&mut buf, fmt).map_err(io::Error::other)?;
    write_replace(&lp, buf.get_ref())
}

/// Write next to the file, then rename over it, so a failure never leaves
/// a half-written image behind.
fn write_replace(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let tmp = path.with_file_name(format!(".{name}.swift-rotate"));
    std::fs::write(&tmp, bytes).inspect_err(|_| {
        let _ = std::fs::remove_file(&tmp);
    })?;
    if let Ok(md) = std::fs::metadata(path) {
        let _ = std::fs::set_permissions(&tmp, md.permissions());
    }
    std::fs::rename(&tmp, path).inspect_err(|_| {
        let _ = std::fs::remove_file(&tmp);
    })
}

/// New bytes for `data` with its orientation turned once.
pub fn jpeg_rotate(data: &[u8], clockwise: bool) -> io::Result<Vec<u8>> {
    let bad = || io::Error::new(io::ErrorKind::InvalidData, "Not a JPEG file");
    if data.len() < 4 || data[0] != 0xFF || data[1] != 0xD8 {
        return Err(bad());
    }
    // Walk the header segments up to the image data.
    let mut i = 2;
    let mut insert_at = 2;
    while i + 4 <= data.len() && data[i] == 0xFF {
        let marker = data[i + 1];
        if marker == 0xDA || marker == 0xD9 {
            break;
        }
        let len = u16::from_be_bytes([data[i + 2], data[i + 3]]) as usize;
        let end = i + 2 + len;
        if len < 2 || end > data.len() {
            return Err(bad());
        }
        if marker == 0xE0 && insert_at == i {
            // Keep JFIF APP0 first.
            insert_at = end;
        }
        if marker == 0xE1 && data[i + 4..end].starts_with(b"Exif\0\0") {
            let tiff = i + 10;
            let mut out = data.to_vec();
            return match orientation_offset(&data[tiff..end]) {
                Some(off) => {
                    let p = tiff + off;
                    let be = data[tiff] == b'M';
                    let cur = if be {
                        u16::from_be_bytes([data[p], data[p + 1]])
                    } else {
                        u16::from_le_bytes([data[p], data[p + 1]])
                    };
                    let new = turn(cur, clockwise);
                    let b = if be {
                        new.to_be_bytes()
                    } else {
                        new.to_le_bytes()
                    };
                    out[p] = b[0];
                    out[p + 1] = b[1];
                    // Upright again, and the block is the one added below:
                    // take it out, so that undo gives the same file back.
                    if new == 1 && out[i..end] == orientation_block(1) {
                        out.drain(i..end);
                    }
                    Ok(out)
                }
                None => Err(io::Error::new(
                    io::ErrorKind::Unsupported,
                    "This JPEG's EXIF data has no orientation tag, so it can't be rotated losslessly",
                )),
            };
        }
        i = end;
    }
    // No EXIF block: add a minimal one holding just the orientation.
    let seg = orientation_block(turn(1, clockwise));
    let mut out = Vec::with_capacity(data.len() + seg.len());
    out.extend_from_slice(&data[..insert_at]);
    out.extend_from_slice(&seg);
    out.extend_from_slice(&data[insert_at..]);
    Ok(out)
}

/// A JPEG segment with EXIF data that holds just the orientation.
fn orientation_block(orientation: u16) -> Vec<u8> {
    let mut seg = Vec::with_capacity(36);
    seg.extend_from_slice(&[0xFF, 0xE1, 0x00, 34]);
    seg.extend_from_slice(b"Exif\0\0");
    seg.extend_from_slice(b"MM\0\x2A\0\0\0\x08");
    seg.extend_from_slice(&[0, 1]); // one entry
    seg.extend_from_slice(&[0x01, 0x12, 0x00, 0x03, 0, 0, 0, 1]);
    seg.extend_from_slice(&orientation.to_be_bytes());
    seg.extend_from_slice(&[0, 0]);
    seg.extend_from_slice(&[0, 0, 0, 0]); // no next IFD
    seg
}

/// Offset (inside the TIFF block) of IFD0's Orientation SHORT value.
fn orientation_offset(t: &[u8]) -> Option<usize> {
    if t.len() < 8 {
        return None;
    }
    let be = match &t[..2] {
        b"MM" => true,
        b"II" => false,
        _ => return None,
    };
    let u16_at = |p: usize| -> Option<u16> {
        let b = t.get(p..p + 2)?;
        Some(if be {
            u16::from_be_bytes([b[0], b[1]])
        } else {
            u16::from_le_bytes([b[0], b[1]])
        })
    };
    let u32_at = |p: usize| -> Option<u32> {
        let b = t.get(p..p + 4)?;
        let a = [b[0], b[1], b[2], b[3]];
        Some(if be {
            u32::from_be_bytes(a)
        } else {
            u32::from_le_bytes(a)
        })
    };
    let ifd = u32_at(4)? as usize;
    let n = u16_at(ifd)? as usize;
    for k in 0..n {
        let e = ifd + 2 + k * 12;
        if u16_at(e)? == 0x0112 && u16_at(e + 2)? == 3 {
            let v = e + 8;
            return (v + 2 <= t.len()).then_some(v);
        }
    }
    None
}

/// Read the EXIF orientation of a JPEG (1 when absent).
pub fn jpeg_orientation(data: &[u8]) -> u16 {
    let mut i = 2;
    while i + 4 <= data.len() && data[i] == 0xFF {
        let marker = data[i + 1];
        if marker == 0xDA || marker == 0xD9 {
            break;
        }
        let len = u16::from_be_bytes([data[i + 2], data[i + 3]]) as usize;
        let end = i + 2 + len;
        if len < 2 || end > data.len() {
            break;
        }
        if marker == 0xE1 && data[i + 4..end].starts_with(b"Exif\0\0") {
            let t = &data[i + 10..end];
            let be = t.first() == Some(&b'M');
            return orientation_offset(t)
                .map(|p| {
                    let b = [t[p], t[p + 1]];
                    if be {
                        u16::from_be_bytes(b)
                    } else {
                        u16::from_le_bytes(b)
                    }
                })
                .unwrap_or(1);
        }
        i = end;
    }
    1
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(name: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("swift-rot-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn turns_form_a_cycle() {
        for o in 1..=8u16 {
            assert_eq!(turn(turn(o, true), false), o);
            let mut x = o;
            for _ in 0..4 {
                x = turn(x, true);
            }
            assert_eq!(x, o);
        }
        assert_eq!(turn(1, true), 6);
        assert_eq!(turn(1, false), 8);
    }

    #[test]
    fn jpeg_rotation_is_lossless_and_reversible() {
        let d = tmp("jpg");
        let p = d.join("a.jpg");
        image::RgbImage::from_fn(8, 4, |x, _| image::Rgb([x as u8 * 30, 0, 0]))
            .save(&p)
            .unwrap();
        let orig = std::fs::read(&p).unwrap();
        rotate(&p, true).unwrap();
        let once = std::fs::read(&p).unwrap();
        assert_eq!(jpeg_orientation(&once), 6);
        // Pixels untouched: the original bytes are all still there.
        assert_eq!(once.len(), orig.len() + 36);
        assert_eq!(&once[once.len() - 100..], &orig[orig.len() - 100..]);
        // The decoder sees a portrait image now.
        let (rgba, size) = crate::thumbs::decode(&p, 64).unwrap();
        assert_eq!(size, [4, 8]);
        assert!(!rgba.is_empty());
        rotate(&p, true).unwrap();
        assert_eq!(jpeg_orientation(&std::fs::read(&p).unwrap()), 3);
        rotate(&p, false).unwrap();
        rotate(&p, false).unwrap();
        // Turned back: the very same file again.
        assert_eq!(std::fs::read(&p).unwrap(), orig);
        assert_eq!(jpeg_orientation(&std::fs::read(&p).unwrap()), 1);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn png_rotation_roundtrips() {
        let d = tmp("png");
        let p = d.join("a.png");
        let img = image::RgbImage::from_fn(5, 2, |x, y| image::Rgb([x as u8, y as u8, 7]));
        img.save(&p).unwrap();
        rotate(&p, true).unwrap();
        assert_eq!(image::image_dimensions(&p).unwrap(), (2, 5));
        rotate(&p, false).unwrap();
        assert_eq!(image::open(&p).unwrap().to_rgb8(), img);
        assert!(!d.join(".a.png.swift-rotate").exists());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn not_a_jpeg() {
        assert!(jpeg_rotate(b"hello", true).is_err());
        // Truncated / corrupt headers never panic.
        assert_eq!(
            jpeg_orientation(&[0xFF, 0xD8, 0xFF, 0xE1, 0x40, 0x00, b'E']),
            1
        );
        assert_eq!(
            jpeg_orientation(&[
                0xFF, 0xD8, 0xFF, 0xE1, 0x00, 0x08, b'E', b'x', b'i', b'f', 0, 0
            ]),
            1
        );
        assert!(
            jpeg_rotate(
                &[
                    0xFF, 0xD8, 0xFF, 0xE1, 0x00, 0x08, b'E', b'x', b'i', b'f', 0, 0
                ],
                true
            )
            .is_err()
        );
    }
}
