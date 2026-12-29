//! Built-in wallpapers and custom images.

use crate::model::Wallpaper;
use image::{Rgba, RgbaImage, imageops};

struct Scene {
    name: &'static str,
    sky: u32,
    sun: u32,
    hills: [u32; 3],
}

/// Drawn in any size. The numbers are in saved settings: never change the order, add new pictures at the end.
const SCENES: [Scene; 4] = [
    Scene { name: "Coast", sky: 0xCFE0E6, sun: 0xF7F3E4, hills: [0x8FB4BF, 0x4F8493, 0x2B5966] },
    Scene { name: "Dunes", sky: 0xF0D9BE, sun: 0xFBF1DF, hills: [0xDDAA7A, 0xBC7B4D, 0x8A5233] },
    Scene { name: "Night", sky: 0x1B2740, sun: 0xE9E4CF, hills: [0x2B3D5E, 0x22314D, 0x141D30] },
    Scene { name: "Plain", sky: 0xDDE2E7, sun: 0xDDE2E7, hills: [0xDDE2E7; 3] },
];

/// Rendered for this program, 3840 × 2160. Their numbers follow those of `SCENES`.
struct Picture {
    name: &'static str,
    file: &'static [u8],
    /// 240 × 150, so that the start does not have to wait for the large one.
    small: &'static [u8],
}

macro_rules! picture {
    ($name:literal, $file:literal) => {
        Picture {
            name: $name,
            file: include_bytes!(concat!("../assets/wallpapers/", $file, ".jpg")),
            small: include_bytes!(concat!("../assets/wallpapers/", $file, "-small.png")),
        }
    };
}

const PICTURES: [Picture; 4] = [picture!("Flow", "flow"), picture!("Ember", "ember"), picture!("Clay", "clay"), picture!("Deep", "deep")];

/// The built-in wallpapers in the order in which they are offered.
pub const OFFERED: [usize; 8] = [4, 5, 6, 7, 0, 1, 2, 3];
/// For somebody who has not chosen one yet.
pub const FIRST: usize = 4;

pub fn count() -> usize {
    SCENES.len() + PICTURES.len()
}

/// A picture, or else one of the `SCENES`; other numbers come from damaged settings.
fn picture(i: usize) -> Option<&'static Picture> {
    PICTURES.get((i % count()).checked_sub(SCENES.len())?)
}

pub fn name(i: usize) -> &'static str {
    picture(i).map_or(SCENES[i % SCENES.len()].name, |p| p.name)
}

/// Small picture to choose a built-in wallpaper by.
pub fn small(i: usize) -> RgbaImage {
    match picture(i) {
        Some(p) => image::load_from_memory(p.small).expect("built-in picture").to_rgba8(),
        None => scene(i, 240, 150),
    }
}

/// Do names of icons need a shadow to be easy to read on it?
pub fn lively(wp: &Wallpaper) -> bool {
    match wp {
        Wallpaper::BuiltIn(i) => picture(*i).is_some(),
        Wallpaper::File(_) => true,
    }
}

fn rgb(c: u32) -> [f32; 3] {
    [(c >> 16 & 255) as f32, (c >> 8 & 255) as f32, (c & 255) as f32]
}

fn mix(a: [f32; 3], b: [f32; 3], t: f32) -> [f32; 3] {
    let t = t.clamp(0.0, 1.0);
    [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t, a[2] + (b[2] - a[2]) * t]
}

fn hill(layer: usize, u: f32) -> f32 {
    let s = |f: f32, p: f32| (u * std::f32::consts::TAU * f + p).sin();
    match layer {
        0 => 0.585 + 0.045 * s(0.85, 2.9) - 0.035 * s(1.4, 0.4),
        1 => 0.735 + 0.040 * s(0.75, 3.6) - 0.018 * s(1.7, 1.2),
        _ => 0.880 + 0.032 * s(0.80, 4.0) - 0.012 * s(1.9, 2.0),
    }
}

fn scene(i: usize, w: u32, h: u32) -> RgbaImage {
    let s = &SCENES[i % SCENES.len()];
    let (wf, hf) = (w as f32, h as f32);
    let lines: Vec<[f32; 3]> =
        (0..w).map(|x| [0, 1, 2].map(|l| hill(l, x as f32 / wf) * hf)).collect();
    let (sx, sy, sr) = (wf * 0.77, hf * 0.33, hf * 0.13);
    let (sky, sun, hills) = (rgb(s.sky), rgb(s.sun), s.hills.map(rgb));
    RgbaImage::from_fn(w, h, |x, y| {
        let (xf, yf) = (x as f32 + 0.5, y as f32 + 0.5);
        let d = ((xf - sx).powi(2) + (yf - sy).powi(2)).sqrt();
        let mut c = mix(sky, sun, sr - d + 0.5);
        for (l, col) in hills.iter().enumerate() {
            c = mix(c, *col, yf - lines[x as usize][l] + 0.5);
        }
        Rgba([c[0].round() as u8, c[1].round() as u8, c[2].round() as u8, 255])
    })
}

