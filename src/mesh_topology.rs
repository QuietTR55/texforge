//! Mesh connectivity: per-face "element" and "UV island" ids, and the face sets the fill
//! tool paints. The ids are computed once per mesh (in [`Mesh::finalize`]) and exposed through
//! [`Mesh::element_ids`] and [`Mesh::uv_island_ids`], so other features (ID maps, masks by
//! part, selection) can reuse them.
//!
//! - An **element** is a set of faces connected through shared vertices, where vertices at
//!   the same position count as shared (so a UV seam or a hard edge does not cut an element).
//!   Think "a loose part of the model".
//! - A **UV island** is a set of faces connected through vertices that share both position
//!   and UV coordinate. Islands are what the texture actually shows as separate patches.
//!
//! Ids are dense, starting at 0, numbered in the order of each set's lowest face index.
//! Both connect through shared vertices rather than shared edges, so two patches touching at
//! a single corner count as one.

use crate::mesh::Mesh;
use glam::{Mat4, Vec3};
use std::collections::HashMap;

/// Which faces a fill covers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FillMode {
    /// Just the face under the cursor.
    Triangle,
    /// Its whole element (a connected part of the mesh).
    Polygon,
    /// Its UV island.
    UvIsland,
    /// Every face.
    WholeMesh,
}

impl FillMode {
    pub const ALL: [FillMode; 4] = [FillMode::Triangle, FillMode::Polygon, FillMode::UvIsland, FillMode::WholeMesh];

    pub fn label(self) -> &'static str {
        match self {
            FillMode::Triangle => "Triangle",
            FillMode::Polygon => "Polygon (element)",
            FillMode::UvIsland => "UV island",
            FillMode::WholeMesh => "Whole mesh",
        }
    }
}

/// Per-face element and UV island ids.
#[derive(Clone, Debug, Default)]
pub struct Topology {
    pub element: Vec<u32>,
    pub island: Vec<u32>,
    pub element_count: u32,
    pub island_count: u32,
}

struct Dsu(Vec<u32>);

impl Dsu {
    fn new(n: usize) -> Dsu {
        Dsu((0..n as u32).collect())
    }
    fn find(&mut self, mut x: u32) -> u32 {
        while self.0[x as usize] != x {
            let p = self.0[x as usize];
            self.0[x as usize] = self.0[p as usize];
            x = self.0[x as usize];
        }
        x
    }
    fn union(&mut self, a: u32, b: u32) {
        let (a, b) = (self.find(a), self.find(b));
        if a != b {
            // Keep the lower root so results don't depend on union order.
            self.0[a.max(b) as usize] = a.min(b);
        }
    }
}

fn quant(v: f32) -> i32 {
    (v * 1e5).round() as i32
}

impl Topology {
    pub fn build(mesh: &Mesh) -> Topology {
        let faces = mesh.indices.len() / 3;
        // Weld vertices: by position for elements, by position + UV for islands.
        let mut by_pos: HashMap<[i32; 3], u32> = HashMap::new();
        let mut by_pos_uv: HashMap<[i32; 5], u32> = HashMap::new();
        let mut pos_id = Vec::with_capacity(mesh.vertices.len());
        let mut uv_id = Vec::with_capacity(mesh.vertices.len());
        for v in &mesh.vertices {
            let p = [quant(v.pos[0]), quant(v.pos[1]), quant(v.pos[2])];
            let n = by_pos.len() as u32;
            pos_id.push(*by_pos.entry(p).or_insert(n));
            let n = by_pos_uv.len() as u32;
            uv_id.push(*by_pos_uv.entry([p[0], p[1], p[2], quant(v.uv[0]), quant(v.uv[1])]).or_insert(n));
        }
        let label = |ids: &[u32], count: usize| -> (Vec<u32>, u32) {
            let mut dsu = Dsu::new(count);
            for t in mesh.indices.as_chunks::<3>().0 {
                let a = ids[t[0] as usize];
                dsu.union(a, ids[t[1] as usize]);
                dsu.union(a, ids[t[2] as usize]);
            }
            let mut dense: HashMap<u32, u32> = HashMap::new();
            let out: Vec<u32> = mesh
                .indices
                .as_chunks::<3>()
                .0
                .iter()
                .map(|t| {
                    let root = dsu.find(ids[t[0] as usize]);
                    let n = dense.len() as u32;
                    *dense.entry(root).or_insert(n)
                })
                .collect();
            debug_assert_eq!(out.len(), faces);
            (out, dense.len() as u32)
        };
        let (element, element_count) = label(&pos_id, by_pos.len());
        let (island, island_count) = label(&uv_id, by_pos_uv.len());
        Topology { element, island, element_count, island_count }
    }
}

