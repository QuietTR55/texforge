//! Brush alphas: grayscale stamps that shape each dab. White paints, black doesn't.

use anyhow::{Context, Result};
use std::path::Path;

/// A square 8-bit grayscale stamp.
#[derive(Clone, Debug, PartialEq)]
pub struct BrushAlpha {
    pub name: String,
    pub size: u32,
    pub pixels: Vec<u8>,
}

pub const BUILTIN: [&str; 4] = ["Square", "Spatter", "Grunge", "Scratches"];

/// Largest stamp side kept after loading; bigger images are downscaled.
const MAX_SIZE: u32 = 512;
const SIZE: u32 = 256;

impl BrushAlpha {
    /// Loads any image the `image` crate reads, converted to luminance, center-cropped to a
    /// square and scaled down to at most 512 px.
    pub fn load(path: &Path) -> Result<BrushAlpha> {
        let img = image::open(path).with_context(|| format!("reading {}", path.display()))?;
        let (w, h) = (img.width(), img.height());
        let side = w.min(h);
        let img = img.crop_imm((w - side) / 2, (h - side) / 2, side, side);
        let img = if side > MAX_SIZE { img.resize_exact(MAX_SIZE, MAX_SIZE, image::imageops::FilterType::Triangle) } else { img };
        let luma = img.to_luma8();
        let name = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| "Image".into());
        Ok(BrushAlpha { name, size: luma.width(), pixels: luma.into_raw() })
    }

    pub fn builtin(name: &str) -> Option<BrushAlpha> {
        let n = SIZE as usize;
        let mut rng = Rng(0x9E37_79B9_7F4A_7C15);
        let px: Vec<u8> = match name {
            "Square" => (0..n * n)
                .map(|i| {
                    let (x, y) = ((i % n) as f32 / n as f32 * 2.0 - 1.0, (i / n) as f32 / n as f32 * 2.0 - 1.0);
                    let d = x.abs().max(y.abs());
                    to_u8(1.0 - smooth(0.85, 0.98, d))
                })
                .collect(),
            "Spatter" => {
                let mut v = vec![0.0f32; n * n];
                for _ in 0..90 {
                    // Bigger drops near the center, small ones further out.
                    let ang = rng.unit() * std::f32::consts::TAU;
                    let dist = rng.unit().sqrt() * 0.85;
                    let (cx, cy) = (0.5 + ang.cos() * dist * 0.5, 0.5 + ang.sin() * dist * 0.5);
                    let r = (0.012 + rng.unit() * 0.06) * (1.0 - dist * 0.8);
                    stamp_disc(&mut v, n, cx, cy, r);
                }
                v.into_iter().map(to_u8).collect()
            }
            "Grunge" => (0..n * n)
                .map(|i| {
                    let (x, y) = ((i % n) as f32 / n as f32, (i / n) as f32 / n as f32);
                    let r = ((x - 0.5).powi(2) + (y - 0.5).powi(2)).sqrt() * 2.0;
                    let f = fbm(x * 6.0, y * 6.0);
                    to_u8(smooth(0.45, 0.6, f) * (1.0 - smooth(0.7, 1.0, r)))
                })
                .collect(),
            "Scratches" => {
                let mut v = vec![0.0f32; n * n];
                for _ in 0..40 {
                    let (x0, y0) = (0.15 + rng.unit() * 0.7, 0.15 + rng.unit() * 0.7);
                    let ang = (rng.unit() - 0.5) * 0.6 + 0.6;
                    let len = 0.1 + rng.unit() * 0.35;
                    let w = 0.002 + rng.unit() * 0.006;
                    stamp_line(&mut v, n, x0, y0, ang, len, w);
                }
                v.into_iter().map(to_u8).collect()
            }
            _ => return None,
        };
        Some(BrushAlpha { name: name.into(), size: SIZE, pixels: px })
    }

    /// The stamp and its mip chain, each level half the size of the previous one.
    pub fn mips(&self) -> Vec<(u32, Vec<u8>)> {
        let mut out = vec![(self.size, self.pixels.clone())];
        while out.last().unwrap().0 > 1 {
            let (s, p) = out.last().unwrap();
            let (s, h) = (*s as usize, *s as usize / 2);
            let next = (0..h * h)
                .map(|i| {
                    let (x, y) = (i % h * 2, i / h * 2);
                    let sum = p[y * s + x] as u32 + p[y * s + x + 1] as u32 + p[(y + 1) * s + x] as u32 + p[(y + 1) * s + x + 1] as u32;
                    ((sum + 2) / 4) as u8
                })
                .collect();
            out.push((h as u32, next));
        }
        out
    }
}

