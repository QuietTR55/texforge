//! Geometry mask: painting limited to selected mesh parts, hidden parts, polygon fill, and the
//! mask in the project file. The mesh is two separate quads (two elements) with UV islands
//! split at u = 0.5: part A is faces 0-1 (u < 0.5), part B is faces 2-3 (u > 0.5).

use std::path::Path;
use texforge::document::*;
use texforge::engine::{Dab, Engine, UvView};
use texforge::mesh::{Mesh, Vertex};
use texforge::project::{load_project, save_project, MeshSource};

const RES: u32 = 256;

fn two_parts() -> Mesh {
    let quad = |x0: f32, x1: f32, u0: f32, u1: f32, vertices: &mut Vec<Vertex>, indices: &mut Vec<u32>| {
        let base = vertices.len() as u32;
        for (p, uv) in [([x0, -1.0], [u0, 0.0]), ([x1, -1.0], [u1, 0.0]), ([x1, 1.0], [u1, 1.0]), ([x0, 1.0], [u0, 1.0])] {
            vertices.push(Vertex { pos: [p[0], p[1], 0.0], normal: [0.0, 0.0, 1.0], uv, ..Default::default() });
        }
        indices.extend_from_slice(&[base, base + 1, base + 2, base, base + 2, base + 3]);
    };
    let (mut v, mut i) = (Vec::new(), Vec::new());
    quad(-1.0, -0.1, 0.0, 0.5, &mut v, &mut i);
    quad(0.1, 1.0, 0.5, 1.0, &mut v, &mut i);
    let mut m = Mesh::new("two_parts", v, i);
    m.finalize();
    assert_eq!(m.element_count(), 2, "the two quads must be two elements");
    m
}

/// Engine on the two-part mesh with one selected paint layer, or None without a GPU.
fn setup() -> Option<(Engine, Document, LayerId)> {
    let Ok((device, queue, _)) = texforge::headless_device() else {
        eprintln!("no GPU adapter, skipping");
        return None;
    };
    let mut engine = Engine::new(device, queue, two_parts(), RES);
    let mut doc = Document::default();
    let layer = doc.new_layer(LayerKind::Paint);
    let id = layer.id;
    engine.add_layer(&layer);
    doc.layers.push(layer);
    doc.selected = Some(id);
    engine.composite(&doc);
    Some((engine, doc, id))
}

/// 2 px per texel, texture at the origin.
fn square_view() -> UvView {
    UvView { offset: [0.0, 0.0], scale: 512.0, width: 512, height: 512 }
}

fn brush() -> Brush {
    let mut b = Brush { radius: 10.0, hardness: 1.0, flow: 1.0, opacity: 1.0, ..Default::default() };
    b.material.color = [1.0, 0.0, 0.0];
    b
}

/// A stroke (2D view) centred on the seam u = 0.5 that covers both parts.
fn seam_stroke(engine: &mut Engine, id: LayerId) {
    let view = square_view();
    let p = view.uv_to_px([0.5, 0.5]);
    let radius = 0.15 * view.texel_px(RES) * RES as f32;
    assert!(engine.begin_stroke_uv(id, PaintTarget::Content, &view));
    engine.stroke_dabs(&[Dab { x: p[0], y: p[1], radius, strength: 1.0, angle: 0.0 }], &brush(), Tool::Paint);
    engine.end_stroke();
}

fn painted(engine: &Engine, id: LayerId, x: u32, y: u32) -> bool {
    let px = engine.read_layer(id).unwrap();
    px.a[((y * RES + x) as usize) * 4 + 3] > 128
}

/// Painted counts on the left (part A) and right (part B) of the seam, on the centre row.
fn sides(engine: &Engine, id: LayerId) -> (usize, usize) {
    let left = (0..RES / 2).filter(|&x| painted(engine, id, x, RES / 2)).count();
    let right = (RES / 2..RES).filter(|&x| painted(engine, id, x, RES / 2)).count();
    (left, right)
}

fn gm(enabled: bool, selected: Vec<u32>, hidden: Vec<u32>) -> GeometryMask {
    GeometryMask { enabled, mode: GeomMode::Parts, selected, hidden }
}

