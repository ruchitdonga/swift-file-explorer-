//! Embeds Swift's icon in the Windows .exe (Explorer, taskbar, Start menu).
//! Writes a compiled resource file (.res) by hand and hands it to the MSVC
//! linker, which accepts .res input directly: no resource compiler or
//! extra crate needed. Other targets: nothing to do.

use std::io::Write;

use icon_art::icon_rgba;

#[path = "src/icon_art.rs"]
mod icon_art;
#[allow(dead_code)]
#[path = "src/raster.rs"]
mod raster;

const SIZES: [u32; 5] = [16, 24, 32, 48, 256];

/// One RESOURCEHEADER with numeric type and name, then the data, padded.
fn entry(out: &mut Vec<u8>, kind: u16, name: u16, flags: u16, data: &[u8]) {
    out.extend((data.len() as u32).to_le_bytes()); // DataSize
    out.extend(32u32.to_le_bytes()); // HeaderSize
    out.extend([0xFF, 0xFF]);
    out.extend(kind.to_le_bytes());
    out.extend([0xFF, 0xFF]);
    out.extend(name.to_le_bytes());
    out.extend(0u32.to_le_bytes()); // DataVersion
    out.extend(flags.to_le_bytes()); // MemoryFlags
    out.extend(0x0409u16.to_le_bytes()); // LanguageId (en-US)
    out.extend(0u32.to_le_bytes()); // Version
    out.extend(0u32.to_le_bytes()); // Characteristics
    out.extend(data);
    while !out.len().is_multiple_of(4) {
        out.push(0);
    }
}

/// A 32-bit DIB icon image: BITMAPINFOHEADER, BGRA rows bottom-up, AND mask.
fn dib(size: u32) -> Vec<u8> {
    let rgba = icon_rgba(size);
    let mask_row = size.div_ceil(32) * 4;
    let mut d = Vec::new();
    d.extend(40u32.to_le_bytes());
    d.extend((size as i32).to_le_bytes());
    d.extend((size as i32 * 2).to_le_bytes()); // XOR + AND masks
    d.extend(1u16.to_le_bytes());
    d.extend(32u16.to_le_bytes());
    d.extend(0u32.to_le_bytes()); // BI_RGB
    d.extend((size * size * 4 + mask_row * size).to_le_bytes());
    d.extend([0u8; 16]); // resolution, colours
    for y in (0..size).rev() {
        for x in 0..size {
            let i = ((y * size + x) * 4) as usize;
            d.extend([rgba[i + 2], rgba[i + 1], rgba[i], rgba[i + 3]]);
        }
    }
    d.extend(std::iter::repeat_n(0u8, (mask_row * size) as usize));
    d
}

fn main() {
    println!("cargo:rerun-if-changed=src/icon_art.rs");
    println!("cargo:rerun-if-changed=src/raster.rs");
    println!("cargo:rerun-if-changed=build.rs");
    let os = std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    let env = std::env::var("CARGO_CFG_TARGET_ENV").unwrap_or_default();
    if os != "windows" || env != "msvc" {
        return;
    }
    let mut res = Vec::new();
    entry(&mut res, 0, 0, 0, &[]); // the empty first entry every .res has
    let mut group = Vec::new();
    group.extend(0u16.to_le_bytes());
    group.extend(1u16.to_le_bytes()); // icon
    group.extend((SIZES.len() as u16).to_le_bytes());
    for (i, &s) in SIZES.iter().enumerate() {
        let img = dib(s);
        let id = i as u16 + 1;
        entry(&mut res, 3, id, 0x1010, &img); // RT_ICON
        let b = if s >= 256 { 0 } else { s as u8 };
        group.extend([b, b, 0, 0]);
        group.extend(1u16.to_le_bytes());
        group.extend(32u16.to_le_bytes());
        group.extend((img.len() as u32).to_le_bytes());
        group.extend(id.to_le_bytes());
    }
    entry(&mut res, 14, 1, 0x1030, &group); // RT_GROUP_ICON "1"
    let out = std::path::PathBuf::from(std::env::var("OUT_DIR").unwrap_or_else(|_| ".".into()))
        .join("swift_icon.res");
    match std::fs::File::create(&out).and_then(|mut f| f.write_all(&res)) {
        Ok(()) => println!("cargo:rustc-link-arg-bins={}", out.display()),
        Err(e) => println!("cargo:warning=could not write the icon resource: {e}"),
    }
}
