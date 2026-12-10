//! The composite prefix cache during strokes must give exactly the pixels of a plain
//! composite. Every check compares the cached result with a composite run with the cache off.

use std::path::Path;
use texforge::camera::OrbitCamera;
use texforge::document::*;
use texforge::engine::{Dab, Engine, ViewSettings};
use texforge::mesh::Mesh;

type Pixels = (Vec<half::f16>, Vec<half::f16>, Vec<half::f16>);

fn read(engine: &Engine) -> Pixels {
    let (a, b) = engine.read_material();
    (a, b, engine.read_material_ext())
}

fn add(engine: &mut Engine, doc: &mut Document, kind: LayerKind, parent: Option<LayerId>) -> LayerId {
    let mut l = doc.new_layer(kind);
    l.parent = parent;
    engine.add_layer(&l);
    let id = l.id;
    doc.layers.push(l);
    id
}

/// Composites with the cache, checks a second (cache-hit) composite, then compares both with
/// a plain composite. Returns the (builds, hits) the cached composites added.
fn check(engine: &mut Engine, doc: &Document, label: &str) -> (u64, u64) {
    let (b0, h0) = engine.composite_cache_stats();
    engine.set_composite_cache(true);
    engine.composite(doc);
    let cached = read(engine);
    engine.composite(doc);
    let again = read(engine);
    let (b1, h1) = engine.composite_cache_stats();
    assert!(cached == again, "{label}: cache hit differs from the build");
    engine.set_composite_cache(false);
    engine.composite(doc);
    let plain = read(engine);
    engine.set_composite_cache(true);
    assert!(cached == plain, "{label}: cached composite differs from the plain composite");
    (b1 - b0, h1 - h0)
}

fn paint_batches(engine: &mut Engine, doc: &mut Document, id: LayerId, target: PaintTarget, batches: usize, label: &str) -> (u64, u64) {
    let brush = Brush { radius: 40.0, hardness: 1.0, flow: 1.0, ..Brush::default() };
    assert!(engine.begin_stroke(id, target), "{label}: stroke must start");
    let mut hits = 0;
    for b in 0..batches {
        let x = 90.0 + b as f32 * 14.0;
        engine.stroke_dabs(&[Dab { x, y: 120.0, radius: 40.0, strength: 1.0, angle: 0.0 }], &brush, Tool::Paint);
        let (_, h) = check(engine, doc, &format!("{label} batch {b}"));
        hits += h;
    }
    engine.end_stroke();
    (batches as u64, hits)
}

