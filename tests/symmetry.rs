//! Symmetry: plane offset, radial copies, the copy cap, UV mirror and UV wrap.
//! Strokes paint a flat grid in the XZ plane (uv = (x, z) mapped to 0..1), seen from above.

use std::collections::HashSet;
use texforge::camera::OrbitCamera;
use texforge::document::*;
use texforge::engine::{Dab, Engine, UvView, ViewSettings};
use texforge::mesh::{Mesh, Vertex};

const RES: u32 = 256;
const VIEW: u32 = 256;

/// An n x n quad grid over x, z in -1..1 (y = 0, normals up); uv = (x, z) mapped to 0..1.
fn grid_mesh(n: usize) -> Mesh {
    let mut verts = Vec::new();
    for j in 0..=n {
        for i in 0..=n {
            let (u, v) = (i as f32 / n as f32, j as f32 / n as f32);
            verts.push(Vertex {
                pos: [2.0 * u - 1.0, 0.0, 2.0 * v - 1.0],
                normal: [0.0, 1.0, 0.0],
                uv: [u, v],
                tangent: [1.0, 0.0, 0.0, 1.0],
                color: [0.0; 3],
                curvature: 0.5,
            });
        }
    }
    let mut idx = Vec::new();
    for j in 0..n {
        for i in 0..n {
            let a = (j * (n + 1) + i) as u32;
            let (b, c) = (a + 1, a + (n + 1) as u32);
            let d = c + 1;
            idx.extend_from_slice(&[a, c, b, b, c, d]);
        }
    }
    Mesh::new("grid", verts, idx)
}

/// Grid engine with one paint layer, rendered from above (orthographic) so that the screen
/// center is the world origin. None without a GPU.
fn setup() -> Option<(Engine, Document, LayerId)> {
    let Ok((device, queue, _)) = texforge::headless_device() else {
        eprintln!("no GPU adapter, skipping");
        return None;
    };
    let mut engine = Engine::new(device, queue, grid_mesh(8), RES);
    let mut doc = Document::default();
    let layer = doc.new_layer(LayerKind::Paint);
    let id = layer.id;
    engine.add_layer(&layer);
    doc.layers.push(layer);
    doc.selected = Some(id);
    engine.composite(&doc);
    let mut cam = OrbitCamera { ortho: true, ..OrbitCamera::default() };
    cam.axis_view(2, false);
    engine.render_viewport(&cam, VIEW, VIEW, &ViewSettings::default());
    Some((engine, doc, id))
}

/// Texels (col, row) whose paint alpha is set.
fn painted(engine: &Engine, id: LayerId) -> HashSet<(u32, u32)> {
    let px = engine.read_layer(id).unwrap();
    assert_eq!(px.size, RES);
    (0..RES * RES)
        .filter(|&i| px.a[(i * 4 + 3) as usize] > 250)
        .map(|i| (i % RES, i / RES))
        .collect()
}

/// World (x, z) of a texel center.
fn world(t: (u32, u32)) -> (f32, f32) {
    let u = (t.0 as f32 + 0.5) / RES as f32;
    let v = (t.1 as f32 + 0.5) / RES as f32;
    (2.0 * u - 1.0, 2.0 * v - 1.0)
}

/// Mean world (x, z) of a painted set.
fn centroid(set: &HashSet<(u32, u32)>) -> (f32, f32) {
    let n = set.len() as f32;
    let (sx, sz) = set.iter().map(|&t| world(t)).fold((0.0, 0.0), |a, p| (a.0 + p.0, a.1 + p.1));
    (sx / n, sz / n)
}

/// One 3D stroke of a small dab at the screen center (the world origin), then undone.
fn stroke_3d(engine: &mut Engine, doc: &mut Document, id: LayerId, brush: &Brush) -> HashSet<(u32, u32)> {
    assert!(engine.begin_stroke(id, PaintTarget::Content));
    engine.stroke_dabs(&[Dab { x: 128.0, y: 128.0, radius: 12.0, strength: 1.0, angle: 0.0 }], brush, Tool::Paint);
    engine.end_stroke();
    let set = painted(engine, id);
    assert!(engine.undo(doc));
    set
}

/// The brush used by the 3D tests: a hard round dab, no pressure or jitter.
fn hard_brush() -> Brush {
    Brush { radius: 12.0, hardness: 1.0, flow: 1.0, angle_fade: 0.0, ..Brush::default() }
}

#[test]
fn mirror_plane_passes_through_the_offset_center() {
    let Some((mut engine, mut doc, id)) = setup() else { return };
    let single = stroke_3d(&mut engine, &mut doc, id, &hard_brush());
    assert!(single.len() > 100, "single disc: {}", single.len());
    assert!(centroid(&single).0.abs() < 0.01);

    // Mirror X through x = 0.2: the disc at the origin and its image at 0.4 (the union is
    // symmetric about 0.2, so the centroid sits at 0.2).
    let brush = Brush { symmetry: [true, false, false], symmetry_center: [0.2, 0.0, 0.0], ..hard_brush() };
    let both = stroke_3d(&mut engine, &mut doc, id, &brush);
    let ratio = both.len() as f32 / single.len() as f32;
    assert!((ratio - 2.0).abs() < 0.05, "two discs expected, got {ratio:.3}x");
    let (cx, cz) = centroid(&both);
    assert!((cx - 0.2).abs() < 0.01, "centroid x {cx}, expected 0.2 (not 0)");
    assert!(cz.abs() < 0.01);
}

