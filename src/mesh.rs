//! Mesh loading (OBJ / glTF), a procedural default mesh, and per-vertex
//! attributes the painter needs: tangents and a convexity ("curvature") value.

use anyhow::{bail, Context, Result};
use bytemuck::{Pod, Zeroable};
use crate::bvh::{intersect_triangle, Bvh};
use crate::mesh_topology::Topology;
use glam::{Mat4, Vec2, Vec3};
use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, Pod, Zeroable)]
pub struct Vertex {
    pub pos: [f32; 3],
    pub normal: [f32; 3],
    pub uv: [f32; 2],
    /// xyz = tangent along +U, w = handedness so that B(+V, image-down) = cross(N, T) * w
    pub tangent: [f32; 4],
    /// 0.5 = flat, >0.5 convex, <0.5 concave
    pub curvature: f32,
    /// Vertex color in sRGB 0..1 (see `Mesh::colors`); 0 when the mesh has none.
    pub color: [f32; 3],
}

#[derive(Clone)]
pub struct Mesh {
    pub name: String,
    pub vertices: Vec<Vertex>,
    pub indices: Vec<u32>,
    /// Ray-cast hierarchy and face ids, built by `finalize` / `Mesh::new`.
    accel: Option<Arc<MeshAccel>>,
    /// Material index of every triangle, from the file (OBJ `usemtl` groups, glTF primitive
    /// materials). Empty means every face is material 0. Used by the Color ID map.
    pub face_material: Vec<u32>,
    /// (center, scale) applied to the positions at normalization: original = stored * scale
    /// + center. Identity for meshes that were never normalized.
    pub normalization: (Vec3, f32),
    /// Vertex colors, one per vertex in sRGB 0..1, or empty when the file has none. glTF
    /// `COLOR_0` (linear) is converted to sRGB on load; OBJ and FBX colors are taken as they
    /// are. Set through `set_colors`, which also fills `Vertex::color` for the viewport.
    pub colors: Vec<[f32; 3]>,
    /// True when the loader had no UVs and `autouv::unwrap` generated them.
    pub uvs_generated: bool,
}

/// Data derived from the geometry once per mesh.
struct MeshAccel {
    bvh: Bvh,
    topology: Topology,
}

/// Where a ray hits a mesh.
#[derive(Clone, Copy, Debug)]
pub struct RayHit {
    pub distance: f32,
    pub pos: [f32; 3],
    pub uv: [f32; 2],
    pub triangle: usize,
}

impl Mesh {
    pub fn triangle_count(&self) -> usize {
        self.indices.len() / 3
    }

    /// Sets the per-vertex colors (sRGB 0..1). A length that doesn't match the vertex count
    /// clears them. Non-finite components become mid grey. Fills `Vertex::color` too.
    pub fn set_colors(&mut self, colors: Vec<[f32; 3]>) {
        if colors.len() != self.vertices.len() {
            self.colors.clear();
            for v in &mut self.vertices {
                v.color = [1.0; 3];
            }
            return;
        }
        let colors: Vec<[f32; 3]> = colors
            .into_iter()
            .map(|c| c.map(|x| if x.is_finite() { x.clamp(0.0, 1.0) } else { 0.5 }))
            .collect();
        for (v, c) in self.vertices.iter_mut().zip(&colors) {
            v.color = *c;
        }
        self.colors = colors;
    }

    pub fn has_colors(&self) -> bool {
        !self.colors.is_empty()
    }

    /// Builds a mesh from raw geometry and its ray-cast hierarchy and face ids. Doesn't
    /// normalize the mesh or compute tangents and curvature (see `finalize`).
    pub fn new(name: impl Into<String>, vertices: Vec<Vertex>, indices: Vec<u32>) -> Mesh {
        let mut m = Mesh { name: name.into(), vertices, indices, accel: None, face_material: Vec::new(), normalization: (Vec3::ZERO, 1.0), colors: Vec::new(), uvs_generated: false };
        m.build_accel();
        m
    }