#[test]
fn composite_prefix_cache_matches_plain_composite() {
    let Ok((device, queue, _)) = texforge::headless_device() else {
        eprintln!("no GPU adapter, skipping");
        return;
    };
    let mesh = Mesh::load(Path::new("tests/fixtures/torus.obj")).unwrap();
    let mut engine = Engine::new(device, queue, mesh, 256);
    engine.render_viewport(&OrbitCamera::default(), 256, 256, &ViewSettings::default());

    // (a) Stroke on the top layer, with two layers below it.
    let mut doc = Document::default();
    let bottom = add(&mut engine, &mut doc, LayerKind::Paint, None);
    let top = add(&mut engine, &mut doc, LayerKind::Paint, None);
    engine.composite(&doc);
    assert!(engine.begin_stroke(bottom, PaintTarget::Content));
    engine.stroke_dabs(&[Dab { x: 60.0, y: 60.0, radius: 30.0, strength: 1.0, angle: 0.0 }], &Brush::default(), Tool::Paint);
    engine.end_stroke();
    let (_, hits) = paint_batches(&mut engine, &mut doc, top, PaintTarget::Content, 3, "top");
    assert!(hits >= 3, "top: the cache was not used (hits {hits})");
    println!("compcache (a) top layer: hits {hits}");

    // (b) Stroke on a middle layer, with a layer above it.
    let mut doc = Document::default();
    let low = add(&mut engine, &mut doc, LayerKind::Paint, None);
    let mid = add(&mut engine, &mut doc, LayerKind::Paint, None);
    let _high = add(&mut engine, &mut doc, LayerKind::Paint, None);
    engine.composite(&doc);
    let (_, hits) = paint_batches(&mut engine, &mut doc, mid, PaintTarget::Content, 3, "middle");
    assert!(hits >= 3, "middle: the cache was not used (hits {hits})");
    println!("compcache (b) middle layer: hits {hits}");
    let _ = low;

    // (c) Stroke on a layer inside a nested folder: folder F holds G, which holds the painted layer.
    let mut doc = Document::default();
    let base = add(&mut engine, &mut doc, LayerKind::Paint, None);
    let outer = add(&mut engine, &mut doc, LayerKind::Folder, None);
    let inner = add(&mut engine, &mut doc, LayerKind::Folder, Some(outer));
    let _sibling = add(&mut engine, &mut doc, LayerKind::Paint, Some(outer));
    let painted = add(&mut engine, &mut doc, LayerKind::Paint, Some(inner));
    engine.composite(&doc);
    let (_, hits) = paint_batches(&mut engine, &mut doc, painted, PaintTarget::Content, 3, "nested");
    assert!(hits >= 3, "nested: the cache was not used (hits {hits})");
    println!("compcache (c) nested folder: hits {hits}");
    let _ = base;

    // (d) A lower layer's property changes mid-stroke: the cache must rebuild, and the result
    // must still match the plain composite.
    let mut doc = Document::default();
    let _a = add(&mut engine, &mut doc, LayerKind::Paint, None);
    let b = add(&mut engine, &mut doc, LayerKind::Paint, None);
    engine.composite(&doc);
    let brush = Brush { radius: 40.0, hardness: 1.0, flow: 1.0, ..Brush::default() };
    assert!(engine.begin_stroke(b, PaintTarget::Content));
    engine.stroke_dabs(&[Dab { x: 100.0, y: 120.0, radius: 40.0, strength: 1.0, angle: 0.0 }], &brush, Tool::Paint);
    let (builds, _) = check(&mut engine, &doc, "before property change");
    assert!(builds >= 1, "the first composite of a stroke builds the cache");
    doc.layers[0].opacity = 0.4;
    engine.stroke_dabs(&[Dab { x: 120.0, y: 120.0, radius: 40.0, strength: 1.0, angle: 0.0 }], &brush, Tool::Paint);
    let (builds, _) = check(&mut engine, &doc, "after lower opacity change");
    assert!(builds >= 1, "a changed lower layer must rebuild the cache");
    engine.end_stroke();
    println!("compcache (d) property change mid-stroke: rebuilt");

    // (e) Undo after the stroke: the plain path must show the pre-stroke pixels.
    let mut doc = Document::default();
    let _lower = add(&mut engine, &mut doc, LayerKind::Paint, None);
    let upper = add(&mut engine, &mut doc, LayerKind::Paint, None);
    engine.composite(&doc);
    let (_, hits) = paint_batches(&mut engine, &mut doc, upper, PaintTarget::Content, 2, "before undo");
    assert!(hits >= 2, "before undo: the cache was not used (hits {hits})");
    let stroked = read(&engine);
    assert!(engine.undo(&mut doc));
    check(&mut engine, &doc, "after undo");
    engine.composite(&doc);
    assert!(read(&engine) != stroked, "undo should change the composite");
    println!("compcache (e) undo after stroke: ok");

    // (f) Mask stroke on the top layer.
    let mut doc = Document::default();
    let _p = add(&mut engine, &mut doc, LayerKind::Paint, None);
    let m = add(&mut engine, &mut doc, LayerKind::Paint, None);
    engine.composite(&doc);
    let (_, hits) = paint_batches(&mut engine, &mut doc, m, PaintTarget::Mask, 3, "mask");
    assert!(hits >= 3, "mask: the cache was not used (hits {hits})");
    println!("compcache (f) mask stroke: hits {hits}");
}
