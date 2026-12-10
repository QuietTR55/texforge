//! "Export mesh maps": writes the maps the bakes hold (baked normal, AO, thickness, high-poly
//! curvature, color ids, and the low mesh's world-space normal and position) as 16-bit PNGs
//! named `<mesh>_<map>.png`. Maps that don't exist are skipped.

use crate::engine::Engine;
use anyhow::{Context, Result};
use image::{ImageBuffer, Luma, Rgb};
use std::path::{Path, PathBuf};

/// Tangent-space normal convention: OpenGL has +Y up (the baked +V, image down, flipped to
/// up), DirectX has +Y down, the convention of the baked map.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum NormalConvention {
    #[default]
    OpenGl,
    DirectX,
}

fn q(v: f32) -> u16 {
    (v.clamp(0.0, 1.0) * 65535.0 + 0.5) as u16
}

fn file_stem(name: &str) -> String {
    let s: String = name.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' { c } else { '_' }).collect();
    let s = s.trim_matches('_');
    if s.is_empty() { "mesh".into() } else { s.into() }
}

fn save_luma(path: &Path, n: u32, px: Vec<u16>) -> Result<PathBuf> {
    ImageBuffer::<Luma<u16>, Vec<u16>>::from_raw(n, n, px).context("mesh map size")?.save(path).with_context(|| format!("writing {}", path.display()))?;
    Ok(path.to_path_buf())
}

fn save_rgb(path: &Path, n: u32, px: Vec<u16>) -> Result<PathBuf> {
    ImageBuffer::<Rgb<u16>, Vec<u16>>::from_raw(n, n, px).context("mesh map size")?.save(path).with_context(|| format!("writing {}", path.display()))?;
    Ok(path.to_path_buf())
}

/// Writes every map that exists into `dir` (created if missing). Returns the files written.
pub fn export_mesh_maps(engine: &Engine, dir: &Path, convention: NormalConvention) -> Result<Vec<PathBuf>> {
    std::fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
    let n = engine.res;
    let stem = file_stem(&engine.mesh.name);
    let file = |map: &str| dir.join(format!("{stem}_{map}.png"));
    let mut written = Vec::new();

    if let Some(normal) = engine.read_baked_normal() {
        let flip = convention == NormalConvention::DirectX;
        let px: Vec<u16> = normal
            .iter()
            .flat_map(|c| {
                let g = if flip { 1.0 - c[1] } else { c[1] };
                [q(c[0]), q(g), q(c[2])]
            })
            .collect();
        let name = if flip { "normal_directx" } else { "normal" };
        written.push(save_rgb(&file(name), n, px)?);
    }

    let status = engine.bake_status();
    if status.ao || status.thickness {
        let imgs = engine.read_bake_images();
        if status.ao {
            written.push(save_luma(&file("ao"), n, imgs.ao.iter().map(|v| q(*v)).collect())?);
        }
        if status.thickness {
            written.push(save_luma(&file("thickness"), n, imgs.thickness.iter().map(|v| q(*v)).collect())?);
        }
    }

    if let Some(curv) = engine.read_hp_curvature() {
        written.push(save_luma(&file("curvature"), n, curv.iter().map(|v| q(*v)).collect())?);
    }

    if engine.id_source() != crate::idmap::IdSource::None {
        // 8-bit colors widened to 16 bits; texels without an id are black.
        let px: Vec<u16> = engine
            .read_id_map()
            .iter()
            .flat_map(|c| [c[0] as u16 * 257, c[1] as u16 * 257, c[2] as u16 * 257])
            .collect();
        written.push(save_rgb(&file("id"), n, px)?);
    }

    let (pos, nrm) = engine.read_low_mesh_maps();
    if pos.iter().any(|p| p[3] > 0.5) {
        // Position is in the normalized mesh space (unit radius), so [-1, 1] -> [0, 1].
        let px: Vec<u16> = pos.iter().flat_map(|p| [q(p[0] * 0.5 + 0.5), q(p[1] * 0.5 + 0.5), q(p[2] * 0.5 + 0.5)]).collect();
        written.push(save_rgb(&file("position"), n, px)?);
        let px: Vec<u16> = nrm.iter().flat_map(|c| [q(c[0] * 0.5 + 0.5), q(c[1] * 0.5 + 0.5), q(c[2] * 0.5 + 0.5)]).collect();
        written.push(save_rgb(&file("world_normal"), n, px)?);
    }
    Ok(written)
}
