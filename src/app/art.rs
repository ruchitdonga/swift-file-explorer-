//! Swift's coloured icons: places, folders, files and drives, as layers of
//! soft gradients. Each is painted once per size, in real pixels, and kept
//! as a small texture, so it is sharp at every display scaling.

use super::icons::line as els;
use super::vector::El;
use crate::model::Kind;
use crate::platform::DriveKind;
use crate::raster::{Layer, fill, line, paint};
use eframe::egui::{self, Color32, Painter, Rect, pos2, vec2};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

/// A place in the sidebar, a tab or the address bar.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Place {
    Home,
    Gallery,
    Folder,
    Desktop,
    Downloads,
    Documents,
    Pictures,
    Music,
    Videos,
    Pc,
    Network,
    Memory,
    Manager,
    Search,
    Trash,
}

const PC_STAND: Layer = fill(
    "M10 17h4l.7 3H17a.9.9 0 0 1 0 1.8H7A.9.9 0 0 1 7 20h2.3z",
    0x8F9BABFF,
    0xB9C3D0FF,
);
const SCREEN: &str = "M4.5 3h15A2.5 2.5 0 0 1 22 5.5v9a2.5 2.5 0 0 1-2.5 2.5h-15A2.5 2.5 0 0 1 2 14.5v-9A2.5 2.5 0 0 1 4.5 3z";
const PICTURE: &str = "M5.5 3h13A3.5 3.5 0 0 1 22 6.5v11a3.5 3.5 0 0 1-3.5 3.5h-13A3.5 3.5 0 0 1 2 17.5v-11A3.5 3.5 0 0 1 5.5 3z";
const HILLS: &str = "M2.2 16.6l4.9-5.2a2 2 0 0 1 2.9 0l8.6 9.6H5.5A3.5 3.5 0 0 1 2.2 18.4z";
const HILL2: &str = "M12.4 14.4l2.2-2.3a2 2 0 0 1 2.9 0L22 16.8v.7a3.5 3.5 0 0 1-3.5 3.5h-.2z";
const DISC: &str = "M12 2a10 10 0 0 1 0 20a10 10 0 0 1 0-20z";

