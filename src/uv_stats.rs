//! UV layout measurements, all on the CPU and needing no GPU: texel density per face and per
//! UV island, UV coverage / overlap of the 0..1 square, out-of-bounds and flipped faces, and
//! the color ramp of the "Texel density" view. The rasters run at [`STAT_RES`]².

use crate::mesh::Mesh;

/// Resolution of the CPU rasters behind the UV statistics and the island lookup.
pub const STAT_RES: u32 = 512;

/// One UV island, as the UV view's tooltip and the 3D island hover describe it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct IslandInfo {
    /// Island id, as in `Mesh::uv_island_ids`.
    pub id: u32,
    pub faces: u32,
    /// Area of the island's triangles in UV space, as a percentage of the 0..1 square.
    /// Overlapping triangles are counted twice.
    pub uv_area_pct: f32,
    /// Texel density relative to the median face of the mesh (1.0 = median).
    pub density_rel: f32,
}

/// Measurements of a mesh's UV layout (see [`uv_stats`]).
#[derive(Clone, Debug, Default)]
pub struct UvStats {
    pub islands: u32,
    /// Share of the 0..1 square covered by at least one triangle, in percent.
    pub coverage_pct: f32,
    /// Share of the covered area that is covered by more than one triangle, in percent.
    /// Overlapping UVs break painting: one texel then belongs to two places on the mesh.
    pub overlap_pct: f32,
    /// Faces with a corner outside 0..1.
    pub oob_faces: u32,
    /// Faces whose UV winding is opposite to the majority of the mesh.
    pub flipped_faces: u32,
    /// Per island, in id order.
    pub island_info: Vec<IslandInfo>,
    /// `STAT_RES`²: island id + 1 of the last triangle covering each texel (0 = empty).
    island_map: Vec<u32>,
}

impl UvStats {
    /// The island under a UV point (0..1), if any triangle covers it.
    pub fn island_at(&self, uv: [f32; 2]) -> Option<u32> {
        if !(0.0..1.0).contains(&uv[0]) || !(0.0..1.0).contains(&uv[1]) {
            return None;
        }
        let x = ((uv[0] * STAT_RES as f32) as usize).min(STAT_RES as usize - 1);
        let y = ((uv[1] * STAT_RES as f32) as usize).min(STAT_RES as usize - 1);
        match self.island_map.get(y * STAT_RES as usize + x).copied().unwrap_or(0) {
            0 => None,
            v => Some(v - 1),
        }
    }
}

/// UV coordinates of face `f`'s corners.
pub fn face_uv(mesh: &Mesh, f: usize) -> [[f32; 2]; 3] {
    [0, 1, 2].map(|k| mesh.vertices[mesh.indices[f * 3 + k] as usize].uv)
}

/// Signed UV area of a triangle (positive = counter-clockwise in UV space), unit square = 1.
fn signed_uv_area(t: [[f32; 2]; 3]) -> f64 {
    let (a, b, c) = (t[0], t[1], t[2]);
    let (ux, uy) = ((b[0] - a[0]) as f64, (b[1] - a[1]) as f64);
    let (vx, vy) = ((c[0] - a[0]) as f64, (c[1] - a[1]) as f64);
    0.5 * (ux * vy - uy * vx)
}

/// World-space area of face `f`.
fn world_area(mesh: &Mesh, f: usize) -> f64 {
    let p = [0, 1, 2].map(|k| glam::Vec3::from(mesh.vertices[mesh.indices[f * 3 + k] as usize].pos).as_dvec3());
    0.5 * (p[1] - p[0]).cross(p[2] - p[0]).length()
}

/// Linear texel density of every face at `res`: texels per world unit, i.e.
/// `sqrt(UV area in texels / world area)`. Zero for degenerate faces. The ratios between
/// faces do not depend on `res`.
pub fn texel_densities(mesh: &Mesh, res: u32) -> Vec<f32> {
    let n = (res as f64) * (res as f64);
    (0..mesh.triangle_count())
        .map(|f| {
            let uv = signed_uv_area(face_uv(mesh, f)).abs() * n;
            let world = world_area(mesh, f);
            if uv > 0.0 && world > 1e-18 { (uv / world).sqrt() as f32 } else { 0.0 }
        })
        .collect()
}

/// Median of the positive values (the average of the two middle ones for an even count);
/// 1.0 when there are none.
pub fn median(values: &[f32]) -> f32 {
    let mut v: Vec<f32> = values.iter().copied().filter(|x| *x > 0.0).collect();
    if v.is_empty() {
        return 1.0;
    }
    v.sort_by(f32::total_cmp);
    let m = v.len() / 2;
    if v.len() % 2 == 1 { v[m] } else { 0.5 * (v[m - 1] + v[m]) }
}

/// Color of a texel density relative to the median (`ratio` = density / median): blue at
/// half, green at the median, red at twice, on a log2 scale, clamped beyond that. sRGB bytes.
pub fn density_color(ratio: f32) -> [u8; 3] {
    let t = ratio.max(1e-6).log2().clamp(-1.0, 1.0);
    let blue = [0.10, 0.35, 1.00];
    let green = [0.10, 0.85, 0.20];
    let red = [1.00, 0.15, 0.10];
    let mix = |a: [f32; 3], b: [f32; 3], s: f32| [0, 1, 2].map(|i| a[i] + (b[i] - a[i]) * s);
    let c = if t < 0.0 { mix(blue, green, t + 1.0) } else { mix(green, red, t) };
    c.map(|x| (x * 255.0).round() as u8)
}

