//! Lasso selection for the polygon fill tool: the point-in-polygon test, face selection
//! through a camera (with and without hidden faces), UV-space selection, and the fill itself
//! as one undo step on unlocked layers only.

use glam::{Mat4, Vec3};
use texforge::document::*;
use texforge::engine::Engine;
use texforge::lasso::point_in_polygon;
use texforge::mesh::{Mesh, Vertex};
use texforge::mesh_topology::FillMode;

const RES: u32 = 128;

#[test]
fn point_in_polygon_handles_convex_concave_and_self_touching_outlines() {
    let square = [[0.0, 0.0], [10.0, 0.0], [10.0, 10.0], [0.0, 10.0]];
    assert!(point_in_polygon([5.0, 5.0], &square));
    assert!(!point_in_polygon([11.0, 5.0], &square));
    assert!(!point_in_polygon([5.0, -0.5], &square));
    // Closing edge: the outline wraps from the last point back to the first.
    let tri = [[0.0, 0.0], [10.0, 0.0], [0.0, 10.0]];
    assert!(point_in_polygon([2.0, 2.0], &tri));
    assert!(!point_in_polygon([8.0, 8.0], &tri));

    // A U shape: the notch in the middle is outside.
    let u = [[0.0, 0.0], [3.0, 0.0], [3.0, 7.0], [7.0, 7.0], [7.0, 0.0], [10.0, 0.0], [10.0, 10.0], [0.0, 10.0]];
    assert!(point_in_polygon([1.0, 5.0], &u));
    assert!(point_in_polygon([9.0, 5.0], &u));
    assert!(point_in_polygon([5.0, 9.0], &u));
    assert!(!point_in_polygon([5.0, 5.0], &u), "inside the notch");

    // A bow-tie (self-touching at the centre): both lobes are inside, the crossing is not
    // a region of its own, and the gap between the lobes is outside.
    let bow = [[0.0, 0.0], [10.0, 10.0], [10.0, 0.0], [0.0, 10.0]];
    assert!(point_in_polygon([2.0, 5.0], &bow));
    assert!(point_in_polygon([8.0, 5.0], &bow));
    assert!(!point_in_polygon([5.0, 1.0], &bow), "the gap under the crossing");

    // A loop drawn inside a larger loop (one outline touching itself) gives a hole.
    let ring = [[0.0, 0.0], [10.0, 0.0], [10.0, 10.0], [0.0, 10.0], [0.0, 0.0], [3.0, 3.0], [7.0, 3.0], [7.0, 7.0], [3.0, 7.0], [3.0, 3.0]];
    assert!(point_in_polygon([1.0, 1.0], &ring));
    assert!(!point_in_polygon([5.0, 5.0], &ring), "hole");

    assert!(!point_in_polygon([0.0, 0.0], &[[0.0, 0.0], [1.0, 1.0]]), "fewer than three points encloses nothing");
}

/// Quad in the z = `z` plane spanning `x0..x1`, `y0..y1`, two faces, UVs = its unit square.
fn quad(v: &mut Vec<Vertex>, i: &mut Vec<u32>, (x0, x1, y0, y1, z): (f32, f32, f32, f32, f32)) {
    let base = v.len() as u32;
    let pos = [[x0, y0, z], [x1, y0, z], [x1, y1, z], [x0, y1, z]];
    let uv = [[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]];
    for k in 0..4 {
        v.push(Vertex { pos: pos[k], normal: [0.0, 0.0, 1.0], uv: uv[k], ..Default::default() });
    }
    i.extend_from_slice(&[base, base + 1, base + 2, base, base + 2, base + 3]);
}

/// Faces 0-1: a flat quad at z = 0 spanning x and y in -1..1 (UV unit square).
/// Faces 2-3: a flat quad at z = 0 off to the right, x in 2..2.6 (outside the centre square).
/// Faces 4-5: an occluder at z = 1 covering the first quad from the camera.
fn scene() -> Mesh {
    let (mut v, mut i) = (Vec::new(), Vec::new());
    quad(&mut v, &mut i, (-1.0, 1.0, -1.0, 1.0, 0.0));
    quad(&mut v, &mut i, (2.0, 2.6, -1.0, 1.0, 0.0));
    quad(&mut v, &mut i, (-1.5, 1.5, -1.5, 1.5, 1.0));
    let mut m = Mesh::new("lasso scene", v, i);
    m.finalize();
    m
}

/// Camera on +Z looking at the origin; a 200 px square viewport. One world unit at z = 0
/// is about 35 px, so the centre square of the screen covers the first quad's middle.
fn view() -> (Mat4, Vec3, [f32; 2]) {
    let eye = Vec3::new(0.0, 0.0, 5.0);
    let vp = glam::camera::rh::proj::directx::perspective(60f32.to_radians(), 1.0, 0.1, 100.0)
        * glam::camera::rh::view::look_at_mat4(eye, Vec3::ZERO, Vec3::Y);
    (vp, eye, [200.0, 200.0])
}

/// Pixel position of the centroid of face `f`.
fn centroid_px(m: &Mesh, vp: Mat4, size: [f32; 2], f: usize) -> [f32; 2] {
    let t = &m.indices[f * 3..f * 3 + 3];
    let c = t.iter().map(|&k| Vec3::from(m.vertices[k as usize].pos)).sum::<Vec3>() / 3.0;
    let ndc = (vp * c.extend(1.0)).truncate();
    let ndc = ndc / (vp * c.extend(1.0)).w;
    [(ndc.x * 0.5 + 0.5) * size[0], (0.5 - ndc.y * 0.5) * size[1]]
}

