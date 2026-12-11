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
    /// Turned 90° in the layout.
    rot: bool,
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
    let charts = grow_charts(&adj, &fnrm, &area, tris, &pos, opts.angle_deg);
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
/// around a tube until early faces flipped.) Faces that would overlap in the projection are
/// left to later charts (see `grow_region`), and tiny charts are merged into neighbours.
fn grow_charts(adj: &[Vec<u32>], fnrm: &[Vec3], area: &[f32], tris: &[[u32; 3]], pos: &[Vec3], angle_deg: f32) -> Vec<(Vec<u32>, Vec3)> {
    let mut order: Vec<u32> = (0..fnrm.len() as u32).collect();
    order.sort_by(|&a, &b| area[b as usize].total_cmp(&area[a as usize]).then(a.cmp(&b)));
    let cell = mean_edge(tris, pos);
    let mut owner = vec![u32::MAX; fnrm.len()];
    let mut charts: Vec<(Vec<u32>, Vec3)> = Vec::new();
    for &seed in &order {
        if owner[seed as usize] != u32::MAX {
            continue;
        }
        let ci = charts.len() as u32;
        charts.push(grow_region(seed, ci, angle_deg, adj, fnrm, area, tris, pos, cell, &mut owner));
    }
    merge_tiny(&mut charts, adj, fnrm, area, tris, pos, angle_deg);
    charts
}

/// Mean 3D edge length: the cell size of the overlap grids (projection only shrinks edges).
fn mean_edge(tris: &[[u32; 3]], pos: &[Vec3]) -> f32 {
    let mut sum = 0.0f64;
    for t in tris {
        for i in 0..3 {
            sum += (pos[t[(i + 1) % 3] as usize] - pos[t[i] as usize]).length() as f64;
        }
    }
    ((sum / (tris.len().max(1) * 3) as f64) as f32).max(1e-6)
}

/// Projected triangles of one chart in a hashed grid, for overlap tests while it grows.
/// Triangles spanning more than `MAX_CELLS` cells go to a list that every test checks.
struct OverlapGrid {
    cell: f32,
    /// Penetration below this counts as touching. Shared edges project to the same line only
    /// up to rounding, which on dense meshes is close to 1e-5 of an edge: a smaller tolerance
    /// split smooth spheres into hundreds of charts.
    eps: f32,
    cells: std::collections::HashMap<(i32, i32), Vec<u32>, FastHash>,
    big: Vec<u32>,
    tris: Vec<[Vec2; 3]>,
}

const MAX_CELLS: i32 = 64;

/// A multiplicative hash for small integer keys: the grids do millions of lookups, and the
/// default SipHash made the unwrap of a 200k-triangle mesh ten times slower.
#[derive(Default)]
struct FxHasher(u64);

impl std::hash::Hasher for FxHasher {
    fn finish(&self) -> u64 {
        self.0
    }
    fn write(&mut self, bytes: &[u8]) {
        for &b in bytes {
            self.write_u64(b as u64);
        }
    }
    fn write_u32(&mut self, i: u32) {
        self.write_u64(i as u64);
    }
    fn write_i32(&mut self, i: i32) {
        self.write_u64(i as u32 as u64);
    }
    fn write_u64(&mut self, i: u64) {
        self.0 = (self.0.rotate_left(5) ^ i).wrapping_mul(0x51_7c_c1_b7_27_22_0a_95);
    }
}

type FastHash = std::hash::BuildHasherDefault<FxHasher>;

impl OverlapGrid {
    fn new(cell: f32) -> Self {
        Self { cell, eps: 1e-3 * cell, cells: Default::default(), big: Vec::new(), tris: Vec::new() }
    }

    fn range(&self, p: &[Vec2; 3]) -> (i32, i32, i32, i32) {
        let (mn, mx) = (p[0].min(p[1]).min(p[2]) / self.cell, p[0].max(p[1]).max(p[2]) / self.cell);
        (mn.x.floor() as i32, mx.x.floor() as i32, mn.y.floor() as i32, mx.y.floor() as i32)
    }