fn edge(a: [f64; 2], b: [f64; 2], c: [f64; 2]) -> f64 {
    (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0])
}

/// Top-left rule: a point exactly on edge `a`→`b` belongs to the triangle only for edges
/// pointing up or left, so the two triangles sharing an edge never both claim it.
fn top_left(a: [f64; 2], b: [f64; 2]) -> bool {
    let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
    dy < 0.0 || (dy == 0.0 && dx > 0.0)
}

/// Calls `f(x, y)` for every texel of a `res`² grid whose center lies inside the UV triangle
/// (texel (x, y) spans uv `x/res..(x+1)/res`, and v runs down like the maps). Degenerate
/// triangles call nothing.
pub fn raster_triangle(tri: [[f32; 2]; 3], res: u32, mut f: impl FnMut(u32, u32)) {
    let n = res as f64;
    let mut p = tri.map(|v| [v[0] as f64 * n, v[1] as f64 * n]);
    let area2 = edge(p[0], p[1], p[2]);
    if !area2.is_finite() || area2 == 0.0 {
        return;
    }
    if area2 < 0.0 {
        p.swap(1, 2);
    }
    let lo = |k: usize| p.iter().map(|v| v[k]).fold(f64::INFINITY, f64::min).floor().clamp(0.0, n) as u32;
    let hi = |k: usize| p.iter().map(|v| v[k]).fold(f64::NEG_INFINITY, f64::max).ceil().clamp(0.0, n) as u32;
    let (x0, x1, y0, y1) = (lo(0), hi(0), lo(1), hi(1));
    for y in y0..y1 {
        for x in x0..x1 {
            let c = [x as f64 + 0.5, y as f64 + 0.5];
            let inside = (0..3).all(|i| {
                let (a, b) = (p[i], p[(i + 1) % 3]);
                let e = edge(a, b, c);
                e > 0.0 || (e == 0.0 && top_left(a, b))
            });
            if inside {
                f(x, y);
            }
        }
    }
}

/// Measures the UV layout of `mesh`. The island statistics use the mesh's UV island ids
/// (`Mesh::uv_island_ids`), so the mesh must be finalized or built with `Mesh::new`.
pub fn uv_stats(mesh: &Mesh) -> UvStats {
    let nf = mesh.triangle_count();
    let res = STAT_RES as usize;
    let uvs: Vec<[[f32; 2]; 3]> = (0..nf).map(|f| face_uv(mesh, f)).collect();
    let areas: Vec<f64> = uvs.iter().map(|t| signed_uv_area(*t)).collect();

    let oob_faces = uvs.iter().filter(|t| t.iter().any(|v| v.iter().any(|c| !(0.0..=1.0).contains(c)))).count() as u32;
    let positive = areas.iter().filter(|a| **a > 0.0).count();
    let negative = areas.iter().filter(|a| **a < 0.0).count();
    let majority_positive = positive >= negative;
    let flipped_faces = areas.iter().filter(|a| if majority_positive { **a < 0.0 } else { **a > 0.0 }).count() as u32;

    let mut count = vec![0u8; res * res];
    let mut island_map = vec![0u32; res * res];
    let island_of = mesh.uv_island_ids();
    for (f, t) in uvs.iter().enumerate() {
        if areas[f] == 0.0 {
            continue;
        }
        let tag = island_of.get(f).map_or(0, |i| i + 1);
        raster_triangle(*t, STAT_RES, |x, y| {
            let i = y as usize * res + x as usize;
            count[i] = count[i].saturating_add(1).min(2);
            island_map[i] = tag;
        });
    }
    let covered = count.iter().filter(|c| **c >= 1).count();
    let overlapped = count.iter().filter(|c| **c >= 2).count();
    let total = (res * res) as f32;
    let coverage_pct = covered as f32 / total * 100.0;
    let overlap_pct = if covered > 0 { overlapped as f32 / covered as f32 * 100.0 } else { 0.0 };

    // Per-island numbers. Density: sqrt(summed UV texels / summed world area), relative to
    // the median face at the same raster size.
    let face_density = texel_densities(mesh, STAT_RES);
    let median_density = median(&face_density);
    let islands = mesh.uv_island_count();
    let mut sums = vec![(0u32, 0f64, 0f64); islands as usize]; // faces, uv area, world area
    for (f, area) in areas.iter().enumerate() {
        if let Some(&i) = island_of.get(f) {
            let s = &mut sums[i as usize];
            s.0 += 1;
            s.1 += area.abs();
            s.2 += world_area(mesh, f);
        }
    }
    let island_info = sums
        .iter()
        .enumerate()
        .map(|(i, &(faces, uv_area, world))| {
            let n = (res * res) as f64;
            let density = if uv_area > 0.0 && world > 1e-18 { (uv_area * n / world).sqrt() as f32 } else { 0.0 };
            IslandInfo {
                id: i as u32,
                faces,
                uv_area_pct: (uv_area * 100.0) as f32,
                density_rel: if density > 0.0 { density / median_density } else { 0.0 },
            }
        })
        .collect();

    UvStats { islands, coverage_pct, overlap_pct, oob_faces, flipped_faces, island_info, island_map }
}
