//! Color ID maps: a per-texel color that tells apart the parts of a mesh, so a generator can
//! select by it (`MaskGenerator::ColorSelect`). Plain CPU code; the engine uploads the result
//! (`engine/idmask.rs`).
//!
//! The map is RGBA8 in texture space (texel = `floor(uv * n)`, v down like every other map).
//! Alpha 0 means "no id" (empty space); generated ids are opaque. Triangles are rasterized
//! with their texel centers, plus a small margin on the edges so seams get covered, and the
//! result is dilated a few texels into the empty space around the islands.

use crate::mesh::Mesh;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

/// Where the color ids come from.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum IdSource {
    /// No id map: the ID generator selects nothing.
    #[default]
    None,
    /// Connected parts of the mesh (`Mesh::element_ids`).
    MeshParts,
    /// UV islands (`Mesh::uv_island_ids`).
    UvIslands,
    /// Material of each triangle, from the file (`Mesh::face_material`).
    Materials,
    /// A user-loaded ID image (for example baked in Blender or Marmoset).
    Image,
    /// The high-poly bake: the color of the high-poly material under each texel.
    HighPoly,
    /// Vertex colors of the mesh (`Mesh::colors`): each triangle's average color, rounded to
    /// 1/32 per channel, so near-equal colors share one id. Needs a mesh with colors.
    VertexColors,
}

impl IdSource {
    pub const ALL: [IdSource; 7] = [
        IdSource::None,
        IdSource::MeshParts,
        IdSource::UvIslands,
        IdSource::Materials,
        IdSource::Image,
        IdSource::HighPoly,
        IdSource::VertexColors,
    ];

    pub fn label(self) -> &'static str {
        match self {
            IdSource::None => "None",
            IdSource::MeshParts => "Mesh parts (elements)",
            IdSource::UvIslands => "UV islands",
            IdSource::Materials => "Materials (from file)",
            IdSource::Image => "Image (loaded)",
            IdSource::HighPoly => "High poly (baked)",
            IdSource::VertexColors => "Vertex colors",
        }
    }
}

/// Texels dilated into the empty space around the islands.
pub const DILATE_TEXELS: u32 = 6;

/// A deterministic, well-separated color for id `i`: golden-ratio steps around the hue wheel,
/// with saturation and value varied so neighbouring ids also differ in brightness.
pub fn id_color(i: u32) -> [u8; 3] {
    let x = i as f32;
    let hue = (x * 0.618_034) .fract() * 6.0;
    let sat = 0.65 + 0.3 * (x * 0.381_966).fract();
    let val = 0.75 + 0.25 * (x * 0.733_333).fract();
    // HSV -> RGB, hue in [0, 6).
    let c = val * sat;
    let m = val - c;
    let h = hue;
    let x2 = c * (1.0 - ((h % 2.0) - 1.0).abs());
    let (r, g, b) = match h as u32 {
        0 => (c, x2, 0.0),
        1 => (x2, c, 0.0),
        2 => (0.0, c, x2),
        3 => (0.0, x2, c),
        4 => (x2, 0.0, c),
        _ => (c, 0.0, x2),
    };
    let to_u8 = |v: f32| ((v + m) * 255.0).round().clamp(0.0, 255.0) as u8;
    [to_u8(r), to_u8(g), to_u8(b)]
}

/// The per-face id for a source, or `None` when the source has no per-face ids.
pub fn face_ids(mesh: &Mesh, src: IdSource) -> Option<Vec<u32>> {
    let faces = mesh.triangle_count();
    match src {
        IdSource::None | IdSource::Image | IdSource::HighPoly => None,
        IdSource::VertexColors => vertex_color_ids(mesh),
        IdSource::MeshParts => Some(mesh.element_ids().to_vec()).filter(|v| v.len() == faces),
        IdSource::UvIslands => Some(mesh.uv_island_ids().to_vec()).filter(|v| v.len() == faces),
        IdSource::Materials => Some(
            (0..faces).map(|f| mesh.face_material.get(f).copied().unwrap_or(0)).collect(),
        ),
    }
}

/// Ids from the vertex colors: each triangle's average color, rounded to 1/32 per channel,
/// numbered in order of first appearance. `None` for meshes without colors.
pub fn vertex_color_ids(mesh: &Mesh) -> Option<Vec<u32>> {
    if !mesh.has_colors() {
        return None;
    }
    let mut seen: HashMap<[u8; 3], u32> = HashMap::new();
    let ids = mesh
        .indices
        .as_chunks::<3>()
        .0
        .iter()
        .map(|tri| {
            let mut avg = [0.0f32; 3];
            for &i in tri {
                let c = mesh.colors[i as usize];
                for k in 0..3 {
                    avg[k] += c[k] / 3.0;
                }
            }
            let key = avg.map(|v| (v * 32.0).round().clamp(0.0, 32.0) as u8);
            let next = seen.len() as u32;
            *seen.entry(key).or_insert(next)
        })
        .collect();
    Some(ids)
}

