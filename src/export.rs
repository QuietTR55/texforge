//! Texture export: Base Color, Roughness, Metallic, Height, Normal and a packed ORM map.

use crate::engine::Engine;
use anyhow::Result;
use half::f16;
use image::{GrayImage, ImageBuffer, Luma, RgbImage};
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug)]
pub struct ExportSettings {
    pub normal_strength: f32,
    /// DirectX convention (green down), e.g. Unreal. Off = OpenGL (Godot, Blender, Unity).
    pub directx_normal: bool,
}

impl Default for ExportSettings {
    fn default() -> Self {
        ExportSettings { normal_strength: 1.0, directx_normal: false }
    }
}

fn u8c(v: f32) -> u8 {
    (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u8
}

pub fn export_textures(engine: &Engine, dir: &Path, name: &str, s: &ExportSettings) -> Result<Vec<PathBuf>> {
    std::fs::create_dir_all(dir)?;
    let n = engine.res as usize;
    let (m0, m1) = engine.read_material();
    let px = |buf: &[f16], i: usize, c: usize| buf[i * 4 + c].to_f32();

    let mut base = RgbImage::new(n as u32, n as u32);
    let mut rough = GrayImage::new(n as u32, n as u32);
    let mut metal = GrayImage::new(n as u32, n as u32);
    let mut orm = RgbImage::new(n as u32, n as u32);
    let mut height: ImageBuffer<Luma<u16>, Vec<u16>> = ImageBuffer::new(n as u32, n as u32);
    let mut normal = RgbImage::new(n as u32, n as u32);

    let h = |x: i64, y: i64| -> f32 {
        let x = x.clamp(0, n as i64 - 1) as usize;
        let y = y.clamp(0, n as i64 - 1) as usize;
        px(&m1, y * n + x, 2)
    };
    let k = s.normal_strength * n as f32 / 20.0;

    for y in 0..n {
        for x in 0..n {
            let i = y * n + x;
            let (xu, yu) = (x as u32, y as u32);
            base.put_pixel(xu, yu, image::Rgb([u8c(px(&m0, i, 0)), u8c(px(&m0, i, 1)), u8c(px(&m0, i, 2))]));
            let r = px(&m1, i, 0);
            let m = px(&m1, i, 1);
            rough.put_pixel(xu, yu, Luma([u8c(r)]));
            metal.put_pixel(xu, yu, Luma([u8c(m)]));
            orm.put_pixel(xu, yu, image::Rgb([255, u8c(r), u8c(m)]));
            height.put_pixel(xu, yu, Luma([(px(&m1, i, 2).clamp(0.0, 1.0) * 65535.0 + 0.5) as u16]));

            let (xi, yi) = (x as i64, y as i64);
            let dhdu = (h(xi + 1, yi) - h(xi - 1, yi)) * 0.5;
            let dhdv = (h(xi, yi + 1) - h(xi, yi - 1)) * 0.5;
            // OpenGL tangent space: +Y points to decreasing image-row (up).
            let mut nv = glam::Vec3::new(-k * dhdu, k * dhdv, 1.0).normalize();
            if s.directx_normal {
                nv.y = -nv.y;
            }
            normal.put_pixel(xu, yu, image::Rgb([u8c(nv.x * 0.5 + 0.5), u8c(nv.y * 0.5 + 0.5), u8c(nv.z * 0.5 + 0.5)]));
        }
    }

    let mut out = Vec::new();
    let mut save = |suffix: &str, f: &dyn Fn(&Path) -> image::ImageResult<()>| -> Result<()> {
        let p = dir.join(format!("{name}_{suffix}.png"));
        f(&p)?;
        out.push(p);
        Ok(())
    };
    save("BaseColor", &|p| base.save(p))?;
    save("Roughness", &|p| rough.save(p))?;
    save("Metallic", &|p| metal.save(p))?;
    save("ORM", &|p| orm.save(p))?;
    save("Height", &|p| height.save(p))?;
    save(if s.directx_normal { "Normal_DirectX" } else { "Normal_OpenGL" }, &|p| normal.save(p))?;
    Ok(out)
}
