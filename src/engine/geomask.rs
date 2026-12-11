//! Geometry mask: restricts every painting path to selected mesh units (parts, UV islands or
//! file materials) and hides units from the viewport so they take no paint.
//!
//! The mask is a UV-space R8 texture (1 = texel may be painted) rasterized on the CPU from the
//! allowed faces. The dab pass multiplies its coverage by it (`dab.wgsl`), so brush, smudge,
//! clone and 2D strokes all respect it. Polygon fill filters its faces by the same per-face
//! flags. Hidden faces are dropped from the viewport's index buffer (`MeshGpu::vis`).

use super::*;
use crate::document::{GeomMode, GeometryMask};
use std::collections::HashSet;

/// Mesh unit of a face under `mode`. None when the mesh has no element/island data.
pub fn geo_unit(mesh: &Mesh, mode: GeomMode, face: usize) -> Option<u32> {
    match mode {
        GeomMode::Parts => mesh.element_of(face),
        GeomMode::Islands => mesh.uv_island_of(face),
        GeomMode::Materials => Some(mesh.face_material.get(face).copied().unwrap_or(0)),
    }
}

/// Every unit of `mode` in the mesh, sorted.
pub fn geo_units(mesh: &Mesh, mode: GeomMode) -> Vec<u32> {
    let mut units: Vec<u32> = (0..mesh.indices.len() / 3).filter_map(|f| geo_unit(mesh, mode, f)).collect();
    units.sort_unstable();
    units.dedup();
    units
}

/// Faces of the mesh that belong to any of `units` (for highlights).
pub fn geo_faces_of(mesh: &Mesh, mode: GeomMode, units: &[u32]) -> Vec<u32> {
    let set: HashSet<u32> = units.iter().copied().collect();
    (0..mesh.indices.len() / 3).filter(|&f| geo_unit(mesh, mode, f).is_some_and(|u| set.contains(&u))).map(|f| f as u32).collect()
}

/// Geometry mask GPU state: the last mask applied, the per-face flags, the paint mask texture
/// (None when the mask is off) and a 1x1 white texture bound when there is no paint mask.
pub(super) struct GeomState {
    gm: GeometryMask,
    /// Per face: may it be painted (polygon fill reads this).
    face_ok: Option<Vec<bool>>,
    paint_mask: Option<Tex>,
    white: Tex,
}

impl GeomState {
    pub(super) fn new(device: &wgpu::Device, queue: &wgpu::Queue) -> GeomState {
        let white = create_tex(device, "paint_mask_white", 1, 1, FMT_MASK, LAYER_USAGE);
        queue.write_texture(
            white.texture.as_image_copy(),
            &[255u8],
            wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(1), rows_per_image: None },
            wgpu::Extent3d { width: 1, height: 1, depth_or_array_layers: 1 },
        );
        GeomState { gm: GeometryMask::default(), face_ok: None, paint_mask: None, white }
    }
}

impl Engine {
    /// Index count of the wireframe overlay: the edges of the visible faces when some faces are
    /// hidden, otherwise every edge.
    pub fn wireframe_edge_count(&self) -> u32 {
        self.mesh_gpu.vis_edge.as_ref().map_or(self.mesh_gpu.edge_count, |(_, n)| *n)
    }

    /// The geometry mask currently applied to painting.
    pub fn geometry_mask(&self) -> &GeometryMask {
        &self.geo.gm
    }

    /// Applies the project's geometry mask. Cheap when it is unchanged; call it every frame.
    /// A change bumps `revision` (it is saved with the project, so it counts as unsaved work).
    pub fn set_geometry_mask(&mut self, gm: &GeometryMask) {
        if self.geo.gm == *gm {
            return;
        }
        self.geo_apply(gm.clone());
        self.revision += 1;
    }

    /// Rebuilds the mask for the current mesh and resolution (after `set_mesh`/`set_resolution`).
    pub(super) fn geo_reapply(&mut self) {
        let gm = self.geo.gm.clone();
        self.geo_apply(gm);
    }

