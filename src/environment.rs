//! Lighting environments: equirectangular HDR images (loaded from `.hdr` / `.exr`, or
//! generated here so that no binary assets are needed) and the analysis the viewport
//! needs from them, namely the direction and strength of the dominant light.
//!
//! Direction convention (shared with `viewport.wgsl`): `u = 0.5 + atan2(d.x, -d.z) / 2π`,
//! `v = acos(d.y) / π` with v = 0 at the top. The image centre looks along -Z, +X is right.

use anyhow::{Context, Result};
use glam::Vec3;
use std::f32::consts::{PI, TAU};
use std::path::Path;

/// Largest width an environment is stored at; larger images are scaled down.
pub const MAX_ENV_WIDTH: u32 = 2048;
const MIN_ENV_WIDTH: u32 = 64;

/// Maps a direction to equirectangular texture coordinates.
pub fn dir_to_uv(d: Vec3) -> (f32, f32) {
    (0.5 + d.x.atan2(-d.z) / TAU, d.y.clamp(-1.0, 1.0).acos() / PI)
}

/// Inverse of [`dir_to_uv`].
pub fn uv_to_dir(u: f32, v: f32) -> Vec3 {
    let phi = (u - 0.5) * TAU;
    let theta = v * PI;
    Vec3::new(theta.sin() * phi.sin(), theta.cos(), -theta.sin() * phi.cos())
}

/// Rotates `d` about the Y axis by `a` radians, the way the viewport shader does when it
/// looks up a world direction in an environment rotated by `a`.
pub fn rotate_y(d: Vec3, a: f32) -> Vec3 {
    let (s, c) = a.sin_cos();
    Vec3::new(c * d.x + s * d.z, d.y, -s * d.x + c * d.z)
}

/// The brightest compact light in an environment.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DominantLight {
    /// Unit vector towards the light, in environment space.
    pub dir: Vec3,
    /// Radiance integrated over the light's solid angle (so a light of this strength
    /// lights a surface facing it with `radiance / π`).
    pub radiance: Vec3,
}

/// An equirectangular image in linear RGB, with the power-of-two size the GPU side expects
/// (width at most [`MAX_ENV_WIDTH`], height = width / 2).
#[derive(Clone)]
pub struct EnvImage {
    pub name: String,
    pub width: u32,
    pub height: u32,
    /// RGBA, f32, `width * height * 4` values (alpha is 1).
    pub pixels: Vec<f32>,
}