const HOME: &[Layer] = &[
    fill(
        "M4.8 9.5L12 3.8l7.2 5.7v9A2.5 2.5 0 0 1 16.7 21H7.3a2.5 2.5 0 0 1-2.5-2.5z",
        0xFFEBD3FF,
        0xFFCB94FF,
    ),
    fill(
        "M9.7 21v-5.2a2.3 2.3 0 0 1 4.6 0V21z",
        0xD9661FFF,
        0xB5480FFF,
    ),
    Layer {
        path: "M2.9 11.3L12 3.9l9.1 7.4",
        ink: crate::raster::Ink::Line(2.7),
        top: 0xFF9A3DFF,
        bottom: 0xEE5A12FF,
    },
];
const GALLERY: &[Layer] = &[
    // A second picture behind the first.
    fill(
        "M8.5 2h10A3.5 3.5 0 0 1 22 5.5v9a3.5 3.5 0 0 1-3.5 3.5h-10A3.5 3.5 0 0 1 5 14.5v-9A3.5 3.5 0 0 1 8.5 2z",
        0xB79BFFFF,
        0x7D55E8FF,
    ),
    fill(
        "M5 6h11a3 3 0 0 1 3 3v10a3 3 0 0 1-3 3H5a3 3 0 0 1-3-3V9a3 3 0 0 1 3-3z",
        0x7FDBFFFF,
        0x2F9BF0FF,
    ),
    fill(
        "M2 18.4l4-4.3a1.9 1.9 0 0 1 2.8 0L15.9 22H5a3 3 0 0 1-3-3z",
        0x35C98AFF,
        0x12905CFF,
    ),
    fill(
        "M10.9 16.3l1.5-1.6a1.9 1.9 0 0 1 2.8 0L19 18.7v.3a3 3 0 0 1-3 3z",
        0x23B078FF,
        0x0C7C4DFF,
    ),
    line("M14.6 10.3h.01", 3.0, 0xFFF3B0FF),
];
const PICTURES: &[Layer] = &[
    fill(PICTURE, 0x86DEFFFF, 0x2C97EFFF),
    fill(HILLS, 0x3BCF90FF, 0x12905CFF),
    fill(HILL2, 0x25B47BFF, 0x0C7C4DFF),
    line("M16.4 8h.01", 3.8, 0xFFF3B0FF),
];
const FOLDER: &[Layer] = &[
    fill(
        "M2 6.4A2.4 2.4 0 0 1 4.4 4h4.2a2.4 2.4 0 0 1 1.7.7L12 6.4h7.6A2.4 2.4 0 0 1 22 8.8v8.8a2.4 2.4 0 0 1-2.4 2.4H4.4A2.4 2.4 0 0 1 2 17.6z",
        0xF0A828FF,
        0xD8860FFF,
    ),
    line("M4.2 8.9h15.6", 2.2, 0xA85F0438),
    fill(
        "M4.4 9h15.2A2.4 2.4 0 0 1 22 11.4v6.2a2.4 2.4 0 0 1-2.4 2.4H4.4A2.4 2.4 0 0 1 2 17.6v-6.2A2.4 2.4 0 0 1 4.4 9z",
        0xFFE08AFF,
        0xF9BC38FF,
    ),
    line("M4.4 9.4h15.2", 0.8, 0xFFF6D6CC),
];
const DESKTOP: &[Layer] = &[
    fill(
        "M5 4h14a3 3 0 0 1 3 3v10a3 3 0 0 1-3 3H5a3 3 0 0 1-3-3V7a3 3 0 0 1 3-3z",
        0x57C5FFFF,
        0x1D63DCFF,
    ),
    fill(
        "M2 14.5C8 15 11 7 22 7.6V17a3 3 0 0 1-3 3H5a3 3 0 0 1-3-3z",
        0xFFFFFF40,
        0xFFFFFF0C,
    ),
    line("M8.6 17.2h6.8", 2.0, 0xFFFFFFE6),
    line("M5.4 7.5h.01 M5.4 10.7h.01", 2.0, 0xFFFFFFE6),
];
const ARROW: &str = "M10.6 3h2.8a1 1 0 0 1 1 1v6.2h2.7a.9.9 0 0 1 .7 1.5l-5.1 5.4a1 1 0 0 1-1.4 0l-5.1-5.4a.9.9 0 0 1 .7-1.5h2.7V4a1 1 0 0 1 1-1z";
const DOWNLOADS: &[Layer] = &[
    line(
        "M3.6 16.4v1.8A2.6 2.6 0 0 0 6.2 20.8h11.6a2.6 2.6 0 0 0 2.6-2.6v-1.8",
        2.5,
        0x5E7FA8FF,
    ),
    fill(ARROW, 0x52DDA0FF, 0x0FA064FF),
];
const DOCUMENTS: &[Layer] = &[
    fill(
        "M4 4.6A2.6 2.6 0 0 1 6.6 2H14l6 6v11.4a2.6 2.6 0 0 1-2.6 2.6H6.6A2.6 2.6 0 0 1 4 19.4z",
        0x72BEFFFF,
        0x2468E0FF,
    ),
    fill(
        "M14 2l6 6h-4.2A1.8 1.8 0 0 1 14 6.2z",
        0xDDEFFFFF,
        0xA9D2FFFF,
    ),
    line("M8 11.8h8 M8 15h8 M8 18.2h4.6", 1.6, 0xFFFFFFF2),
];
const MUSIC: &[Layer] = &[
    fill(DISC, 0xFF9A6BFF, 0xD92B74FF),
    line("M10 16V8.2l6-1.4v7.4", 1.7, 0xFFFFFFFF),
    line("M8.6 16.2h.01 M14.6 14.4h.01", 3.7, 0xFFFFFFFF),
];
const VIDEOS: &[Layer] = &[
    fill(
        "M5.5 4h13A3.5 3.5 0 0 1 22 7.5v9a3.5 3.5 0 0 1-3.5 3.5h-13A3.5 3.5 0 0 1 2 16.5v-9A3.5 3.5 0 0 1 5.5 4z",
        0xB78BFFFF,
        0x6D35DCFF,
    ),
    fill(
        "M9.6 8.9a1 1 0 0 1 1.5-.9l5.2 3.1a1 1 0 0 1 0 1.8L11.1 16a1 1 0 0 1-1.5-.9z",
        0xFFFFFFFF,
        0xF0E6FFFF,
    ),
];
const PC: &[Layer] = &[
    PC_STAND,
    fill(SCREEN, 0x55606FFF, 0x343C48FF),
    fill(
        "M5 4.6h14A1.4 1.4 0 0 1 20.4 6v8a1.4 1.4 0 0 1-1.4 1.4H5A1.4 1.4 0 0 1 3.6 14V6A1.4 1.4 0 0 1 5 4.6z",
        0x6FD6FFFF,
        0x2478E8FF,
    ),
    fill(
        "M3.6 12.2C9 12 12 5.6 20.4 6.4V14a1.4 1.4 0 0 1-1.4 1.4H5A1.4 1.4 0 0 1 3.6 14z",
        0xFFFFFF48,
        0xFFFFFF10,
    ),
];
const NETWORK: &[Layer] = &[
    fill(DISC, 0x5FD8F0FF, 0x1B66D8FF),
    line(
        "M12 2.6v18.8 M2.8 12h18.4 M12 2.6c-6.4 5.4-6.4 13.4 0 18.8 M12 2.6c6.4 5.4 6.4 13.4 0 18.8 M4.4 7.2h15.2 M4.4 16.8h15.2",
        1.0,
        0xFFFFFFB8,
    ),
];
const MEMORY: &[Layer] = &[
    line(
        "M8.5 2.4v19.2 M12 2.4v19.2 M15.5 2.4v19.2 M2.4 8.5h19.2 M2.4 12h19.2 M2.4 15.5h19.2",
        1.5,
        0xC9A24BFF,
    ),
    fill(
        "M7 4.6h10A2.4 2.4 0 0 1 19.4 7v10a2.4 2.4 0 0 1-2.4 2.4H7A2.4 2.4 0 0 1 4.6 17V7A2.4 2.4 0 0 1 7 4.6z",
        0x3FCB8FFF,
        0x0E8A5CFF,
    ),
    fill(
        "M9.6 8.6h4.8a1 1 0 0 1 1 1v4.8a1 1 0 0 1-1 1H9.6a1 1 0 0 1-1-1V9.6a1 1 0 0 1 1-1z",
        0xE9FFF4FF,
        0xB6F0D4FF,
    ),
];
const MANAGER: &[Layer] = &[
    fill(DISC, 0xFFB14AFF, 0xEC5B0FFF),
    line(
        "M12 6.6v7.2 M8.6 10.8l3.4 3.4 3.4-3.4 M8.4 17.2h7.2",
        1.9,
        0xFFFFFFFF,
    ),
];
const SEARCH: &[Layer] = &[
    line("M15.6 15.6l4.8 4.8", 3.6, 0x5B6B82FF),
    fill(
        "M10 2.4a7.6 7.6 0 0 1 0 15.2a7.6 7.6 0 0 1 0-15.2z",
        0x35C6C0FF,
        0x1183A6FF,
    ),
    fill(
        "M10 4.8a5.2 5.2 0 0 1 0 10.4a5.2 5.2 0 0 1 0-10.4z",
        0xE9FCFFFF,
        0xB2E6F5FF,
    ),
];
const TRASH: &[Layer] = &[
    fill(
        "M5 7h14l-1.2 12.7a2.6 2.6 0 0 1-2.6 2.3H8.8a2.6 2.6 0 0 1-2.6-2.3z",
        0xB4C6DAFF,
        0x7088A6FF,
    ),
    line("M9.4 10.6l.4 7.6 M14.6 10.6l-.4 7.6", 1.4, 0xFFFFFFC8),
    line(
        "M9 4.6V4a1.4 1.4 0 0 1 1.4-1.4h3.2A1.4 1.4 0 0 1 15 4v.6",
        1.5,
        0x7088A6FF,
    ),
    line("M4.4 6.2h15.2", 2.3, 0x8CA2BDFF),
];