/// Fills the area and crops what sticks out.
pub fn cover(img: &RgbaImage, w: u32, h: u32) -> RgbaImage {
    let k = (w as f32 / img.width() as f32).max(h as f32 / img.height() as f32);
    let cw = ((w as f32 / k).round() as u32).clamp(1, img.width());
    let ch = ((h as f32 / k).round() as u32).clamp(1, img.height());
    let part = imageops::crop_imm(img, (img.width() - cw) / 2, (img.height() - ch) / 2, cw, ch);
    let mut out = imageops::resize(&part.to_image(), w, h, imageops::FilterType::Triangle);
    for p in out.pixels_mut() {
        p.0[3] = 255;
    }
    out
}

#[cfg(test)]
fn render(wp: &Wallpaper, w: u32, h: u32) -> Result<RgbaImage, String> {
    Ok(render_all(wp, &[(w, h)])?.remove(0))
}

/// The same wallpaper in several sizes; the file is read only once.
pub fn render_all(wp: &Wallpaper, sizes: &[(u32, u32)]) -> Result<Vec<RgbaImage>, String> {
    match wp {
        Wallpaper::BuiltIn(i) => Ok(match picture(*i) {
            Some(p) => {
                let img = image::load_from_memory(p.file).expect("built-in picture").to_rgba8();
                sizes.iter().map(|&(w, h)| cover(&img, w, h)).collect()
            }
            None => sizes.iter().map(|&(w, h)| scene(*i, w, h)).collect(),
        }),
        Wallpaper::File(path) => {
            let img = image::ImageReader::open(path)
                .and_then(|r| r.with_guessed_format())
                .map_err(|e| format!("Cannot open image: {e}"))?
                .decode()
                .map_err(|e| format!("Image format is not supported: {e}"))?;
            let img = img.to_rgba8();
            Ok(sizes.iter().map(|&(w, h)| cover(&img, w, h)).collect())
        }
    }
}

/// Soft, darker version of a wallpaper that surrounds the display in other formats.
pub fn backdrop(img: &RgbaImage, w: u32, h: u32) -> RgbaImage {
    // Shrinking and enlarging blurs at almost no cost.
    let mut small = cover(img, 12, (12 * h / w).max(1));
    for p in small.pixels_mut() {
        for c in &mut p.0[..3] {
            *c = (*c as u32 * 3 / 5) as u8;
        }
    }
    imageops::resize(&small, w, h, imageops::FilterType::CatmullRom)
}

/// Is the icon area (top left) bright enough for dark text?
pub fn wants_dark_labels(img: &RgbaImage) -> bool {
    let (w, h) = (img.width() / 5, img.height() * 3 / 5);
    let (mut sum, mut n) = (0.0f64, 0.0f64);
    for y in (0..h).step_by(8) {
        for x in (0..w).step_by(8) {
            let p = img.get_pixel(x, y).0;
            sum += 0.2126 * p[0] as f64 + 0.7152 * p[1] as f64 + 0.0722 * p[2] as f64;
            n += 1.0;
        }
    }
    n > 0.0 && sum / n > 150.0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cover_fills_exact_size() {
        let src = RgbaImage::from_pixel(333, 901, Rgba([9, 9, 9, 10]));
        let out = cover(&src, 640, 360);
        assert_eq!(out.dimensions(), (640, 360));
        assert!(out.pixels().all(|p| p.0[3] == 255));
    }

    #[test]
    fn label_contrast() {
        for (name, dark) in [("Coast", true), ("Night", false), ("Flow", true), ("Ember", false), ("Clay", true), ("Deep", false)] {
            let i = (0..count()).find(|&i| super::name(i) == name).unwrap();
            assert_eq!(wants_dark_labels(&render(&Wallpaper::BuiltIn(i), 640, 360).unwrap()), dark, "{name}");
        }
    }

    #[test]
    fn built_in_wallpapers_keep_their_number_and_all_are_offered() {
        // As saved by version 1.8.0.
        assert_eq!([0, 1, 2, 3].map(name), ["Coast", "Dunes", "Night", "Plain"]);
        assert_eq!([4, 5, 6, 7].map(name), ["Flow", "Ember", "Clay", "Deep"]);
        let mut offered = OFFERED;
        offered.sort();
        assert_eq!(offered.to_vec(), (0..count()).collect::<Vec<_>>());
        for i in 0..count() {
            assert_eq!(small(i).dimensions(), (240, 150));
            // The small one shows the same as the large one.
            let large = render(&Wallpaper::BuiltIn(i), 240, 150).unwrap();
            let apart = small(i).pixels().zip(large.pixels()).map(|(a, b)| a.0[1].abs_diff(b.0[1]) as u32).sum::<u32>() / (240 * 150);
            assert!(apart < 6, "{}: {apart}", name(i));
        }
        assert_eq!(render(&Wallpaper::BuiltIn(99), 64, 36).unwrap().dimensions(), (64, 36));
    }
}