    fn geo_apply(&mut self, gm: GeometryMask) {
        let faces = self.mesh.indices.len() / 3;
        let selected: HashSet<u32> = gm.selected.iter().copied().collect();
        let hidden: HashSet<u32> = gm.hidden.iter().copied().collect();
        let mut face_ok = vec![true; faces];
        let mut hidden_face = vec![false; faces];
        for (f, (ok, hid)) in face_ok.iter_mut().zip(hidden_face.iter_mut()).enumerate() {
            let unit = geo_unit(&self.mesh, gm.mode, f);
            *hid = unit.is_some_and(|u| hidden.contains(&u));
            *ok = match unit {
                Some(u) => (!gm.enabled || selected.contains(&u)) && !*hid,
                None => !gm.enabled,
            };
        }
        let restrict = gm.enabled || !gm.hidden.is_empty();
        let any_hidden = hidden_face.iter().any(|&h| h);
        self.mesh_gpu.vis = any_hidden.then(|| {
            let idx: Vec<u32> = (0..faces).filter(|&f| !hidden_face[f]).flat_map(|f| self.mesh.indices[f * 3..f * 3 + 3].to_vec()).collect();
            let buf = self.device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("visible_indices"),
                contents: bytemuck::cast_slice(&idx),
                usage: wgpu::BufferUsages::INDEX,
            });
            (buf, idx.len() as u32)
        });
        // Wireframe edges of the visible faces only, so hidden parts show no edges either.
        self.mesh_gpu.vis_edge = any_hidden.then(|| {
            let mut seen = HashSet::new();
            let mut edges: Vec<u32> = Vec::new();
            for f in (0..faces).filter(|&f| !hidden_face[f]) {
                let t = &self.mesh.indices[f * 3..f * 3 + 3];
                for (a, b) in [(t[0], t[1]), (t[1], t[2]), (t[2], t[0])] {
                    if seen.insert((a.min(b), a.max(b))) {
                        edges.extend([a, b]);
                    }
                }
            }
            let buf = self.device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("visible_edges"),
                contents: bytemuck::cast_slice(&edges),
                usage: wgpu::BufferUsages::INDEX,
            });
            (buf, edges.len() as u32)
        });
        self.geo.paint_mask = restrict.then(|| self.rasterize_paint_mask(&face_ok));
        self.geo.face_ok = restrict.then_some(face_ok);
        self.geo.gm = gm;
    }

    /// Texel mask of the allowed faces (a texel is allowed when its centre lies in one).
    fn rasterize_paint_mask(&self, face_ok: &[bool]) -> Tex {
        let n = self.res as usize;
        let mut data = vec![0u8; n * n];
        let nf = n as f32;
        for (f, _) in face_ok.iter().enumerate().filter(|(_, ok)| **ok) {
            let t = &self.mesh.indices[f * 3..f * 3 + 3];
            let p: Vec<[f32; 2]> = t.iter().map(|&i| {
                let uv = self.mesh.vertices[i as usize].uv;
                [uv[0] * nf, uv[1] * nf]
            }).collect();
            let area = (p[1][0] - p[0][0]) * (p[2][1] - p[0][1]) - (p[2][0] - p[0][0]) * (p[1][1] - p[0][1]);
            if !area.is_finite() || area.abs() < 1e-12 {
                continue;
            }
            let (min_x, max_x) = (p.iter().map(|q| q[0]).fold(f32::MAX, f32::min), p.iter().map(|q| q[0]).fold(f32::MIN, f32::max));
            let (min_y, max_y) = (p.iter().map(|q| q[1]).fold(f32::MAX, f32::min), p.iter().map(|q| q[1]).fold(f32::MIN, f32::max));
            let x0 = min_x.floor().max(0.0) as usize;
            let y0 = min_y.floor().max(0.0) as usize;
            let x1 = (max_x.ceil().max(0.0) as usize).min(n);
            let y1 = (max_y.ceil().max(0.0) as usize).min(n);
            for y in y0..y1 {
                for x in x0..x1 {
                    let c = [x as f32 + 0.5, y as f32 + 0.5];
                    // Edge functions with the same sign as the triangle area.
                    let inside = (0..3).all(|k| {
                        let (a, b) = (p[k], p[(k + 1) % 3]);
                        let e = (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0]);
                        e * area.signum() >= 0.0
                    });
                    if inside {
                        data[y * n + x] = 255;
                    }
                }
            }
        }
        let tex = create_tex(&self.device, "paint_mask", self.res, self.res, FMT_MASK, LAYER_USAGE);
        self.write_tex(&tex, &data);
        tex
    }

    /// The paint mask texture bound by the dab pass (a white texture when there is none).
    pub(super) fn paint_mask_view(&self) -> &wgpu::TextureView {
        &self.geo.paint_mask.as_ref().unwrap_or(&self.geo.white).view
    }

    /// Whether the dab pass should apply the paint mask.
    pub(super) fn paint_mask_on(&self) -> bool {
        self.geo.paint_mask.is_some()
    }

    /// Per-face flags of the faces in `faces` that may be painted, in the same order.
    pub(super) fn geo_allowed_faces(&self, faces: &[u32]) -> Vec<u32> {
        match &self.geo.face_ok {
            None => faces.to_vec(),
            Some(ok) => faces.iter().copied().filter(|&f| ok.get(f as usize).copied().unwrap_or(false)).collect(),
        }
    }
}