fn to_u8(v: f32) -> u8 {
    (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u8
}

fn smooth(e0: f32, e1: f32, x: f32) -> f32 {
    let t = ((x - e0) / (e1 - e0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

fn stamp_disc(v: &mut [f32], n: usize, cx: f32, cy: f32, r: f32) {
    let nf = n as f32;
    let (x0, x1) = (((cx - r) * nf).floor().max(0.0) as usize, (((cx + r) * nf).ceil() as usize).min(n));
    let (y0, y1) = (((cy - r) * nf).floor().max(0.0) as usize, (((cy + r) * nf).ceil() as usize).min(n));
    for y in y0..y1 {
        for x in x0..x1 {
            let d = (((x as f32 + 0.5) / nf - cx).powi(2) + ((y as f32 + 0.5) / nf - cy).powi(2)).sqrt();
            let a = 1.0 - smooth(r * 0.8, r, d);
            v[y * n + x] = v[y * n + x].max(a);
        }
    }
}

fn stamp_line(v: &mut [f32], n: usize, x0: f32, y0: f32, ang: f32, len: f32, w: f32) {
    let (dx, dy) = (ang.cos(), ang.sin());
    let nf = n as f32;
    for y in 0..n {
        for x in 0..n {
            let (px, py) = ((x as f32 + 0.5) / nf - x0, (y as f32 + 0.5) / nf - y0);
            let t = (px * dx + py * dy).clamp(0.0, len);
            let d = ((px - t * dx).powi(2) + (py - t * dy).powi(2)).sqrt();
            // Thinner towards both ends.
            let taper = (1.0 - (2.0 * t / len - 1.0).powi(2)).max(0.0).sqrt();
            let a = (1.0 - smooth(w * taper * 0.5, w * taper + 1e-4, d)) * 0.9;
            v[y * n + x] = v[y * n + x].max(a);
        }
    }
}

fn hash(x: i32, y: i32) -> f32 {
    let mut h = (x as u32).wrapping_mul(0x8da6_b343) ^ (y as u32).wrapping_mul(0xd816_3841);
    h = (h ^ (h >> 13)).wrapping_mul(0x85eb_ca6b);
    h ^= h >> 16;
    h as f32 / u32::MAX as f32
}

fn value_noise(x: f32, y: f32) -> f32 {
    let (ix, iy) = (x.floor() as i32, y.floor() as i32);
    let (fx, fy) = (x - x.floor(), y - y.floor());
    let (ux, uy) = (fx * fx * (3.0 - 2.0 * fx), fy * fy * (3.0 - 2.0 * fy));
    let a = hash(ix, iy) + (hash(ix + 1, iy) - hash(ix, iy)) * ux;
    let b = hash(ix, iy + 1) + (hash(ix + 1, iy + 1) - hash(ix, iy + 1)) * ux;
    a + (b - a) * uy
}

fn fbm(x: f32, y: f32) -> f32 {
    let (mut s, mut a, mut f) = (0.0, 0.5, 1.0);
    for _ in 0..5 {
        s += a * value_noise(x * f, y * f);
        f *= 2.03;
        a *= 0.5;
    }
    s / 0.96875
}

/// Small deterministic PRNG (xorshift64*), for stamp generation and brush jitter.
#[derive(Clone, Debug)]
pub struct Rng(pub u64);

impl Rng {
    /// Uniform in [0, 1).
    pub fn unit(&mut self) -> f32 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        ((self.0.wrapping_mul(0x2545_F491_4F6C_DD1D) >> 40) as f32) / (1u64 << 24) as f32
    }

    /// Uniform in [-1, 1).
    pub fn signed(&mut self) -> f32 {
        self.unit() * 2.0 - 1.0
    }
}