impl Place {
    fn layers(self) -> &'static [Layer] {
        match self {
            Place::Home => HOME,
            Place::Gallery => GALLERY,
            Place::Folder => FOLDER,
            Place::Desktop => DESKTOP,
            Place::Downloads => DOWNLOADS,
            Place::Documents => DOCUMENTS,
            Place::Pictures => PICTURES,
            Place::Music => MUSIC,
            Place::Videos => VIDEOS,
            Place::Pc => PC,
            Place::Network => NETWORK,
            Place::Memory => MEMORY,
            Place::Manager => MANAGER,
            Place::Search => SEARCH,
            Place::Trash => TRASH,
        }
    }

    /// The same place as a line icon.
    pub fn line(self) -> &'static [El] {
        match self {
            Place::Home => els::HOME,
            Place::Gallery | Place::Pictures => els::IMAGE,
            Place::Folder => els::FOLDER,
            Place::Desktop => els::DESKTOP,
            Place::Downloads | Place::Manager => els::DOWNLOAD,
            Place::Documents => els::DOCUMENT,
            Place::Music => els::MUSIC,
            Place::Videos => els::VIDEO,
            Place::Pc => els::PC,
            Place::Network => els::NETWORK,
            Place::Memory => els::MEMORY,
            Place::Search => els::SEARCH,
            Place::Trash => els::TRASH,
        }
    }

    /// Its tile's colours, top and bottom.
    fn tile(self) -> (u32, u32) {
        match self {
            Place::Home | Place::Manager => (0xFFA94DFF, 0xF2650FFF),
            Place::Folder => (0xFFCB45FF, 0xF09A0CFF),
            Place::Gallery | Place::Pictures => (0x4FD594FF, 0x16975FFF),
            Place::Desktop => (0x9C8CFFFF, 0x5F48E0FF),
            Place::Downloads | Place::Documents | Place::Pc => (0x5FB0FFFF, 0x2468E0FF),
            Place::Music => (0xFF8A7AFF, 0xDB2F74FF),
            Place::Videos => (0xC08BFFFF, 0x7A3BE0FF),
            Place::Network | Place::Search | Place::Memory => (0x40D0C4FF, 0x0E8C99FF),
            Place::Trash => (0xA5B1C0FF, 0x6C7A8CFF),
        }
    }
}

