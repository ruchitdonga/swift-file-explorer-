//! Swift's app icon, drawn in code: a folder at speed on an orange tile.
//! Used by build.rs (the .exe icon on Windows) and for the window.

use super::raster::{fill, line, paint};

const TILE: &str =
    "M14 3h36a11 11 0 0 1 11 11v36a11 11 0 0 1-11 11H14A11 11 0 0 1 3 50V14A11 11 0 0 1 14 3z";
/// The folder leans forward, like italics.
const BACK: &str = "M24.4 18h9.2a3 3 0 0 1 2.4 1.2l2.3 3.1h13.3a3.4 3.4 0 0 1 3.3 4.1L51 43.5\
                    a4 4 0 0 1-3.9 3.1H20.2a3.4 3.4 0 0 1-3.3-4.1l4.6-21.8";
const FRONT: &str = "M24.6 27.4h28.8a3.2 3.2 0 0 1 3.1 4L53 43.7a4 4 0 0 1-3.9 2.9H18.3\
                     a3.2 3.2 0 0 1-3.1-4l3.5-12.3a4 4 0 0 1 3.9-2.9z";

/// RGBA pixels (non-premultiplied), `size` x `size`.
pub fn icon_rgba(size: u32) -> Vec<u8> {
    let mut l = vec![
        fill(TILE, 0xFFB347FF, 0xF2560EFF),
        // Light from above.
        fill(
            "M14 3h36a11 11 0 0 1 11 11v14Q32 36 3 24V14A11 11 0 0 1 14 3z",
            0xFFFFFF38,
            0xFFFFFF08,
        ),
    ];
    // A soft shadow under the folder.
    for (w, a) in [(8.0, 0x0C), (6.0, 0x0E), (4.0, 0x10), (2.0, 0x10)] {
        l.push(line("M22 48.2h28", w, 0x7A220000 | a));
    }
    l.push(fill(BACK, 0xFFE0B8FF, 0xFFC27AFF));
    l.push(fill(FRONT, 0xFFFFFFFF, 0xFFF1E2FF));
    if size >= 24 {
        // Speed lines behind the folder.
        l.push(line(
            "M12.2 29.6h4.2 M8.6 36h6.2 M11.4 42.4h2",
            2.8,
            0xFFFFFFF0,
        ));
    }
    let mut px = paint(size as usize, 64.0, &l);
    for p in px.as_chunks_mut::<4>().0 {
        let a = u32::from(p[3]).max(1);
        for c in &mut p[..3] {
            *c = (u32::from(*c) * 255 / a).min(255) as u8;
        }
    }
    px
}