#[test]
fn radial_four_paints_four_rotated_copies() {
    let Some((mut engine, mut doc, id)) = setup() else { return };
    let single = stroke_3d(&mut engine, &mut doc, id, &hard_brush());

    // Copies of the origin disc turned about the Y axis through (0.25, 0, 0): at the origin
    // itself, (0.5, 0), (0.25, 0.25) and (0.25, -0.25).
    let brush = Brush { radial: 4, radial_axis: 1, symmetry_center: [0.25, 0.0, 0.0], ..hard_brush() };
    let set = stroke_3d(&mut engine, &mut doc, id, &brush);
    let ratio = set.len() as f32 / single.len() as f32;
    assert!((ratio - 4.0).abs() < 0.1, "four discs expected, got {ratio:.3}x");
    let (cx, cz) = centroid(&set);
    assert!((cx - 0.25).abs() < 0.01 && cz.abs() < 0.01, "centroid {cx}, {cz}");

    // A point 45 degrees around the ring (radius 0.25 from the axis) is between copies.
    let (px, pz) = (0.25 + 0.25 * std::f32::consts::FRAC_1_SQRT_2, 0.25 * std::f32::consts::FRAC_1_SQRT_2);
    let near = set.iter().any(|&t| {
        let (x, z) = world(t);
        (x - px).hypot(z - pz) < 0.03
    });
    assert!(!near, "a texel at 45 degrees must stay unpainted");
}

#[test]
fn radial_copies_are_capped_with_mirror_images() {
    let all = Brush { symmetry: [true; 3], radial: 32, ..Brush::default() };
    assert_eq!(all.radial_copies(), 8, "8 mirror variants x 8 copies = 64 images");
    let two = Brush { symmetry: [true, true, false], radial: 32, ..Brush::default() };
    assert_eq!(two.radial_copies(), 16);
    let off = Brush { radial: 1, ..Brush::default() };
    assert_eq!(off.radial_copies(), 1);
    assert_eq!(Brush { radial: 6, ..Brush::default() }.radial_copies(), 6);

    // The capped stroke still runs and paints.
    let Some((mut engine, mut doc, id)) = setup() else { return };
    let brush = Brush { symmetry: [true; 3], radial: 32, radial_axis: 2, ..hard_brush() };
    let set = stroke_3d(&mut engine, &mut doc, id, &brush);
    assert!(set.len() > 100);
}

/// One 2D stroke at (u, v) with the given brush, then undone.
fn stroke_2d(engine: &mut Engine, doc: &mut Document, id: LayerId, brush: &Brush, u: f32, v: f32) -> HashSet<(u32, u32)> {
    let view = UvView { offset: [0.0, 0.0], scale: RES as f32, width: RES, height: RES };
    assert!(engine.begin_stroke_uv(id, PaintTarget::Content, &view));
    let dab = Dab { x: u * RES as f32, y: v * RES as f32, radius: 10.0, strength: 1.0, angle: 0.0 };
    engine.stroke_dabs(&[dab], brush, Tool::Paint);
    engine.end_stroke();
    let set = painted(engine, id);
    assert!(engine.undo(doc));
    set
}

#[test]
fn uv_mirror_u_paints_the_opposite_side() {
    let Some((mut engine, mut doc, id)) = setup() else { return };
    let plain = Brush { hardness: 1.0, flow: 1.0, ..Brush::default() };
    let set = stroke_2d(&mut engine, &mut doc, id, &plain, 0.2, 0.5);
    assert!(set.iter().all(|t| t.0 < 80), "without mirror only u = 0.2 is painted");

    let mirrored = Brush { uv_mirror: [true, false], ..plain };
    let set = stroke_2d(&mut engine, &mut doc, id, &mirrored, 0.2, 0.5);
    let near_08 = set.iter().filter(|t| (190..=215).contains(&t.0)).count();
    assert!(near_08 > 100, "u = 0.8 should be painted too: {near_08}");
    assert!(set.iter().any(|t| t.0 < 80), "u = 0.2 is still painted");
    // The mirror is about U = 0.5 only: V is untouched.
    assert!(set.iter().all(|t| (t.1 as i32 - 128).abs() < 40));
}

#[test]
fn uv_wrap_paints_across_the_border() {
    let Some((mut engine, mut doc, id)) = setup() else { return };
    let plain = Brush { hardness: 1.0, flow: 1.0, ..Brush::default() };
    let set = stroke_2d(&mut engine, &mut doc, id, &plain, 0.99, 0.5);
    assert!(!set.iter().any(|t| t.0 < 5), "no wrap: nothing at u = 0");

    let wrapping = Brush { uv_wrap: true, ..plain };
    let set = stroke_2d(&mut engine, &mut doc, id, &wrapping, 0.99, 0.5);
    let near_zero = set.iter().filter(|t| t.0 < 5).count();
    assert!(near_zero > 20, "the wrapped copy at u = 0 should be painted: {near_zero}");
    assert!(set.iter().any(|t| t.0 > 240), "the stroke itself stays");
}

#[test]
fn defaults_keep_old_brush_files_and_behaviour() {
    // Brushes saved before symmetry existed load with symmetry off.
    let old: Brush = serde_json::from_str(r#"{ "radius": 12.0, "hardness": 0.9 }"#).unwrap();
    assert_eq!(old.radial_copies(), 1);
    assert_eq!(old.symmetry_center, [0.0; 3]);
    assert_eq!(old.uv_mirror, [false; 2]);
    assert!(!old.uv_wrap);
    assert_eq!(old.radial_axis, 1);

    // Explicit defaults paint the same as the defaults themselves.
    let Some((mut engine, mut doc, id)) = setup() else { return };
    let a = stroke_3d(&mut engine, &mut doc, id, &hard_brush());
    let explicit = Brush { symmetry_center: [0.0; 3], radial: 0, radial_axis: 1, uv_mirror: [false; 2], uv_wrap: false, ..hard_brush() };
    let b = stroke_3d(&mut engine, &mut doc, id, &explicit);
    assert_eq!(a, b);
}