/// The place for one of the user's folders, by its name in Swift.
pub fn user_folder(name: &str) -> Place {
    match name {
        "Desktop" => Place::Desktop,
        "Downloads" => Place::Downloads,
        "Documents" => Place::Documents,
        "Pictures" => Place::Pictures,
        "Music" => Place::Music,
        "Videos" => Place::Videos,
        _ => Place::Folder,
    }
}

type Key = (&'static str, u64, usize);
type Cache = Arc<Mutex<HashMap<Key, egui::TextureHandle>>>;

/// Paint an icon into the square in the middle of `r`, from the cache or
/// from `layers`.
fn picture(p: &Painter, r: Rect, key: (&'static str, u64), layers: impl FnOnce() -> Vec<Layer>) {
    let ctx = p.ctx();
    let ppp = ctx.pixels_per_point();
    let px = (r.width().min(r.height()) * ppp).round().clamp(1.0, 512.0) as usize;
    let cache = ctx.data_mut(|d| {
        d.get_temp_mut_or_default::<Cache>(egui::Id::unique("swift-art"))
            .clone()
    });
    let mut cache = cache.lock().unwrap_or_else(|e| e.into_inner());
    // Many sizes (the zoom was changed): start again.
    if cache.len() > 400 {
        cache.clear();
    }
    let tex = cache.entry((key.0, key.1, px)).or_insert_with(|| {
        let rgba = paint(px, 24.0, &layers());
        let img = egui::ColorImage::from_rgba_premultiplied([px, px], &rgba);
        ctx.load_texture("art", img, egui::TextureOptions::LINEAR)
    });
    // On whole pixels, or the edges blur.
    let side = px as f32 / ppp;
    let min = r.center() - vec2(side, side) / 2.0;
    let min = pos2((min.x * ppp).round() / ppp, (min.y * ppp).round() / ppp);
    p.image(
        tex.id(),
        Rect::from_min_size(min, vec2(side, side)),
        Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)),
        Color32::WHITE,
    );
}

