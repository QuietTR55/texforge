//! Known limits lifted: the color selection generator takes level/contrast/invert like the
//! other generators, merge down onto a fill layer, and locks inherited through folders.

use std::path::Path;
use texforge::document::*;
use texforge::engine::Engine;
use texforge::idmap::{id_color, IdSource};
use texforge::mesh::{Mesh, Vertex};

const RES: u32 = 128;

fn engine_with(mesh: Mesh) -> Option<Engine> {
    let Ok((device, queue, _)) = texforge::headless_device() else {
        eprintln!("no GPU adapter, skipping");
        return None;
    };
    Some(Engine::new(device, queue, mesh, RES))
}

fn torus_engine() -> Option<Engine> {
    engine_with(Mesh::load(Path::new("tests/fixtures/torus.obj")).unwrap())
}

fn quad(vertices: &mut Vec<Vertex>, indices: &mut Vec<u32>, pos: [[f32; 3]; 4], normal: [f32; 3], uv_min: [f32; 2], uv_max: [f32; 2]) {
    let base = vertices.len() as u32;
    let uvs = [[uv_min[0], uv_min[1]], [uv_max[0], uv_min[1]], [uv_max[0], uv_max[1]], [uv_min[0], uv_max[1]]];
    for k in 0..4 {
        vertices.push(Vertex { pos: pos[k], normal, uv: uvs[k], ..Default::default() });
    }
    indices.extend_from_slice(&[base, base + 1, base + 2, base, base + 2, base + 3]);
}