    /// (Re)builds the ray-cast hierarchy and the face ids. `finalize` does this; call it again
    /// after editing `vertices` or `indices` by hand (a stale hierarchy is detected only when
    /// the triangle count changed, and then `raycast` falls back to a linear scan).
    pub fn build_accel(&mut self) {
        let bvh = Bvh::build(&self.vertices, &self.indices);
        let topology = Topology::build(self);
        self.accel = Some(Arc::new(MeshAccel { bvh, topology }));
    }

    pub(crate) fn topology(&self) -> Option<&Topology> {
        self.accel.as_deref().map(|a| &a.topology).filter(|t| t.element.len() == self.triangle_count())
    }

    /// Closest intersection of the ray `origin + t * dir` (t > 0) with the mesh, both sides
    /// of each triangle counted (Möller–Trumbore). Uses the BVH built at load.
    pub fn raycast(&self, origin: Vec3, dir: Vec3) -> Option<RayHit> {
        match self.accel.as_deref().map(|a| &a.bvh).filter(|b| b.triangle_count() == self.triangle_count()) {
            Some(bvh) => {
                let (ti, h) = bvh.raycast(&self.vertices, &self.indices, origin, dir)?;
                Some(self.make_hit(origin, dir, ti, h.dist, h.u, h.v))
            }
            None => self.raycast_brute(origin, dir),
        }
    }

    /// Linear scan over every triangle; what `raycast` is checked against.
    pub fn raycast_brute(&self, origin: Vec3, dir: Vec3) -> Option<RayHit> {
        let mut best: Option<(usize, f32, f32, f32)> = None;
        for (ti, t) in self.indices.as_chunks::<3>().0.iter().enumerate() {
            let [a, b, c] = t.map(|k| Vec3::from(self.vertices[k as usize].pos));
            if let Some(h) = intersect_triangle(origin, dir, a, b, c) {
                if best.is_none_or(|b| h.dist < b.1) {
                    best = Some((ti, h.dist, h.u, h.v));
                }
            }
        }
        best.map(|(ti, dist, u, v)| self.make_hit(origin, dir, ti, dist, u, v))
    }

    fn make_hit(&self, origin: Vec3, dir: Vec3, ti: usize, dist: f32, u: f32, v: f32) -> RayHit {
        let [a, b, c] = [0, 1, 2].map(|j| &self.vertices[self.indices[ti * 3 + j] as usize]);
        let w = 1.0 - u - v;
        let uv = Vec2::from(a.uv) * w + Vec2::from(b.uv) * u + Vec2::from(c.uv) * v;
        RayHit { distance: dist, pos: (origin + dir * dist).into(), uv: uv.into(), triangle: ti }
    }

    /// Loads OBJ, glTF, GLB or binary FBX. All sub-meshes are merged into one texture set.
    pub fn load(path: &Path) -> Result<Mesh> {
        let mut mesh = Self::load_raw(path)?;
        mesh.validate()?;
        mesh.finalize();
        Ok(mesh)
    }

    /// Checks a freshly loaded mesh before the engine sees it. Non-finite positions are an
    /// error. Triangles that reference a missing vertex, or are degenerate in their indices,
    /// are dropped (with their material entries). A mesh left without triangles is an error.
    pub(crate) fn validate(&mut self) -> Result<()> {
        if self.vertices.len() > u32::MAX as usize {
            bail!("mesh has too many vertices ({})", self.vertices.len());
        }
        if let Some(i) = self.vertices.iter().position(|v| v.pos.iter().any(|c| !c.is_finite())) {
            bail!("mesh vertex {i} has a NaN or infinite position");
        }
        for v in &mut self.vertices {
            if v.normal.iter().any(|c| !c.is_finite()) {
                v.normal = [0.0, 1.0, 0.0];
            }
            if v.uv.iter().any(|c| !c.is_finite()) {
                v.uv = [0.0, 0.0];
            }
            if v.tangent.iter().any(|c| !c.is_finite()) {
                v.tangent = [1.0, 0.0, 0.0, 1.0];
            }
            if !v.curvature.is_finite() {
                v.curvature = 0.5;
            }
        }
        if self.colors.len() != self.vertices.len() {
            self.colors.clear();
        }
        let n = self.vertices.len() as u32;
        let tris = self.indices.len() / 3;
        self.indices.truncate(tris * 3);
        let keep: Vec<bool> = (0..tris)
            .map(|t| {
                let f = &self.indices[t * 3..t * 3 + 3];
                f.iter().all(|&i| i < n) && f[0] != f[1] && f[1] != f[2] && f[0] != f[2]
            })
            .collect();
        if keep.iter().any(|k| !k) {
            let same_len = self.face_material.len() == tris;
            let mut indices = Vec::with_capacity(self.indices.len());
            let mut materials = Vec::new();
            for (t, k) in keep.iter().enumerate() {
                if *k {
                    indices.extend_from_slice(&self.indices[t * 3..t * 3 + 3]);
                    if same_len {
                        materials.push(self.face_material[t]);
                    }
                }
            }
            self.indices = indices;
            if same_len {
                self.face_material = materials;
            }
        }
        if self.indices.is_empty() {
            bail!("mesh has no valid triangles");
        }
        if self.indices.len() / 3 > crate::robust::MAX_TRIANGLES {
            bail!("mesh has too many triangles ({})", self.indices.len() / 3);
        }
        Ok(())
    }