pub fn place(p: &Painter, r: Rect, w: Place) {
    picture(p, r, ("place", w as u64), || w.layers().to_vec());
}

/// The place's line icon in white on a coloured tile.
pub fn tile(p: &Painter, r: Rect, w: Place) {
    tile_with(p, r, w.tile(), w.line());
}

pub fn tile_with(p: &Painter, r: Rect, (a, b): (u32, u32), line: &[El]) {
    let key = (u64::from(a) << 32) | u64::from(b);
    picture(p, r, ("tile", key), || {
        vec![fill(
            "M7.5 1h9A6.5 6.5 0 0 1 23 7.5v9a6.5 6.5 0 0 1-6.5 6.5h-9A6.5 6.5 0 0 1 1 16.5v-9A6.5 6.5 0 0 1 7.5 1z",
            a,
            b,
        )]
    });
    let inner = Rect::from_center_size(r.center(), r.size() * 0.58);
    super::vector::draw(p, inner, line, Color32::WHITE);
}

const PAGE: &str =
    "M4 4.4A2.4 2.4 0 0 1 6.4 2H14l6 6v11.6a2.4 2.4 0 0 1-2.4 2.4H6.4A2.4 2.4 0 0 1 4 19.6z";
const FOLD: &str = "M14 2l6 6h-4.2A1.8 1.8 0 0 1 14 6.2z";

/// What is drawn on a file's page, and the page's colours.
fn sheet(kind: Kind, ext: &str) -> (&'static [Layer], u32, u32) {
    const W: u32 = 0xFFFFFFF5;
    const TEXT: &[Layer] = &[line("M7.8 12h8.4 M7.8 15h8.4 M7.8 18h5", 1.5, W)];
    const CELLS: &[Layer] = &[line(
        "M7.6 11.4h8.8v7H7.6z M7.6 14.9h8.8 M12 11.4v7",
        1.3,
        W,
    )];
    const SLIDE: &[Layer] = &[
        line("M7.4 11.2h9.2v5.8H7.4z", 1.4, W),
        line("M12 17v2", 1.4, W),
    ];
    const PLAY: &[Layer] = &[fill(
        "M9.4 11.3a.8.8 0 0 1 1.2-.7l5.4 3.4a.8.8 0 0 1 0 1.4l-5.4 3.4a.8.8 0 0 1-1.2-.7z",
        W,
        W,
    )];
    const NOTE: &[Layer] = &[
        line("M10.7 17.4v-6l4.8-1.1v5.6", 1.4, W),
        line("M9.6 17.5h.01 M14.4 16h.01", 3.1, W),
    ];
    const HILL: &[Layer] = &[
        fill(
            "M6.8 18.8l3.3-4.6a.9.9 0 0 1 1.4 0l1.8 2.4 1-1.2a.9.9 0 0 1 1.4 0l2 3.4z",
            W,
            W,
        ),
        line("M15 11.4h.01", 2.5, W),
    ];
    const CODE: &[Layer] = &[line(
        "M9.6 11.8L6.9 15l2.7 3.2 M14.4 11.8l2.7 3.2-2.7 3.2",
        1.6,
        W,
    )];
    const NONE: &[Layer] = &[line("M7.8 12h8.4 M7.8 15h8.4 M7.8 18h5", 1.4, 0xFFFFFF90)];
    match kind {
        Kind::Image => (HILL, 0x4FD594FF, 0x159560FF),
        Kind::Video => (PLAY, 0xB88CFFFF, 0x6D35DCFF),
        Kind::Audio => (NOTE, 0xFF8F78FF, 0xD92B74FF),
        Kind::Code => (CODE, 0x45CFC8FF, 0x0D8495FF),
        Kind::Document => match ext {
            "pdf" => (TEXT, 0xFF7468FF, 0xD3241FFF),
            "xls" | "xlsx" | "xlsm" | "csv" | "tsv" | "ods" => (CELLS, 0x4CCB86FF, 0x0F7F49FF),
            "ppt" | "pptx" | "odp" => (SLIDE, 0xFF9D66FF, 0xD1481BFF),
            "txt" | "md" | "log" | "rtf" => (TEXT, 0x93A8C2FF, 0x5B7291FF),
            _ => (TEXT, 0x72BEFFFF, 0x2468E0FF),
        },
        _ => (NONE, 0xB4C0CFFF, 0x8391A5FF),
    }
}