    /// True when `p` overlaps a triangle already in the grid (shared edges and corners don't
    /// count).
    fn hits(&self, p: &[Vec2; 3]) -> bool {
        if self.big.iter().any(|&i| tri_overlap(&self.tris[i as usize], p, self.eps)) {
            return true;
        }
        let (x0, x1, y0, y1) = self.range(p);
        if (x1 - x0 + 1) * (y1 - y0 + 1) > MAX_CELLS * MAX_CELLS {
            return self.tris.iter().any(|t| tri_overlap(t, p, self.eps));
        }
        for y in y0..=y1 {
            for x in x0..=x1 {
                if let Some(list) = self.cells.get(&(x, y)) {
                    if list.iter().any(|&i| tri_overlap(&self.tris[i as usize], p, self.eps)) {
                        return true;
                    }
                }
            }
        }
        false
    }

    fn insert(&mut self, p: [Vec2; 3]) {
        let i = self.tris.len() as u32;
        let (x0, x1, y0, y1) = self.range(&p);
        self.tris.push(p);
        if (x1 - x0 + 1) * (y1 - y0 + 1) > MAX_CELLS * MAX_CELLS {
            self.big.push(i);
            return;
        }
        for y in y0..=y1 {
            for x in x0..=x1 {
                self.cells.entry((x, y)).or_default().push(i);
            }
        }
    }
}

/// Breadth-first growth from `seed` over faces whose normal stays within `limit_deg` of the
/// seed's normal. A face whose projection would overlap a face already in the chart is left
/// out (a strip that curls back over itself, a spiral ramp): it seeds a later chart. Claims the
/// faces in `owner` for chart `ci`.
#[allow(clippy::too_many_arguments)]
fn grow_region(seed: u32, ci: u32, limit_deg: f32, adj: &[Vec<u32>], fnrm: &[Vec3], area: &[f32], tris: &[[u32; 3]], pos: &[Vec3], cell: f32, owner: &mut [u32]) -> (Vec<u32>, Vec3) {
    let cos_limit = limit_deg.to_radians().cos();
    let seed_n = fnrm[seed as usize].normalize_or(Vec3::Y);
    let (t, b) = frame(seed_n);
    let project = |f: u32| tris[f as usize].map(|k| Vec2::new(pos[k as usize].dot(t), pos[k as usize].dot(b)));
    let mut grid = OverlapGrid::new(cell);
    let mut rejected: std::collections::HashSet<u32, FastHash> = Default::default();
    owner[seed as usize] = ci;
    grid.insert(project(seed));
    let mut faces = vec![seed];
    let mut head = 0;
    while head < faces.len() {
        let f = faces[head] as usize;
        head += 1;
        for &g in &adj[f] {
            if owner[g as usize] != u32::MAX || rejected.contains(&g) {
                continue;
            }
            let n = fnrm[g as usize].normalize_or_zero();
            // Degenerate faces have no direction: they join whatever touches them.
            let degenerate = area[g as usize] <= 1e-12;
            if !degenerate && n.dot(seed_n) < cos_limit {
                continue;
            }
            let p = project(g);
            // Slivers in projection have no area to overlap with.
            let flat = (p[1] - p[0]).perp_dot(p[2] - p[0]).abs() <= 1e-12;
            if !degenerate && !flat && grid.hits(&p) {
                rejected.insert(g);
                continue;
            }
            owner[g as usize] = ci;
            if !flat {
                grid.insert(p);
            }
            faces.push(g);
        }
    }
    (faces, seed_n)
}

/// Charts smaller than this many faces, or than this fraction of the mesh area, are merged
/// into a neighbour when the neighbour's projection still fits them.
const TINY_FACES: usize = 4;
const TINY_AREA: f32 = 1e-3;