    /// Loads like `load`, but normalizes with the given (center, scale) instead of the mesh's
    /// own bounds. Used for a high-poly mesh that must share the low-poly mesh's space.
    pub fn load_with_transform(path: &Path, center: Vec3, scale: f32) -> Result<Mesh> {
        let mut mesh = Self::load_raw(path)?;
        mesh.validate()?;
        let scale = scale.max(1e-9);
        for v in &mut mesh.vertices {
            v.pos = ((Vec3::from(v.pos) - center) / scale).into();
        }
        mesh.normalization = (center, scale);
        mesh.compute_tangents();
        mesh.compute_curvature();
        mesh.build_accel();
        Ok(mesh)
    }

    fn load_raw(path: &Path) -> Result<Mesh> {
        let ext = path
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        let mut mesh = match ext.as_str() {
            "obj" => load_obj(path)?,
            "gltf" | "glb" => load_gltf(path)?,
            "fbx" => crate::fbx::load_fbx(path)?,
            _ => bail!("Unsupported mesh format '.{ext}' (use .obj, .gltf, .glb or .fbx)"),
        };
        mesh.name = path
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_else(|| "mesh".into());
        Ok(mesh)
    }

    /// Centers the mesh, scales it to unit radius and computes tangents + curvature.
    pub fn finalize(&mut self) {
        self.normalize_scale();
        self.compute_tangents();
        self.compute_curvature();
        self.build_accel();
    }

    fn normalize_scale(&mut self) {
        if self.vertices.is_empty() {
            return;
        }
        let mut min = Vec3::splat(f32::MAX);
        let mut max = Vec3::splat(f32::MIN);
        for v in &self.vertices {
            let p = Vec3::from(v.pos);
            min = min.min(p);
            max = max.max(p);
        }
        let center = (min + max) * 0.5;
        let radius = self
            .vertices
            .iter()
            .map(|v| (Vec3::from(v.pos) - center).length())
            .fold(0.0f32, f32::max)
            .max(1e-6);
        for v in &mut self.vertices {
            v.pos = ((Vec3::from(v.pos) - center) / radius).into();
        }
        self.normalization = (center, radius);
    }

    pub fn compute_smooth_normals(&mut self) {
        let mut acc = vec![Vec3::ZERO; self.vertices.len()];
        for t in self.indices.as_chunks::<3>().0 {
            let (a, b, c) = (t[0] as usize, t[1] as usize, t[2] as usize);
            let pa = Vec3::from(self.vertices[a].pos);
            let n = (Vec3::from(self.vertices[b].pos) - pa)
                .cross(Vec3::from(self.vertices[c].pos) - pa);
            acc[a] += n;
            acc[b] += n;
            acc[c] += n;
        }
        for (v, n) in self.vertices.iter_mut().zip(acc) {
            v.normal = n.normalize_or(Vec3::Y).into();
        }
    }