/// A program: a window with a gear-like mark.
const APP: &[Layer] = &[
    fill(
        "M5.2 3.5h13.6A3.2 3.2 0 0 1 22 6.7v10.6a3.2 3.2 0 0 1-3.2 3.2H5.2A3.2 3.2 0 0 1 2 17.3V6.7a3.2 3.2 0 0 1 3.2-3.2z",
        0xF4F7FBFF,
        0xCBD6E4FF,
    ),
    fill(
        "M5.2 3.5h13.6A3.2 3.2 0 0 1 22 6.7v1.8H2V6.7a3.2 3.2 0 0 1 3.2-3.2z",
        0x5FA8FFFF,
        0x2D74E6FF,
    ),
    line("M5.2 6.1h.01 M7.8 6.1h.01", 1.5, 0xFFFFFFE6),
    fill(
        "M12 10.4a4 4 0 0 1 0 8a4 4 0 0 1 0-8z",
        0x5C6F8AFF,
        0x3F506AFF,
    ),
    fill(
        "M12 12.8a1.6 1.6 0 0 1 0 3.2a1.6 1.6 0 0 1 0-3.2z",
        0xF4F7FBFF,
        0xDCE5F0FF,
    ),
];

const PACKAGE: &[Layer] = &[
    fill(
        "M5.4 2.5h13.2A2.4 2.4 0 0 1 21 4.9v14.2a2.4 2.4 0 0 1-2.4 2.4H5.4A2.4 2.4 0 0 1 3 19.1V4.9a2.4 2.4 0 0 1 2.4-2.4z",
        0xFFD469FF,
        0xEB9A17FF,
    ),
    fill("M10.2 2.5h3.6v8h-3.6z", 0xC47A0BFF, 0xB0690AFF),
    line(
        "M11.2 3.6h.7 M12.2 5.3h.7 M11.2 7h.7 M12.2 8.7h.7",
        1.0,
        0xFFF1CCFF,
    ),
    fill(
        "M10.9 9.6h2.2a1.4 1.4 0 0 1 1.4 1.4v2.6a2.5 2.5 0 0 1-5 0V11a1.4 1.4 0 0 1 1.4-1.4z",
        0xFFFFFFFF,
        0xF3E3C2FF,
    ),
    line("M12 13.6h.01", 1.7, 0xB0690AFF),
];