/// Merges tiny charts into the edge-adjacent chart whose projection normal is closest, if every
/// face of the tiny chart stays within the angle limit of that normal and the merged chart
/// still lays out without overlap.
fn merge_tiny(charts: &mut Vec<(Vec<u32>, Vec3)>, adj: &[Vec<u32>], fnrm: &[Vec3], area: &[f32], tris: &[[u32; 3]], pos: &[Vec3], angle_deg: f32) {
    let cos_limit = angle_deg.to_radians().cos();
    let total: f32 = area.iter().sum();
    let mut owner = vec![u32::MAX; fnrm.len()];
    for (ci, (faces, _)) in charts.iter().enumerate() {
        for &f in faces {
            owner[f as usize] = ci as u32;
        }
    }
    let chart_area = |faces: &[u32]| -> f32 { faces.iter().map(|&f| area[f as usize]).sum() };
    let mut tiny: Vec<usize> = (0..charts.len())
        .filter(|&c| charts[c].0.len() < TINY_FACES || chart_area(&charts[c].0) < TINY_AREA * total)
        .collect();
    tiny.sort_by(|&a, &b| chart_area(&charts[a].0).total_cmp(&chart_area(&charts[b].0)).then(a.cmp(&b)));
    for c in tiny {
        if charts[c].0.is_empty() {
            continue;
        }
        let own = c as u32;
        let own_faces = charts[c].0.clone();
        // Neighbour charts, closest projection normal first.
        let mut cands: Vec<u32> = Vec::new();
        for &f in &own_faces {
            for &g in &adj[f as usize] {
                let o = owner[g as usize];
                if o != u32::MAX && o != own && !cands.contains(&o) {
                    cands.push(o);
                }
            }
        }
        cands.sort_by(|&a, &b| charts[b as usize].1.dot(charts[c].1).total_cmp(&charts[a as usize].1.dot(charts[c].1)).then(a.cmp(&b)));
        for cand in cands {
            let cand_n = charts[cand as usize].1;
            let fits_normal = own_faces.iter().all(|&f| area[f as usize] <= 1e-12 || fnrm[f as usize].normalize_or_zero().dot(cand_n) >= cos_limit);
            if !fits_normal {
                continue;
            }
            let mut merged = charts[cand as usize].0.clone();
            merged.extend_from_slice(&own_faces);
            if chart_overlaps(&merged, cand_n, tris, pos) {
                continue;
            }
            for &f in &own_faces {
                owner[f as usize] = cand;
            }
            charts[cand as usize].0 = merged;
            charts[c].0.clear();
            break;
        }
    }
    charts.retain(|(faces, _)| !faces.is_empty());
}

/// Orthonormal basis (t, b) of the projection plane with normal `n`.
fn frame(n: Vec3) -> (Vec3, Vec3) {
    let t = n.any_orthonormal_vector();
    (t, n.cross(t))
}

