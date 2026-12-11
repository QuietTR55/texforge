//! Automatic UV unwrapping for meshes that have no UVs (or unusable ones).
//!
//! Pipeline: weld the vertices by position, grow charts over edge-adjacent triangles while
//! the face normal stays within `angle_deg` of the chart's average normal, project every chart
//! onto the plane of its average normal, rotate it to its minimum-area bounding rectangle,
//! then shelf-pack the charts into the unit square with a padding gap. All charts share one
//! scale, so texel density is uniform. Triangles keep their order, so `face_material` stays
//! aligned. Deterministic: seeds are chosen by area with the index as the tie breaker.

use crate::mesh::{Mesh, Vertex};
use glam::{Vec2, Vec3};
use std::collections::HashMap;

/// Options for `unwrap`.
#[derive(Clone, Copy, Debug)]
pub struct UnwrapOptions {
    /// Largest angle between a face normal and its chart's average normal, in degrees.
    pub angle_deg: f32,
    /// Gap between charts in texels, measured at `resolution`.
    pub padding_px: f32,
    /// Texture resolution the padding refers to.
    pub resolution: f32,
}

impl Default for UnwrapOptions {
    fn default() -> Self {
        UnwrapOptions { angle_deg: 66.0, padding_px: 4.0, resolution: 2048.0 }
    }
}

/// Fraction of the unit square the charts aim to cover before shrinking to fit.
const TARGET_FILL: f32 = 0.92;

/// A grown chart: its faces and the 2D frame its faces are projected into.
struct Chart {
    faces: Vec<u32>,
    /// Orthonormal basis of the projection plane (t, b); n = t x b.
    t: Vec3,
    b: Vec3,
    /// Rotation applied after projection, and the offset that puts the minimum corner at 0.
    cos: f32,
    sin: f32,
    min: Vec2,
    /// Size of the rotated bounding rectangle, in world units.
    size: Vec2,
    /// Lower-left corner of the chart in the packed layout (unit square coordinates).
    place: Vec2,
}

impl Chart {
    /// Chart-local coordinates of a world position, before scaling.
    fn local(&self, p: Vec3) -> Vec2 {
        let x = p.dot(self.t);
        let y = p.dot(self.b);
        Vec2::new(x * self.cos - y * self.sin, x * self.sin + y * self.cos) - self.min
    }
}

/// Returns a copy of `mesh` with new UVs in [0, 1]. Positions, normals, `face_material` and
/// the triangle order are kept; vertices are split where two charts meet. Tangents and
/// curvature are recomputed for the new UVs.
pub fn unwrap(mesh: &Mesh, opts: &UnwrapOptions) -> Mesh {
    let tris = mesh.indices.as_chunks::<3>().0;
    let nf = tris.len();
    let pos: Vec<Vec3> = mesh.vertices.iter().map(|v| Vec3::from(v.pos)).collect();

    // Face normals (area weighted, so the length is twice the triangle area).
    let fnrm: Vec<Vec3> = tris
        .iter()
        .map(|t| {
            let [a, b, c] = t.map(|k| pos[k as usize]);
            (b - a).cross(c - a)
        })
        .collect();
    let area: Vec<f32> = fnrm.iter().map(|n| 0.5 * n.length()).collect();

    let adj = face_adjacency(tris, &pos);
    let charts = grow_charts(&adj, &fnrm, &area, opts.angle_deg);
    let mut charts = fit_charts(charts, tris, &pos);
    let uv_of = layout(&mut charts, opts);

    // Per-chart vertex copies: a vertex shared by two charts gets one copy per chart.
    let mut vertices: Vec<Vertex> = Vec::new();
    let mut indices: Vec<u32> = vec![0; nf * 3];
    let mut copies: HashMap<(u32, u32), u32> = HashMap::new();
    // Original vertex of every new one, to carry the vertex colors over.
    let mut source: Vec<u32> = Vec::new();
    for (ci, chart) in charts.iter().enumerate() {
        for &f in &chart.faces {
            let f = f as usize;
            for j in 0..3 {
                let vi = tris[f][j];
                let idx = *copies.entry((vi, ci as u32)).or_insert_with(|| {
                    let src = &mesh.vertices[vi as usize];
                    let uv = uv_of(chart, pos[vi as usize]);
                    vertices.push(Vertex { pos: src.pos, normal: src.normal, uv: uv.into(), color: src.color, ..Default::default() });
                    source.push(vi);
                    (vertices.len() - 1) as u32
                });
                indices[f * 3 + j] = idx;
            }
        }
    }

    let mut out = Mesh::new(mesh.name.clone(), vertices, indices);
    out.face_material = mesh.face_material.clone();
    out.normalization = mesh.normalization;
    if mesh.colors.len() == mesh.vertices.len() && !mesh.colors.is_empty() {
        out.set_colors(source.iter().map(|&i| mesh.colors[i as usize]).collect());
    }
    out.compute_tangents();
    out.compute_curvature();
    out
}

