// Swift's app icon, drawn in code: an orange rounded square with a white
// folder. Used by build.rs (the .exe icon on Windows) and at runtime (the
// window icon). Self-contained so build.rs can `include!` it.

/// RGBA pixels (non-premultiplied), `size` x `size`.
pub fn icon_rgba(size: u32) -> Vec<u8> {
    let n = size as f32;
    // Rounded-rectangle signed distance (negative inside), in pixels.
    fn rrect(px: f32, py: f32, x0: f32, y0: f32, x1: f32, y1: f32, r: f32) -> f32 {
        let cx = (x0 + x1) * 0.5;
        let cy = (y0 + y1) * 0.5;
        let hx = (x1 - x0) * 0.5 - r;
        let hy = (y1 - y0) * 0.5 - r;
        let qx = (px - cx).abs() - hx;
        let qy = (py - cy).abs() - hy;
        let ox = qx.max(0.0);
        let oy = qy.max(0.0);
        (ox * ox + oy * oy).sqrt() + qx.max(qy).min(0.0) - r
    }
    let ss = 4; // supersamples per axis
    let mut out = vec![0u8; (size * size * 4) as usize];
    for y in 0..size {
        for x in 0..size {
            let (mut r, mut g, mut b, mut a) = (0.0f32, 0.0f32, 0.0f32, 0.0f32);
            for sy in 0..ss {
                for sx in 0..ss {
                    let px = x as f32 + (sx as f32 + 0.5) / ss as f32;
                    let py = y as f32 + (sy as f32 + 0.5) / ss as f32;
                    let u = px / n;
                    let v = py / n;
                    // Background: orange, a little lighter at the top.
                    if rrect(u, v, 0.04, 0.04, 0.96, 0.96, 0.2) <= 0.0 {
                        let t = v;
                        let (br, bg, bb) = (
                            255.0,
                            0xA0 as f32 * (1.0 - t) + 0x7A as f32 * t,
                            0x40 as f32 * (1.0 - t) + 0x10 as f32 * t,
                        );
                        // Folder: tab + body, white.
                        let tab = rrect(u, v, 0.2, 0.27, 0.47, 0.42, 0.05);
                        let body = rrect(u, v, 0.2, 0.34, 0.8, 0.76, 0.07);
                        let (fr, fg, fb) = if body <= 0.0 {
                            // A slim orange slot reads as "fast" at large sizes.
                            if size >= 48 && rrect(u, v, 0.3, 0.52, 0.7, 0.58, 0.03) <= 0.0 {
                                (br, bg, bb)
                            } else {
                                (255.0, 255.0, 255.0)
                            }
                        } else if tab <= 0.0 {
                            (255.0, 0xEE as f32, 0xDD as f32)
                        } else {
                            (br, bg, bb)
                        };
                        r += fr;
                        g += fg;
                        b += fb;
                        a += 1.0;
                    }
                }
            }
            let k = (ss * ss) as f32;
            let i = ((y * size + x) * 4) as usize;
            if a > 0.0 {
                out[i] = (r / a) as u8;
                out[i + 1] = (g / a) as u8;
                out[i + 2] = (b / a) as u8;
            }
            out[i + 3] = (a / k * 255.0).round() as u8;
        }
    }
    out
}
