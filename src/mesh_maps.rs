//! "Export mesh maps": writes the maps the bakes hold (baked normal, AO, thickness, high-poly
//! curvature, color ids, and the low mesh's world-space normal and position) as 16-bit PNGs
//! named `<mesh>_<map>.png`. Maps that don't exist are skipped.

use crate::engine::Engine;
use crate::mesh::Mesh;
use anyhow::{Context, Result};
use glam::Vec3;
use image::{ImageBuffer, Luma, Rgb};
use std::path::{Path, PathBuf};

/// Mesh attributes rasterized in texture space on the CPU, one entry per texel (row-major,
/// v down like the other maps). `None` marks texels no triangle covers.
pub struct AttributeMaps {
    /// Object-space normal (interpolated, normalized).
    pub normal: Vec<Option<[f32; 3]>>,
    /// Object-space position, normalized per axis to the mesh's bounding box (0 at the min
    /// corner, 1 at the max corner).
    pub position: Vec<Option<[f32; 3]>>,
    /// sRGB vertex color; `None` when the mesh has no colors.
    pub color: Option<Vec<Option<[f32; 3]>>>,
}

/// Rasterizes the normal, position and (if present) vertex color of `mesh` into an `n`×`n`
/// texture. Texel `(x, y)` is sampled at its center, `uv = ((x + 0.5) / n, (y + 0.5) / n)`.
/// Triangles that overlap a texel: the later one wins.
pub fn attribute_maps(mesh: &Mesh, n: u32) -> AttributeMaps {
    let count = (n * n) as usize;
    let mut normal = vec![None; count];
    let mut position = vec![None; count];
    let mut color = mesh.has_colors().then(|| vec![None; count]);
    if n == 0 || mesh.vertices.is_empty() {
        return AttributeMaps { normal, position, color };
    }
    let (mut lo, mut hi) = (Vec3::splat(f32::MAX), Vec3::splat(f32::MIN));
    for v in &mesh.vertices {
        lo = lo.min(Vec3::from(v.pos));
        hi = hi.max(Vec3::from(v.pos));
    }
    let span = (hi - lo).max(Vec3::splat(1e-9));
    let nf = n as f32;
    for tri in mesh.indices.as_chunks::<3>().0 {
        let vs = tri.map(|i| mesh.vertices[i as usize]);
        let p: [[f32; 2]; 3] = std::array::from_fn(|k| [vs[k].uv[0] * nf, vs[k].uv[1] * nf]);
        let area = (p[1][0] - p[0][0]) * (p[2][1] - p[0][1]) - (p[2][0] - p[0][0]) * (p[1][1] - p[0][1]);
        if area.abs() < 1e-12 {
            continue;
        }
        let min_x = p.iter().map(|q| q[0]).fold(f32::MAX, f32::min);
        let max_x = p.iter().map(|q| q[0]).fold(f32::MIN, f32::max);
        let min_y = p.iter().map(|q| q[1]).fold(f32::MAX, f32::min);
        let max_y = p.iter().map(|q| q[1]).fold(f32::MIN, f32::max);
        let x0 = (min_x - 1.0).floor().max(0.0) as u32;
        let y0 = (min_y - 1.0).floor().max(0.0) as u32;
        let x1 = ((max_x + 1.0).ceil().max(0.0) as u32).min(n);
        let y1 = ((max_y + 1.0).ceil().max(0.0) as u32).min(n);
        let nrm: [Vec3; 3] = vs.map(|v| Vec3::from(v.normal));
        let pos: [Vec3; 3] = vs.map(|v| Vec3::from(v.pos));
        for y in y0..y1 {
            for x in x0..x1 {
                let q = [x as f32 + 0.5, y as f32 + 0.5];
                let w0 = ((p[1][0] - q[0]) * (p[2][1] - q[1]) - (p[2][0] - q[0]) * (p[1][1] - q[1])) / area;
                let w1 = ((p[2][0] - q[0]) * (p[0][1] - q[1]) - (p[0][0] - q[0]) * (p[2][1] - q[1])) / area;
                let w2 = 1.0 - w0 - w1;
                if w0 < -1e-5 || w1 < -1e-5 || w2 < -1e-5 {
                    continue;
                }
                let i = (y * n + x) as usize;
                let nv = nrm[0] * w0 + nrm[1] * w1 + nrm[2] * w2;
                normal[i] = Some(nv.normalize_or(Vec3::Y).into());
                let pv = pos[0] * w0 + pos[1] * w1 + pos[2] * w2;
                position[i] = Some(((pv - lo) / span).into());
                if let Some(c) = color.as_mut() {
                    let cv: [[f32; 3]; 3] = std::array::from_fn(|k| mesh.vertices[tri[k] as usize].color);
                    c[i] = Some(std::array::from_fn(|ch| cv[0][ch] * w0 + cv[1][ch] * w1 + cv[2][ch] * w2));
                }
            }
        }
    }
    AttributeMaps { normal, position, color }
}

/// Writes the object-space normal (`object_normal`), object position (`object_position`) and,
/// for meshes with colors, `vertex_color` as 16-bit PNGs named `<stem>_<map>.png`. Normals
/// are packed as n * 0.5 + 0.5; uncovered texels are black. Returns the files written.
pub fn write_attribute_maps(mesh: &Mesh, n: u32, dir: &Path) -> Result<Vec<PathBuf>> {
    std::fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
    let stem = file_stem(&mesh.name);
    let file = |map: &str| dir.join(format!("{stem}_{map}.png"));
    let maps = attribute_maps(mesh, n);
    let pack = |m: &[Option<[f32; 3]>], f: &dyn Fn(f32) -> f32| -> Vec<u16> {
        m.iter().flat_map(|c| c.unwrap_or([0.0; 3]).map(|v| q(f(v)))).collect()
    };
    let mut written = Vec::new();
    written.push(save_rgb(&file("object_normal"), n, pack(&maps.normal, &|v| v * 0.5 + 0.5))?);
    written.push(save_rgb(&file("object_position"), n, pack(&maps.position, &|v| v))?);
    if let Some(color) = &maps.color {
        written.push(save_rgb(&file("vertex_color"), n, pack(color, &|v| v))?);
    }
    Ok(written)
}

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

    written.extend(write_attribute_maps(&engine.mesh, n, dir)?);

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