fn centre_square() -> Vec<[f32; 2]> {
    vec![[80.0, 80.0], [120.0, 80.0], [120.0, 120.0], [80.0, 120.0]]
}

#[test]
fn lasso_selects_the_faces_inside_the_outline() {
    let m = scene();
    let (vp, eye, size) = view();
    let mut hit = m.faces_in_screen_polygon(vp, eye, size, &centre_square(), false);
    hit.sort_unstable();
    assert_eq!(hit, vec![0, 1, 4, 5], "the centre square covers the first quad and the occluder, not the quad on the right");

    // A small outline around the right-hand quad's centre selects only that quad.
    let c = centroid_px(&m, vp, size, 2);
    let around = [[c[0] - 8.0, c[1] - 8.0], [c[0] + 8.0, c[1] - 8.0], [c[0] + 8.0, c[1] + 8.0], [c[0] - 8.0, c[1] + 8.0]];
    let mut hit = m.faces_in_screen_polygon(vp, eye, size, &around, false);
    hit.sort_unstable();
    assert_eq!(hit, vec![2], "only the right-hand quad face whose centre is inside");
}

#[test]
fn hidden_faces_are_skipped_only_when_asked() {
    let m = scene();
    let (vp, eye, size) = view();
    // The first quad is behind the occluder from this camera.
    let shown = m.faces_in_screen_polygon(vp, eye, size, &centre_square(), false);
    assert!(shown.contains(&0) && shown.contains(&1));
    let mut visible = m.faces_in_screen_polygon(vp, eye, size, &centre_square(), true);
    visible.sort_unstable();
    assert_eq!(visible, vec![4, 5], "only the occluder is visible inside the lasso");
    // The rectangle path agrees on the same screen area.
    let mut rect = m.faces_in_screen_rect(vp, eye, size, [80.0, 80.0], [120.0, 120.0], true);
    rect.sort_unstable();
    assert_eq!(rect, visible);
}

#[test]
fn uv_lasso_selects_faces_by_their_uv_centroid() {
    let m = scene();
    // The UV unit square of the first quad (faces 0-1, and the occluder's UVs too).
    let mut hit = m.faces_in_uv_polygon(&[[-0.1, -0.1], [1.1, -0.1], [1.1, 1.1], [-0.1, 1.1]]);
    hit.sort_unstable();
    assert_eq!(hit, vec![0, 1, 2, 3, 4, 5]);
    // A UV outline in the lower-left quarter picks only the faces whose centroid is there.
    // Each quad's first triangle has its UV centroid at (2/3, 1/3); the second at (1/3, 2/3).
    let mut hit = m.faces_in_uv_polygon(&[[0.0, 0.0], [0.9, 0.0], [0.9, 0.5], [0.0, 0.5]]);
    hit.sort_unstable();
    assert_eq!(hit, vec![0, 2, 4], "faces 2 and 4 share face 0's UV triangle");
    assert!(m.faces_in_uv_polygon(&[[5.0, 5.0], [6.0, 5.0], [6.0, 6.0]]).is_empty());
}

fn setup(mesh: Mesh) -> Option<(Engine, Document, LayerId)> {
    let Ok((device, queue, _)) = texforge::headless_device() else {
        eprintln!("no GPU adapter, skipping");
        return None;
    };
    let mut engine = Engine::new(device, queue, mesh, RES);
    let mut doc = Document::default();
    let layer = doc.new_layer(LayerKind::Paint);
    let id = layer.id;
    engine.add_layer(&layer);
    doc.layers.push(layer);
    doc.selected = Some(id);
    Some((engine, doc, id))
}

fn red() -> Brush {
    Brush { opacity: 1.0, material: Material { color: [1.0, 0.0, 0.0], enabled: [true, true, false, false], ..Brush::default().material }, ..Brush::default() }
}

fn painted_count(engine: &Engine, id: LayerId) -> usize {
    engine.read_layer(id).unwrap().a.chunks(4).filter(|c| c[3] > 250).count()
}

#[test]
fn lasso_fill_is_one_undo_step_and_refused_on_locked_layers() {
    let Some((mut engine, mut doc, id)) = setup(scene()) else { return };
    let (vp, eye, size) = view();
    let brush = red();

    // Visible faces only, expanded to their UV island (faces 4-5, the occluder).
    let hit = engine.mesh.faces_in_screen_polygon(vp, eye, size, &centre_square(), true);
    let faces = engine.mesh.fill_faces(FillMode::UvIsland, hit[0] as usize);
    let rev = engine.revision;
    assert!(engine.fill_faces(id, PaintTarget::Content, &faces, &brush, false));
    assert!(engine.revision > rev);
    assert_eq!(engine.undo_len(), (1, 0), "the lasso fill is one step");
    let painted = painted_count(&engine, id);
    assert!(painted > 0, "the lasso covered something (ran on the GPU)");
    assert!(engine.undo(&mut doc));
    assert_eq!(painted_count(&engine, id), 0);

    // A locked layer refuses the fill.
    doc.layers[0].locked = true;
    engine.sync_locks(&doc);
    assert!(!engine.fill_faces(id, PaintTarget::Content, &faces, &brush, false));
    assert_eq!(painted_count(&engine, id), 0);
}