/// True when two triangles of the chart overlap in its projection along `n`. Triangles that
/// only share an edge or a corner don't count. Uses a uniform grid, so the cost stays near
/// linear in the chart's size.
fn chart_overlaps(faces: &[u32], n: Vec3, tris: &[[u32; 3]], pos: &[Vec3]) -> bool {
    if faces.len() < 2 {
        return false;
    }
    let (t, b) = frame(n);
    let mut tri2: Vec<[Vec2; 3]> = Vec::with_capacity(faces.len());
    for &f in faces {
        let p = tris[f as usize].map(|k| {
            let q = pos[k as usize];
            Vec2::new(q.dot(t), q.dot(b))
        });
        // Skip slivers: their projection has no area to overlap with.
        if (p[1] - p[0]).perp_dot(p[2] - p[0]).abs() > 1e-12 {
            tri2.push(p);
        }
    }
    let (mut lo, mut hi) = (Vec2::splat(f32::MAX), Vec2::splat(f32::MIN));
    for p in &tri2 {
        for v in p {
            lo = lo.min(*v);
            hi = hi.max(*v);
        }
    }
    let diag = (hi - lo).length();
    if tri2.len() < 2 || diag <= 0.0 {
        return false;
    }
    let eps = 1e-5 * diag;
    let g = ((tri2.len() as f32).sqrt().ceil() as usize).clamp(1, 512);
    let cell = (hi - lo).max(Vec2::splat(1e-30)) / g as f32;
    let mut grid: Vec<Vec<u32>> = vec![Vec::new(); g * g];
    let cell_range = |p: &[Vec2; 3]| {
        let (mn, mx) = (p[0].min(p[1]).min(p[2]), p[0].max(p[1]).max(p[2]));
        let x0 = (((mn.x - lo.x) / cell.x) as usize).min(g - 1);
        let x1 = (((mx.x - lo.x) / cell.x) as usize).min(g - 1);
        let y0 = (((mn.y - lo.y) / cell.y) as usize).min(g - 1);
        let y1 = (((mx.y - lo.y) / cell.y) as usize).min(g - 1);
        (x0, x1, y0, y1)
    };
    for (i, p) in tri2.iter().enumerate() {
        let (x0, x1, y0, y1) = cell_range(p);
        for y in y0..=y1 {
            for x in x0..=x1 {
                grid[y * g + x].push(i as u32);
            }
        }
    }
    for list in &grid {
        for (k, &i) in list.iter().enumerate() {
            for &j in &list[k + 1..] {
                if tri_overlap(&tri2[i as usize], &tri2[j as usize], eps) {
                    return true;
                }
            }
        }
    }
    false
}