/// Rasterizes every triangle in UV space into an `n`×`n` map. `ids[f]` is the id of face `f`;
/// the color is `id_color(ids[f])`. Empty texels stay transparent. Result is undilated.
pub fn rasterize(mesh: &Mesh, ids: &[u32], n: u32) -> Vec<[u8; 4]> {
    let nf = n as f32;
    let mut px = vec![[0u8; 4]; (n * n) as usize];
    if n == 0 {
        return px;
    }
    // Margin in texels: centers slightly outside an edge still count, so seams close up.
    const EDGE: f32 = 0.25;
    for (f, tri) in mesh.indices.as_chunks::<3>().0.iter().enumerate() {
        let Some(&id) = ids.get(f) else { continue };
        let [r, g, b] = id_color(id);
        let c = [r, g, b, 255];
        let p: [[f32; 2]; 3] = std::array::from_fn(|k| {
            let uv = mesh.vertices[tri[k] as usize].uv;
            [uv[0] * nf, uv[1] * nf]
        });
        let area = (p[1][0] - p[0][0]) * (p[2][1] - p[0][1]) - (p[2][0] - p[0][0]) * (p[1][1] - p[0][1]);
        if area.abs() < 1e-12 {
            continue;
        }
        let len = [dist(p[1], p[2]), dist(p[2], p[0]), dist(p[0], p[1])];
        let min_x = p.iter().map(|q| q[0]).fold(f32::MAX, f32::min);
        let max_x = p.iter().map(|q| q[0]).fold(f32::MIN, f32::max);
        let min_y = p.iter().map(|q| q[1]).fold(f32::MAX, f32::min);
        let max_y = p.iter().map(|q| q[1]).fold(f32::MIN, f32::max);
        let x0 = (min_x - 1.0).floor().max(0.0) as u32;
        let y0 = (min_y - 1.0).floor().max(0.0) as u32;
        let x1 = ((max_x + 1.0).ceil().max(0.0) as u32).min(n);
        let y1 = ((max_y + 1.0).ceil().max(0.0) as u32).min(n);
        for y in y0..y1 {
            for x in x0..x1 {
                let q = [x as f32 + 0.5, y as f32 + 0.5];
                // Barycentric weights; a texel inside within EDGE of the boundary counts too.
                let w0 = ((p[1][0] - q[0]) * (p[2][1] - q[1]) - (p[2][0] - q[0]) * (p[1][1] - q[1])) / area;
                let w1 = ((p[2][0] - q[0]) * (p[0][1] - q[1]) - (p[0][0] - q[0]) * (p[2][1] - q[1])) / area;
                let w2 = 1.0 - w0 - w1;
                // w_k is the distance to the edge opposite vertex k over that edge's altitude,
                // so the margin of EDGE texels is EDGE * len_k / |area| in barycentric units.
                let inside = w0 >= -EDGE * len[0] / area.abs()
                    && w1 >= -EDGE * len[1] / area.abs()
                    && w2 >= -EDGE * len[2] / area.abs();
                if inside {
                    px[(y * n + x) as usize] = c;
                }
            }
        }
    }
    px
}

fn dist(a: [f32; 2], b: [f32; 2]) -> f32 {
    ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2)).sqrt()
}

/// Grows the opaque texels by `steps` texels into the empty space (4-neighbourhood, nearest
/// id wins by scan order).
pub fn dilate(px: &mut [[u8; 4]], n: u32, steps: u32) {
    let n = n as usize;
    for _ in 0..steps {
        let src = px.to_vec();
        for y in 0..n {
            for x in 0..n {
                if src[y * n + x][3] != 0 {
                    continue;
                }
                let around = [
                    (x > 0).then(|| src[y * n + x - 1]),
                    (x + 1 < n).then(|| src[y * n + x + 1]),
                    (y > 0).then(|| src[(y - 1) * n + x]),
                    (y + 1 < n).then(|| src[(y + 1) * n + x]),
                ];
                if let Some(c) = around.into_iter().flatten().find(|c| c[3] != 0) {
                    px[y * n + x] = c;
                }
            }
        }
    }
}

/// Nearest-neighbour resample of an RGBA8 image to `n`×`n`.
pub fn resample_nearest(src: &[u8], w: u32, h: u32, n: u32) -> Vec<[u8; 4]> {
    let mut out = vec![[0u8; 4]; (n * n) as usize];
    if w == 0 || h == 0 || src.len() < (w * h * 4) as usize {
        return out;
    }
    for y in 0..n {
        let sy = (((y as u64 * 2 + 1) * h as u64) / (2 * n as u64)).min(h as u64 - 1) as usize;
        for x in 0..n {
            let sx = (((x as u64 * 2 + 1) * w as u64) / (2 * n as u64)).min(w as u64 - 1) as usize;
            let i = (sy * w as usize + sx) * 4;
            out[(y * n + x) as usize] = [src[i], src[i + 1], src[i + 2], src[i + 3]];
        }
    }
    out
}

/// The full pipeline for the generated sources: rasterize, then dilate. `None` for sources
/// without per-face ids (see [`face_ids`]).
pub fn generate(mesh: &Mesh, src: IdSource, n: u32) -> Option<Vec<[u8; 4]>> {
    let ids = face_ids(mesh, src)?;
    let mut px = rasterize(mesh, &ids, n);
    dilate(&mut px, n, DILATE_TEXELS);
    Some(px)
}

/// Color of the id that covers texel `(x, y)`; `None` for empty texels.
pub fn texel_id(px: &[[u8; 4]], n: u32, x: u32, y: u32) -> Option<[u8; 3]> {
    if x >= n || y >= n {
        return None;
    }
    let c = px.get((y * n + x) as usize)?;
    (c[3] != 0).then_some([c[0], c[1], c[2]])
}