impl Mesh {
    /// Element id of every face (see the module docs). Empty if the mesh was not finalized.
    pub fn element_ids(&self) -> &[u32] {
        self.topology().map_or(&[], |t| &t.element)
    }

    /// UV island id of every face (see the module docs). Empty if the mesh was not finalized.
    pub fn uv_island_ids(&self) -> &[u32] {
        self.topology().map_or(&[], |t| &t.island)
    }

    pub fn element_count(&self) -> u32 {
        self.topology().map_or(0, |t| t.element_count)
    }

    pub fn uv_island_count(&self) -> u32 {
        self.topology().map_or(0, |t| t.island_count)
    }

    pub fn element_of(&self, face: usize) -> Option<u32> {
        self.element_ids().get(face).copied()
    }

    pub fn uv_island_of(&self, face: usize) -> Option<u32> {
        self.uv_island_ids().get(face).copied()
    }

    /// The faces a fill of `mode` covers when `face` is the one under the cursor.
    /// Ascending face indices.
    pub fn fill_faces(&self, mode: FillMode, face: usize) -> Vec<u32> {
        let n = self.triangle_count();
        if face >= n {
            return Vec::new();
        }
        let pick = |ids: &[u32]| -> Vec<u32> {
            match ids.get(face) {
                Some(&id) => (0..n as u32).filter(|&f| ids[f as usize] == id).collect(),
                None => vec![face as u32],
            }
        };
        match mode {
            FillMode::Triangle => vec![face as u32],
            FillMode::Polygon => pick(self.element_ids()),
            FillMode::UvIsland => pick(self.uv_island_ids()),
            FillMode::WholeMesh => (0..n as u32).collect(),
        }
    }

    /// Faces whose center projects into the screen rectangle `min..max` (pixels, y down) of
    /// a `size` viewport rendered with `view_proj` from `eye`. With `visible_only`, faces
    /// hidden behind other geometry are skipped (one ray per candidate face).
    pub fn faces_in_screen_rect(
        &self,
        view_proj: Mat4,
        eye: Vec3,
        size: [f32; 2],
        min: [f32; 2],
        max: [f32; 2],
        visible_only: bool,
    ) -> Vec<u32> {
        self.faces_in_screen_area(view_proj, eye, size, visible_only, |p| {
            p[0] >= min[0] && p[0] <= max[0] && p[1] >= min[1] && p[1] <= max[1]
        })
    }

    /// Faces whose center projects inside the screen polygon `poly` (pixels, y down, closed
    /// by its last-to-first edge; even-odd, see `lasso::point_in_polygon`). Otherwise as
    /// `faces_in_screen_rect`.
    pub fn faces_in_screen_polygon(
        &self,
        view_proj: Mat4,
        eye: Vec3,
        size: [f32; 2],
        poly: &[[f32; 2]],
        visible_only: bool,
    ) -> Vec<u32> {
        self.faces_in_screen_area(view_proj, eye, size, visible_only, |p| crate::lasso::point_in_polygon(p, poly))
    }

