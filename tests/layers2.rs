//! Nested folders (composite, cycles, display order, depth pool) and the Levels adjustment.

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

/// Adds `layer` to the document and the engine (on top of the stack).
fn push(engine: &mut Engine, doc: &mut Document, layer: Layer) -> LayerId {
    let id = layer.id;
    engine.add_layer(&layer);
    doc.layers.push(layer);
    doc.selected = Some(id);
    id
}

fn fill(doc: &mut Document, color: [f32; 3]) -> Layer {
    let mut l = doc.new_layer(LayerKind::Fill);
    l.fill = Material { color, roughness: 0.3, metallic: 0.2, height: 0.5, enabled: [true, true, true, false], ..Default::default() };
    l
}

fn folder(doc: &mut Document, opacity: f32, parent: Option<LayerId>) -> Layer {
    let mut f = doc.new_layer(LayerKind::Folder);
    f.opacity = opacity;
    f.parent = parent;
    f
}

fn color_at(engine: &Engine, x: f32, y: f32) -> [f32; 3] {
    engine.sample_material([x, y]).0
}

fn approx(a: [f32; 3], b: [f32; 3], tol: f32) -> bool {
    a.iter().zip(b).all(|(x, y)| (x - y).abs() <= tol)
}

/// `t` of the way from `a` to `b`, per channel.
fn mix(a: [f32; 3], b: [f32; 3], t: f32) -> [f32; 3] {
    [0, 1, 2].map(|i| a[i] + (b[i] - a[i]) * t)
}

const BASE: [f32; 3] = [0.2, 0.4, 0.6];
const RED: [f32; 3] = [1.0, 0.0, 0.0];

/// Fill A at the bottom, F1 (50%) > F2 (50%) > fill B (red), or B directly in F1 when
/// `b_in_f2` is false. Returns the document, the B id and the folder ids.
fn nested(engine: &mut Engine, b_in_f2: bool) -> (Document, LayerId, LayerId, LayerId) {
    let mut doc = Document::default();
    let a = fill(&mut doc, BASE);
    push(engine, &mut doc, a);
    let f1 = folder(&mut doc, 0.5, None);
    let f1 = push(engine, &mut doc, f1);
    let f2 = folder(&mut doc, 0.5, Some(f1));
    let f2 = push(engine, &mut doc, f2);
    let mut b = fill(&mut doc, RED);
    b.parent = Some(if b_in_f2 { f2 } else { f1 });
    let b = push(engine, &mut doc, b);
    (doc, b, f1, f2)
}

#[test]
fn nested_folders_composite_recursively() {
    let Some(mut engine) = engine() else { return };
    let (doc, _, _, _) = nested(&mut engine, true);
    engine.composite(&doc);
    // Both folders are 50%: the red fill shows through a quarter of the way.
    let c = color_at(&engine, 0.3, 0.4);
    assert!(approx(c, mix(BASE, RED, 0.25), 0.02), "nested 50% x 50%: {c:?}");
    // Hidden outer folder hides everything inside it.
    let (mut doc, _, f1, _) = nested(&mut engine, true);
    doc.layer_mut(f1).unwrap().visible = false;
    engine.composite(&doc);
    assert!(approx(color_at(&engine, 0.3, 0.4), BASE, 0.02), "hidden outer folder");
}

#[test]
fn moving_a_layer_out_of_the_inner_folder_changes_the_result() {
    let Some(mut engine) = engine() else { return };
    let (mut doc, b, f1, f2) = nested(&mut engine, true);
    doc.layer_mut(f2).unwrap().visible = false;
    engine.composite(&doc);
    assert!(approx(color_at(&engine, 0.3, 0.4), BASE, 0.02), "hidden inner folder");
    doc.layer_mut(f2).unwrap().visible = true;
    // B moves from F2 into F1: F1 at 50% alone now.
    doc.layer_mut(b).unwrap().parent = Some(f1);
    engine.composite(&doc);
    let c = color_at(&engine, 0.3, 0.4);
    assert!(approx(c, mix(BASE, RED, 0.5), 0.02), "B moved to F1: {c:?}");
}

#[test]
fn three_levels_deep_uses_the_depth_pool_and_survives_resize() {
    let Some(mut engine) = engine() else { return };
    let mut doc = Document::default();
    let a = fill(&mut doc, BASE);
    push(&mut engine, &mut doc, a);
    let mut parent = None;
    for _ in 0..3 {
        let f = folder(&mut doc, 0.5, parent);
        parent = Some(push(&mut engine, &mut doc, f));
    }
    let mut b = fill(&mut doc, RED);
    b.parent = parent;
    push(&mut engine, &mut doc, b);
    engine.composite(&doc);
    let want = mix(BASE, RED, 0.125);
    let c = color_at(&engine, 0.3, 0.4);
    assert!(approx(c, want, 0.02), "three folders at 50%: {c:?}");
    // Freed and rebuilt at the new resolution; the composite must not change.
    engine.set_resolution(256);
    engine.composite(&doc);
    let c = color_at(&engine, 0.3, 0.4);
    assert!(approx(c, want, 0.02), "after set_resolution: {c:?}");
}

