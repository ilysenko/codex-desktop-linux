//! The picture the model sees, and the sharper one `inspect` gives, as
//! macOS sizes them.
//!
//! The display's native pixels are scaled to `edge: 1024` (the longer side
//! at most 1024, never up), and then, as production macOS does
//! (`usesSkydiveV1`), fitted to the server's tile budget: at most 768
//! tiles of 32 px, and a picture that came out smaller than 0.41 of the
//! display's points is grown toward that within the budget. The inspect
//! picture is 0.78 of the display's points within 2048 tiles; when it is no
//! larger than the picture on both sides there is none. Sizes are even and
//! keep the display's shape; nothing is letterboxed or padded.
//!
//! The model's coordinates are picture pixels. They map onto the shared
//! output by its logical size, which is all the hands and the overlay
//! need: `to_points`.

/// The tile the server cuts pictures into.
const TILE: u32 = 32;
/// The longest side of the picture before the tile fit.
const EDGE: f64 = 1024.0;
/// The picture's tile budget.
const PICTURE_TILES: u32 = 768;
/// The inspect picture's tile budget.
const INSPECT_TILES: u32 = 2048;
/// A picture smaller than this share of the display's points is grown.
const LEAST_SHARE: f64 = 0.41;
/// The inspect picture's share of the display's points.
const INSPECT_SHARE: f64 = 0.78;
/// The text size macOS states in the context, in desktop points.
const TEXT_POINTS: f64 = 20.0;

/// The shared display: its native pixels and its logical size (points),
/// both upright (as the stream delivers it).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Display {
    pub pixels: (u32, u32),
    pub points: (f64, f64),
}

/// The sizes of one display's pictures.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Picture {
    pub display: Display,
    /// What the model sees.
    pub size: (u32, u32),
    /// What `inspect` sends, where it is larger than `size`.
    pub inspect: Option<(u32, u32)>,
}

/// Tiles of 32 px a size takes (fractions cut off first, as macOS does).
fn tiles((w, h): (f64, f64)) -> u32 {
    (w.max(0.0) as u32).div_ceil(TILE) * (h.max(0.0) as u32).div_ceil(TILE)
}

/// Half away from zero, as Swift's `rounded()`.
fn round(value: f64) -> f64 {
    value.round()
}

/// The largest even size of the display's shape within `budget` tiles and
/// within the display (macOS's tile fit): the best scale over every grid
/// of columns and rows the budget allows.
fn fit((w, h): (u32, u32), budget: u32) -> (u32, u32) {
    if budget == 0 || w < 2 || h < 2 {
        return (0, 0);
    }
    let (fw, fh) = (w as f64, h as f64);
    let mut best = 0.0f64;
    for columns in 1..=budget.min(255) {
        let rows = (budget / columns).min(255);
        let scale = (TILE as f64 * columns as f64 / fw).min(TILE as f64 * rows as f64 / fh);
        best = best.max(scale);
    }
    let side = |native: f64| ((native * 0.5).floor().min(round(native * best * 0.5)) * 2.0) as u32;
    (side(fw), side(fh))
}

impl Picture {
    pub fn of(display: Display) -> Self {
        let (nw, nh) = (display.pixels.0.max(2), display.pixels.1.max(2));
        let (pw, ph) = (display.points.0.max(1.0), display.points.1.max(1.0));
        let (fw, fh) = (nw as f64, nh as f64);
        let scale = (EDGE / fw.max(fh)).min(1.0);
        let edge = |native: f64| ((((native * scale) as u32) / 2) * 2).max(2);
        let mut size = (edge(fw), edge(fh));
        if tiles((size.0 as f64, size.1 as f64)) > PICTURE_TILES {
            size = fit((nw, nh), PICTURE_TILES);
        } else if (size.0 as f64) < pw * LEAST_SHARE || (size.1 as f64) < ph * LEAST_SHARE {
            let target = |points: f64, native: f64| {
                2.0 * round(points * LEAST_SHARE * 0.5).min((native * 0.5).floor())
            };
            let budget = tiles((target(pw, fw), target(ph, fh))).min(PICTURE_TILES);
            let grown = fit((nw, nh), budget);
            if size.0 <= grown.0 && size.1 <= grown.1 {
                size = grown;
            }
        }
        let target = |native: f64, points: f64| {
            2.0 * (native * 0.5)
                .floor()
                .min((points * INSPECT_SHARE * 0.5).floor())
        };
        let budget = tiles((target(fw, pw), target(fh, ph))).min(INSPECT_TILES);
        let inspect = fit((nw, nh), budget);
        let inspect = (inspect.0 > size.0 && inspect.1 > size.1).then_some(inspect);
        Self {
            display,
            size,
            inspect,
        }
    }