/// Room for the file type's name, below the picture.
fn label(p: &Painter, r: Rect, y: f32, ext: &str, color: Color32) {
    let h = r.width().min(r.height());
    let text: String = ext.chars().take(4).collect::<String>().to_uppercase();
    p.text(
        pos2(r.center().x, r.center().y + h * (y / 24.0 - 0.5)),
        egui::Align2::CENTER_CENTER,
        text,
        super::theme::semibold((h * 0.16).clamp(7.0, 24.0)),
        color,
    );
}

pub fn file(p: &Painter, r: Rect, kind: Kind, ext: &str) {
    if kind == Kind::Executable {
        return picture(p, r, ("app", 0), || APP.to_vec());
    }
    let ext = ext.to_ascii_lowercase();
    let (mark, a, b) = sheet(kind, &ext);
    // Large icons name the file type instead of its lines.
    let named = r.width() >= 34.0 && !ext.is_empty();
    let mark = if named { &[] } else { mark };
    let key = (u64::from(a) << 32) | u64::from(b);
    picture(p, r, (if named { "named" } else { "page" }, key), || {
        let mut l = vec![fill(PAGE, a, b), fill(FOLD, 0xFFFFFFD8, 0xFFFFFF90)];
        l.extend_from_slice(mark);
        l
    });
    if named {
        label(p, r, 16.0, &ext, Color32::WHITE);
    }
}

pub fn archive(p: &Painter, r: Rect, ext: &str) {
    picture(p, r, ("package", 0), || PACKAGE.to_vec());
    if r.width() >= 34.0 && !ext.is_empty() {
        label(p, r, 18.7, ext, Color32::from_rgb(0x5A, 0x34, 0x04));
    }
}