    /// Faces whose UV centroid lies inside the UV-space polygon `poly` (even-odd).
    pub fn faces_in_uv_polygon(&self, poly: &[[f32; 2]]) -> Vec<u32> {
        let mut out = Vec::new();
        for (f, t) in self.indices.as_chunks::<3>().0.iter().enumerate() {
            let uv = t.map(|k| self.vertices[k as usize].uv);
            let c = [(uv[0][0] + uv[1][0] + uv[2][0]) / 3.0, (uv[0][1] + uv[1][1] + uv[2][1]) / 3.0];
            if crate::lasso::point_in_polygon(c, poly) {
                out.push(f as u32);
            }
        }
        out
    }

    /// Shared by the screen-space selections: `inside` gets each face center's pixel position.
    fn faces_in_screen_area(
        &self,
        view_proj: Mat4,
        eye: Vec3,
        size: [f32; 2],
        visible_only: bool,
        inside: impl Fn([f32; 2]) -> bool,
    ) -> Vec<u32> {
        let mut out = Vec::new();
        for (f, t) in self.indices.as_chunks::<3>().0.iter().enumerate() {
            let c = t.map(|k| Vec3::from(self.vertices[k as usize].pos)).iter().sum::<Vec3>() / 3.0;
            let clip = view_proj * c.extend(1.0);
            if clip.w <= 0.0 {
                continue;
            }
            let ndc = clip.truncate() / clip.w;
            let px = [(ndc.x * 0.5 + 0.5) * size[0], (0.5 - ndc.y * 0.5) * size[1]];
            if !inside(px) || !(0.0..=1.0).contains(&ndc.z) {
                continue;
            }
            if visible_only {
                let to = c - eye;
                let dist = to.length();
                let hit = self.raycast(eye, to / dist.max(1e-9));
                if hit.is_some_and(|h| h.triangle != f && h.distance < dist * (1.0 - 1e-3) - 1e-5) {
                    continue;
                }
            }
            out.push(f as u32);
        }
        out
    }
}

impl Mesh {
    /// The edges where the UV layout is cut, as pairs of vertex indices (into `vertices`),
    /// each edge once and sorted. An edge is a seam when it is a border (one face), or when
    /// its faces disagree on the UV of an endpoint. Edges are matched by welded position, so
    /// a cut between separate vertices still counts. Empty if the mesh has no faces.
    pub fn seam_edges(&self) -> Vec<[u32; 2]> {
        struct Edge {
            verts: [u32; 2],
            uv: [[i32; 2]; 2],
            count: u32,
            differs: bool,
        }
        let mut pos_id: HashMap<[i32; 3], u32> = HashMap::new();
        let ids: Vec<u32> = self
            .vertices
            .iter()
            .map(|v| {
                let p = [quant(v.pos[0]), quant(v.pos[1]), quant(v.pos[2])];
                let n = pos_id.len() as u32;
                *pos_id.entry(p).or_insert(n)
            })
            .collect();
        let uv_q = |v: u32| {
            let uv = self.vertices[v as usize].uv;
            [quant(uv[0]), quant(uv[1])]
        };
        let mut edges: HashMap<(u32, u32), Edge> = HashMap::new();
        for t in self.indices.as_chunks::<3>().0 {
            for (a, b) in [(t[0], t[1]), (t[1], t[2]), (t[2], t[0])] {
                let (pa, pb) = (ids[a as usize], ids[b as usize]);
                if pa == pb {
                    continue;
                }
                // Key and UV signature are both ordered by welded position.
                let (lo, hi, key) = if pa < pb { (a, b, (pa, pb)) } else { (b, a, (pb, pa)) };
                let uv = [uv_q(lo), uv_q(hi)];
                edges
                    .entry(key)
                    .and_modify(|e| {
                        e.count += 1;
                        e.differs |= e.uv != uv;
                    })
                    .or_insert(Edge { verts: [lo, hi], uv, count: 1, differs: false });
            }
        }
        let mut out: Vec<[u32; 2]> = edges.into_values().filter(|e| e.count == 1 || e.differs).map(|e| e.verts).collect();
        out.sort_unstable();
        out
    }
}
