//! Backgrounds of icons ("plates") and of the pages of instances ("banners").
//!
//! A color becomes a small field of blocks in its shades, as if they were lit from above. A
//! texture of the game is laid out like a wall. Banners dissolve towards the left, so text stays
//! readable.

use std::fmt::Write as _;
use std::io::Cursor;

use image::{ImageFormat, Rgba, RgbaImage, imageops};

pub type Rgb = [u8; 3];

/// Tint without any better idea.
const FALLBACK_TINT: Rgb = [0x18, 0x9C, 0xC4];
/// Deep blue-black that colors are mixed into, so icons and text stand out on top.
const SHADE: Rgb = [0x0C, 0x14, 0x20];

/// Pixels of a block. GPUI draws SVGs at twice this size and keeps them in memory.
const CELL: u32 = 16;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Backdrop {
    Plate,
    Banner,
}

impl Backdrop {
    /// Blocks next to and above each other.
    fn cells(self) -> (u32, u32) {
        match self {
            Self::Plate => (8, 6),
            Self::Banner => (40, 10),
        }
    }

    /// How solid the picture is at a place between left (0) and right (1).
    fn density(self, x: f32) -> f32 {
        match self {
            Self::Plate => 1.0,
            Self::Banner => ((x - 0.30) / 0.70).clamp(0.0, 1.0),
        }
    }
}

/// Color of the logo of a mod loader.
pub fn logo_tint(icon_key: &str) -> Rgb {
    match icon_key {
        "fabricmc" => [0xC6, 0xAE, 0x86],
        "neoforged" => [0xDE, 0x78, 0x2C],
        "forge" => [0x5A, 0x7C, 0xA8],
        "quiltmc" => [0x9A, 0x5F, 0xD8],
        "liteloader" => [0x4F, 0xA3, 0xD9],
        _ => FALLBACK_TINT,
    }
}

/// Typical color of a picture, but bright. Strong colors count more than gray ones.
pub fn picture_tint(picture: &[u8]) -> Rgb {
    let Ok(picture) = image::load_from_memory(picture) else {
        return FALLBACK_TINT;
    };
    let (mut sum, mut weights) = ([0.0f32; 3], 0.0);
    for Rgba([r, g, b, alpha]) in picture.thumbnail(32, 32).into_rgba8().pixels() {
        let (low, high) = (*r.min(g).min(b), *r.max(g).max(b));
        let weight = f32::from(*alpha) * (8.0 + f32::from(high - low));
        weights += weight;
        for (sum, color) in sum.iter_mut().zip([r, g, b]) {
            *sum += f32::from(*color) * weight;
        }
    }
    if weights == 0.0 {
        return FALLBACK_TINT;
    }
    let brightest = sum.into_iter().fold(1.0, f32::max);
    sum.map(|color| (color / brightest * 200.0) as u8)
}

fn mix(from: Rgb, to: Rgb, amount: f32) -> Rgb {
    let amount = amount.clamp(0.0, 1.0);
    std::array::from_fn(|i| {
        let (a, b) = (f32::from(from[i]), f32::from(to[i]));
        (a + (b - a) * amount).round() as u8
    })
}

/// Stable pseudo-random value in `0.0..1.0` for one cell (FNV-1a over color and position).
fn noise(tint: Rgb, x: u32, y: u32) -> f32 {
    let mut hash: u32 = 0x811C_9DC5;
    for byte in tint.into_iter().chain(x.to_le_bytes()).chain(y.to_le_bytes()) {
        hash = (hash ^ u32::from(byte)).wrapping_mul(0x0100_0193);
    }
    hash ^= hash >> 15;
    hash = hash.wrapping_mul(0x2C1B_3C6D);
    hash ^= hash >> 12;
    (hash % 1024) as f32 / 1024.0
}

/// Blocks in the shades of one color, as SVG.
pub fn colored(kind: Backdrop, tint: Rgb) -> String {
    let (columns, rows) = kind.cells();
    let mut svg = format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{}\" height=\"{}\" \
         viewBox=\"0 0 {columns} {rows}\" shape-rendering=\"crispEdges\">",
        columns * CELL,
        rows * CELL,
    );
    for (y, x) in (0..rows).flat_map(|y| (0..columns).map(move |x| (y, x))) {
        let density = kind.density(x as f32 / (columns - 1) as f32);
        // Single blocks are missing where the banner begins.
        if noise(tint, x + 97, y + 31) > density * 1.25 {
            continue;
        }
        let shade = noise(tint, x, y);
        let light = 0.10 * (1.0 - y as f32 / rows as f32);
        let [r, g, b] = mix(SHADE, tint, 0.26 + light + 0.16 * shade);
        let opacity = density.powf(0.6);
        let _ = write!(
            svg,
            "<rect x=\"{x}\" y=\"{y}\" width=\"1\" height=\"1\" \
             fill=\"#{r:02X}{g:02X}{b:02X}\" fill-opacity=\"{opacity:.2}\"/>"
        );
    }
    svg.push_str("</svg>");
    svg
}

/// A wall of one of the game's textures, as PNG.
pub fn textured(kind: Backdrop, texture: &[u8]) -> Option<Vec<u8>> {
    let texture = image::load_from_memory(texture).ok()?.into_rgba8();
    let (columns, rows) = kind.cells();
    let (width, height) = (columns * 8, rows * 8);
    let wall = RgbaImage::from_fn(width, height, |x, y| {
        let Rgba([r, g, b, _]) = *texture.get_pixel(x % texture.width(), y % texture.height());
        let density = kind.density(x as f32 / width as f32);
        let [r, g, b] = mix(SHADE, [r, g, b], 0.62 - 0.12 * y as f32 / height as f32);
        Rgba([r, g, b, (density.powf(0.8) * 255.0) as u8])
    });
    let wall = imageops::resize(&wall, width * 4, height * 4, imageops::FilterType::Nearest);
    let mut png = Cursor::new(Vec::new());
    wall.write_to(&mut png, ImageFormat::Png).ok()?;
    Some(png.into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plates_are_solid_and_banners_leave_the_text_side_empty() {
        let plate = colored(Backdrop::Plate, [0, 200, 90]);
        assert_eq!(plate, colored(Backdrop::Plate, [0, 200, 90]));
        assert_eq!(plate.matches("<rect").count(), 48);
        let banner = colored(Backdrop::Banner, [0, 200, 90]);
        assert!(!banner.contains("x=\"11\"") && banner.contains("x=\"39\""));
    }

    #[test]
    fn textures_become_walls_and_pictures_give_their_color() {
        let mut png = Cursor::new(Vec::new());
        let texture = RgbaImage::from_fn(16, 16, |x, _| match x {
            0..4 => Rgba([0, 0, 0, 0]),
            4..8 => Rgba([90, 90, 90, 255]),
            _ => Rgba([200, 40, 40, 255]),
        });
        texture.write_to(&mut png, ImageFormat::Png).expect("png");
        let png = png.into_inner();
        let [r, g, b] = picture_tint(&png);
        assert!(r > 180 && g < 60 && b < 60, "{r} {g} {b}");
        assert_eq!(picture_tint(b"no picture"), FALLBACK_TINT);

        let wall = textured(Backdrop::Banner, &png).expect("wall");
        let wall = image::load_from_memory(&wall).expect("png").into_rgba8();
        assert_eq!(wall.get_pixel(0, 0).0[3], 0);
        assert!(wall.get_pixel(wall.width() - 1, 0).0[3] > 240);
    }
}