const BOX_TOP: Layer = fill(
    "M2.4 14L4.7 6.6A2.6 2.6 0 0 1 7.2 4.8h9.6a2.6 2.6 0 0 1 2.5 1.8L21.6 14z",
    0xF1F4F8FF,
    0xC3CCD8FF,
);
const BOX: Layer = fill(
    "M4.6 11.8h14.8A2.4 2.4 0 0 1 21.8 14.2v2.6a2.4 2.4 0 0 1-2.4 2.4H4.6a2.4 2.4 0 0 1-2.4-2.4v-2.6a2.4 2.4 0 0 1 2.4-2.4z",
    0xA2AEBEFF,
    0x6D7A8CFF,
);
const SLOT: Layer = line("M5.6 15.5h6.4", 1.4, 0xFFFFFF80);
const DISK: &[Layer] = &[BOX_TOP, BOX, SLOT, line("M18 15.5h.01", 2.2, 0x4BE58BFF)];
const SHARE: &[Layer] = &[
    BOX_TOP,
    BOX,
    SLOT,
    line("M18 15.5h.01", 2.2, 0x62C4FFFF),
    line("M12 19.4v2 M5 21.8h14", 1.7, 0x3D93EAFF),
];
const STICK: &[Layer] = &[
    fill(
        "M8.6 2h6.8a.9.9 0 0 1 .9.9V9H7.7V2.9A.9.9 0 0 1 8.6 2z",
        0xE6EBF1FF,
        0xB2BDCBFF,
    ),
    line("M10.4 5h.01 M13.6 5h.01", 1.7, 0x5F6C7DFF),
    fill(
        "M7.4 8h9.2A1.9 1.9 0 0 1 18.5 9.9v8.9a3.2 3.2 0 0 1-3.2 3.2H8.7a3.2 3.2 0 0 1-3.2-3.2V9.9A1.9 1.9 0 0 1 7.4 8z",
        0xFFB357FF,
        0xE5650FFF,
    ),
    line("M12 12v5.6", 1.7, 0xFFFFFFE0),
];
const OPTICAL: &[Layer] = &[
    fill(DISC, 0xE3E9F5FF, 0x8FA2CCFF),
    fill("M12 12L5 4.9A10 10 0 0 1 12 2z", 0xFFFFFFA0, 0xFFFFFF30),
    fill("M12 12l7 7.1A10 10 0 0 1 12 22z", 0xFFFFFF30, 0xFFFFFFA0),
    fill("M12 8a4 4 0 0 1 0 8a4 4 0 0 1 0-8z", 0x7C8FB8FF, 0x64769FFF),
    fill(
        "M12 10.2a1.8 1.8 0 0 1 0 3.6a1.8 1.8 0 0 1 0-3.6z",
        0xF7F9FDFF,
        0xF7F9FDFF,
    ),
];
const PHONE: &[Layer] = &[
    fill(
        "M8.6 1.5h6.8A2.8 2.8 0 0 1 18.2 4.3v15.4a2.8 2.8 0 0 1-2.8 2.8H8.6a2.8 2.8 0 0 1-2.8-2.8V4.3A2.8 2.8 0 0 1 8.6 1.5z",
        0x6C7788FF,
        0x3A424FFF,
    ),
    fill(
        "M8.7 3h6.6a1.4 1.4 0 0 1 1.4 1.4v15.2a1.4 1.4 0 0 1-1.4 1.4H8.7a1.4 1.4 0 0 1-1.4-1.4V4.4A1.4 1.4 0 0 1 8.7 3z",
        0x6CC4FFFF,
        0x7A54F0FF,
    ),
    line("M10.6 19.2h2.8", 1.1, 0xFFFFFFE0),
];
const CLOUD: &[Layer] = &[
    fill(
        "M9.4 5.2a6 6 0 0 1 5.6 3.9A5.4 5.4 0 0 1 16 19.6H6.6A4.8 4.8 0 0 1 5 10.3a5 5 0 0 1 4.4-5.1z",
        0xA6DBFFFF,
        0x4FA3F5FF,
    ),
    fill(
        "M15.8 9.2a5.2 5.2 0 0 1 1.4 10.2H9a4.6 4.6 0 0 1-.6-9.1 6 6 0 0 1 7.4-1.1z",
        0x6CBCFFFF,
        0x1F6FE0FF,
    ),
];
/// Google Drive: the three-colour triangle.
const GOOGLE: &[Layer] = &[
    fill("M8.3 3.2l3.8 6.6-6.5 11.2-3.8-6.6z", 0x1FB765FF, 0x0C9F50FF),
    fill("M8.3 3.2h7.4l6.5 11.2h-7.5z", 0xFFD54AFF, 0xFBBC05FF),
    fill("M9.5 14.4h12.7L18.4 21H5.7z", 0x5C9CFFFF, 0x2F74E8FF),
];

pub fn drive(p: &Painter, r: Rect, kind: DriveKind, google: bool) {
    let (name, layers) = match kind {
        _ if google => ("google", GOOGLE),
        DriveKind::Phone => ("phone", PHONE),
        DriveKind::Network => ("share", SHARE),
        DriveKind::Removable => ("stick", STICK),
        DriveKind::Optical => ("optical", OPTICAL),
        DriveKind::Cloud => ("cloud", CLOUD),
        _ => ("disk", DISK),
    };
    picture(p, r, (name, 0), || layers.to_vec());
}

/// A drive in the other icon styles.
pub fn drive_line(kind: DriveKind) -> &'static [El] {
    match kind {
        DriveKind::Phone => els::PHONE,
        DriveKind::Removable => els::USB,
        DriveKind::Cloud => els::CLOUD,
        DriveKind::Optical => els::DISC,
        _ => els::DRIVE,
    }
}

pub fn drive_tile(p: &Painter, r: Rect, kind: DriveKind) {
    let c = match kind {
        DriveKind::Removable => (0xFFA94DFF, 0xE5650FFF),
        DriveKind::Cloud | DriveKind::Phone => (0x6CBCFFFF, 0x1F6FE0FF),
        _ => (0x98A6B8FF, 0x5E6C80FF),
    };
    tile_with(p, r, c, drive_line(kind));
}