fn srgb_to_linear(c: f32) -> f32 {
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

impl EnvImage {
    /// Builds an environment from RGBA f32 pixels of any size. The image is resampled to
    /// the 2:1 power-of-two size used on the GPU; NaNs and absurd values are tamed.
    pub fn from_rgba32f(name: &str, width: u32, height: u32, pixels: Vec<f32>) -> Result<EnvImage> {
        anyhow::ensure!(width > 0 && height > 0 && pixels.len() == width as usize * height as usize * 4, "bad image size");
        let w = (1u32 << width.min(MAX_ENV_WIDTH).ilog2()).max(MIN_ENV_WIDTH);
        let h = w / 2;
        let mut pixels = if (width, height) == (w, h) {
            pixels
        } else {
            let buf = image::ImageBuffer::<image::Rgba<f32>, Vec<f32>>::from_raw(width, height, pixels).context("bad image buffer")?;
            image::imageops::resize(&buf, w, h, image::imageops::FilterType::Triangle).into_raw()
        };
        for (i, v) in pixels.iter_mut().enumerate() {
            *v = if i % 4 == 3 {
                1.0
            } else if v.is_finite() {
                v.clamp(0.0, 60000.0)
            } else {
                0.0
            };
        }
        Ok(EnvImage { name: name.to_string(), width: w, height: h, pixels })
    }

    /// Loads `.hdr` (Radiance) and `.exr` files; ordinary 8-bit images (PNG, JPEG) work too
    /// and are treated as sRGB.
    pub fn load(path: &Path) -> Result<EnvImage> {
        use image::DynamicImage as D;
        let img = image::open(path).with_context(|| format!("reading {}", path.display()))?;
        let is_float = matches!(img, D::ImageRgb32F(_) | D::ImageRgba32F(_));
        let (w, h) = (img.width(), img.height());
        let mut px = img.to_rgba32f().into_raw();
        if !is_float {
            for (i, v) in px.iter_mut().enumerate() {
                if i % 4 != 3 {
                    *v = srgb_to_linear(*v);
                }
            }
        }
        let name = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| "HDRI".into());
        Self::from_rgba32f(&name, w, h, px)
    }

    /// Radiance at a direction, nearest texel.
    pub fn sample(&self, d: Vec3) -> Vec3 {
        let (u, v) = dir_to_uv(d);
        let x = ((u * self.width as f32) as u32).min(self.width - 1);
        let y = ((v * self.height as f32) as u32).min(self.height - 1);
        let i = (y * self.width + x) as usize * 4;
        Vec3::new(self.pixels[i], self.pixels[i + 1], self.pixels[i + 2])
    }

    /// Fills an image by evaluating `f` for the direction of every texel.
    pub fn generate(name: &str, width: u32, f: impl Fn(Vec3) -> Vec3) -> EnvImage {
        let (w, h) = (width, width / 2);
        let mut pixels = Vec::with_capacity((w * h * 4) as usize);
        for y in 0..h {
            for x in 0..w {
                let d = uv_to_dir((x as f32 + 0.5) / w as f32, (y as f32 + 0.5) / h as f32);
                let c = f(d);
                pixels.extend([c.x, c.y, c.z, 1.0]);
            }
        }
        EnvImage { name: name.to_string(), width: w, height: h, pixels }
    }

    /// Finds the dominant light: the brightest compact region, compared with the average
    /// radiance. Environments without one (a uniform grey, say) get a weak synthetic key
    /// light from above, so shadows still have a direction.
    pub fn dominant_light(&self) -> DominantLight {
        let (w, h) = (self.width as usize, self.height as usize);
        let lum = |i: usize| 0.2126 * self.pixels[i * 4] + 0.7152 * self.pixels[i * 4 + 1] + 0.0722 * self.pixels[i * 4 + 2];
        let d_omega = |y: usize| (TAU / w as f32) * (PI / h as f32) * (((y as f32 + 0.5) / h as f32) * PI).sin();
        let mut mean = Vec3::ZERO;
        let mut total_sr = 0.0;
        for y in 0..h {
            for x in 0..w {
                let i = y * w + x;
                let o = d_omega(y);
                mean += Vec3::new(self.pixels[i * 4], self.pixels[i * 4 + 1], self.pixels[i * 4 + 2]) * o;
                total_sr += o;
            }
        }
        mean /= total_sr.max(1e-6);
        let mean_lum = 0.2126 * mean.x + 0.7152 * mean.y + 0.0722 * mean.z;

        // Flux (radiance x solid angle) per 8x8 block: robust against single hot pixels.
        let block = 8;
        let mut best = (0usize, 0usize, -1.0f32);
        for by in (0..h).step_by(block) {
            for bx in (0..w).step_by(block) {
                let mut flux = 0.0;
                for y in by..(by + block).min(h) {
                    for x in bx..(bx + block).min(w) {
                        flux += lum(y * w + x) * d_omega(y);
                    }
                }
                if flux > best.2 {
                    best = (bx, by, flux);
                }
            }
        }
        let peak_dir = uv_to_dir((best.0 + block / 2) as f32 / w as f32, (best.1 + block / 2) as f32 / h as f32);
        // Light pixels: well above the average and near the peak.
        let cos_limit = 30f32.to_radians().cos();
        let mut peak = 0.0f32;
        for y in 0..h {
            for x in 0..w {
                let d = uv_to_dir((x as f32 + 0.5) / w as f32, (y as f32 + 0.5) / h as f32);
                if d.dot(peak_dir) > cos_limit {
                    peak = peak.max(lum(y * w + x));
                }
            }
        }
        let threshold = (3.0 * mean_lum).max(0.5 * peak);
        let (mut sum, mut centroid) = (Vec3::ZERO, Vec3::ZERO);
        for y in 0..h {
            for x in 0..w {
                let i = y * w + x;
                let l = lum(i);
                if l < threshold {
                    continue;
                }
                let d = uv_to_dir((x as f32 + 0.5) / w as f32, (y as f32 + 0.5) / h as f32);
                if d.dot(peak_dir) > cos_limit {
                    let o = d_omega(y);
                    sum += Vec3::new(self.pixels[i * 4], self.pixels[i * 4 + 1], self.pixels[i * 4 + 2]) * o;
                    centroid += d * l * o;
                }
            }
        }
        let sum_lum = 0.2126 * sum.x + 0.7152 * sum.y + 0.0722 * sum.z;
        if sum_lum < 0.25 * PI * mean_lum || centroid.length_squared() < 1e-12 {
            return DominantLight { dir: Vec3::new(0.45, 0.8, 0.4).normalize(), radiance: mean * 0.9 };
        }
        DominantLight { dir: centroid.normalize(), radiance: sum }
    }

    // ----------------------------------------------------------------------------------------
    // Built-in environments

    /// Sky and a few soft boxes: a key, a rim and a fill light.
    pub fn studio() -> EnvImage {
        let key = Vec3::new(0.6, 0.75, 0.55).normalize();
        let rim = Vec3::new(-0.7, 0.35, -0.6).normalize();
        let fill = Vec3::new(-0.8, 0.2, 0.7).normalize();
        let boxes = [
            (key, Vec3::new(1.0, 0.96, 0.9), 1.2, 0.35),
            (rim, Vec3::new(0.75, 0.85, 1.0), 0.6, 0.4),
            (fill, Vec3::ONE, 0.25, 0.5),
        ];
        Self::generate("Studio", 1024, |d| {
            let horizon = Vec3::new(0.4, 0.4, 0.43);
            let zenith = Vec3::new(0.16, 0.19, 0.25);
            let ground = Vec3::new(0.05, 0.045, 0.04);
            let mut c = if d.y >= 0.0 {
                horizon.lerp(zenith, d.y.sqrt())
            } else {
                horizon.lerp(ground, smoothstep(0.0, 0.45, -d.y))
            };
            for (dir, color, power, radius) in boxes {
                // Soft round box; the solid angle of this falloff is about 2.04 r².
                let angle = d.dot(dir).clamp(-1.0, 1.0).acos();
                let w = 1.0 - smoothstep(radius * 0.55, radius, angle);
                c += color * (power / (2.04 * radius * radius)) * w;
            }
            c
        })
    }

    /// Outdoors: blue sky, a bright sun, a warm ground.
    pub fn sky() -> EnvImage {
        let sun = Vec3::new(0.55, 0.62, -0.5).normalize();
        Self::generate("Outdoor sky", 1024, |d| {
            let horizon = Vec3::new(0.75, 0.82, 0.95);
            let zenith = Vec3::new(0.12, 0.29, 0.68);
            let ground = Vec3::new(0.2, 0.17, 0.14);
            let mut c = if d.y >= 0.0 {
                horizon.lerp(zenith, d.y.powf(0.55))
            } else {
                horizon.lerp(ground, smoothstep(0.0, 0.12, -d.y))
            };
            let angle = d.dot(sun).clamp(-1.0, 1.0).acos();
            // Disc (about 3 in total flux) plus a glow around it.
            c += Vec3::new(1.0, 0.93, 0.8) * (450.0 * (1.0 - smoothstep(0.04, 0.05, angle)));
            c += Vec3::new(1.0, 0.85, 0.6) * (0.9 * (-angle / 0.22).exp());
            c
        })
    }

    /// Even, soft grey light with no strong highlights: for judging colours.
    pub fn neutral() -> EnvImage {
        Self::generate("Neutral", 256, |d| {
            let v = if d.y >= 0.0 { 0.62 + 0.3 * d.y } else { 0.62 - 0.27 * smoothstep(0.0, 0.5, -d.y) };
            Vec3::splat(v)
        })
    }
}