    pub(crate) fn compute_tangents(&mut self) {
        let n = self.vertices.len();
        let mut tan = vec![Vec3::ZERO; n];
        let mut bit = vec![Vec3::ZERO; n];
        for t in self.indices.as_chunks::<3>().0 {
            let i = [t[0] as usize, t[1] as usize, t[2] as usize];
            let p: [Vec3; 3] = i.map(|k| Vec3::from(self.vertices[k].pos));
            let w: [Vec2; 3] = i.map(|k| Vec2::from(self.vertices[k].uv));
            let e1 = p[1] - p[0];
            let e2 = p[2] - p[0];
            let d1 = w[1] - w[0];
            let d2 = w[2] - w[0];
            let det = d1.x * d2.y - d2.x * d1.y;
            if det.abs() < 1e-12 {
                continue;
            }
            let r = 1.0 / det;
            let sdir = (e1 * d2.y - e2 * d1.y) * r;
            let tdir = (e2 * d1.x - e1 * d2.x) * r;
            for k in i {
                tan[k] += sdir;
                bit[k] += tdir;
            }
        }
        for (k, v) in self.vertices.iter_mut().enumerate() {
            let nrm = Vec3::from(v.normal);
            let mut t = tan[k] - nrm * nrm.dot(tan[k]);
            if t.length_squared() < 1e-12 {
                t = nrm.any_orthonormal_vector();
            }
            let t = t.normalize();
            let w = if nrm.cross(t).dot(bit[k]) < 0.0 { -1.0 } else { 1.0 };
            v.tangent = [t.x, t.y, t.z, w];
        }
    }

    /// Per-vertex convexity from welded topology. Vertices split by UV seams or
    /// hard edges are welded by position so hard edges register as sharp.
    pub(crate) fn compute_curvature(&mut self) {
        let n = self.vertices.len();
        if n == 0 {
            return;
        }
        let quant = |p: Vec3| -> (i32, i32, i32) {
            let s = 1e5;
            ((p.x * s).round() as i32, (p.y * s).round() as i32, (p.z * s).round() as i32)
        };
        let mut weld_map: HashMap<(i32, i32, i32), u32> = HashMap::new();
        let mut weld = vec![0u32; n];
        let mut wpos: Vec<Vec3> = Vec::new();
        let mut wnrm: Vec<Vec3> = Vec::new();
        for (i, v) in self.vertices.iter().enumerate() {
            let p = Vec3::from(v.pos);
            let id = *weld_map.entry(quant(p)).or_insert_with(|| {
                wpos.push(p);
                wnrm.push(Vec3::ZERO);
                (wpos.len() - 1) as u32
            });
            weld[i] = id;
            wnrm[id as usize] += Vec3::from(v.normal);
        }
        for nn in &mut wnrm {
            *nn = nn.normalize_or(Vec3::Y);
        }
        let wn = wpos.len();
        let mut sum = vec![0.0f32; wn];
        let mut cnt = vec![0u32; wn];
        for t in self.indices.as_chunks::<3>().0 {
            for (a, b) in [(t[0], t[1]), (t[1], t[2]), (t[2], t[0])] {
                let (a, b) = (weld[a as usize] as usize, weld[b as usize] as usize);
                if a == b {
                    continue;
                }
                let d = wpos[b] - wpos[a];
                let l2 = d.length_squared().max(1e-12);
                let k = (wnrm[b] - wnrm[a]).dot(d) / l2;
                sum[a] += k;
                cnt[a] += 1;
                sum[b] += k;
                cnt[b] += 1;
            }
        }
        let curv: Vec<f32> = (0..wn)
            .map(|i| if cnt[i] > 0 { sum[i] / cnt[i] as f32 } else { 0.0 })
            .collect();
        // Robust normalization: 95th percentile of |k| maps to 0.5 offset.
        let mut abs: Vec<f32> = curv.iter().map(|c| c.abs()).filter(|c| *c > 1e-4).collect();
        abs.sort_by(|a, b| a.partial_cmp(b).unwrap());
        let scale = if abs.is_empty() {
            1.0
        } else {
            abs[((abs.len() as f32 * 0.95) as usize).min(abs.len() - 1)].max(1e-4)
        };
        for (i, v) in self.vertices.iter_mut().enumerate() {
            let k = curv[weld[i] as usize] / scale;
            v.curvature = (0.5 + 0.5 * k).clamp(0.0, 1.0);
        }
    }