#[test]
fn parent_cycles_terminate_and_list_every_layer_once() {
    let Some(mut engine) = engine() else { return };
    let mut doc = Document::default();
    let base = fill(&mut doc, BASE);
    push(&mut engine, &mut doc, base);
    // F and G point at each other; M is a member of F; S points at itself.
    let f = folder(&mut doc, 1.0, None);
    let f = push(&mut engine, &mut doc, f);
    let g = folder(&mut doc, 1.0, Some(f));
    let g = push(&mut engine, &mut doc, g);
    doc.layer_mut(f).unwrap().parent = Some(g);
    let mut m = fill(&mut doc, RED);
    m.parent = Some(f);
    push(&mut engine, &mut doc, m);
    let mut s = doc.new_layer(LayerKind::Folder);
    s.parent = Some(s.id);
    let s_id = s.id;
    push(&mut engine, &mut doc, s);
    let _ = g;

    for l in &doc.layers {
        let _ = doc.folder_of(l);
        let _ = doc.depth(l.id);
    }
    let order = doc.display_order();
    let mut sorted = order.clone();
    sorted.sort_unstable();
    sorted.dedup();
    assert_eq!(order.len(), doc.layers.len(), "every layer listed");
    assert_eq!(sorted.len(), doc.layers.len(), "no layer listed twice");
    assert!(doc.folder_of(doc.layer(f).unwrap()).is_none(), "a cycle member has no folder");
    assert!(doc.folder_of(doc.layer(s_id).unwrap()).is_none(), "self parent is ignored");
    // Compositing terminates too.
    engine.composite(&doc);
    let _ = color_at(&engine, 0.3, 0.4);
}

#[test]
fn collapsed_nested_folder_hides_all_its_descendants() {
    let mut doc = Document::default();
    let top = doc.new_layer(LayerKind::Paint);
    let f1 = folder(&mut doc, 1.0, None);
    let f1id = f1.id;
    let f2 = folder(&mut doc, 1.0, Some(f1id));
    let f2id = f2.id;
    let mut m = doc.new_layer(LayerKind::Paint);
    m.parent = Some(f2id);
    let mut n = doc.new_layer(LayerKind::Paint);
    n.parent = Some(f1id);
    let m_id = m.id;
    doc.layers = vec![top, f1, f2, n, m];
    // The panel lists the highest index first (the top of the stack): F1, then its members
    // N and F2 (with M inside), then the bottom layer.
    assert_eq!(doc.display_order(), vec![1, 3, 2, 4, 0]);
    assert_eq!(doc.depth(m_id), 2);
    assert!(doc.is_descendant(m_id, f1id));
    assert!(!doc.is_descendant(f1id, f2id));
    // Collapsing F2 hides M only.
    doc.layers[2].collapsed = true;
    assert_eq!(doc.display_order(), vec![1, 3, 2, 0]);
    // Collapsing F1 hides everything under it.
    doc.layers[2].collapsed = false;
    doc.layers[1].collapsed = true;
    assert_eq!(doc.display_order(), vec![1, 0]);
}

#[test]
fn levels_remap_the_color_below() {
    let Some(mut engine) = engine() else { return };
    let gray = [0.5, 0.5, 0.5];
    let mut doc = Document::default();
    let base = fill(&mut doc, gray);
    push(&mut engine, &mut doc, base);
    let mut adj = doc.new_layer(LayerKind::Adjustment);
    adj.adjust.levels_in = [0.25, 0.75];
    push(&mut engine, &mut doc, adj);
    engine.composite(&doc);
    // Stored base colors are sRGB-encoded and the composite works on those values directly,
    // so the levels math runs on the stored 0..1 values (no linearization).
    let c = color_at(&engine, 0.3, 0.4);
    assert!(approx(c, [0.5; 3], 0.01), "levels 0.25..0.75 on 0.5: {c:?}");

    let mut doc = Document::default();
    let base = fill(&mut doc, [0.25; 3]);
    push(&mut engine, &mut doc, base);
    let mut adj = doc.new_layer(LayerKind::Adjustment);
    adj.adjust.levels_in = [0.25, 0.75];
    push(&mut engine, &mut doc, adj);
    engine.composite(&doc);
    let c = color_at(&engine, 0.3, 0.4);
    assert!(approx(c, [0.0; 3], 0.01), "levels 0.25..0.75 on 0.25: {c:?}");

    let mut doc = Document::default();
    let base = fill(&mut doc, [0.25; 3]);
    push(&mut engine, &mut doc, base);
    let mut adj = doc.new_layer(LayerKind::Adjustment);
    adj.adjust.levels_gamma = 2.0;
    push(&mut engine, &mut doc, adj);
    engine.composite(&doc);
    // pow(0.25, 1 / 2) = 0.5
    let c = color_at(&engine, 0.3, 0.4);
    assert!(approx(c, [0.5; 3], 0.01), "gamma 2 on 0.25: {c:?}");
}