fn smoothstep(a: f32, b: f32, x: f32) -> f32 {
    let t = ((x - a) / (b - a)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uv_round_trip() {
        for d in [Vec3::X, Vec3::NEG_Z, Vec3::new(0.3, -0.5, 0.8).normalize()] {
            let (u, v) = dir_to_uv(d);
            assert!((uv_to_dir(u, v) - d).length() < 1e-4, "{d:?}");
        }
        let (u, _) = dir_to_uv(Vec3::NEG_Z);
        assert!((u - 0.5).abs() < 1e-5);
    }

    #[test]
    fn finds_the_sun() {
        let sun = Vec3::new(0.55, 0.62, -0.5).normalize();
        let l = EnvImage::sky().dominant_light();
        assert!(l.dir.dot(sun) > 0.98, "{:?}", l.dir);
        assert!(l.radiance.length() > 2.0, "{:?}", l.radiance);
    }

    #[test]
    fn studio_key_is_the_key_light() {
        let key = Vec3::new(0.6, 0.75, 0.55).normalize();
        assert!(EnvImage::studio().dominant_light().dir.dot(key) > 0.97);
    }

    #[test]
    fn neutral_gets_a_synthetic_light() {
        let l = EnvImage::neutral().dominant_light();
        assert!(l.dir.y > 0.5 && l.radiance.min_element() > 0.0);
    }
}