    /// A rounded cube with one UV island per face (laid out in a 3x3 atlas).
    /// Good default: flat areas, convex edges and clean UVs.
    pub fn rounded_cube(subdiv: u32, bevel: f32) -> Mesh {
        let faces: [(Vec3, Vec3, Vec3); 6] = [
            (Vec3::X, -Vec3::Z, Vec3::Y),
            (-Vec3::X, Vec3::Z, Vec3::Y),
            (Vec3::Y, Vec3::X, -Vec3::Z),
            (-Vec3::Y, Vec3::X, Vec3::Z),
            (Vec3::Z, Vec3::X, Vec3::Y),
            (-Vec3::Z, -Vec3::X, Vec3::Y),
        ];
        let inner = 1.0 - bevel;
        let cell = 1.0 / 3.0;
        let pad = 0.012;
        let mut vertices = Vec::new();
        let mut indices = Vec::new();
        for (fi, (n, u, v)) in faces.iter().enumerate() {
            let base = vertices.len() as u32;
            let (cx, cy) = ((fi % 3) as f32 * cell, (fi / 3) as f32 * cell);
            for j in 0..=subdiv {
                for i in 0..=subdiv {
                    let s = i as f32 / subdiv as f32;
                    let t = j as f32 / subdiv as f32;
                    let p = *n + *u * (s * 2.0 - 1.0) + *v * (t * 2.0 - 1.0);
                    let c = p.clamp(Vec3::splat(-inner), Vec3::splat(inner));
                    let nrm = (p - c).normalize();
                    let pos = c + nrm * bevel;
                    let uv = [
                        cx + pad + s * (cell - 2.0 * pad),
                        cy + pad + (1.0 - t) * (cell - 2.0 * pad),
                    ];
                    vertices.push(Vertex {
                        pos: pos.into(),
                        normal: nrm.into(),
                        uv,
                        ..Default::default()
                    });
                }
            }
            let row = subdiv + 1;
            for j in 0..subdiv {
                for i in 0..subdiv {
                    let a = base + j * row + i;
                    let b = a + 1;
                    let c = a + row + 1;
                    let d = a + row;
                    indices.extend_from_slice(&[a, b, c, a, c, d]);
                }
            }
        }
        let mut m = Mesh { name: "Rounded Cube".into(), vertices, indices, accel: None, face_material: Vec::new(), normalization: (Vec3::ZERO, 1.0), colors: Vec::new(), uvs_generated: false };
        m.finalize();
        m
    }

    /// UV sphere (single island, seam at the back).
    pub fn sphere(segments: u32, rings: u32) -> Mesh {
        let mut vertices = Vec::new();
        let mut indices = Vec::new();
        for r in 0..=rings {
            let v = r as f32 / rings as f32;
            let theta = v * std::f32::consts::PI;
            for s in 0..=segments {
                let u = s as f32 / segments as f32;
                let phi = u * std::f32::consts::TAU;
                let n = Vec3::new(-theta.sin() * phi.cos(), theta.cos(), theta.sin() * phi.sin());
                vertices.push(Vertex { pos: n.into(), normal: n.into(), uv: [u, v], ..Default::default() });
            }
        }
        let row = segments + 1;
        for r in 0..rings {
            for s in 0..segments {
                let a = r * row + s;
                let b = a + row;
                indices.extend_from_slice(&[a, b, a + 1, a + 1, b, b + 1]);
            }
        }
        let mut m = Mesh { name: "Sphere".into(), vertices, indices, accel: None, face_material: Vec::new(), normalization: (Vec3::ZERO, 1.0), colors: Vec::new(), uvs_generated: false };
        m.finalize();
        m
    }
}

