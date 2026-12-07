use texforge::camera::OrbitCamera;
use texforge::document::*;
use texforge::engine::{Dab, Engine, ViewSettings};
use texforge::mesh::Mesh;
use std::path::Path;

#[test]
fn loads_obj_with_uvs_and_normals() {
    let m = Mesh::load(Path::new("tests/fixtures/torus.obj")).unwrap();
    assert_eq!(m.triangle_count(), 48 * 24 * 2);
    // normalized to unit radius
    let r = m.vertices.iter().map(|v| glam::Vec3::from(v.pos).length()).fold(0.0f32, f32::max);
    assert!((r - 1.0).abs() < 1e-3);
    // V flipped to image convention: vertex at j=0 (v=0 in OBJ) -> 1.0
    assert!(m.vertices.iter().any(|v| (v.uv[1] - 1.0).abs() < 1e-6));
    // torus: convex everywhere in the mean, but the outer ring more than the inner (saddle) ring
    let max_c = m.vertices.iter().map(|v| v.curvature).fold(0.0f32, f32::max);
    let min_c = m.vertices.iter().map(|v| v.curvature).fold(1.0f32, f32::min);
    assert!(min_c > 0.5 && max_c > min_c + 0.1, "curvature range {min_c}..{max_c}");
}

#[test]
fn loads_gltf_with_node_transform_and_generates_normals() {
    let m = Mesh::load(Path::new("tests/fixtures/plane.gltf")).unwrap();
    assert_eq!(m.triangle_count(), 2);
    // 90° about X turns the XZ plane into the XY plane: normals point along ±Z
    for v in &m.vertices {
        assert!(v.pos[2].abs() < 1e-4, "pos {:?}", v.pos);
        assert!(v.normal[2].abs() > 0.99, "normal {:?}", v.normal);
    }
}

#[test]
fn paints_on_loaded_mesh() {
    let Ok((device, queue, _)) = texforge::headless_device() else {
        eprintln!("no GPU adapter, skipping");
        return;
    };
    let mesh = Mesh::load(Path::new("tests/fixtures/torus.obj")).unwrap();
    let mut engine = Engine::new(device, queue, mesh, 256);
    assert!(engine.uv_coverage() > 0.95);
    let mut doc = Document::default();
    let layer = doc.new_layer(LayerKind::Paint);
    engine.add_layer(&layer);
    let id = layer.id;
    doc.layers.push(layer);
    engine.composite(&doc);
    engine.render_viewport(&OrbitCamera::default(), 256, 256, &ViewSettings::default());
    let brush = Brush { radius: 60.0, hardness: 1.0, flow: 1.0, ..Brush::default() };
    assert!(engine.begin_stroke(id, PaintTarget::Content));
    engine.stroke_dabs(&[Dab { x: 128.0, y: 128.0, radius: 60.0, strength: 1.0 }], &brush, Tool::Paint);
    engine.end_stroke();
    let px = engine.read_layer(id).unwrap();
    let painted = px.a.chunks(4).filter(|c| c[3] > 250).count();
    assert!(painted > 100, "painted texels: {painted}");
    assert!(painted < 256 * 256 / 2, "brush should only hit what the camera sees: {painted}");
    assert!(engine.undo(&mut doc));
    assert_eq!(doc.selected, Some(id));
    let px = engine.read_layer(id).unwrap();
    assert_eq!(px.a.chunks(4).filter(|c| c[3] > 0).count(), 0);
}

#[test]
fn deleting_a_layer_can_be_undone_and_redone() {
    let Ok((device, queue, _)) = texforge::headless_device() else {
        eprintln!("no GPU adapter, skipping");
        return;
    };
    let mesh = Mesh::load(Path::new("tests/fixtures/torus.obj")).unwrap();
    let mut engine = Engine::new(device, queue, mesh, 256);
    let mut doc = Document::default();
    let layer = doc.new_layer(LayerKind::Paint);
    let id = layer.id;
    engine.add_layer(&layer);
    doc.layers.push(layer);
    doc.selected = Some(id);
    engine.composite(&doc);
    engine.render_viewport(&OrbitCamera::default(), 256, 256, &ViewSettings::default());
    let brush = Brush { radius: 60.0, hardness: 1.0, flow: 1.0, ..Brush::default() };
    assert!(engine.begin_stroke(id, PaintTarget::Content));
    engine.stroke_dabs(&[Dab { x: 128.0, y: 128.0, radius: 60.0, strength: 1.0 }], &brush, Tool::Paint);
    engine.end_stroke();
    let painted = |engine: &Engine| engine.read_layer(id).map(|px| px.a.chunks(4).filter(|c| c[3] > 250).count());
    let before_delete = painted(&engine).unwrap();
    assert!(before_delete > 100);

    // Delete the way the editor does: change the document, then record the change.
    let (before, sel) = (doc.layers.clone(), doc.selected);
    doc.layers.clear();
    doc.selected = None;
    engine.record_layers(&doc, before, sel);
    assert!(painted(&engine).is_none(), "deleted layer should leave the live stack");

    assert!(engine.undo(&mut doc));
    assert_eq!(doc.layers.len(), 1);
    assert_eq!(doc.selected, Some(id));
    assert_eq!(painted(&engine), Some(before_delete), "pixels should come back with the layer");

    // The stroke under the delete is still undoable once the layer is back.
    assert!(engine.undo(&mut doc));
    assert_eq!(painted(&engine), Some(0));
    assert!(engine.redo(&mut doc));
    assert!(engine.redo(&mut doc));
    assert!(doc.layers.is_empty());
    assert!(painted(&engine).is_none());
}
