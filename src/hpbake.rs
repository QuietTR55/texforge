//! High-poly to low-poly normal baking. CPU only, so it runs headless and on a worker thread.
//!
//! The low mesh is rasterized in UV space. Each covered texel gets a position, normal and
//! tangent frame (T, B, N) by barycentric interpolation. A ray goes from `p + n * front`
//! along `-n`; the closest high-poly hit within `front + rear` gives a normal, which is
//! written in that frame. Texels without a hit are flat (0.5, 0.5, 1.0).
//!
//! Output convention: the baked tangent-space normal is encoded as `xyz * 0.5 + 0.5`, with
//! x along +U (the tangent), y along B = cross(N, T) * w (+V, image down) and z along N.

use crate::mesh::Mesh;
use glam::{Vec2, Vec3};
use serde::{Deserialize, Serialize};
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

/// Distances are in mesh units; meshes are normalized to unit radius, so they are also a
/// fraction of the low mesh radius.
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct HpBakeSettings {
    /// How far in front of the low surface the ray starts.
    pub front: f32,
    /// How far behind the low surface a high-poly hit may lie.
    pub rear: f32,
    /// true: interpolate the low mesh's vertex normals (what the viewport shades with).
    /// false: use each low triangle's face normal (faceted low poly).
    pub smooth_low_normals: bool,
}

impl Default for HpBakeSettings {
    fn default() -> Self {
        HpBakeSettings { front: 0.05, rear: 0.05, smooth_low_normals: true }
    }
}

/// Texels closer than this many texels to a covered texel are filled from it.
const DILATE_TEXELS: u32 = 8;
const FLAT: [f32; 3] = [0.5, 0.5, 1.0];

#[derive(Clone, Copy)]
struct Texel {
    p: Vec3,
    n: Vec3,
    t: Vec3,
    b: Vec3,
}

/// Bakes the high mesh's normals onto the low mesh's UV layout at `n`×`n`. Both meshes
/// must share one normalized space (see `Mesh::load_with_transform`).
///
/// Returns the row-major encoded normals, or None if cancelled or there is no geometry.
/// `progress` counts finished rows (out of `n`).
pub fn bake_normal_map(
    low: &Mesh,
    high: &Mesh,
    n: u32,
    settings: &HpBakeSettings,
    progress: Option<&AtomicU32>,
    cancel: Option<&AtomicBool>,
) -> Option<Vec<[f32; 3]>> {
    if n == 0 || low.indices.len() < 3 || high.indices.len() < 3 {
        return None;
    }
    let texels = rasterize(low, n, settings.smooth_low_normals);
    let nu = n as usize;
    let mut out = vec![FLAT; nu * nu];
    let threads = std::thread::available_parallelism().map(|t| t.get()).unwrap_or(1).min(nu).max(1);
    let rows_per_band = nu.div_ceil(threads);
    let cancelled = AtomicBool::new(false);
    std::thread::scope(|s| {
        for (out_band, tex_band) in out.chunks_mut(rows_per_band * nu).zip(texels.chunks(rows_per_band * nu)) {
            let (high, cancelled) = (high, &cancelled);
            s.spawn(move || {
                for (row_out, row_tex) in out_band.chunks_mut(nu).zip(tex_band.chunks(nu)) {
                    if cancel.is_some_and(|c| c.load(Ordering::Relaxed)) || cancelled.load(Ordering::Relaxed) {
                        cancelled.store(true, Ordering::Relaxed);
                        return;
                    }
                    for (dst, texel) in row_out.iter_mut().zip(row_tex) {
                        if let Some(t) = texel {
                            *dst = shade(high, t, settings);
                        }
                    }
                    if let Some(p) = progress {
                        p.fetch_add(1, Ordering::Relaxed);
                    }
                }
            });
        }
    });
    if cancelled.load(Ordering::Relaxed) || cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
        return None;
    }
    // Rasterized texels without a hit are flat, so dilate only into texels that were never
    // covered by the low mesh.
    let mut covered: Vec<bool> = texels.iter().map(|t| t.is_some()).collect();
    for _ in 0..DILATE_TEXELS {
        let prev_out = out.clone();
        let prev_cov = covered.clone();
        for y in 0..nu {
            for x in 0..nu {
                let i = y * nu + x;
                if prev_cov[i] {
                    continue;
                }
                let neighbours = [
                    (x > 0).then(|| i - 1),
                    (x + 1 < nu).then(|| i + 1),
                    (y > 0).then(|| i - nu),
                    (y + 1 < nu).then(|| i + nu),
                ];
                if let Some(j) = neighbours.into_iter().flatten().find(|&j| prev_cov[j]) {
                    out[i] = prev_out[j];
                    covered[i] = true;
                }
            }
        }
    }
    Some(out)
}

