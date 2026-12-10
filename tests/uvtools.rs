//! UV inspection: UV statistics, seam edges, texel density, and the GPU view mode and seam
//! overlay (which must not change the depth the paint pass reads).

use texforge::camera::OrbitCamera;
use texforge::document::*;
use texforge::engine::{Dab, Engine, ViewSettings};
use texforge::mesh::{Mesh, Vertex};
use texforge::uv_stats::{density_color, median, texel_densities, uv_stats, STAT_RES};

fn vert(pos: [f32; 3], uv: [f32; 2]) -> Vertex {
    Vertex { pos, normal: [0.0, 0.0, 1.0], uv, ..Default::default() }
}

/// Appends a quad (two triangles, counter-clockwise in the given corner order).
fn push_quad(vertices: &mut Vec<Vertex>, indices: &mut Vec<u32>, pos: [[f32; 3]; 4], uv: [[f32; 2]; 4]) {
    let b = vertices.len() as u32;
    for k in 0..4 {
        vertices.push(vert(pos[k], uv[k]));
    }
    indices.extend_from_slice(&[b, b + 1, b + 2, b, b + 2, b + 3]);
}

const UNIT_QUAD: [[f32; 3]; 4] = [[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [1.0, 1.0, 0.0], [0.0, 1.0, 0.0]];

/// The UV rectangle `[u0, u1] x [v0, v1]` as the four corners of [`UNIT_QUAD`].
fn rect_uv(u0: f32, v0: f32, u1: f32, v1: f32) -> [[f32; 2]; 4] {
    [[u0, v0], [u1, v0], [u1, v1], [u0, v1]]
}

/// A cube whose six faces are separate (no shared vertices) and each sits in its own cell of
/// a 3x2 UV atlas, so no two faces touch in UV space.
fn atlas_cube() -> Mesh {
    let faces: [[[f32; 3]; 4]; 6] = [
        [[1.0, -1.0, -1.0], [1.0, 1.0, -1.0], [1.0, 1.0, 1.0], [1.0, -1.0, 1.0]],
        [[-1.0, -1.0, 1.0], [-1.0, 1.0, 1.0], [-1.0, 1.0, -1.0], [-1.0, -1.0, -1.0]],
        [[-1.0, 1.0, -1.0], [1.0, 1.0, -1.0], [1.0, 1.0, 1.0], [-1.0, 1.0, 1.0]],
        [[-1.0, -1.0, 1.0], [1.0, -1.0, 1.0], [1.0, -1.0, -1.0], [-1.0, -1.0, -1.0]],
        [[-1.0, -1.0, 1.0], [1.0, -1.0, 1.0], [1.0, 1.0, 1.0], [-1.0, 1.0, 1.0]],
        [[1.0, -1.0, -1.0], [-1.0, -1.0, -1.0], [-1.0, 1.0, -1.0], [1.0, 1.0, -1.0]],
    ];
    let (mut vertices, mut indices) = (Vec::new(), Vec::new());
    for (i, pos) in faces.iter().enumerate() {
        let (cx, cy) = ((i % 3) as f32, (i / 3) as f32);
        let uv = rect_uv(cx / 3.0, cy / 2.0, (cx + 1.0) / 3.0, (cy + 1.0) / 2.0);
        push_quad(&mut vertices, &mut indices, *pos, uv);
    }
    // Not finalized: that would normalize the cube to unit radius.
    Mesh::new("atlas_cube", vertices, indices)
}

#[test]
fn uv_stats_two_overlapping_islands_with_one_flipped_triangle() {
    // Island A: UV [0, .5]^2. Island B: UV [.25, .75] x [0, .5], which overlaps A in
    // [.25, .5] x [0, .5]. One triangle of B is wound the other way.
    let (mut vertices, mut indices) = (Vec::new(), Vec::new());
    push_quad(&mut vertices, &mut indices, UNIT_QUAD, rect_uv(0.0, 0.0, 0.5, 0.5));
    push_quad(&mut vertices, &mut indices, UNIT_QUAD, rect_uv(0.25, 0.0, 0.75, 0.5));
    // Flip the second triangle of island B.
    let n = indices.len();
    indices.swap(n - 2, n - 1);
    let mesh = Mesh::new("two", vertices, indices);
    let s = uv_stats(&mesh);
    assert_eq!(s.islands, 2);
    // Covered: [0, .75] x [0, .5] = 37.5% of the square; the raster is exact at this size.
    assert!((s.coverage_pct - 37.5).abs() < 0.01, "coverage {}", s.coverage_pct);
    // Overlap [.25, .5] x [0, .5] is a third of the covered area.
    assert!((s.overlap_pct - 100.0 / 3.0).abs() < 0.05, "overlap {}", s.overlap_pct);
    assert_eq!(s.flipped_faces, 1);
    assert_eq!(s.oob_faces, 0);
    assert_eq!(s.island_info.len(), 2);
    assert_eq!(s.island_info[0].faces, 2);
    assert_eq!(s.island_info[1].faces, 2);
    // Hit-testing: a point in A only, a point in both (B wins, it is the later triangle).
    assert_eq!(s.island_at([0.1, 0.1]), Some(0));
    assert_eq!(s.island_at([0.6, 0.1]), Some(1));
    assert_eq!(s.island_at([0.9, 0.9]), None);
}

#[test]
fn uv_stats_counts_faces_outside_the_unit_square() {
    let (mut vertices, mut indices) = (Vec::new(), Vec::new());
    let mut uv = rect_uv(0.0, 0.0, 0.5, 0.5);
    uv[2] = [1.2, 0.5]; // one corner shared by both triangles
    push_quad(&mut vertices, &mut indices, UNIT_QUAD, uv);
    let s = uv_stats(&Mesh::new("oob", vertices, indices));
    assert_eq!(s.oob_faces, 2);
    assert_eq!(s.flipped_faces, 0);
}

#[test]
fn seams_of_a_cube_with_separate_uv_faces_are_all_its_edges() {
    let cube = atlas_cube();
    let seams = cube.seam_edges();
    assert_eq!(seams.len(), 12, "{seams:?}");
    for [a, b] in seams {
        let d = glam::Vec3::from(cube.vertices[a as usize].pos).distance(glam::Vec3::from(cube.vertices[b as usize].pos));
        assert!((d - 2.0).abs() < 1e-4, "seam of length {d}");
    }
}

#[test]
fn seams_of_a_planar_grid_are_only_its_border() {
    // 2x2 quads on a plane, shared vertices, planar UVs: only the outline is cut.
    let (mut vertices, mut indices) = (Vec::new(), Vec::new());
    for j in 0..3 {
        for i in 0..3 {
            let (x, z) = (i as f32 - 1.0, j as f32 - 1.0);
            vertices.push(vert([x, 0.0, z], [(x + 1.0) / 2.0, (z + 1.0) / 2.0]));
        }
    }
    let idx = |i: u32, j: u32| j * 3 + i;
    for j in 0..2 {
        for i in 0..2 {
            let (a, b, c, d) = (idx(i, j), idx(i + 1, j), idx(i + 1, j + 1), idx(i, j + 1));
            indices.extend_from_slice(&[a, b, c, a, c, d]);
        }
    }
    let grid = Mesh::new("grid", vertices, indices);
    assert_eq!(grid.seam_edges().len(), 8);
}

#[test]
fn texel_density_is_linear_in_uv_scale_and_median_normalized() {
    // Two unit quads with the same world size; UV areas 0.25 and 0.0625 (ratio 4:1).
    let (mut vertices, mut indices) = (Vec::new(), Vec::new());
    push_quad(&mut vertices, &mut indices, UNIT_QUAD, rect_uv(0.0, 0.0, 0.5, 0.5));
    push_quad(&mut vertices, &mut indices, UNIT_QUAD, rect_uv(0.5, 0.5, 0.75, 0.75));
    let mesh = Mesh::new("density", vertices, indices);
    let d = texel_densities(&mesh, STAT_RES);
    assert!((d[0] / d[2] - 2.0).abs() < 1e-4, "ratio {}", d[0] / d[2]);
    assert!((d[0] - d[1]).abs() < 1e-4, "both triangles of a quad share a density");
    // Densities [256, 256, 128, 128]: the median is their average, 192.
    assert!((median(&d) - 192.0).abs() < 1e-3, "median {}", median(&d));
    let s = uv_stats(&mesh);
    assert!((s.island_info[0].density_rel - 256.0 / 192.0).abs() < 1e-3);
    assert!((s.island_info[1].density_rel - 128.0 / 192.0).abs() < 1e-3);
    // Ramp: blue at half, green at the median, red at double, clamped beyond.
    let [r, g, b] = density_color(1.0);
    assert!(g > r && g > b, "median is green: {:?}", [r, g, b]);
    let [r, _, b] = density_color(0.5);
    assert!(b > r, "half density is blue");
    let [r, _, b] = density_color(2.0);
    assert!(r > b, "double density is red");
    assert_eq!(density_color(64.0), density_color(2.0), "clamped above 2x");
}

#[test]
fn seams_and_density_view_render_without_validation_errors_or_touching_depth() {
    let Ok((device, queue, _)) = texforge::headless_device() else {
        eprintln!("no GPU adapter, skipping");
        return;
    };
    let scope_device = device.clone();
    let scope = scope_device.push_error_scope(texforge::wgpu::ErrorFilter::Validation);

    let mut engine = Engine::new(device, queue, atlas_cube(), 256);
    let mut doc = Document::default();
    let layer = doc.new_layer(LayerKind::Paint);
    engine.add_layer(&layer);
    let id = layer.id;
    doc.layers.push(layer);
    engine.composite(&doc);
    let cam = OrbitCamera::default();
    let brush = Brush { radius: 60.0, hardness: 1.0, flow: 1.0, ..Brush::default() };
    let paint = |engine: &mut Engine, doc: &Document| -> Vec<u8> {
        assert!(engine.begin_stroke(id, PaintTarget::Content));
        engine.stroke_dabs(&[Dab { x: 128.0, y: 128.0, radius: 60.0, strength: 1.0, angle: 0.0 }], &brush, Tool::Paint);
        engine.end_stroke();
        engine.composite(doc);
        engine.read_layer(id).unwrap().a
    };

    // Texel density view: renders, and the 3D view still paints.
    let density = ViewSettings { mode: ViewMode::TexelDensity, ..ViewSettings::default() };
    engine.render_viewport(&cam, 256, 256, &density);
    let (w, h, px) = engine.read_viewport().expect("viewport rendered");
    assert_eq!((w, h), (256, 256));
    assert!(px.chunks(4).any(|c| c[0] != c[1] || c[1] != c[2]), "density colors visible");
    let _ = paint(&mut engine, &doc);
    assert!(engine.undo(&mut doc));

    // Seams off, then on: the overlay must leave depth alone, so the paint is identical.
    engine.render_viewport(&cam, 256, 256, &ViewSettings::default());
    let without = paint(&mut engine, &doc);
    assert!(engine.undo(&mut doc));
    engine.render_viewport(&cam, 256, 256, &ViewSettings::default());
    engine.draw_seams([0.2, 1.0, 0.9, 0.9]);
    let with = paint(&mut engine, &doc);
    let painted = without.chunks(4).filter(|c| c[3] > 250).count();
    assert!(painted > 100, "painted texels: {painted}");
    assert_eq!(without, with, "seam overlay changed what the paint pass sees");

    let err = pollster::block_on(scope.pop());
    assert!(err.is_none(), "validation error: {err:?}");
}
