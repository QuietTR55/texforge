//! Texture export: Base Color, Roughness, Metallic, Height, Normal and packed maps, with
//! presets for common engines.

use crate::engine::Engine;
use anyhow::Result;
use half::f16;
use image::{DynamicImage, ImageBuffer, Luma, Rgb, RgbImage, Rgba, RgbaImage};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// One output texture.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum MapKind {
    BaseColor,
    Roughness,
    Metallic,
    /// R = occlusion (white), G = roughness, B = metallic. Unreal, Godot and glTF read this.
    Orm,
    /// Unity: RGB = metallic, A = smoothness (1 − roughness).
    MetallicSmoothness,
    Height,
    Normal,
}

impl MapKind {
    pub const ALL: [MapKind; 7] = [
        MapKind::BaseColor,
        MapKind::Roughness,
        MapKind::Metallic,
        MapKind::Orm,
        MapKind::MetallicSmoothness,
        MapKind::Height,
        MapKind::Normal,
    ];

    pub fn label(self) -> &'static str {
        match self {
            MapKind::BaseColor => "Base color",
            MapKind::Roughness => "Roughness",
            MapKind::Metallic => "Metallic",
            MapKind::Orm => "ORM (occlusion, roughness, metallic)",
            MapKind::MetallicSmoothness => "Metallic + smoothness (Unity)",
            MapKind::Height => "Height",
            MapKind::Normal => "Normal",
        }
    }

    fn suffix(self, directx: bool) -> &'static str {
        match self {
            MapKind::BaseColor => "BaseColor",
            MapKind::Roughness => "Roughness",
            MapKind::Metallic => "Metallic",
            MapKind::Orm => "ORM",
            MapKind::MetallicSmoothness => "MetallicSmoothness",
            MapKind::Height => "Height",
            MapKind::Normal if directx => "Normal_DirectX",
            MapKind::Normal => "Normal_OpenGL",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum FileFormat {
    Png,
    Tga,
}

impl FileFormat {
    pub const ALL: [FileFormat; 2] = [FileFormat::Png, FileFormat::Tga];
    pub fn label(self) -> &'static str {
        match self {
            FileFormat::Png => "PNG",
            FileFormat::Tga => "TGA (8-bit)",
        }
    }
    fn ext(self) -> &'static str {
        match self {
            FileFormat::Png => "png",
            FileFormat::Tga => "tga",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Preset {
    AllMaps,
    Unreal,
    Unity,
    Godot,
    Gltf,
}

impl Preset {
    pub const ALL: [Preset; 5] = [Preset::AllMaps, Preset::Unreal, Preset::Unity, Preset::Godot, Preset::Gltf];
    pub fn label(self) -> &'static str {
        match self {
            Preset::AllMaps => "All maps",
            Preset::Unreal => "Unreal Engine",
            Preset::Unity => "Unity (URP / HDRP)",
            Preset::Godot => "Godot",
            Preset::Gltf => "glTF / Blender",
        }
    }

    /// The maps and normal-map convention each engine expects.
    pub fn apply(self, s: &mut ExportSettings) {
        use MapKind::*;
        let (maps, dx): (&[MapKind], bool) = match self {
            Preset::AllMaps => (&[BaseColor, Roughness, Metallic, Orm, Height, Normal], s.directx_normal),
            Preset::Unreal => (&[BaseColor, Orm, Normal, Height], true),
            Preset::Unity => (&[BaseColor, MetallicSmoothness, Normal, Height], false),
            Preset::Godot => (&[BaseColor, Orm, Normal, Height], false),
            Preset::Gltf => (&[BaseColor, Orm, Normal], false),
        };
        s.maps = maps.to_vec();
        s.directx_normal = dx;
    }
}

#[derive(Clone, Debug)]
pub struct ExportSettings {
    pub normal_strength: f32,
    /// DirectX convention (green down), e.g. Unreal. Off = OpenGL (Godot, Blender, Unity).
    pub directx_normal: bool,
    pub maps: Vec<MapKind>,
    pub format: FileFormat,
    /// Output size in pixels; None = the project's texture resolution.
    pub size: Option<u32>,
}

impl Default for ExportSettings {
    fn default() -> Self {
        let mut s = ExportSettings {
            normal_strength: 1.0,
            directx_normal: false,
            maps: Vec::new(),
            format: FileFormat::Png,
            size: None,
        };
        Preset::AllMaps.apply(&mut s);
        s
    }
}

fn u8c(v: f32) -> u8 {
    (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u8
}

fn u16c(v: f32) -> u16 {
    (v.clamp(0.0, 1.0) * 65535.0 + 0.5) as u16
}

/// Writes the maps listed in `s.maps` as `{name}_{Map}.{ext}` into `dir` and returns the
/// paths. Composite the engine first so the material is current.
pub fn export_textures(engine: &Engine, dir: &Path, name: &str, s: &ExportSettings) -> Result<Vec<PathBuf>> {
    std::fs::create_dir_all(dir)?;
    let n = engine.res as usize;
    let nu = n as u32;
    let (m0, m1) = engine.read_material();
    let px = |buf: &[f16], i: usize, c: usize| buf[i * 4 + c].to_f32();
    let each = |f: &dyn Fn(usize, usize, usize) -> [f32; 4]| -> Vec<[f32; 4]> {
        (0..n * n).map(|i| f(i % n, i / n, i)).collect()
    };
    let rgb8 = |v: Vec<[f32; 4]>| -> DynamicImage {
        RgbImage::from_fn(nu, nu, |x, y| {
            let p = v[(y * nu + x) as usize];
            Rgb([u8c(p[0]), u8c(p[1]), u8c(p[2])])
        })
        .into()
    };
    let gray8 = |v: Vec<[f32; 4]>| -> DynamicImage {
        ImageBuffer::<Luma<u8>, Vec<u8>>::from_fn(nu, nu, |x, y| Luma([u8c(v[(y * nu + x) as usize][0])])).into()
    };

    let h = |x: i64, y: i64| -> f32 {
        let x = x.clamp(0, n as i64 - 1) as usize;
        let y = y.clamp(0, n as i64 - 1) as usize;
        px(&m1, y * n + x, 2)
    };
    let k = s.normal_strength * n as f32 / 20.0;

    let mut out = Vec::new();
    for &map in &s.maps {
        let img: DynamicImage = match map {
            MapKind::BaseColor => rgb8(each(&|_, _, i| [px(&m0, i, 0), px(&m0, i, 1), px(&m0, i, 2), 1.0])),
            MapKind::Roughness => gray8(each(&|_, _, i| [px(&m1, i, 0); 4])),
            MapKind::Metallic => gray8(each(&|_, _, i| [px(&m1, i, 1); 4])),
            MapKind::Orm => rgb8(each(&|_, _, i| [1.0, px(&m1, i, 0), px(&m1, i, 1), 1.0])),
            MapKind::MetallicSmoothness => RgbaImage::from_fn(nu, nu, |x, y| {
                let i = (y * nu + x) as usize;
                let m = u8c(px(&m1, i, 1));
                Rgba([m, m, m, u8c(1.0 - px(&m1, i, 0))])
            })
            .into(),
            MapKind::Height if s.format == FileFormat::Png => {
                ImageBuffer::<Luma<u16>, Vec<u16>>::from_fn(nu, nu, |x, y| Luma([u16c(px(&m1, (y * nu + x) as usize, 2))])).into()
            }
            MapKind::Height => gray8(each(&|_, _, i| [px(&m1, i, 2); 4])),
            MapKind::Normal => rgb8(each(&|x, y, _| {
                let (xi, yi) = (x as i64, y as i64);
                let dhdu = (h(xi + 1, yi) - h(xi - 1, yi)) * 0.5;
                let dhdv = (h(xi, yi + 1) - h(xi, yi - 1)) * 0.5;
                // OpenGL tangent space: +Y points to decreasing image-row (up).
                let mut nv = glam::Vec3::new(-k * dhdu, k * dhdv, 1.0).normalize();
                if s.directx_normal {
                    nv.y = -nv.y;
                }
                [nv.x * 0.5 + 0.5, nv.y * 0.5 + 0.5, nv.z * 0.5 + 0.5, 1.0]
            })),
        };
        let img = match s.size {
            Some(size) if size != nu => img.resize_exact(size, size, image::imageops::FilterType::Lanczos3),
            _ => img,
        };
        let p = dir.join(format!("{name}_{}.{}", map.suffix(s.directx_normal), s.format.ext()));
        img.save(&p)?;
        out.push(p);
    }
    Ok(out)
}