#[test]
fn stroke_over_two_parts_paints_only_the_selected_part() {
    let Some((mut engine, mut doc, id)) = setup() else { return };
    seam_stroke(&mut engine, id);
    let (l, r) = sides(&engine, id);
    assert!(l > 0 && r > 0, "unmasked stroke must cover both parts (left {l}, right {r})");

    // A second layer gets the same stroke with part A selected.
    let layer = doc.new_layer(LayerKind::Paint);
    let id2 = layer.id;
    engine.add_layer(&layer);
    doc.layers.push(layer);
    engine.set_geometry_mask(&gm(true, vec![0], vec![]));
    seam_stroke(&mut engine, id2);
    let (l2, r2) = sides(&engine, id2);
    assert!(l2 > 0, "part A must be painted");
    assert_eq!(r2, 0, "part B must not be painted");
    println!("geomask stroke: unmasked {l}/{r} texels, masked {l2}/{r2}");
}

#[test]
fn disabled_mask_and_unselected_hidden_mask_paint_like_no_mask() {
    let Some((mut engine, _doc, id)) = setup() else { return };
    // Selection kept but the mask switched off: painting is unchanged.
    engine.set_geometry_mask(&gm(false, vec![0], vec![]));
    seam_stroke(&mut engine, id);
    let (l, r) = sides(&engine, id);
    assert!(l > 0 && r > 0, "disabled mask must not restrict (left {l}, right {r})");
    println!("geomask disabled: {l}/{r} texels");
}

#[test]
fn polygon_fill_obeys_the_mask() {
    let Some((mut engine, _doc, id)) = setup() else { return };
    engine.set_geometry_mask(&gm(true, vec![1], vec![]));
    // Ask for every face; only part B (faces 2 and 3) may be filled.
    assert!(engine.fill_faces(id, PaintTarget::Content, &[0, 1, 2, 3], &brush(), false));
    let (l, r) = sides(&engine, id);
    assert_eq!(l, 0, "part A is outside the selection");
    assert!(r > 0, "part B must be filled");
    println!("geomask fill: {l}/{r} texels");
}

#[test]
fn hidden_parts_take_no_paint_even_with_the_mask_off() {
    let Some((mut engine, _doc, id)) = setup() else { return };
    engine.set_geometry_mask(&gm(false, vec![], vec![1]));
    seam_stroke(&mut engine, id);
    let (l, r) = sides(&engine, id);
    assert!(l > 0, "visible part A must still be painted");
    assert_eq!(r, 0, "hidden part B must not be painted");

    // Hidden faces are also refused by polygon fill.
    assert!(!engine.fill_faces(id, PaintTarget::Content, &[2, 3], &brush(), false), "only hidden faces: nothing to fill");
    println!("geomask hidden: {l}/{r} texels");
}

#[test]
fn turning_the_mask_off_restores_full_painting() {
    let Some((mut engine, _doc, id)) = setup() else { return };
    engine.set_geometry_mask(&gm(true, vec![0], vec![]));
    engine.set_geometry_mask(&GeometryMask::default());
    seam_stroke(&mut engine, id);
    let (l, r) = sides(&engine, id);
    assert!(l > 0 && r > 0, "after reset both parts are painted (left {l}, right {r})");
}

#[test]
fn mask_round_trips_in_the_project_and_old_files_load() {
    let Some((mut engine, mut doc, id)) = setup() else { return };
    doc.geometry_mask = gm(true, vec![0, 1], vec![1]);
    engine.set_geometry_mask(&doc.geometry_mask);
    seam_stroke(&mut engine, id);
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("geomask_project.tfproj");
    let _ = std::fs::remove_dir_all(&dir);
    save_project(&dir, &engine, &doc, &MeshSource::Builtin("cube".into())).unwrap();
    assert_eq!(load_project(&dir).unwrap().doc.geometry_mask, doc.geometry_mask);

    // A project without the key (written before the feature) loads with no mask.
    let mut json: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(dir.join("project.json")).unwrap()).unwrap();
    json.as_object_mut().unwrap().remove("geometry_mask");
    std::fs::write(dir.join("project.json"), json.to_string()).unwrap();
    assert_eq!(load_project(&dir).unwrap().doc.geometry_mask, GeometryMask::default());
}