#[test]
fn old_adjustment_json_deserializes_with_neutral_levels() {
    let mut v = serde_json::to_value(Adjustments::default()).unwrap();
    for k in ["levels_in", "levels_gamma", "levels_out", "levels_target"] {
        v.as_object_mut().unwrap().remove(k);
    }
    let old: Adjustments = serde_json::from_value(v).unwrap();
    assert_eq!(old, Adjustments::default());
    assert_eq!(old.levels_in, [0.0, 1.0]);
    assert_eq!(old.levels_gamma, 1.0);
    assert_eq!(old.levels_target, LevelsTarget::Color);
    let partial: Adjustments = serde_json::from_str(r#"{"hue":0.1}"#).unwrap();
    assert_eq!(partial.hue, 0.1);
    assert_eq!(partial.saturation, 1.0);
}

fn f16_bytes(v: &[(f32, f32)]) -> Vec<u8> {
    let h: Vec<f16> = v.iter().flat_map(|&(a, b)| [f16::from_f32(a), f16::from_f32(b)]).collect();
    bytemuck::cast_slice(&h).to_vec()
}

fn write_paint(engine: &mut Engine, id: LayerId, f: impl Fn(u32, u32) -> ([u8; 4], [u8; 4], (f32, f32))) {
    let n = RES as usize;
    let (mut a, mut b, mut h) = (Vec::new(), Vec::new(), Vec::new());
    for y in 0..n as u32 {
        for x in 0..n as u32 {
            let (pa, pb, ph) = f(x, y);
            a.extend(pa);
            b.extend(pb);
            h.push(ph);
        }
    }
    engine.write_layer(id, &LayerPixels { size: RES, a, b, h: f16_bytes(&h), mask: vec![255; n * n], ..Default::default() });
}

fn material(engine: &mut Engine, doc: &Document) -> (Vec<f16>, Vec<f16>) {
    engine.composite(doc);
    engine.read_material()
}

fn max_diff(a: &[f16], b: &[f16]) -> f32 {
    a.iter().zip(b).map(|(x, y)| (x.to_f32() - y.to_f32()).abs()).fold(0.0, f32::max)
}

#[test]
fn merge_down_and_flatten_keep_the_composite_with_nested_folders() {
    let Some(mut engine) = engine() else { return };
    let mut doc = Document::default();
    let base = fill(&mut doc, BASE);
    push(&mut engine, &mut doc, base);
    let f1 = folder(&mut doc, 0.7, None);
    let f1 = push(&mut engine, &mut doc, f1);
    let f2 = folder(&mut doc, 0.6, Some(f1));
    let f2 = push(&mut engine, &mut doc, f2);
    // Two paint layers in F2: the upper one merges down into the lower one.
    let mut p0 = doc.new_layer(LayerKind::Paint);
    p0.parent = Some(f2);
    let p0 = push(&mut engine, &mut doc, p0);
    write_paint(&mut engine, p0, |x, _| ([200, 40, 40, (x * 255 / (RES - 1)) as u8], [100, 30, 255, 255], (0.7, 1.0)));
    let mut p1 = doc.new_layer(LayerKind::Paint);
    p1.parent = Some(f2);
    p1.opacity = 0.6;
    let p1 = push(&mut engine, &mut doc, p1);
    write_paint(&mut engine, p1, |_, y| {
        let on = if y > RES / 2 { 255 } else { 0 };
        ([30, 190, 60, on], [200, 220, on, on], (0.3, on as f32 / 255.0))
    });
    // A fill in F1 above F2.
    let mut red = fill(&mut doc, RED);
    red.parent = Some(f1);
    red.opacity = 0.4;
    push(&mut engine, &mut doc, red);

    let before = material(&mut engine, &doc);
    assert!(engine.merge_down(&mut doc, p1).is_some(), "merge inside the nested folder");
    let after = material(&mut engine, &doc);
    let d = max_diff(&before.0, &after.0).max(max_diff(&before.1, &after.1));
    assert!(d <= 0.02, "merge down changed the nested composite by {d}");

    let before = material(&mut engine, &doc);
    assert!(engine.flatten(&mut doc).is_some());
    let after = material(&mut engine, &doc);
    let d = max_diff(&before.0, &after.0).max(max_diff(&before.1, &after.1));
    assert!(d <= 0.02, "flatten changed the nested composite by {d}");
}
