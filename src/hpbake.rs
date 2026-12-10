//! High-poly bake to the low-poly UV layout. CPU only, so it runs headless and on a worker thread.
//!
//! The low mesh is rasterized in UV space. Each covered texel gets a position, normal and
//! tangent frame (T, B, N) by barycentric interpolation. A ray goes from `p + n * front`
//! along `-n`; the closest high-poly hit within `front + rear` gives the maps:
//!
//! - normal: the hit normal in that frame. Output convention: encoded `xyz * 0.5 + 0.5`, with
//!   x along +U (the tangent), y along B = cross(N, T) * w (+V, image down) and z along N.
//! - AO: unoccluded fraction of `ao_samples` cosine-weighted rays cast from the hit point
//!   against the high mesh, up to `ao_distance`. Deterministic per texel.
//! - ID: the color of the hit triangle's material (or mesh part when there are no materials).
//!
//! Texels without a hit are flat (0.5, 0.5, 1.0), unoccluded (AO 1) and have no id.
//! Curvature is not in here: it is derived from the normal map by [`curvature_map`].

use crate::idmap;
use crate::mesh::{Mesh, RayHit, Vertex};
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
    /// Rays per texel for the high-poly AO.
    pub ao_samples: u32,
    /// Largest distance an AO ray counts as occluded, in mesh units.
    pub ao_distance: f32,
    /// Whether the curvature derived from the baked normal replaces the vertex curvature
    /// that the generators read. Curvature needs the normal map, so it is baked with it.
    pub curvature: bool,
}

impl Default for HpBakeSettings {
    fn default() -> Self {
        HpBakeSettings {
            front: 0.05,
            rear: 0.05,
            smooth_low_normals: true,
            ao_samples: 48,
            ao_distance: 1.0,
            curvature: true,
        }
    }
}

/// Which maps a high-poly bake produces. The normal map is always computed; `normal` only
/// decides whether it is kept.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct HpWant {
    pub normal: bool,
    pub ao: bool,
    pub ids: bool,
}

impl Default for HpWant {
    fn default() -> Self {
        HpWant { normal: true, ao: true, ids: true }
    }
}

/// The maps of one high-poly bake, row-major, `n`×`n`. A map that was not asked for is None.
#[derive(Clone, Debug, Default)]
pub struct HpMaps {
    /// Encoded tangent-space normal (0..1).
    pub normal: Option<Vec<[f32; 3]>>,
    /// Ambient occlusion, 1 = open.
    pub ao: Option<Vec<f32>>,
    /// Color ids (RGBA8, alpha 0 = no id), dilated into the empty space like the id maps.
    pub ids: Option<Vec<[u8; 4]>>,
}

/// Texels closer than this many texels to a covered texel are filled from it.
const DILATE_TEXELS: u32 = 8;
const FLAT: [f32; 3] = [0.5, 0.5, 1.0];
/// Offset of AO rays off the high-poly surface, in mesh units.
const AO_BIAS: f32 = 0.002;

#[derive(Clone, Copy)]
struct Texel {
    p: Vec3,
    n: Vec3,
    t: Vec3,
    b: Vec3,
}

/// What one texel gets from the high mesh.
#[derive(Clone, Copy)]
struct Out {
    normal: [f32; 3],
    ao: f32,
    id: [u8; 4],
}

const EMPTY: Out = Out { normal: FLAT, ao: 1.0, id: [0; 4] };