/// Conservative rasterization: a texel is covered when its center lies within half a texel
/// of the triangle, so UV seams do not leave holes.
fn rasterize(low: &Mesh, n: u32, smooth: bool) -> Vec<Option<Texel>> {
    let nf = n as f32;
    let nu = n as usize;
    let mut out: Vec<Option<Texel>> = vec![None; nu * nu];
    for tri in low.indices.as_chunks::<3>().0 {
        let v = tri.map(|k| low.vertices[k as usize]);
        let s: [Vec2; 3] = v.map(|x| Vec2::from(x.uv) * nf);
        let area2 = (s[1] - s[0]).perp_dot(s[2] - s[0]);
        if area2.abs() < 1e-9 {
            continue;
        }
        // Barycentric tolerance for half a texel outside each edge; edge i is opposite vertex i.
        let tol = [
            0.5 * (s[2] - s[1]).length() / area2.abs(),
            0.5 * (s[0] - s[2]).length() / area2.abs(),
            0.5 * (s[1] - s[0]).length() / area2.abs(),
        ];
        let (mut lo, mut hi) = (Vec2::splat(f32::MAX), Vec2::splat(f32::MIN));
        for p in s {
            lo = lo.min(p);
            hi = hi.max(p);
        }
        let x0 = (lo.x.floor() - 1.0).max(0.0) as usize;
        let y0 = (lo.y.floor() - 1.0).max(0.0) as usize;
        let x1 = ((hi.x.ceil() + 1.0).max(0.0) as usize).min(nu - 1);
        let y1 = ((hi.y.ceil() + 1.0).max(0.0) as usize).min(nu - 1);
        if x0 > x1 || y0 > y1 {
            continue;
        }
        let face_n = (Vec3::from(v[1].pos) - Vec3::from(v[0].pos)).cross(Vec3::from(v[2].pos) - Vec3::from(v[0].pos));
        let vn_avg: Vec3 = v.iter().map(|x| Vec3::from(x.normal)).sum();
        let face_n = if face_n.dot(vn_avg) < 0.0 { -face_n } else { face_n }.normalize_or(Vec3::Y);
        for y in y0..=y1 {
            for x in x0..=x1 {
                let c = Vec2::new(x as f32 + 0.5, y as f32 + 0.5);
                let w0 = (s[2] - s[1]).perp_dot(c - s[1]) / area2;
                let w1 = (s[0] - s[2]).perp_dot(c - s[2]) / area2;
                let w2 = 1.0 - w0 - w1;
                let w = [w0, w1, w2];
                if w.iter().zip(tol).any(|(wi, t)| *wi < -t) {
                    continue;
                }
                let w = w.map(|wi| wi.max(0.0));
                let sum: f32 = w.iter().sum();
                let w = w.map(|wi| wi / sum.max(1e-9));
                let p: Vec3 = (0..3).map(|k| Vec3::from(v[k].pos) * w[k]).sum();
                let nrm = if smooth {
                    let nn: Vec3 = (0..3).map(|k| Vec3::from(v[k].normal) * w[k]).sum();
                    nn.normalize_or(face_n)
                } else {
                    face_n
                };
                let tt: Vec3 = (0..3).map(|k| Vec3::new(v[k].tangent[0], v[k].tangent[1], v[k].tangent[2]) * w[k]).sum();
                let tt = tt - nrm * nrm.dot(tt);
                let t = if tt.length_squared() < 1e-12 { nrm.any_orthonormal_vector() } else { tt.normalize() };
                let handed: f32 = (0..3).map(|k| v[k].tangent[3] * w[k]).sum();
                let handed = if handed < 0.0 { -1.0 } else { 1.0 };
                let b = nrm.cross(t) * handed;
                out[y * nu + x] = Some(Texel { p, n: nrm, t, b });
            }
        }
    }
    out
}

