//! Mask effect stacks (several generators per layer) and anchors (a layer's painted content
//! read by another layer's Anchor generator).

use half::f16;
use std::path::Path;
use texforge::document::*;
use texforge::engine::{Engine, LayerPixels};
use texforge::mesh::Mesh;

const RES: u32 = 128;

fn engine() -> Option<Engine> {
    let Ok((device, queue, _)) = texforge::headless_device() else {
        eprintln!("no GPU adapter, skipping");
        return None;
    };
    let mesh = Mesh::load(Path::new("tests/fixtures/torus.obj")).unwrap();
    Some(Engine::new(device, queue, mesh, RES))
}

fn push(engine: &mut Engine, doc: &mut Document, layer: Layer) -> LayerId {
    let id = layer.id;
    engine.add_layer(&layer);
    doc.layers.push(layer);
    doc.selected = Some(id);
    id
}

fn solid_fill(doc: &mut Document, color: [f32; 3]) -> Layer {
    let mut l = doc.new_layer(LayerKind::Fill);
    l.fill = Material { color, roughness: 0.5, metallic: 0.0, height: 0.5, enabled: [true, false, false, false], ..Default::default() };
    l
}

fn gen(mode: MaskGenerator) -> GeneratorParams {
    GeneratorParams { mode, ..GeneratorParams::default() }
}

fn effect(mode: MaskGenerator, op: MaskOp, opacity: f32) -> MaskEffect {
    MaskEffect { generator: gen(mode), op, opacity, ..MaskEffect::default() }
}

/// The red channel of the composited material, one value per texel.
fn red(engine: &mut Engine, doc: &Document) -> Vec<f32> {
    engine.composite(doc);
    let (mat, _) = engine.read_material();
    mat.chunks(4).map(|px| px[0].to_f32()).collect()
}

/// A black base fill with `top` (a white fill) above it, composited.
fn scene(engine: &mut Engine, top: impl FnOnce(&mut Document) -> Layer) -> Vec<f32> {
    engine.clear_all_layers();
    let mut doc = Document::default();
    let base = solid_fill(&mut doc, [0.0; 3]);
    push(engine, &mut doc, base);
    let t = top(&mut doc);
    push(engine, &mut doc, t);
    red(engine, &doc)
}

fn max_diff(a: &[f32], b: &[f32]) -> f32 {
    a.iter().zip(b).map(|(x, y)| (x - y).abs()).fold(0.0, f32::max)
}

fn assert_close(a: &[f32], b: &[f32], tol: f32, what: &str) {
    let d = max_diff(a, b);
    assert!(d <= tol, "{what}: differs by {d}");
}

#[test]
fn old_layer_json_loads_without_the_new_fields() {
    let mut layer = Document::default().new_layer(LayerKind::Fill);
    layer.mask_stack.push(MaskEffect::default());
    let mut v = serde_json::to_value(&layer).unwrap();
    let obj = v.as_object_mut().unwrap();
    obj.remove("mask_stack");
    obj.remove("anchor");
    if let Some(w) = obj.get_mut("world").and_then(|w| w.as_object_mut()) {
        w.remove("anchor_layer");
        w.remove("anchor_source");
    }
    let old: Layer = serde_json::from_value(v).expect("a layer without the new fields loads");
    assert!(old.mask_stack.is_empty());
    assert!(!old.anchor);
    assert_eq!(old.world.anchor_layer, None);
}