/// Bakes the high mesh onto the low mesh's UV layout at `n`×`n`. Both meshes must share one
/// normalized space (see `Mesh::load_with_transform`).
///
/// Returns None if cancelled or there is no geometry. `progress` counts finished rows (out
/// of `n`).
pub fn bake_maps(
    low: &Mesh,
    high: &Mesh,
    n: u32,
    settings: &HpBakeSettings,
    want: HpWant,
    progress: Option<&AtomicU32>,
    cancel: Option<&AtomicBool>,
) -> Option<HpMaps> {
    if n == 0 || low.indices.len() < 3 || high.indices.len() < 3 {
        return None;
    }
    let texels = rasterize(low, n, settings.smooth_low_normals);
    let nu = n as usize;
    let mut out = vec![EMPTY; nu * nu];
    let face_ids = high_face_ids(high);
    let threads = std::thread::available_parallelism().map(|t| t.get()).unwrap_or(1).min(nu).max(1);
    let rows_per_band = nu.div_ceil(threads);
    let cancelled = AtomicBool::new(false);
    std::thread::scope(|s| {
        for (band, (out_band, tex_band)) in out.chunks_mut(rows_per_band * nu).zip(texels.chunks(rows_per_band * nu)).enumerate() {
            let (high, cancelled, face_ids) = (high, &cancelled, &face_ids);
            s.spawn(move || {
                let first = band * rows_per_band * nu;
                for (r, (row_out, row_tex)) in out_band.chunks_mut(nu).zip(tex_band.chunks(nu)).enumerate() {
                    if cancel.is_some_and(|c| c.load(Ordering::Relaxed)) || cancelled.load(Ordering::Relaxed) {
                        cancelled.store(true, Ordering::Relaxed);
                        return;
                    }
                    for (x, (dst, texel)) in row_out.iter_mut().zip(row_tex).enumerate() {
                        if let Some(t) = texel {
                            *dst = shade(high, face_ids, t, settings, want, first + r * nu + x);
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
    // Rasterized texels without a hit keep their flat values; the empty space around the
    // islands is filled from the nearest covered texel.
    let mut covered: Vec<bool> = texels.iter().map(|t| t.is_some()).collect();
    dilate(&mut out, &mut covered, nu, DILATE_TEXELS);
    Some(HpMaps {
        normal: Some(out.iter().map(|o| o.normal).collect()),
        ao: want.ao.then(|| out.iter().map(|o| o.ao).collect()),
        ids: want.ids.then(|| out.iter().map(|o| o.id).collect()),
    })
}

/// Normal map only, for callers that don't need AO or ids. None if cancelled or empty.
pub fn bake_normal_map(
    low: &Mesh,
    high: &Mesh,
    n: u32,
    settings: &HpBakeSettings,
    progress: Option<&AtomicU32>,
    cancel: Option<&AtomicBool>,
) -> Option<Vec<[f32; 3]>> {
    let want = HpWant { normal: true, ao: false, ids: false };
    bake_maps(low, high, n, settings, want, progress, cancel)?.normal
}

/// Copies covered texels into the uncovered ones next to them, `steps` times. Shared by all
/// the maps so that they stay in step.
fn dilate(out: &mut [Out], covered: &mut [bool], nu: usize, steps: u32) {
    for _ in 0..steps {
        let prev_out = out.to_vec();
        let prev_cov = covered.to_vec();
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

/// Per-triangle id of the high mesh: its material, or its mesh part when it has no materials.
fn high_face_ids(high: &Mesh) -> Vec<u32> {
    let faces = high.triangle_count();
    if high.face_material.len() == faces {
        high.face_material.clone()
    } else {
        high.element_ids().to_vec()
    }
}

/// Casts the texel's ray at the high mesh and derives all maps for the texel.
fn shade(high: &Mesh, face_ids: &[u32], t: &Texel, s: &HpBakeSettings, want: HpWant, texel: usize) -> Out {
    let origin = t.p + t.n * s.front;
    let max_t = s.front + s.rear;
    let Some(hit) = high.raycast(origin, -t.n).filter(|h| h.distance <= max_t) else {
        return EMPTY;
    };
    let mut nh = hit_normal(high, &hit);
    if nh.dot(t.n) < 0.0 {
        nh = -nh;
    }
    let local = Vec3::new(nh.dot(t.t), nh.dot(t.b), nh.dot(t.n)).normalize_or(Vec3::Z);
    let normal = (local * 0.5 + 0.5).into();
    let ao = if want.ao && s.ao_samples > 0 { ambient_occlusion(high, &hit, nh, s, texel) } else { 1.0 };
    let id = if want.ids {
        let [r, g, b] = idmap::id_color(face_ids.get(hit.triangle).copied().unwrap_or(0));
        [r, g, b, 255]
    } else {
        [0; 4]
    };
    Out { normal, ao, id }
}

/// Unoccluded fraction of cosine-weighted rays from the hit point over its hemisphere.
/// The sequence depends only on the texel index, so a bake is reproducible.
fn ambient_occlusion(high: &Mesh, hit: &RayHit, nh: Vec3, s: &HpBakeSettings, texel: usize) -> f32 {
    let origin = Vec3::from(hit.pos) + nh * AO_BIAS;
    let (t0, b0) = (nh.any_orthonormal_vector(), nh.cross(nh.any_orthonormal_vector()));
    let seed = hash(texel as u32);
    let mut open = 0u32;
    for k in 0..s.ao_samples {
        let u1 = unit(hash(seed ^ hash(2 * k + 1)));
        let u2 = unit(hash(seed ^ hash(2 * k + 2)));
        // Cosine-weighted: z = sqrt(u1), azimuth 2*pi*u2.
        let (z, r) = (u1.sqrt(), (1.0 - u1).sqrt());
        let phi = std::f32::consts::TAU * u2;
        let dir = t0 * (r * phi.cos()) + b0 * (r * phi.sin()) + nh * z;
        match high.raycast(origin, dir) {
            Some(h) if h.distance <= s.ao_distance => {}
            _ => open += 1,
        }
    }
    open as f32 / s.ao_samples as f32
}

fn hash(mut x: u32) -> u32 {
    x ^= x >> 16;
    x = x.wrapping_mul(0x7feb_352d);
    x ^= x >> 15;
    x = x.wrapping_mul(0x846c_a68b);
    x ^ (x >> 16)
}

/// A uniform value in [0, 1) from 24 bits of a hash.
fn unit(h: u32) -> f32 {
    (h >> 8) as f32 * (1.0 / 16_777_216.0)
}

/// Interpolated vertex normal of the high mesh at a hit.
fn hit_normal(high: &Mesh, hit: &RayHit) -> Vec3 {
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
    n.normalize_or(Vec3::Z)
}

/// Mean texel edge length in mesh units: sqrt(3D area / UV area) per UV unit, over `n` texels.
pub fn texel_size(mesh: &Mesh, n: u32) -> f32 {
    let (mut area3, mut area_uv) = (0.0f64, 0.0f64);
    for tri in mesh.indices.as_chunks::<3>().0 {
        let v: [Vertex; 3] = tri.map(|k| mesh.vertices[k as usize]);
        let (p0, p1, p2) = (Vec3::from(v[0].pos), Vec3::from(v[1].pos), Vec3::from(v[2].pos));
        area3 += 0.5 * (p1 - p0).cross(p2 - p0).length() as f64;
        let (u0, u1, u2) = (Vec2::from(v[0].uv), Vec2::from(v[1].uv), Vec2::from(v[2].uv));
        area_uv += 0.5 * (u1 - u0).perp_dot(u2 - u0).abs() as f64;
    }
    if area3 <= 0.0 || area_uv <= 0.0 || n == 0 {
        return 1.0 / n.max(1) as f32;
    }
    (area3 / area_uv).sqrt() as f32 / n as f32
}

/// Curvature from the normal map, in the vertex curvature convention: 0.5 flat, above 0.5
/// convex, below concave. It is the divergence of the normal's xy over the neighbouring
/// texels (per mesh unit, using `texel_len`), normalized so the 95th percentile of |k| maps
/// to the edge of the range. Texels the bake did not cover (flat normal) are 0.5 and take
/// no part in the differences, so the coverage border does not show up as an edge.
pub fn curvature_map(normal: &[[f32; 3]], n: u32, texel_len: f32) -> Vec<f32> {
    let nu = n as usize;
    let valid: Vec<bool> = normal.iter().map(|c| *c != FLAT).collect();
    let xy = |i: usize| -> Vec2 {
        let c = normal[i];
        Vec2::new(c[0] * 2.0 - 1.0, c[1] * 2.0 - 1.0)
    };
    // Central difference along one axis (step = index offset), one-sided at the border of
    // the valid area, zero when neither neighbour is valid.
    let diff = |minus: Option<usize>, plus: Option<usize>, c: Vec2| -> Vec2 {
        let p = plus.filter(|&j| valid[j]).map(xy);
        let m = minus.filter(|&j| valid[j]).map(xy);
        match (m, p) {
            (Some(m), Some(p)) => (p - m) * 0.5,
            (None, Some(p)) => p - c,
            (Some(m), None) => c - m,
            (None, None) => Vec2::ZERO,
        }
    };
    let mut k = vec![0.0f32; nu * nu];
    let texel_len = texel_len.max(1e-9);
    for y in 0..nu {
        for x in 0..nu {
            let i = y * nu + x;
            if !valid[i] {
                continue;
            }
            let c = xy(i);
            let dx = diff((x > 0).then(|| i - 1), (x + 1 < nu).then(|| i + 1), c);
            let dy = diff((y > 0).then(|| i - nu), (y + 1 < nu).then(|| i + nu), c);
            // d(nx)/du + d(ny)/dv
            k[i] = (dx.x + dy.y) / texel_len;
        }
    }
    let mut abs: Vec<f32> = k.iter().zip(&valid).filter(|(_, v)| **v).map(|(k, _)| k.abs()).filter(|a| *a > 1e-6).collect();
    abs.sort_by(|a, b| a.total_cmp(b));
    let scale = if abs.is_empty() { 1.0 } else { abs[((abs.len() as f32 * 0.95) as usize).min(abs.len() - 1)] };
    k.iter()
        .zip(&valid)
        .map(|(k, v)| if *v { (0.5 + 0.5 * (k / scale)).clamp(0.0, 1.0) } else { 0.5 })
        .collect()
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