/// Casts the texel's ray at the high mesh and encodes the hit normal in the texel's frame.
fn shade(high: &Mesh, t: &Texel, s: &HpBakeSettings) -> [f32; 3] {
    let origin = t.p + t.n * s.front;
    let max_t = s.front + s.rear;
    let Some(mut nh) = closest_normal(high, origin, -t.n, max_t) else {
        return FLAT;
    };
    if nh.dot(t.n) < 0.0 {
        nh = -nh;
    }
    let local = Vec3::new(nh.dot(t.t), nh.dot(t.b), nh.dot(t.n)).normalize_or(Vec3::Z);
    (local * 0.5 + 0.5).into()
}

/// Closest high-poly hit with distance <= max_t, as its vertex normal interpolated at the hit.
fn closest_normal(high: &Mesh, origin: Vec3, dir: Vec3, max_t: f32) -> Option<Vec3> {
    let hit = high.raycast(origin, dir)?;
    if hit.distance > max_t {
        return None;
    }
    let [i0, i1, i2] = [0, 1, 2].map(|j| high.indices[hit.triangle * 3 + j] as usize);
    let (a, b, c) = (&high.vertices[i0], &high.vertices[i1], &high.vertices[i2]);
    let (pa, pb, pc) = (Vec3::from(a.pos), Vec3::from(b.pos), Vec3::from(c.pos));
    let p = Vec3::from(hit.pos);
    // Barycentrics of the hit point on its triangle.
    let (e0, e1, e2) = (pb - pa, pc - pa, p - pa);
    let (d00, d01, d11) = (e0.dot(e0), e0.dot(e1), e1.dot(e1));
    let (d20, d21) = (e2.dot(e0), e2.dot(e1));
    let den = (d00 * d11 - d01 * d01).max(1e-20);
    let v = (d11 * d20 - d01 * d21) / den;
    let w = (d00 * d21 - d01 * d20) / den;
    let u = 1.0 - v - w;
    let n = Vec3::from(a.normal) * u + Vec3::from(b.normal) * v + Vec3::from(c.normal) * w;
    Some(n.normalize_or(Vec3::Z))
}

// ---------------------------------------------------------------------------
// Project files

/// File names inside a `.tfproj` folder.
pub const NORMAL_FILE: &str = "bake_normal.png";
pub const SETTINGS_FILE: &str = "hp_bake.json";

/// Writes the baked normal (16-bit RGB PNG) and its settings into a project folder, or
/// removes both files when there is no baked normal.
pub fn save_baked(dir: &Path, n: u32, data: Option<&[[f32; 3]]>, settings: &HpBakeSettings) -> anyhow::Result<()> {
    use anyhow::Context;
    let (png, json) = (dir.join(NORMAL_FILE), dir.join(SETTINGS_FILE));
    let Some(data) = data else {
        let _ = std::fs::remove_file(&png);
        let _ = std::fs::remove_file(&json);
        return Ok(());
    };
    let raw: Vec<u16> = data.iter().flat_map(|c| c.map(|v| (v.clamp(0.0, 1.0) * 65535.0 + 0.5) as u16)).collect();
    image::ImageBuffer::<image::Rgb<u16>, Vec<u16>>::from_raw(n, n, raw)
        .context("baked normal size")?
        .save(&png)
        .with_context(|| format!("writing {}", png.display()))?;
    std::fs::write(&json, serde_json::to_string_pretty(settings)?)?;
    Ok(())
}

/// (resolution, encoded normals, settings) as read by `load_baked`.
pub type BakedFile = (u32, Vec<[f32; 3]>, HpBakeSettings);

/// Reads back what `save_baked` wrote. None when the project has no baked normal.
pub fn load_baked(dir: &Path) -> anyhow::Result<Option<BakedFile>> {
    use anyhow::Context;
    let png = dir.join(NORMAL_FILE);
    if !png.exists() {
        return Ok(None);
    }
    let img = image::open(&png).with_context(|| format!("reading {}", png.display()))?.to_rgb16();
    let n = img.width();
    let data: Vec<[f32; 3]> = img
        .as_raw()
        .as_chunks::<3>()
        .0
        .iter()
        .map(|c| c.map(|v| v as f32 / 65535.0))
        .collect();
    let settings = match std::fs::read_to_string(dir.join(SETTINGS_FILE)) {
        Ok(text) => serde_json::from_str(&text).context("reading hp_bake.json")?,
        Err(_) => HpBakeSettings::default(),
    };
    Ok(Some((n, data, settings)))
}