/// Pairs of edge-adjacent faces, found through welded (position-based) vertex ids.
fn face_adjacency(tris: &[[u32; 3]], pos: &[Vec3]) -> Vec<Vec<u32>> {
    let mut weld_map: HashMap<[u32; 3], u32> = HashMap::new();
    let weld: Vec<u32> = pos
        .iter()
        .map(|p| {
            let key = p.to_array().map(|c| (c * 1e5).round() as i32 as u32);
            let n = weld_map.len() as u32;
            *weld_map.entry(key).or_insert(n)
        })
        .collect();
    let mut edges: Vec<(u32, u32, u32)> = Vec::with_capacity(tris.len() * 3);
    for (f, t) in tris.iter().enumerate() {
        for (a, b) in [(t[0], t[1]), (t[1], t[2]), (t[2], t[0])] {
            let (wa, wb) = (weld[a as usize], weld[b as usize]);
            if wa != wb {
                edges.push((wa.min(wb), wa.max(wb), f as u32));
            }
        }
    }
    edges.sort_unstable();
    let mut adj: Vec<Vec<u32>> = vec![Vec::new(); tris.len()];
    let mut i = 0;
    while i < edges.len() {
        let mut j = i + 1;
        while j < edges.len() && edges[j].0 == edges[i].0 && edges[j].1 == edges[i].1 {
            j += 1;
        }
        // Manifold edges have two faces; non-manifold ones link every pair.
        for x in i..j {
            for y in i..j {
                if x != y && edges[x].2 != edges[y].2 {
                    adj[edges[x].2 as usize].push(edges[y].2);
                }
            }
        }
        i = j;
    }
    for a in &mut adj {
        a.sort_unstable();
        a.dedup();
    }
    adj
}

/// Region growing. A chart's projection normal is its seed's normal, fixed for the whole
/// chart: a neighbor joins only while its normal stays within the angle limit of it. Every
/// face then sits within that angle of the projection normal, so no face folds over and the
/// UV orientation is the same everywhere. (A running average would let a long chart drift
/// around a tube until early faces flipped.)
fn grow_charts(adj: &[Vec<u32>], fnrm: &[Vec3], area: &[f32], angle_deg: f32) -> Vec<(Vec<u32>, Vec3)> {
    let cos_limit = angle_deg.to_radians().cos();
    let mut order: Vec<u32> = (0..fnrm.len() as u32).collect();
    order.sort_by(|&a, &b| area[b as usize].total_cmp(&area[a as usize]).then(a.cmp(&b)));
    let mut owner = vec![u32::MAX; fnrm.len()];
    let mut charts = Vec::new();
    for &seed in &order {
        if owner[seed as usize] != u32::MAX {
            continue;
        }
        let ci = charts.len() as u32;
        owner[seed as usize] = ci;
        let mut faces = vec![seed];
        let seed_n = fnrm[seed as usize].normalize_or(Vec3::Y);
        let mut head = 0;
        while head < faces.len() {
            let f = faces[head] as usize;
            head += 1;
            for &g in &adj[f] {
                if owner[g as usize] != u32::MAX {
                    continue;
                }
                let n = fnrm[g as usize].normalize_or_zero();
                // Degenerate faces have no direction: they join whatever touches them.
                let fits = area[g as usize] <= 1e-12 || n.dot(seed_n) >= cos_limit;
                if fits {
                    owner[g as usize] = ci;
                    faces.push(g);
                }
            }
        }
        charts.push((faces, seed_n));
    }
    charts
}