#[test]
fn stack_effects_combine_with_the_primary_generator() {
    let Some(mut e) = engine() else { return };
    let primary = scene(&mut e, |d| {
        let mut l = solid_fill(d, [1.0; 3]);
        l.generator = gen(MaskGenerator::Noise);
        l
    });
    // An empty primary with one Noise effect (Multiply, opacity 1) is the same as the Noise primary.
    let stacked = scene(&mut e, |d| {
        let mut l = solid_fill(d, [1.0; 3]);
        l.mask_stack.push(effect(MaskGenerator::Noise, MaskOp::Multiply, 1.0));
        l
    });
    assert!(primary.iter().any(|&v| v > 0.05 && v < 0.95), "the noise generator should produce soft values");
    assert_close(&primary, &stacked, 1e-3, "Multiply with a noise effect");

    // Subtracting a constant 1 leaves nothing.
    let sub = scene(&mut e, |d| {
        let mut l = solid_fill(d, [1.0; 3]);
        l.mask_stack.push(effect(MaskGenerator::None, MaskOp::Subtract, 1.0));
        l
    });
    assert_close(&sub, &vec![0.0; sub.len()], 1e-3, "Subtract of a constant 1");

    // Max with a constant 1 covers everything.
    let max = scene(&mut e, |d| {
        let mut l = solid_fill(d, [1.0; 3]);
        l.generator = gen(MaskGenerator::Noise);
        l.mask_stack.push(effect(MaskGenerator::None, MaskOp::Max, 1.0));
        l
    });
    assert_close(&max, &vec![1.0; max.len()], 1e-3, "Max with a constant 1");

    // Min with the noise on an empty primary is the noise itself.
    let min = scene(&mut e, |d| {
        let mut l = solid_fill(d, [1.0; 3]);
        l.mask_stack.push(effect(MaskGenerator::Noise, MaskOp::Min, 1.0));
        l
    });
    assert_close(&primary, &min, 1e-3, "Min of 1 and the noise");

    // Opacity mixes the result with the value before the effect: 0.5 * noise - 0.5 * 0.
    let half = scene(&mut e, |d| {
        let mut l = solid_fill(d, [1.0; 3]);
        l.generator = gen(MaskGenerator::Noise);
        l.mask_stack.push(effect(MaskGenerator::None, MaskOp::Subtract, 0.5));
        l
    });
    let expect: Vec<f32> = primary.iter().map(|v| v * 0.5).collect();
    assert_close(&expect, &half, 2e-3, "Subtract at half opacity");
}

/// A paint layer whose alpha is 1 inside a square and 0 outside it; its height is `height_in`
/// inside and `height_out` outside. It is hidden, so it doesn't show in the composite.
fn anchor_layer(engine: &mut Engine, doc: &mut Document, height_in: f32, height_out: f32) -> LayerId {
    let mut l = doc.new_layer(LayerKind::Paint);
    l.anchor = true;
    l.visible = false;
    let id = push(engine, doc, l);
    let n = RES as usize;
    let inside = |x: usize, y: usize| (24..104).contains(&x) && (24..104).contains(&y);
    let (mut a, mut b, mut h) = (Vec::new(), Vec::new(), Vec::new());
    for y in 0..n {
        for x in 0..n {
            let on = inside(x, y);
            a.extend([200, 40, 40, if on { 255 } else { 0 }]);
            b.extend([100, 30, 255, 255]);
            let hv = if on { height_in } else { height_out };
            h.push(f16::from_f32(hv));
            h.push(f16::from_f32(1.0));
        }
    }
    let h: Vec<u8> = bytemuck::cast_slice(&h).to_vec();
    engine.write_layer(id, &LayerPixels { size: RES, a, b, h, mask: vec![255; n * n], ..Default::default() });
    id
}

fn anchored_fill(doc: &mut Document, anchor: LayerId, source: AnchorSource) -> Layer {
    let mut l = solid_fill(doc, [1.0; 3]);
    l.generator = gen(MaskGenerator::Anchor);
    l.world.anchor_layer = Some(anchor);
    l.world.anchor_source = source;
    l
}

fn inside_outside(v: &[f32]) -> (f32, f32) {
    let n = RES as usize;
    let at = |x: usize, y: usize| v[y * n + x];
    (at(64, 64), at(4, 4))
}

#[test]
fn anchor_alpha_shows_the_anchored_paint_only() {
    let Some(mut e) = engine() else { return };
    e.clear_all_layers();
    let mut doc = Document::default();
    let base = solid_fill(&mut doc, [0.0; 3]);
    push(&mut e, &mut doc, base);
    let anchor = anchor_layer(&mut e, &mut doc, 0.5, 0.5);
    let top = anchored_fill(&mut doc, anchor, AnchorSource::Alpha);
    push(&mut e, &mut doc, top);
    let v = red(&mut e, &doc);
    let (inside, outside) = inside_outside(&v);
    assert!((inside - 1.0).abs() < 0.01, "inside the stroke: {inside}");
    assert!(outside.abs() < 0.01, "outside the stroke: {outside}");
    let lit = v.iter().filter(|&&x| x > 0.5).count();
    assert_eq!(lit, 80 * 80, "exactly the painted square is visible");
}

