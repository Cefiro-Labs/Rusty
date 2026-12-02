//! Curated 5-stop Oklab gradients with 20 procedural texture effects
//! (hatching, flow lines, film grain, digits, ring halftone, engraving,
//! triangle dots, LED matrix, hex dots, fluted glass, wave lines, contour bands,
//! ASCII, braille, mezzotint, diamond dots, Bayer dither, pixel dither,
//! CRT scanlines, and 45° halftone), rendered into cached GPU `RenderImage`s.

use std::collections::HashMap;
use std::f32::consts::FRAC_1_SQRT_2;
use std::sync::{Arc, LazyLock, Mutex};

use alacritty_terminal::vte::ansi::Rgb;
use gpui::RenderImage;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum Direction {
    #[default]
    Vertical,
    Diagonal,
    Horizontal,
}

impl Direction {
    pub const ALL: [(Direction, &'static str); 3] = [
        (Direction::Vertical, "Vertical"),
        (Direction::Diagonal, "Diagonal"),
        (Direction::Horizontal, "Horizontal"),
    ];
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Effect {
    Hatching,
    FlowLines,
    FilmGrain,
    Digits,
    RingHalftone,
    Engraving,
    TriangleDots,
    LedMatrix,
    HexDots,
    FlutedGlass,
    WaveLines,
    ContourBands,
    Ascii,
    Braille,
    Mezzotint,
    DiamondDots,
    BayerDither,
    PixelDither,
    CrtScanlines,
    Halftone,
}

pub struct GradientPreset {
    pub id: &'static str,
    pub index: u8,
    pub name: &'static str,
    pub effect: Effect,
    pub effect_label: &'static str,
    pub param_label: &'static str,
    /// Five color stops at 0%, 25%, 50%, 75%, 100%.
    pub stops: [Rgb; 5],
}

const fn hex(v: u32) -> Rgb {
    Rgb {
        r: (v >> 16) as u8,
        g: (v >> 8) as u8,
        b: v as u8,
    }
}

pub const GRADIENTS: &[GradientPreset] = &[
    GradientPreset {
        id: "indigo-hour",
        index: 1,
        name: "Indigo hour",
        effect: Effect::Hatching,
        effect_label: "hatching",
        param_label: "11 px",
        stops: [hex(0x23284E), hex(0x403C6E), hex(0x826897), hex(0xDCA39E), hex(0xF4C99E)],
    },
    GradientPreset {
        id: "cedar-smoke",
        index: 2,
        name: "Cedar smoke",
        effect: Effect::FlowLines,
        effect_label: "flow lines",
        param_label: "12 px",
        stops: [hex(0x1E1A17), hex(0x3A312A), hex(0x685C50), hex(0xA09486), hex(0xCEC6B9)],
    },
    GradientPreset {
        id: "moon-haze",
        index: 3,
        name: "Moon haze",
        effect: Effect::FilmGrain,
        effect_label: "film grain",
        param_label: "5% lightness",
        stops: [hex(0x3A404E), hex(0xA19E99), hex(0xE1D8C7), hex(0x747883), hex(0x222836)],
    },
    GradientPreset {
        id: "kyoto-dusk",
        index: 4,
        name: "Kyoto dusk",
        effect: Effect::Digits,
        effect_label: "digits",
        param_label: "16 px",
        stops: [hex(0x0B1634), hex(0x1E3C6E), hex(0x8294A8), hex(0xEBAF7F), hex(0xE76C27)],
    },
    GradientPreset {
        id: "harbor-dawn",
        index: 5,
        name: "Harbor dawn",
        effect: Effect::RingHalftone,
        effect_label: "ring halftone",
        param_label: "13 px",
        stops: [hex(0x0F1A30), hex(0x253952), hex(0x61687C), hex(0xB18886), hex(0xD9AB9E)],
    },
    GradientPreset {
        id: "moss-light",
        index: 6,
        name: "Moss light",
        effect: Effect::Engraving,
        effect_label: "engraving",
        param_label: "3 × 9 px",
        stops: [hex(0xDFE3D4), hex(0xA7B79B), hex(0x5E765E), hex(0x223225), hex(0x080D09)],
    },
    GradientPreset {
        id: "yuzu-grove",
        index: 7,
        name: "Yuzu grove",
        effect: Effect::TriangleDots,
        effect_label: "triangle dots",
        param_label: "18 px",
        stops: [hex(0xF3EFD2), hex(0xE8DEA1), hex(0xCEC76F), hex(0x99A455), hex(0x5C6E3C)],
    },
    GradientPreset {
        id: "aurora-field",
        index: 8,
        name: "Aurora field",
        effect: Effect::LedMatrix,
        effect_label: "LED matrix",
        param_label: "13 px",
        stops: [hex(0x89AEDB), hex(0x9AC79E), hex(0x487F48), hex(0x0F271A), hex(0x060807)],
    },
    GradientPreset {
        id: "sage-horizon",
        index: 9,
        name: "Sage horizon",
        effect: Effect::HexDots,
        effect_label: "hex dots",
        param_label: "13 px",
        stops: [hex(0x0E1A32), hex(0x2B4872), hex(0x7CA0C4), hex(0x9DBB87), hex(0x6F9558)],
    },
    GradientPreset {
        id: "kelp-forest",
        index: 10,
        name: "Kelp forest",
        effect: Effect::FlutedGlass,
        effect_label: "fluted glass",
        param_label: "14 px",
        stops: [hex(0x08130F), hex(0x15342F), hex(0x52664D), hex(0xA5A46E), hex(0xE3D8A3)],
    },
    GradientPreset {
        id: "low-tide",
        index: 11,
        name: "Low tide",
        effect: Effect::WaveLines,
        effect_label: "wave lines",
        param_label: "14 px",
        stops: [hex(0xC9D5C7), hex(0x87B1AD), hex(0x3D767D), hex(0x173D4A), hex(0x091A24)],
    },
    GradientPreset {
        id: "fuji-morning",
        index: 12,
        name: "Fuji morning",
        effect: Effect::ContourBands,
        effect_label: "contour bands",
        param_label: "5.5% lightness",
        stops: [hex(0xF4EAE1), hex(0xECC8B8), hex(0xC0B6BE), hex(0x7A89A8), hex(0x3E4F7A)],
    },
    GradientPreset {
        id: "snow-country",
        index: 13,
        name: "Snow country",
        effect: Effect::Ascii,
        effect_label: "ascii",
        param_label: ".:-=+*#%@",
        stops: [hex(0xD6D9DE), hex(0xC6CDD5), hex(0x9BA2AC), hex(0x595F6B), hex(0x252932)],
    },
    GradientPreset {
        id: "lantern-dusk",
        index: 14,
        name: "Lantern dusk",
        effect: Effect::Braille,
        effect_label: "braille",
        param_label: "7 px",
        stops: [hex(0x28334F), hex(0x65637A), hex(0xC1AC99), hex(0xBEA6A4), hex(0x8F939E)],
    },
    GradientPreset {
        id: "tottori-dunes",
        index: 15,
        name: "Tottori dunes",
        effect: Effect::Mezzotint,
        effect_label: "mezzotint",
        param_label: "4 px",
        stops: [hex(0x1A2B49), hex(0x486285), hex(0xB2B4AF), hex(0xCDA371), hex(0xA8733F)],
    },
    GradientPreset {
        id: "autumn-ridge",
        index: 16,
        name: "Autumn ridge",
        effect: Effect::DiamondDots,
        effect_label: "diamond dots",
        param_label: "13 px",
        stops: [hex(0x24150E), hex(0x5D2E1C), hex(0xA45630), hex(0xD38D5C), hex(0xEAC18C)],
    },
    GradientPreset {
        id: "persimmon-haze",
        index: 17,
        name: "Persimmon haze",
        effect: Effect::BayerDither,
        effect_label: "Bayer dither",
        param_label: "8×8 · 5 px",
        stops: [hex(0xC3CCD3), hex(0xD3BFB8), hex(0xE0A690), hex(0xE28157), hex(0xD55530)],
    },
    GradientPreset {
        id: "plum-ember",
        index: 18,
        name: "Plum ember",
        effect: Effect::PixelDither,
        effect_label: "pixel dither",
        param_label: "10 px",
        stops: [hex(0x290E15), hex(0x8F302A), hex(0xBC866C), hex(0x8CBBC3), hex(0xD9D3DD)],
    },
    GradientPreset {
        id: "shrine-gate",
        index: 19,
        name: "Shrine gate",
        effect: Effect::CrtScanlines,
        effect_label: "CRT scanlines",
        param_label: "18 px triad",
        stops: [hex(0x10121E), hex(0x2D1827), hex(0x7C2D31), hex(0xC57B72), hex(0xE2D3CE)],
    },
    GradientPreset {
        id: "red-horizon",
        index: 20,
        name: "Red horizon",
        effect: Effect::Halftone,
        effect_label: "halftone",
        param_label: "14 px · 45°",
        stops: [hex(0x0B0B0B), hex(0x7A2721), hex(0xD7585F), hex(0xEEB0BD), hex(0xC2C7CD)],
    },
];

pub fn by_id(id: &str) -> Option<&'static GradientPreset> {
    if id.is_empty() {
        return None;
    }
    GRADIENTS.iter().find(|g| g.id == id)
}

// ---- Perceptual Oklab color math ----------------------------------------------

#[derive(Clone, Copy)]
struct Lab {
    l: f32,
    a: f32,
    b: f32,
}

#[inline]
fn srgb_to_linear(u: u8) -> f32 {
    let x = (u as f32) / 255.0;
    if x <= 0.04045 {
        x / 12.92
    } else {
        ((x + 0.055) / 1.055).powf(2.4)
    }
}

#[inline]
fn linear_to_srgb(x: f32) -> u8 {
    let x = x.clamp(0.0, 1.0);
    let s = if x <= 0.0031308 {
        12.92 * x
    } else {
        1.055 * x.powf(1.0 / 2.4) - 0.055
    };
    (s.clamp(0.0, 1.0) * 255.0).round() as u8
}

#[inline]
fn rgb_to_oklab(c: Rgb) -> Lab {
    let r = srgb_to_linear(c.r);
    let g = srgb_to_linear(c.g);
    let b = srgb_to_linear(c.b);
    let l = (0.41222147 * r + 0.53633255 * g + 0.05144599 * b).cbrt();
    let m = (0.2119035 * r + 0.6806995 * g + 0.10739696 * b).cbrt();
    let s = (0.08830246 * r + 0.28171884 * g + 0.6299787 * b).cbrt();
    Lab {
        l: 0.21045426 * l + 0.7936178 * m - 0.004072047 * s,
        a: 1.9779985 * l - 2.4285922 * m + 0.4505937 * s,
        b: 0.025904037 * l + 0.78277177 * m - 0.80867577 * s,
    }
}

#[inline]
fn oklab_to_rgb(c: Lab) -> Rgb {
    let l_ = c.l + 0.39633778 * c.a + 0.21580376 * c.b;
    let m_ = c.l - 0.105561346 * c.a - 0.06385417 * c.b;
    let s_ = c.l - 0.08948418 * c.a - 1.2914855 * c.b;
    let l = l_ * l_ * l_;
    let m = m_ * m_ * m_;
    let s = s_ * s_ * s_;
    Rgb {
        r: linear_to_srgb(4.0767417 * l - 3.3077116 * m + 0.23096994 * s),
        g: linear_to_srgb(-1.268438 * l + 2.6097574 * m - 0.34131938 * s),
        b: linear_to_srgb(-0.0041960863 * l - 0.7034186 * m + 1.7076147 * s),
    }
}

#[inline]
fn sample_lab(stops: &[Lab; 5], t: f32) -> Lab {
    let t = t.clamp(0.0, 1.0) * 4.0;
    let i = (t.floor() as usize).min(3);
    let f = t - i as f32;
    let a = stops[i];
    let b = stops[i + 1];
    Lab {
        l: a.l + (b.l - a.l) * f,
        a: a.a + (b.a - a.a) * f,
        b: a.b + (b.b - a.b) * f,
    }
}

/// Sample a 5-stop gradient perceptually in Oklab space (`t` in `0.0..=1.0`).
#[cfg(test)]
pub fn sample_oklab(stops: &[Rgb; 5], t: f32) -> Rgb {
    let labs = stops.map(rgb_to_oklab);
    oklab_to_rgb(sample_lab(&labs, t))
}

// ---- Deterministic noise, Bayer matrix, and compact 5×7 glyph bitmaps ---------

#[inline]
fn hash2(x: i32, y: i32) -> f32 {
    let mut n = (x.wrapping_mul(374_761_393))
        .wrapping_add(y.wrapping_mul(668_265_263)) as u32;
    n = (n ^ (n >> 13)).wrapping_mul(1_274_126_177);
    n ^= n >> 16;
    (n as f32) / (u32::MAX as f32)
}

#[inline]
fn smoothstep(edge0: f32, edge1: f32, x: f32) -> f32 {
    let t = ((x - edge0) / (edge1 - edge0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Standard 8×8 Bayer threshold matrix (0..64).
const BAYER8: [u8; 64] = [
    0, 32, 8, 40, 2, 34, 10, 42,
    48, 16, 56, 24, 50, 18, 58, 26,
    12, 44, 4, 36, 14, 46, 6, 38,
    60, 28, 52, 20, 62, 30, 54, 22,
    3, 35, 11, 43, 1, 33, 9, 41,
    51, 19, 59, 27, 49, 17, 57, 25,
    15, 47, 7, 39, 13, 45, 5, 37,
    63, 31, 55, 23, 61, 29, 53, 21,
];

/// Compact 5×7 bitmaps for digits `0..=9` (each row uses the low 5 bits, MSB left).
const DIGITS_5X7: [[u8; 7]; 10] = [
    [0b01110, 0b10001, 0b10011, 0b10101, 0b11001, 0b10001, 0b01110], // 0
    [0b00100, 0b01100, 0b00100, 0b00100, 0b00100, 0b00100, 0b01110], // 1
    [0b01110, 0b10001, 0b00001, 0b00110, 0b01000, 0b10000, 0b11111], // 2
    [0b11110, 0b00001, 0b00001, 0b01110, 0b00001, 0b00001, 0b11110], // 3
    [0b00010, 0b00110, 0b01010, 0b10010, 0b11111, 0b00010, 0b00010], // 4
    [0b11111, 0b10000, 0b11110, 0b00001, 0b00001, 0b10001, 0b01110], // 5
    [0b01110, 0b10000, 0b11110, 0b10001, 0b10001, 0b10001, 0b01110], // 6
    [0b11111, 0b00001, 0b00010, 0b00100, 0b01000, 0b01000, 0b01000], // 7
    [0b01110, 0b10001, 0b10001, 0b01110, 0b10001, 0b10001, 0b01110], // 8
    [0b01110, 0b10001, 0b10001, 0b01111, 0b00001, 0b00010, 0b01100], // 9
];

/// Compact 5×7 bitmaps for ASCII density ramp: ` .:-=+*#%@`.
const ASCII_5X7: [[u8; 7]; 10] = [
    [0b00000, 0b00000, 0b00000, 0b00000, 0b00000, 0b00000, 0b00000], // ' '
    [0b00000, 0b00000, 0b00000, 0b00000, 0b00000, 0b00100, 0b00100], // '.'
    [0b00000, 0b00100, 0b00100, 0b00000, 0b00100, 0b00100, 0b00000], // ':'
    [0b00000, 0b00000, 0b00000, 0b01110, 0b00000, 0b00000, 0b00000], // '-'
    [0b00000, 0b00000, 0b11111, 0b00000, 0b11111, 0b00000, 0b00000], // '='
    [0b00000, 0b00100, 0b00100, 0b11111, 0b00100, 0b00100, 0b00000], // '+'
    [0b00000, 0b10101, 0b01110, 0b11111, 0b01110, 0b10101, 0b00000], // '*'
    [0b01010, 0b01010, 0b11111, 0b01010, 0b11111, 0b01010, 0b01010], // '#'
    [0b11001, 0b11010, 0b00100, 0b00100, 0b01011, 0b10011, 0b00000], // '%'
    [0b01110, 0b10001, 0b10111, 0b10101, 0b10110, 0b10000, 0b01111], // '@'
];

#[inline]
fn glyph_bit(glyph: &[u8; 7], gx: i32, gy: i32) -> bool {
    if !(0..5).contains(&gx) || !(0..7).contains(&gy) {
        return false;
    }
    (glyph[gy as usize] >> (4 - gx)) & 1 != 0
}

#[inline]
fn gradient_t(x: f32, y: f32, w: f32, h: f32, dir: Direction) -> f32 {
    let u = (x / w.max(1.0)).clamp(0.0, 1.0);
    let v = (y / h.max(1.0)).clamp(0.0, 1.0);
    match dir {
        Direction::Vertical => v,
        Direction::Horizontal => u,
        Direction::Diagonal => (0.55 * v + 0.45 * u).clamp(0.0, 1.0),
    }
}

#[derive(Clone, Copy)]
struct ShadeCtx<'a> {
    w: f32,
    h: f32,
    scale: f32,
    dir: Direction,
    effect: Option<Effect>,
    labs: &'a [Lab; 5],
}

/// Evaluate one pixel of a textured gradient in Oklab -> RGB.
#[inline]
fn shade_pixel(x: f32, y: f32, ctx: &ShadeCtx<'_>) -> Rgb {
    let (w, h, scale, dir, labs) = (ctx.w, ctx.h, ctx.scale, ctx.dir, ctx.labs);
    let t = gradient_t(x, y, w, h, dir);
    let base = sample_lab(labs, t);
    let Some(eff) = ctx.effect else {
        return oklab_to_rgb(base);
    };

    // Scale coordinates so thumbnails preserve visible texture density while full canvases
    // match the exact pixel pitches specified on the 20 cards.
    let sx = x / scale;
    let sy = y / scale;

    let mut lab = base;
    match eff {
        Effect::Hatching => {
            // 45° diagonal parallel hatch lines, 11 px period.
            let period = 11.0;
            let phase = (sx + sy).rem_euclid(period) / period;
            let dist = (phase - 0.5).abs();
            let line = 1.0 - smoothstep(0.11, 0.22, dist);
            let delta = if lab.l > 0.55 { -0.075 } else { 0.085 };
            lab.l = (lab.l + line * delta).clamp(0.0, 1.0);
        }
        Effect::FlowLines => {
            // Organic gently undulating horizontal flow lines, 12 px spacing.
            let spacing = 12.0;
            let warp = 3.2 * (sx * 0.022 + sy * 0.008).sin() + 1.6 * (sx * 0.053 - sy * 0.015).cos();
            let phase = (sy + warp).rem_euclid(spacing) / spacing;
            let dist = (phase - 0.5).abs();
            let stroke = 1.0 - smoothstep(0.05, 0.14, dist);
            let lift = 0.065 + 0.065 * lab.l;
            lab.l = (lab.l + stroke * lift).clamp(0.0, 1.0);
        }
        Effect::FilmGrain => {
            // Tactile ±5% lightness micro-grain.
            let n = (hash2(x as i32, y as i32) - 0.5) * 0.10;
            lab.l = (lab.l + n).clamp(0.0, 1.0);
        }
        Effect::Digits => {
            // 16 px cell grid with crisp 5×7 numerals 0-9.
            let cell = 16.0;
            let cx = (sx / cell).floor() as i32;
            let cy = (sy / cell).floor() as i32;
            let lx = sx - (cx as f32) * cell;
            let ly = sy - (cy as f32) * cell;
            let gx = ((lx - 3.0) / 2.0).floor() as i32;
            let gy = ((ly - 1.0) / 2.0).floor() as i32;
            let digit = ((hash2(cx, cy) * 10.0) as usize).min(9);
            if glyph_bit(&DIGITS_5X7[digit], gx, gy) {
                let delta = if lab.l > 0.62 { -0.10 } else { 0.12 };
                lab.l = (lab.l + delta).clamp(0.0, 1.0);
            }
        }
        Effect::RingHalftone => {
            // Concentric hollow ring dots on a 13 px grid.
            let cell = 13.0;
            let lx = sx.rem_euclid(cell) - cell * 0.5;
            let ly = sy.rem_euclid(cell) - cell * 0.5;
            let r = (lx * lx + ly * ly).sqrt();
            let ring_r = 2.4 + 2.3 * lab.l;
            let ring = 1.0 - smoothstep(0.55, 1.35, (r - ring_r).abs());
            let delta = if lab.l > 0.65 { -0.09 } else { 0.11 };
            lab.l = (lab.l + ring * delta).clamp(0.0, 1.0);
        }
        Effect::Engraving => {
            // 3-layer banknote engraving at 9 px pitch engaging progressively in shadows.
            let p = 9.0;
            let l1 = 1.0 - smoothstep(0.10, 0.22, ((sx + sy).rem_euclid(p) / p - 0.5).abs());
            let l2 = 1.0 - smoothstep(0.10, 0.22, ((sx - sy).rem_euclid(p) / p - 0.5).abs());
            let l3 = 1.0 - smoothstep(0.09, 0.20, ((sx * 0.5 + sy).rem_euclid(p) / p - 0.5).abs());
            let w1 = smoothstep(0.95, 0.55, lab.l);
            let w2 = smoothstep(0.68, 0.28, lab.l);
            let w3 = smoothstep(0.42, 0.10, lab.l);
            let ink = (l1 * w1).max(l2 * w2).max(l3 * w3);
            let delta = if lab.l > 0.30 { -0.095 } else { 0.065 };
            lab.l = (lab.l + ink * delta).clamp(0.0, 1.0);
        }
        Effect::TriangleDots => {
            // Equilateral triangles tiled on an 18 px grid.
            let cell = 18.0;
            let row = (sy / cell).floor() as i32;
            let ox = if row & 1 != 0 { cell * 0.5 } else { 0.0 };
            let lx = (sx + ox).rem_euclid(cell) / cell - 0.5;
            let ly = sy.rem_euclid(cell) / cell - 0.5;
            let rad = 0.20 + 0.24 * (1.0 - lab.l * 0.55);
            // Signed distance to upright equilateral triangle centered at origin.
            let k = 1.7320508_f32;
            let px = lx.abs() - rad;
            let py = ly + rad / k;
            let inside = py < rad * 1.1 && (px * k + py) < rad * 0.85 && py > -rad * 0.65;
            if inside {
                let delta = if lab.l > 0.5 { -0.085 } else { 0.08 };
                lab.l = (lab.l + delta).clamp(0.0, 1.0);
            }
        }
        Effect::LedMatrix => {
            // Glowing circular LED pixels on a 13 px pitch with recessed dark bezel.
            let pitch = 13.0;
            let lx = sx.rem_euclid(pitch) - pitch * 0.5;
            let ly = sy.rem_euclid(pitch) - pitch * 0.5;
            let r = (lx * lx + ly * ly).sqrt();
            let core = 1.0 - smoothstep(2.4, 4.6, r);
            let bezel = smoothstep(4.2, 5.8, r);
            lab.l = (lab.l + core * 0.11 - bezel * 0.085).clamp(0.0, 1.0);
        }
        Effect::HexDots => {
            // Honeycomb-packed circular dots at 13 px pitch.
            let pitch = 13.0;
            let row_h = pitch * 0.8660254;
            let row = (sy / row_h).floor() as i32;
            let ox = if row & 1 != 0 { pitch * 0.5 } else { 0.0 };
            let lx = (sx + ox).rem_euclid(pitch) - pitch * 0.5;
            let ly = sy.rem_euclid(row_h) - row_h * 0.5;
            let r = (lx * lx + ly * ly).sqrt();
            let dot_r = 2.6 + 2.1 * lab.l;
            let dot = 1.0 - smoothstep(dot_r - 0.8, dot_r + 0.7, r);
            let delta = if lab.l > 0.55 { 0.085 } else { 0.11 };
            lab.l = (lab.l + dot * delta - (1.0 - dot) * 0.045).clamp(0.0, 1.0);
        }
        Effect::FlutedGlass => {
            // Vertical architectural fluted/reeded glass ribs every 14 px.
            let rib = 14.0;
            let phase = sx.rem_euclid(rib) / rib; // 0..1 across one glass reed
            // Subtle optical refraction offset along the gradient axis.
            let refract = (phase * std::f32::consts::TAU).sin() * 0.018;
            lab = sample_lab(labs, t + refract);
            // Specular flute highlight on one flank, gentle shadow trough at rib seam.
            let flute = (phase * std::f32::consts::TAU).cos();
            let seam = 1.0 - smoothstep(0.0, 0.12, phase.min(1.0 - phase));
            lab.l = (lab.l + flute * 0.042 - seam * 0.055).clamp(0.0, 1.0);
        }
        Effect::WaveLines => {
            // Horizontal ocean-contour wave strokes every 14 px.
            let pitch = 14.0;
            let wave = 2.8 * (sx * 0.032 + sy * 0.012).sin() + 1.4 * (sx * 0.071).cos();
            let phase = (sy + wave).rem_euclid(pitch) / pitch;
            let dist = (phase - 0.5).abs();
            let stroke = 1.0 - smoothstep(0.05, 0.13, dist);
            let lift = 0.07 + 0.08 * lab.l;
            lab.l = (lab.l + stroke * lift).clamp(0.0, 1.0);
        }
        Effect::ContourBands => {
            // Topographic elevation bands (5.5% lightness step) with delicate luminous ridge lines.
            let step = 0.055;
            let elev = t + 0.035 * (sx * 0.011).sin() + 0.018 * (sx * 0.023 + sy * 0.006).cos();
            let band_pos = (elev / step).clamp(0.0, 18.0);
            let snapped_t = (band_pos.floor() * step).clamp(0.0, 1.0);
            lab = sample_lab(labs, snapped_t);
            let frac = band_pos.fract();
            let ridge = 1.0 - smoothstep(0.0, 0.07, frac.min(1.0 - frac));
            lab.l = (lab.l + ridge * 0.13).clamp(0.0, 1.0);
        }
        Effect::Ascii => {
            // Classic 10-character ASCII density ramp ` .:-=+*#%@`.
            let cw = 10.0;
            let ch = 14.0;
            let cx = (sx / cw).floor() as i32;
            let cy = (sy / ch).floor() as i32;
            let lx = sx - (cx as f32) * cw;
            let ly = sy - (cy as f32) * ch;
            let gx = (lx / 2.0).floor() as i32;
            let gy = (ly / 2.0).floor() as i32;
            let ct = gradient_t((cx as f32 + 0.5) * cw * scale, (cy as f32 + 0.5) * ch * scale, w, h, dir);
            let cl = sample_lab(labs, ct).l;
            let idx = ((cl * 9.99).clamp(0.0, 9.0)) as usize;
            if glyph_bit(&ASCII_5X7[idx], gx, gy) {
                let delta = if lab.l > 0.58 { 0.11 } else { 0.13 };
                lab.l = (lab.l + delta).clamp(0.0, 1.0);
            }
        }
        Effect::Braille => {
            // 2×4 Braille dot cells on a 7 px dot pitch.
            let pitch = 7.0;
            let dot_x = (sx / pitch).floor() as i32;
            let dot_y = (sy / pitch).floor() as i32;
            let lx = sx - (dot_x as f32 + 0.5) * pitch;
            let ly = sy - (dot_y as f32 + 0.5) * pitch;
            // Subtle spacing between 2×4 cells.
            let in_cell_x = (dot_x.rem_euclid(3)) < 2;
            let in_cell_y = (dot_y.rem_euclid(5)) < 4;
            if in_cell_x && in_cell_y {
                let r = (lx * lx + ly * ly).sqrt();
                let dot = 1.0 - smoothstep(1.3, 2.2, r);
                let density = smoothstep(0.18, 0.85, lab.l);
                let active = hash2(dot_x, dot_y) < (0.25 + 0.72 * density);
                if active {
                    lab.l = (lab.l + dot * 0.11).clamp(0.0, 1.0);
                }
            }
        }
        Effect::Mezzotint => {
            // Organic clustered 4 px copperplate mezzotint stipple grain.
            let g = 4.0;
            let gx = (sx / g).floor() as i32;
            let gy = (sy / g).floor() as i32;
            let n1 = hash2(gx, gy);
            let n2 = hash2(gx + 17, gy - 31);
            let fine = hash2((sx / 2.0).floor() as i32, (sy / 2.0).floor() as i32);
            let fleck = if n1 > 0.72 && fine > 0.42 {
                0.085
            } else if n2 < 0.24 && fine < 0.58 {
                -0.07
            } else {
                (fine - 0.5) * 0.035
            };
            lab.l = (lab.l + fleck).clamp(0.0, 1.0);
        }
        Effect::DiamondDots => {
            // Manhattan-distance diamond halftone dots on a 13 px grid.
            let cell = 13.0;
            let lx = (sx.rem_euclid(cell) - cell * 0.5).abs();
            let ly = (sy.rem_euclid(cell) - cell * 0.5).abs();
            let d = lx + ly;
            let rad = 2.6 + 2.8 * lab.l;
            let dot = 1.0 - smoothstep(rad - 0.8, rad + 0.8, d);
            lab.l = (lab.l + dot * 0.10 - (1.0 - dot) * 0.035).clamp(0.0, 1.0);
        }
        Effect::BayerDither => {
            // Ordered 8×8 Bayer dither at 5 px blocks snapping between adjacent stops.
            let blk = 5.0;
            let bx = (sx / blk).floor() as i32;
            let by = (sy / blk).floor() as i32;
            let threshold = (BAYER8[(by.rem_euclid(8) * 8 + bx.rem_euclid(8)) as usize] as f32 + 0.5) / 64.0;
            let steps = 8.0;
            let qt = ((t * steps + (threshold - 0.5)).floor() / steps).clamp(0.0, 1.0);
            lab = sample_lab(labs, qt);
        }
        Effect::PixelDither => {
            // Bold 10 px mosaic pixel-dither grid with subtle checkered quantization.
            let cell = 10.0;
            let cx = (sx / cell).floor() as i32;
            let cy = (sy / cell).floor() as i32;
            let lx = sx - (cx as f32) * cell;
            let ly = sy - (cy as f32) * cell;
            let ct = gradient_t(
                (cx as f32 + 0.5) * cell * scale,
                (cy as f32 + 0.5) * cell * scale,
                w,
                h,
                dir,
            );
            let jitter = (hash2(cx, cy) - 0.5) * 0.085;
            lab = sample_lab(labs, (ct + jitter).clamp(0.0, 1.0));
            // Crisp 1 px cell edge shading.
            let edge = lx < 1.0 || ly < 1.0;
            if edge {
                lab.l = (lab.l - 0.045).clamp(0.0, 1.0);
            }
        }
        Effect::CrtScanlines => {
            // Authentic 18 px RGB phosphor triads + staggered horizontal scanline aperture.
            let triad = 18.0;
            let col = (sx / triad).floor() as i32;
            let sub = (sx.rem_euclid(triad) / (triad / 3.0)).floor() as i32; // 0=R, 1=G, 2=B
            let stagger = if col & 1 != 0 { 4.5 } else { 0.0 };
            let scan_p = 9.0;
            let scan_f = (sy + stagger).rem_euclid(scan_p) / scan_p;
            let scan_gap = smoothstep(0.76, 0.94, scan_f);
            let rgb = oklab_to_rgb(lab);
            let boost = 1.08 - scan_gap * 0.36;
            let (mr, mg, mb) = match sub {
                0 => (1.14, 0.92, 0.90),
                1 => (0.92, 1.12, 0.92),
                _ => (0.90, 0.94, 1.15),
            };
            return Rgb {
                r: ((rgb.r as f32) * mr * boost).clamp(0.0, 255.0) as u8,
                g: ((rgb.g as f32) * mg * boost).clamp(0.0, 255.0) as u8,
                b: ((rgb.b as f32) * mb * boost).clamp(0.0, 255.0) as u8,
            };
        }
        Effect::Halftone => {
            // Classic print-screen circular halftone rotated 45° at 14 px pitch.
            let pitch = 14.0;
            let rx = (sx + sy) * FRAC_1_SQRT_2;
            let ry = (sy - sx) * FRAC_1_SQRT_2;
            let lx = rx.rem_euclid(pitch) - pitch * 0.5;
            let ly = ry.rem_euclid(pitch) - pitch * 0.5;
            let r = (lx * lx + ly * ly).sqrt();
            let dot_r = 2.0 + 3.6 * (1.0 - lab.l * 0.55);
            let dot = 1.0 - smoothstep(dot_r - 0.8, dot_r + 0.8, r);
            let delta = if lab.l > 0.45 { -0.095 } else { 0.095 };
            lab.l = (lab.l + dot * delta).clamp(0.0, 1.0);
        }
    }
    oklab_to_rgb(lab)
}

/// Rendering parameters for generating a BGRA gradient texture.
#[derive(Clone, Copy)]
pub struct RenderSpec {
    pub w: u32,
    pub h: u32,
    pub scale: f32,
    pub dir: Direction,
    pub with_effect: bool,
    pub base_bg: Rgb,
    pub intensity: f32,
}

/// Render a gradient BGRA buffer (`w * h * 4` bytes, top-down) blended over `base_bg` at `intensity`.
pub fn render_bgra(preset: &GradientPreset, spec: RenderSpec) -> Vec<u8> {
    let labs = preset.stops.map(rgb_to_oklab);
    let ctx = ShadeCtx {
        w: spec.w as f32,
        h: spec.h as f32,
        scale: spec.scale,
        dir: spec.dir,
        effect: spec.with_effect.then_some(preset.effect),
        labs: &labs,
    };
    let alpha = spec.intensity.clamp(0.0, 1.0);
    let inv = 1.0 - alpha;
    let br = spec.base_bg.r as f32;
    let bg = spec.base_bg.g as f32;
    let bb = spec.base_bg.b as f32;

    let mut out = vec![0u8; (spec.w as usize) * (spec.h as usize) * 4];
    for yi in 0..spec.h {
        let y = yi as f32;
        let row = (yi as usize) * (spec.w as usize) * 4;
        for xi in 0..spec.w {
            let c = shade_pixel(xi as f32, y, &ctx);
            let r = (br * inv + (c.r as f32) * alpha).round() as u8;
            let g = (bg * inv + (c.g as f32) * alpha).round() as u8;
            let b = (bb * inv + (c.b as f32) * alpha).round() as u8;
            let idx = row + (xi as usize) * 4;
            // GPUI RenderImage on macOS expects BGRA byte order.
            out[idx] = b;
            out[idx + 1] = g;
            out[idx + 2] = r;
            out[idx + 3] = 255;
        }
    }
    out
}

fn to_render_image(w: u32, h: u32, bgra: Vec<u8>) -> Option<Arc<RenderImage>> {
    let buf = image::RgbaImage::from_raw(w, h, bgra)?;
    Some(Arc::new(RenderImage::new(vec![image::Frame::new(buf)])))
}

// ---- Bounded GPU image caches -------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct ThumbKey {
    id: &'static str,
    with_effect: bool,
    dir: Direction,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct CanvasKey {
    id: &'static str,
    with_effect: bool,
    dir: Direction,
    intensity_pct: u8,
    base: (u8, u8, u8),
    w: u32,
    h: u32,
}

static THUMB_CACHE: LazyLock<Mutex<HashMap<ThumbKey, Arc<RenderImage>>>> = LazyLock::new(|| Mutex::new(HashMap::new()));
static CANVAS_CACHE: LazyLock<Mutex<HashMap<CanvasKey, Arc<RenderImage>>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

/// Cached `168 × 96` thumbnail for the Settings gradient gallery.
pub fn thumbnail(preset: &'static GradientPreset, dir: Direction, with_effect: bool) -> Option<Arc<RenderImage>> {
    let key = ThumbKey {
        id: preset.id,
        with_effect,
        dir,
    };
    if let Some(img) = THUMB_CACHE.lock().unwrap_or_else(|e| e.into_inner()).get(&key).cloned() {
        return Some(img);
    }
    let (w, h) = (168u32, 96u32);
    // Slightly tighter texture scale on thumbnails so every pattern reads crisply at card size.
    let bgra = render_bgra(
        preset,
        RenderSpec {
            w,
            h,
            scale: 0.55,
            dir,
            with_effect,
            base_bg: preset.stops[0],
            intensity: 1.0,
        },
    );
    let img = to_render_image(w, h, bgra)?;
    let mut cache = THUMB_CACHE.lock().unwrap_or_else(|e| e.into_inner());
    if cache.len() > 64 {
        cache.clear();
    }
    cache.insert(key, img.clone());
    Some(img)
}

/// Cached full-canvas procedural texture (bucketed to 64 px steps so window resizing stays silky smooth).
pub fn canvas_image(
    preset: &'static GradientPreset,
    width_px: f32,
    height_px: f32,
    dir: Direction,
    with_effect: bool,
    base_bg: Rgb,
    intensity: f32,
) -> Option<Arc<RenderImage>> {
    let bucket = |v: f32, max: u32| -> u32 { (((v.max(64.0) / 64.0).ceil() as u32) * 64).clamp(64, max) };
    let w = bucket(width_px, 1152);
    let h = bucket(height_px, 768);
    let intensity_pct = (intensity.clamp(0.0, 1.0) * 100.0).round() as u8;
    let key = CanvasKey {
        id: preset.id,
        with_effect,
        dir,
        intensity_pct,
        base: (base_bg.r, base_bg.g, base_bg.b),
        w,
        h,
    };
    if let Some(img) = CANVAS_CACHE.lock().unwrap_or_else(|e| e.into_inner()).get(&key).cloned() {
        return Some(img);
    }
    let bgra = render_bgra(
        preset,
        RenderSpec {
            w,
            h,
            scale: 1.0,
            dir,
            with_effect,
            base_bg,
            intensity: (intensity_pct as f32) / 100.0,
        },
    );
    let img = to_render_image(w, h, bgra)?;
    let mut cache = CANVAS_CACHE.lock().unwrap_or_else(|e| e.into_inner());
    if cache.len() >= 6 {
        cache.clear();
    }
    cache.insert(key, img.clone());
    Some(img)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn twenty_unique_presets_and_effects() {
        assert_eq!(GRADIENTS.len(), 20);
        let ids: HashSet<&str> = GRADIENTS.iter().map(|g| g.id).collect();
        let effects: HashSet<Effect> = GRADIENTS.iter().map(|g| g.effect).collect();
        assert_eq!(ids.len(), 20);
        assert_eq!(effects.len(), 20);
        for (i, g) in GRADIENTS.iter().enumerate() {
            assert_eq!(g.index as usize, i + 1);
            assert!(by_id(g.id).is_some());
        }
    }

    #[test]
    fn oklab_endpoints_match_stops() {
        let stops = GRADIENTS[0].stops;
        let first = sample_oklab(&stops, 0.0);
        let last = sample_oklab(&stops, 1.0);
        assert!((first.r as i16 - stops[0].r as i16).abs() <= 1);
        assert!((first.g as i16 - stops[0].g as i16).abs() <= 1);
        assert!((first.b as i16 - stops[0].b as i16).abs() <= 1);
        assert!((last.r as i16 - stops[4].r as i16).abs() <= 1);
        assert!((last.g as i16 - stops[4].g as i16).abs() <= 1);
        assert!((last.b as i16 - stops[4].b as i16).abs() <= 1);
    }

    #[test]
    fn all_twenty_effects_render_valid_bgra() {
        let bg = Rgb { r: 17, g: 18, b: 20 };
        for g in GRADIENTS {
            let buf = render_bgra(
                g,
                RenderSpec {
                    w: 32,
                    h: 32,
                    scale: 1.0,
                    dir: Direction::Vertical,
                    with_effect: true,
                    base_bg: bg,
                    intensity: 1.0,
                },
            );
            assert_eq!(buf.len(), 32 * 32 * 4);
            assert!(buf.iter().skip(3).step_by(4).all(|&a| a == 255));
            // Blended at 0% must match theme background exactly.
            let zero = render_bgra(
                g,
                RenderSpec {
                    w: 8,
                    h: 8,
                    scale: 1.0,
                    dir: Direction::Diagonal,
                    with_effect: true,
                    base_bg: bg,
                    intensity: 0.0,
                },
            );
            assert_eq!(&zero[0..4], &[bg.b, bg.g, bg.r, 255]);
        }
    }
}