/// Part A: UV [0, 0.25]² (texels 0..32). Part B: UV [0.5, 0.75]² (texels 64..96). Disconnected.
fn two_parts() -> Mesh {
    let (mut v, mut i) = (Vec::new(), Vec::new());
    quad(&mut v, &mut i, [[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [1.0, 1.0, 0.0], [0.0, 1.0, 0.0]], [0.0, 0.0, 1.0], [0.0, 0.0], [0.25, 0.25]);
    quad(&mut v, &mut i, [[2.0, 0.0, 0.0], [3.0, 0.0, 0.0], [3.0, 1.0, 0.0], [2.0, 1.0, 0.0]], [0.0, 0.0, 1.0], [0.5, 0.5], [0.75, 0.75]);
    let mut m = Mesh::new("two parts", v, i);
    m.finalize();
    m
}

fn push(engine: &mut Engine, doc: &mut Document, layer: Layer) -> LayerId {
    let id = layer.id;
    engine.add_layer(&layer);
    doc.layers.push(layer);
    doc.selected = Some(id);
    id
}

fn solid(doc: &mut Document, kind: LayerKind, color: [f32; 3]) -> Layer {
    let mut l = doc.new_layer(kind);
    l.fill = Material { color, roughness: 0.5, metallic: 0.0, height: 0.5, enabled: [true, false, false, false], ..Default::default() };
    l
}

/// The red channel of the composited material, one value per texel.
fn red(engine: &mut Engine, doc: &Document) -> Vec<f32> {
    engine.composite(doc);
    let (mat, _) = engine.read_material();
    mat.chunks(4).map(|px| px[0].to_f32()).collect()
}

fn texel(v: &[f32], x: u32, y: u32) -> f32 {
    v[(y * RES + x) as usize]
}

#[test]
fn color_selection_applies_level_contrast_and_invert() {
    let Some(mut engine) = engine_with(two_parts()) else { return };
    engine.set_id_source(IdSource::MeshParts);
    let mut doc = Document::default();
    let base = solid(&mut doc, LayerKind::Fill, [0.0; 3]);
    push(&mut engine, &mut doc, base);
    let mut sel = solid(&mut doc, LayerKind::Fill, [1.0, 0.0, 0.0]);
    sel.generator = GeneratorParams { mode: MaskGenerator::ColorSelect, level: 0.0, contrast: 0.6, noise_amount: 0.0, invert: false, ..Default::default() };
    sel.color_select = ColorSelectParams { colors: vec![id_color(0).map(|v| v as f32 / 255.0)], tolerance: 0.1, soft: 0.02 };
    let id = push(&mut engine, &mut doc, sel);

    // Level 0 moves the threshold to 1: the selected part only reaches the half-way value of
    // the contrast falloff (width (1 - 0.6) / 2 + 0.005 = 0.205), so it is no longer full.
    let v = red(&mut engine, &doc);
    let (a, b) = (texel(&v, 10, 10), texel(&v, 80, 80));
    assert!((a - 0.5).abs() < 0.02, "level 0 should give the half-way value, got {a}");
    assert!(b < 0.02, "unselected part must stay empty, got {b}");

    // Level 0.5 with invert: the selected part is cleared and the rest filled.
    let l = doc.layer_mut(id).unwrap();
    l.generator.level = 0.5;
    l.generator.invert = true;
    let v = red(&mut engine, &doc);
    let (a, b) = (texel(&v, 10, 10), texel(&v, 80, 80));
    assert!(a < 0.02, "inverted selection must clear the selected part, got {a}");
    assert!(b > 0.98, "inverted selection must fill the rest, got {b}");
}

#[test]
fn merge_down_onto_a_fill_matches_the_composite_and_undoes_in_one_step() {
    let Some(mut engine) = torus_engine() else { return };
    let mut doc = Document::default();
    let base = solid(&mut doc, LayerKind::Fill, [0.1, 0.5, 0.2]);
    push(&mut engine, &mut doc, base);
    let mut top = solid(&mut doc, LayerKind::Fill, [0.9, 0.2, 0.1]);
    top.opacity = 0.6;
    let top_id = push(&mut engine, &mut doc, top);

    let before = red(&mut engine, &doc);
    let steps = engine.undo_len().0;
    let merged = engine.merge_down(&mut doc, top_id).expect("a fill can merge onto a fill");
    assert_eq!(doc.layers.len(), 1, "both layers become one");
    assert_eq!(doc.layers[0].id, merged);
    assert_eq!(doc.layers[0].kind, LayerKind::Paint, "the result is a paint layer");
    assert_eq!(engine.undo_len().0, steps + 1, "merge and rasterize are one undo step");

    let after = red(&mut engine, &doc);
    let diff = before.iter().zip(&after).map(|(a, b)| (a - b).abs()).fold(0.0, f32::max);
    assert!(diff <= 1.0 / 255.0 + 1e-3, "merged composite differs by {diff}");

    assert!(engine.undo(&mut doc));
    assert_eq!(doc.layers.len(), 2, "one undo brings both layers back");
    assert_eq!(doc.layers[1].id, top_id);
    assert_eq!(doc.layers[0].kind, LayerKind::Fill, "the fill below is a fill again");
}

#[test]
fn merge_down_refuses_a_locked_fill_below() {
    let Some(mut engine) = torus_engine() else { return };
    let mut doc = Document::default();
    let mut base = solid(&mut doc, LayerKind::Fill, [0.1, 0.5, 0.2]);
    base.locked = true;
    push(&mut engine, &mut doc, base);
    let top = solid(&mut doc, LayerKind::Fill, [0.9, 0.2, 0.1]);
    let top_id = push(&mut engine, &mut doc, top);
    engine.sync_locks(&doc);
    assert!(engine.merge_down(&mut doc, top_id).is_none(), "a locked layer below blocks the merge");
    assert_eq!(doc.layers.len(), 2);
}

#[test]
fn locked_folder_locks_its_members_until_unlocked() {
    let Some(mut engine) = torus_engine() else { return };
    let mut doc = Document::default();
    let mut folder = doc.new_layer(LayerKind::Folder);
    folder.locked = true;
    let fid = push(&mut engine, &mut doc, folder);
    let mut member = doc.new_layer(LayerKind::Paint);
    member.parent = Some(fid);
    let mid = push(&mut engine, &mut doc, member);
    engine.composite(&doc);
    engine.render_viewport(&texforge::camera::OrbitCamera::default(), RES, RES, &Default::default());

    engine.sync_locks(&doc);
    assert!(engine.is_locked(mid), "a member of a locked folder is locked");
    assert!(!engine.begin_stroke(mid, PaintTarget::Content), "painting into a locked folder's member is refused");
    assert!(!engine.begin_stroke(mid, PaintTarget::Mask));

    doc.layer_mut(fid).unwrap().locked = false;
    engine.sync_locks(&doc);
    assert!(!engine.is_locked(mid), "unlocking the folder unlocks the member");
    assert!(engine.begin_stroke(mid, PaintTarget::Content), "painting works again");
    engine.end_stroke();
    println!("locked-folder test ran with a GPU");
}