#[test]
fn anchor_height_source_reads_height() {
    let Some(mut e) = engine() else { return };
    e.clear_all_layers();
    let mut doc = Document::default();
    let base = solid_fill(&mut doc, [0.0; 3]);
    push(&mut e, &mut doc, base);
    let anchor = anchor_layer(&mut e, &mut doc, 0.8, 0.2);
    let top = anchored_fill(&mut doc, anchor, AnchorSource::Height);
    push(&mut e, &mut doc, top);
    let v = red(&mut e, &doc);
    let (inside, outside) = inside_outside(&v);
    assert!((inside - 0.8).abs() < 0.01, "height inside: {inside}");
    assert!((outside - 0.2).abs() < 0.01, "height outside: {outside}");
}

#[test]
fn deleting_the_anchor_hides_the_fill_and_undo_brings_it_back() {
    let Some(mut e) = engine() else { return };
    e.clear_all_layers();
    let mut doc = Document::default();
    let base = solid_fill(&mut doc, [0.0; 3]);
    push(&mut e, &mut doc, base);
    let anchor = anchor_layer(&mut e, &mut doc, 0.5, 0.5);
    let top = anchored_fill(&mut doc, anchor, AnchorSource::Alpha);
    push(&mut e, &mut doc, top);
    assert!(inside_outside(&red(&mut e, &doc)).0 > 0.99);

    let before = doc.layers.clone();
    let selected = doc.selected;
    doc.layers.retain(|l| l.id != anchor);
    doc.selected = doc.layers.last().map(|l| l.id);
    e.record_layers(&doc, before, selected);
    let v = red(&mut e, &doc);
    assert!(v.iter().all(|&x| x.abs() < 1e-3), "a missing anchor gives 0 everywhere");

    assert!(e.undo(&mut doc));
    let (inside, outside) = inside_outside(&red(&mut e, &doc));
    assert!(inside > 0.99 && outside < 0.01, "undo restores the anchor: {inside} / {outside}");
}

#[test]
fn anchors_and_stacks_work_in_folders_filters_merges_and_thumbnails() {
    let Some(mut e) = engine() else { return };
    e.clear_all_layers();
    let mut doc = Document::default();
    let base = solid_fill(&mut doc, [0.0; 3]);
    push(&mut e, &mut doc, base);
    let anchor = anchor_layer(&mut e, &mut doc, 0.5, 0.5);

    // A folder holding an anchored fill with a stack.
    let folder = doc.new_layer(LayerKind::Folder);
    let folder_id = push(&mut e, &mut doc, folder);
    let mut member = anchored_fill(&mut doc, anchor, AnchorSource::Alpha);
    member.parent = Some(folder_id);
    member.mask_stack.push(effect(MaskGenerator::None, MaskOp::Multiply, 1.0));
    push(&mut e, &mut doc, member);
    // A filter layer with a stack, above the folder.
    let mut filter = doc.new_layer(LayerKind::Filter);
    filter.mask_stack.push(effect(MaskGenerator::Noise, MaskOp::Multiply, 1.0));
    push(&mut e, &mut doc, filter);

    let v = red(&mut e, &doc);
    assert!(inside_outside(&v).0 > 0.5, "the folder's anchored fill shows inside the square");
    e.update_thumbnails(&doc);
    assert!(e.layer_thumbnail(folder_id).is_some(), "the folder gets a thumbnail");

    // Merging the anchored fill into the layer below must not alias the anchor's textures.
    let member_id = doc.layers.iter().find(|l| l.parent == Some(folder_id)).map(|l| l.id).unwrap();
    if Engine::can_merge_down(&doc, member_id) {
        e.merge_down(&mut doc, member_id);
    }
    red(&mut e, &doc);
    let flat = e.flatten(&mut doc);
    assert!(flat.is_some());
    red(&mut e, &doc);
}