/// Builds the projection frame and the minimum-area rectangle of every chart.
fn fit_charts(grown: Vec<(Vec<u32>, Vec3)>, tris: &[[u32; 3]], pos: &[Vec3]) -> Vec<Chart> {
    grown
        .into_iter()
        .map(|(faces, n)| {
            let t = n.any_orthonormal_vector();
            let b = n.cross(t);
            // Hull of the projected corners; the rectangle search only needs the hull.
            let mut pts: Vec<Vec2> = Vec::with_capacity(faces.len() * 3);
            for &f in &faces {
                for &k in &tris[f as usize] {
                    let p = pos[k as usize];
                    pts.push(Vec2::new(p.dot(t), p.dot(b)));
                }
            }
            let hull = convex_hull(pts);
            let (mut best_area, mut best) = (f32::MAX, (0.0f32, 0.0f32, Vec2::ZERO, Vec2::ZERO));
            for deg in 0..90 {
                let (s, c) = (deg as f32).to_radians().sin_cos();
                let (mut mn, mut mx) = (Vec2::splat(f32::MAX), Vec2::splat(f32::MIN));
                for p in &hull {
                    let r = Vec2::new(p.x * c - p.y * s, p.x * s + p.y * c);
                    mn = mn.min(r);
                    mx = mx.max(r);
                }
                let size = (mx - mn).max(Vec2::ZERO);
                let a = size.x * size.y;
                if a < best_area {
                    best_area = a;
                    best = (c, s, mn, size);
                }
            }
            let (cos, sin, min, size) = best;
            Chart { faces, t, b, cos, sin, min, size, place: Vec2::ZERO }
        })
        .collect()
}

/// Andrew's monotone chain. Returns the hull counter-clockwise without repeated points.
fn convex_hull(mut pts: Vec<Vec2>) -> Vec<Vec2> {
    pts.sort_by(|a, b| a.x.total_cmp(&b.x).then(a.y.total_cmp(&b.y)));
    pts.dedup();
    if pts.len() < 3 {
        return pts;
    }
    let cross = |o: Vec2, a: Vec2, b: Vec2| (a - o).perp_dot(b - o);
    let mut hull: Vec<Vec2> = Vec::with_capacity(pts.len() * 2);
    for &p in &pts {
        while hull.len() >= 2 && cross(hull[hull.len() - 2], hull[hull.len() - 1], p) <= 0.0 {
            hull.pop();
        }
        hull.push(p);
    }
    let lower = hull.len() + 1;
    for &p in pts.iter().rev().skip(1) {
        while hull.len() >= lower && cross(hull[hull.len() - 2], hull[hull.len() - 1], p) <= 0.0 {
            hull.pop();
        }
        hull.push(p);
    }
    hull.pop();
    hull
}

/// Scales every chart by one factor, shelf-packs them into the unit square and returns the
/// mapping from a world position of a chart to its UV. The layout is stored in `place`.
fn layout(charts: &mut [Chart], opts: &UnwrapOptions) -> impl Fn(&Chart, Vec3) -> Vec2 {
    let pad = (opts.padding_px / opts.resolution.max(1.0)).max(0.0);
    let total: f32 = charts.iter().map(|c| c.size.x * c.size.y).sum();
    let max_w = charts.iter().map(|c| c.size.x).fold(0.0f32, f32::max);
    let max_h = charts.iter().map(|c| c.size.y).fold(0.0f32, f32::max);
    let mut scale = if total > 1e-20 { (TARGET_FILL / total).sqrt() } else { 1.0 };
    let fit_w = if max_w > 0.0 { (1.0 - pad) / max_w } else { f32::MAX };
    let fit_h = if max_h > 0.0 { (1.0 - pad) / max_h } else { f32::MAX };
    scale = scale.min(fit_w).min(fit_h);

    // Charts sorted by height (then width, then index) so each shelf is tidy and stable.
    let mut order: Vec<usize> = (0..charts.len()).collect();
    order.sort_by(|&a, &b| {
        let (ca, cb) = (&charts[a], &charts[b]);
        cb.size.y.total_cmp(&ca.size.y).then(cb.size.x.total_cmp(&ca.size.x)).then(a.cmp(&b))
    });
    let pack = |scale: f32, charts: &mut [Chart]| -> f32 {
        let (mut x, mut y, mut row_h) = (0.0f32, 0.0f32, 0.0f32);
        for &i in &order {
            let w = charts[i].size.x * scale;
            let h = charts[i].size.y * scale;
            if x > 0.0 && x + w > 1.0 {
                x = 0.0;
                y += row_h + pad;
                row_h = 0.0;
            }
            charts[i].place = Vec2::new(x, y);
            x += w + pad;
            row_h = row_h.max(h);
        }
        y + row_h
    };
    // The stack height grows with the scale, so bisect for the largest scale that still fits
    // in the unit square (the target fill is only a starting guess).
    let mut lo = 0.0f32;
    let mut hi = scale;
    for _ in 0..24 {
        if pack(hi, charts) > 1.0 {
            break;
        }
        lo = hi;
        hi *= 1.25;
    }
    for _ in 0..40 {
        let mid = 0.5 * (lo + hi);
        if pack(mid, charts) <= 1.0 {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    let scale = lo;
    pack(scale, charts);
    move |c: &Chart, p: Vec3| {
        let l = c.local(p);
        c.place + l * scale
    }
}