fn load_obj(path: &Path) -> Result<Mesh> {
    let (models, _) = tobj::load_obj(
        path,
        &tobj::LoadOptions { single_index: true, triangulate: true, ..Default::default() },
    )
    .with_context(|| format!("reading {}", path.display()))?;
    let mut vertices = Vec::new();
    let mut indices = Vec::new();
    let mut face_material = Vec::new();
    let mut missing_normals = false;
    let mut missing_uvs = false;
    for m in &models {
        let mesh = &m.mesh;
        if mesh.texcoords.is_empty() {
            missing_uvs = true;
        }
        let base = vertices.len() as u32;
        let count = mesh.positions.len() / 3;
        if mesh.normals.len() != mesh.positions.len() {
            missing_normals = true;
        }
        for i in 0..count {
            let normal = if mesh.normals.len() == mesh.positions.len() {
                [mesh.normals[i * 3], mesh.normals[i * 3 + 1], mesh.normals[i * 3 + 2]]
            } else {
                [0.0, 1.0, 0.0]
            };
            vertices.push(Vertex {
                pos: [mesh.positions[i * 3], mesh.positions[i * 3 + 1], mesh.positions[i * 3 + 2]],
                normal,
                // OBJ has V pointing up; textures here are stored top-down.
                uv: match mesh.texcoords.get(i * 2 + 1) {
                    Some(&v) => [mesh.texcoords[i * 2], 1.0 - v],
                    None => [0.0, 0.0],
                },
                ..Default::default()
            });
        }
        indices.extend(mesh.indices.iter().map(|i| i + base));
        let material = mesh.material_id.unwrap_or(0) as u32;
        face_material.extend(std::iter::repeat_n(material, mesh.indices.len() / 3));
    }
    if vertices.is_empty() {
        bail!("OBJ contains no geometry");
    }
    let mut m = Mesh { name: String::new(), vertices, indices, accel: None, face_material, normalization: (Vec3::ZERO, 1.0), colors: Vec::new(), uvs_generated: false };
    if missing_normals {
        m.compute_smooth_normals();
    }
    if let Some(colors) = obj_vertex_colors(path, &m.vertices) {
        m.set_colors(colors);
    }
    Ok(generate_missing_uvs(m, missing_uvs))
}

/// Meshes without UVs are unwrapped automatically (see `autouv`); the flag records it. Vertex
/// colors are set before, and the unwrap carries them to the split vertices.
fn generate_missing_uvs(mesh: Mesh, missing: bool) -> Mesh {
    if !missing {
        return mesh;
    }
    let mut m = crate::autouv::unwrap(&mesh, &crate::autouv::UnwrapOptions::default());
    m.uvs_generated = true;
    m
}

/// Colors from the extended OBJ vertex lines `v x y z r g b` (a common export of Blender and
/// ZBrush polypaint). tobj drops the extra numbers and merges vertices, so the colors are read
/// here and matched to each loaded vertex by its exact position. When two positions in the
/// file share a point with different colors, the first one wins. `None` when no line has a
/// color.
fn obj_vertex_colors(path: &Path, vertices: &[Vertex]) -> Option<Vec<[f32; 3]>> {
    let src = std::fs::read_to_string(path).ok()?;
    let mut by_pos: HashMap<[u32; 3], [f32; 3]> = HashMap::new();
    for line in src.lines() {
        let mut it = line.split_whitespace();
        if it.next() != Some("v") {
            continue;
        }
        let nums: Vec<f32> = it.filter_map(|t| t.parse::<f32>().ok()).collect();
        if nums.len() < 6 {
            continue;
        }
        let key = [nums[0].to_bits(), nums[1].to_bits(), nums[2].to_bits()];
        by_pos.entry(key).or_insert([nums[3], nums[4], nums[5]]);
    }
    if by_pos.is_empty() {
        return None;
    }
    let mut found = false;
    let colors: Vec<[f32; 3]> = vertices
        .iter()
        .map(|v| match by_pos.get(&v.pos.map(f32::to_bits)) {
            Some(c) => {
                found = true;
                *c
            }
            None => [1.0; 3],
        })
        .collect();
    found.then_some(colors)
}

/// Linear to sRGB transfer function, per channel.
fn linear_to_srgb(c: [f32; 3]) -> [f32; 3] {
    c.map(|x| {
        let x = x.clamp(0.0, 1.0);
        if x <= 0.003_130_8 {
            x * 12.92
        } else {
            1.055 * x.powf(1.0 / 2.4) - 0.055
        }
    })
}