/// Separating-axis test for two 2D triangles. Penetration below `eps` counts as separated,
/// so shared edges and corners don't register as overlap.
fn tri_overlap(a: &[Vec2; 3], b: &[Vec2; 3], eps: f32) -> bool {
    for tri in [a, b] {
        for i in 0..3 {
            let e = tri[(i + 1) % 3] - tri[i];
            let axis = Vec2::new(-e.y, e.x);
            let len = axis.length();
            if len <= 0.0 {
                continue;
            }
            let proj = |t: &[Vec2; 3]| {
                let (mut mn, mut mx) = (f32::MAX, f32::MIN);
                for v in t {
                    let d = v.dot(axis);
                    mn = mn.min(d);
                    mx = mx.max(d);
                }
                (mn, mx)
            };
            let (amin, amax) = proj(a);
            let (bmin, bmax) = proj(b);
            if amax.min(bmax) - amin.max(bmin) <= eps * len {
                return false;
            }
        }
    }
    true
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
            Chart { faces, t, b, cos, sin, min, size, place: Vec2::ZERO, rot: false }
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

/// Top edge of the packed charts so far, as a function of x: a list of horizontal segments
/// covering [0, 1] left to right. Used by the skyline (bottom-left) packer.
struct Skyline {
    /// (left x, width, top y) per segment.
    segs: Vec<(f32, f32, f32)>,
}

impl Skyline {
    fn new() -> Self {
        Skyline { segs: vec![(0.0, 1.0, 0.0)] }
    }

    /// Lowest position (x, y) where a w×h box fits inside the unit width, or None if it can't
    /// fit horizontally. Ties go to the leftmost position.
    fn find(&self, w: f32, h: f32) -> Option<(f32, f32)> {
        const EPS: f32 = 1e-6;
        if w > 1.0 + EPS {
            return None;
        }
        let mut best: Option<(f32, f32)> = None;
        for i in 0..self.segs.len() {
            let x = self.segs[i].0;
            if x + w > 1.0 + EPS {
                break;
            }
            let mut y = 0.0f32;
            let mut j = i;
            loop {
                y = y.max(self.segs[j].2);
                if self.segs[j].0 + self.segs[j].1 >= x + w - EPS || j + 1 == self.segs.len() {
                    break;
                }
                j += 1;
            }
            let better = match best {
                None => true,
                Some((bx, by)) => y + h < by + h - EPS || (y + h <= by + h + EPS && x < bx),
            };
            if better {
                best = Some((x, y));
            }
        }
        best
    }

    /// Records a w×h box placed at (x, y).
    fn place(&mut self, x: f32, y: f32, w: f32, h: f32) {
        let (x1, top) = (x + w, y + h);
        let mut out: Vec<(f32, f32, f32)> = Vec::with_capacity(self.segs.len() + 2);
        for &(sx, sw, sy) in &self.segs {
            let (a, b) = (sx, sx + sw);
            if a < x {
                out.push((a, x.min(b) - a, sy));
            }
            if b > x1 {
                let l = a.max(x1);
                out.push((l, b - l, sy));
            }
        }
        out.push((x, w, top));
        out.sort_by(|p, q| p.0.total_cmp(&q.0));
        // Merge neighbours at the same height so the skyline stays short.
        let mut merged: Vec<(f32, f32, f32)> = Vec::with_capacity(out.len());
        for s in out {
            match merged.last_mut() {
                Some(last) if (last.2 - s.2).abs() < 1e-9 => last.1 += s.1,
                _ => merged.push(s),
            }
        }
        self.segs = merged;
    }
}

/// Scales every chart by one factor, skyline-packs them into the unit square and returns the
/// mapping from a world position of a chart to its UV. The layout is stored in `place` and
/// `rot`. Each chart may be rotated by 90°, whichever orientation sits lower on the skyline.
fn layout(charts: &mut [Chart], opts: &UnwrapOptions) -> impl Fn(&Chart, Vec3) -> Vec2 {
    let pad = (opts.padding_px / opts.resolution.max(1.0)).max(0.0);
    let total: f32 = charts.iter().map(|c| c.size.x * c.size.y).sum();
    let max_side = charts.iter().map(|c| c.size.max_element()).fold(0.0f32, f32::max);
    let mut scale = if total > 1e-20 { (TARGET_FILL / total).sqrt() } else { 1.0 };
    if max_side > 0.0 {
        scale = scale.min((1.0 - pad) / max_side);
    }

    // Biggest charts first (by longest side, then area, then index), so the tall ones don't
    // strand gaps under the small ones.
    let mut order: Vec<usize> = (0..charts.len()).collect();
    order.sort_by(|&a, &b| {
        let (ca, cb) = (&charts[a], &charts[b]);
        cb.size.max_element().total_cmp(&ca.size.max_element()).then((cb.size.x * cb.size.y).total_cmp(&(ca.size.x * ca.size.y))).then(a.cmp(&b))
    });
    // Returns the stack height, or infinity when a chart is wider than the unit square.
    let pack = |scale: f32, charts: &mut [Chart]| -> f32 {
        let mut sky = Skyline::new();
        let mut top = 0.0f32;
        for &i in &order {
            let (w, h) = (charts[i].size.x * scale + pad, charts[i].size.y * scale + pad);
            let a = sky.find(w, h);
            let b = sky.find(h, w);
            let choice = match (a, b) {
                (None, None) => return f32::INFINITY,
                (Some((x, y)), None) => (false, x, y),
                (None, Some((x, y))) => (true, x, y),
                (Some((xa, ya)), Some((xb, yb))) => {
                    if ya + h <= yb + w { (false, xa, ya) } else { (true, xb, yb) }
                }
            };
            let (rot, x, y) = choice;
            let (pw, ph) = if rot { (h, w) } else { (w, h) };
            sky.place(x, y, pw, ph);
            charts[i].rot = rot;
            charts[i].place = Vec2::new(x, y);
            top = top.max(y + ph);
        }
        top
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
        // A 90° turn maps the chart's (w, h) box to (h, w): (x, y) -> (h - y, x).
        let l = if c.rot { Vec2::new(c.size.y - l.y, l.x) } else { l };
        c.place + l * scale
    }
}