    /// Display points per picture pixel, across and down.
    pub fn scale(&self) -> (f64, f64) {
        (
            self.display.points.0 / self.size.0 as f64,
            self.display.points.1 / self.size.1 as f64,
        )
    }

    /// A point of the picture on the display, in points from its top-left
    /// corner.
    pub fn to_points(&self, (x, y): (f64, f64)) -> (f64, f64) {
        let (sx, sy) = self.scale();
        (x * sx, y * sy)
    }

    /// A point of the display (points from its top-left) in the picture.
    #[cfg(test)]
    fn of_points(&self, (x, y): (f64, f64)) -> (f64, f64) {
        let (sx, sy) = self.scale();
        (x / sx, y / sy)
    }

    /// 20 desktop points in picture pixels, to a tenth, within 1 to 256:
    /// the context's `Default text1 SIZE`.
    pub fn text_size(&self) -> f64 {
        let size = TEXT_POINTS * self.size.0 as f64 / self.display.points.0.max(1.0);
        ((size * 10.0).round() / 10.0).clamp(1.0, 256.0)
    }

    /// The first line of the context, macOS's words.
    pub fn header(&self) -> String {
        let (w, h) = self.size;
        match self.inspect {
            Some((iw, ih)) => format!("Screen {w}×{h}, inspect {iw}×{ih}."),
            None => format!("Screen: {w} x {h}. Coordinates are pixels in the image."),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn picture(pixels: (u32, u32), scale: f64) -> Picture {
        Picture::of(Display {
            pixels,
            points: (pixels.0 as f64 / scale, pixels.1 as f64 / scale),
        })
    }

    /// macOS's sizes, from the decompile and the dynamic run.
    #[test]
    fn pictures_are_sized_as_macos_sizes_them() {
        for (pixels, scale, size, inspect) in [
            ((2880, 1800), 2.0, (1024, 640), Some((1126, 704))),
            ((1920, 1080), 1.0, (1024, 576), Some((1504, 846))),
            ((2560, 1440), 1.0, (1056, 594), Some((1920, 1080))),
            ((3440, 1440), 1.0, (1344, 562), Some((2216, 928))),
            ((1280, 1024), 1.0, (960, 768), Some((1000, 800))),
            ((1080, 1920), 1.0, (576, 1024), Some((846, 1504))),
            ((3024, 1964), 2.0, (1024, 664), Some((1182, 768))),
            ((2560, 1440), 1.5, (1024, 576), Some((1344, 756))),
            ((2560, 1600), 2.0, (1024, 640), None),
            ((3456, 2234), 2.0, (1024, 660), Some((1376, 890))),
            ((3840, 2160), 1.0, (1152, 648), Some((1920, 1080))),
            ((5120, 2880), 2.0, (1056, 594), Some((1920, 1080))),
            ((1920, 1200), 1.0, (1024, 640), Some((1504, 940))),
            ((1024, 1024), 1.0, (864, 864), None),
        ] {
            let picture = picture(pixels, scale);
            assert_eq!(
                (picture.size, picture.inspect),
                (size, inspect),
                "{pixels:?}@{scale}"
            );
        }
    }

    #[test]
    fn the_header_and_text_size_are_macos_numbers() {
        let mac = picture((2880, 1800), 2.0);
        assert_eq!(mac.header(), "Screen 1024×640, inspect 1126×704.");
        assert_eq!(
            picture((1024, 768), 1.0).header(),
            "Screen: 1024 x 768. Coordinates are pixels in the image."
        );
        assert_eq!(mac.text_size(), 14.2);
        // niri at 1.5: 20 points of 1706.7 in 1024 pixels.
        assert_eq!(picture((2560, 1440), 1.5).text_size(), 12.0);
    }

    #[test]
    fn picture_pixels_map_onto_the_display_by_its_points() {
        let niri = picture((2560, 1440), 1.5);
        let (x, y) = niri.to_points((512.0, 288.0));
        assert!((x - 853.333).abs() < 0.01 && (y - 480.0).abs() < 0.01);
        let back = niri.of_points((x, y));
        assert!((back.0 - 512.0).abs() < 1e-9 && (back.1 - 288.0).abs() < 1e-9);
        // A 3840x2160 monitor at 1.5: the picture's far corner is the
        // output's, whatever the rounding of the picture's size.
        let desk = picture((3840, 2160), 1.5);
        assert_eq!(
            desk.to_points((desk.size.0 as f64, desk.size.1 as f64)),
            (2560.0, 1440.0)
        );
        // A portrait display maps each axis by its own scale.
        let portrait = picture((1080, 1920), 1.0);
        let (x, y) = portrait.to_points((288.0, 512.0));
        assert!(
            (x - 540.0).abs() < 1e-9 && (y - 960.0).abs() < 1e-9,
            "{x}, {y}"
        );
    }
}