fn load_gltf(path: &Path) -> Result<Mesh> {
    let (doc, buffers, _) =
        gltf::import(path).with_context(|| format!("reading {}", path.display()))?;
    let mut vertices = Vec::new();
    let mut indices = Vec::new();
    let mut face_material = Vec::new();
    let mut missing_normals = false;
    let mut missing_uvs = false;

    #[allow(clippy::too_many_arguments)]
    fn visit(
        node: gltf::Node,
        parent: Mat4,
        buffers: &[gltf::buffer::Data],
        vertices: &mut Vec<Vertex>,
        indices: &mut Vec<u32>,
        face_material: &mut Vec<u32>,
        missing_normals: &mut bool,
        colors: &mut Vec<Option<[f32; 3]>>,
        missing_uvs: &mut bool,
    ) -> Result<()> {
        let world = parent * Mat4::from_cols_array_2d(&node.transform().matrix());
        let nmat = world.inverse().transpose();
        if let Some(mesh) = node.mesh() {
            for prim in mesh.primitives() {
                if prim.mode() != gltf::mesh::Mode::Triangles {
                    continue;
                }
                let reader = prim.reader(|b| Some(&buffers[b.index()]));
                let Some(pos) = reader.read_positions() else { continue };
                let pos: Vec<[f32; 3]> = pos.collect();
                let uvs: Vec<[f32; 2]> = match reader.read_tex_coords(0) {
                    Some(uvs) => uvs.into_f32().collect(),
                    None => {
                        *missing_uvs = true;
                        vec![[0.0, 0.0]; pos.len()]
                    }
                };
                let nrm: Option<Vec<[f32; 3]>> = reader.read_normals().map(|n| n.collect());
                // COLOR_0 is linear; stored colors are sRGB.
                let cols: Option<Vec<[f32; 3]>> = reader.read_colors(0).map(|c| c.into_rgb_f32().map(linear_to_srgb).collect());
                if nrm.is_none() {
                    *missing_normals = true;
                }
                let base = vertices.len() as u32;
                for i in 0..pos.len() {
                    let p = world.transform_point3(Vec3::from(pos[i]));
                    let n = nrm
                        .as_ref()
                        .map(|n| nmat.transform_vector3(Vec3::from(n[i])).normalize_or(Vec3::Y))
                        .unwrap_or(Vec3::Y);
                    vertices.push(Vertex { pos: p.into(), normal: n.into(), uv: uvs[i], ..Default::default() });
                    colors.push(cols.as_ref().map(|c| c[i]));
                }
                let first = indices.len();
                match reader.read_indices() {
                    Some(ix) => indices.extend(ix.into_u32().map(|i| i + base)),
                    None => indices.extend((0..pos.len() as u32).map(|i| i + base)),
                }
                let material = prim.material().index().unwrap_or(0) as u32;
                face_material.extend(std::iter::repeat_n(material, (indices.len() - first) / 3));
            }
        }
        for child in node.children() {
            visit(child, world, buffers, vertices, indices, face_material, missing_normals, colors, missing_uvs)?;
        }
        Ok(())
    }

    let mut colors: Vec<Option<[f32; 3]>> = Vec::new();
    let scene = doc.default_scene().or_else(|| doc.scenes().next()).context("glTF has no scene")?;
    for node in scene.nodes() {
        visit(node, Mat4::IDENTITY, &buffers, &mut vertices, &mut indices, &mut face_material, &mut missing_normals, &mut colors, &mut missing_uvs)?;
    }
    if vertices.is_empty() {
        bail!("glTF contains no triangle geometry");
    }
    let any_colors = colors.iter().any(Option::is_some);
    let mut m = Mesh { name: String::new(), vertices, indices, accel: None, face_material, normalization: (Vec3::ZERO, 1.0), colors: Vec::new(), uvs_generated: false };
    if missing_normals {
        m.compute_smooth_normals();
    }
    if any_colors {
        m.set_colors(colors.into_iter().map(|c| c.unwrap_or([1.0; 3])).collect());
    }
    Ok(generate_missing_uvs(m, missing_uvs))
}
