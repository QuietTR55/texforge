//! Undo history with names: step labels, jumping through the history, trimming and resolution
//! changes.

use std::path::Path;
use texforge::camera::OrbitCamera;
use texforge::document::*;
use texforge::engine::{Dab, Engine, ViewSettings};
use texforge::mesh::Mesh;

const VIEW: u32 = 256;

/// Torus engine with a viewport render to paint through, and an empty document. None without a GPU.
fn setup() -> Option<(Engine, Document)> {
    let Ok((device, queue, _)) = texforge::headless_device() else {
        eprintln!("no GPU adapter, skipping");
        return None;
    };
    let mesh = Mesh::load(Path::new("tests/fixtures/torus.obj")).unwrap();
    let mut engine = Engine::new(device, queue, mesh, 256);
    let doc = Document::default();
    let cam = OrbitCamera { yaw: 0.0, pitch: 0.6, ..OrbitCamera::default() };
    engine.render_viewport(&cam, VIEW, VIEW, &ViewSettings::default());
    println!("history test: GPU engine ready");
    Some((engine, doc))
}

/// Adds a layer of `kind` on top of the stack as one named undo step.
fn add(engine: &mut Engine, doc: &mut Document, kind: LayerKind) -> LayerId {
    let before = doc.layers.clone();
    let sel = doc.selected;
    let layer = doc.new_layer(kind);
    let id = layer.id;
    engine.add_layer(&layer);
    doc.layers.push(layer);
    doc.selected = Some(id);
    engine.record_layers_named(doc, before, sel, "Add layer");
    id
}

fn stroke(engine: &mut Engine, id: LayerId, x: f32, label: &'static str) {
    let brush = Brush { radius: 20.0, hardness: 1.0, flow: 1.0, ..Brush::default() };
    assert!(engine.begin_stroke_named(id, PaintTarget::Content, label));
    engine.stroke_dabs(&[Dab { x, y: 128.0, radius: 20.0, strength: 1.0, angle: 0.0 }], &brush, Tool::Paint);
    engine.end_stroke();
}

fn names(engine: &Engine) -> Vec<String> {
    engine.history().into_iter().map(|(n, _)| n).collect()
}

/// Pixels and mask of a layer, plus the stack's layer ids, as a comparable state.
fn state(engine: &Engine, doc: &Document) -> (Vec<u8>, Vec<u8>, Vec<LayerId>) {
    let ids: Vec<LayerId> = doc.layers.iter().map(|l| l.id).collect();
    let px = doc.layers.iter().find(|l| l.kind == LayerKind::Paint).and_then(|l| engine.read_layer(l.id));
    let px = px.expect("a paint layer");
    (px.a, px.mask, ids)
}

#[test]
fn labels_follow_the_steps_in_order() {
    let Some((mut engine, mut doc)) = setup() else { return };
    let base = add(&mut engine, &mut doc, LayerKind::Paint);
    stroke(&mut engine, base, 80.0, "Paint stroke");
    stroke(&mut engine, base, 160.0, "Erase");
    let top = add(&mut engine, &mut doc, LayerKind::Paint);
    engine.mask_op(top, Some(0.5));
    assert!(engine.merge_down(&mut doc, top).is_some(), "merge down");
    let got = engine.history();
    let labels: Vec<&str> = got.iter().map(|(n, _)| n.as_str()).collect();
    assert_eq!(labels, ["Add layer", "Paint stroke", "Erase", "Add layer", "Mask fill", "Merge down"]);
    assert!(got.iter().all(|(_, undone)| !undone), "nothing is undone yet");
    println!("history labels: {labels:?}");
}

#[test]
fn jump_matches_manual_undo_and_redo() {
    let Some((mut engine, mut doc)) = setup() else { return };
    let base = add(&mut engine, &mut doc, LayerKind::Paint);
    stroke(&mut engine, base, 60.0, "Paint stroke");
    stroke(&mut engine, base, 120.0, "Paint stroke");
    engine.mask_op(base, Some(0.25));
    stroke(&mut engine, base, 180.0, "Erase");
    let full = state(&engine, &doc);
    assert_eq!(engine.undo_len().0, 5);

    // Manual: back 3, forward 2.
    for _ in 0..3 {
        assert!(engine.undo(&mut doc));
    }
    for _ in 0..2 {
        assert!(engine.redo(&mut doc));
    }
    let manual = state(&engine, &doc);
    assert_eq!(engine.undo_len().0, 4);
    let flags: Vec<bool> = engine.history().into_iter().map(|(_, u)| u).collect();
    assert_eq!(flags, [false, false, false, false, true]);

    // Jump: back to 2 applied steps, then forward to 4.
    assert!(engine.jump_to(&mut doc, 5));
    assert!(state(&engine, &doc) == full, "jump to the end restores the newest state");
    assert!(engine.jump_to(&mut doc, 2));
    assert!(engine.jump_to(&mut doc, 4));
    assert!(state(&engine, &doc) == manual, "jump back 3 and forward 2 equals manual undo/redo");
    assert!(engine.jump_to(&mut doc, 0));
    assert_eq!(engine.undo_len().0, 0);
    assert!(!engine.undo(&mut doc), "nothing left to undo at the original state");
    println!("jump test: {} steps checked", names(&engine).len());
}

#[test]
fn trimming_keeps_labels_aligned() {
    let Some((mut engine, mut doc)) = setup() else { return };
    let base = add(&mut engine, &mut doc, LayerKind::Paint);
    stroke(&mut engine, base, 60.0, "Paint stroke");
    stroke(&mut engine, base, 100.0, "Erase");
    stroke(&mut engine, base, 140.0, "Clone stroke");
    // Every stroke step holds the same texture set, so one step is a third of the stroke bytes.
    let total = engine.history_bytes();
    let before = names(&engine);
    assert_eq!(before, ["Add layer", "Paint stroke", "Erase", "Clone stroke"]);
    let per_stroke = total / 3;
    engine.undo_budget = per_stroke * 2 + per_stroke / 2;
    stroke(&mut engine, base, 180.0, "Blur");
    let kept = names(&engine);
    assert!(engine.history_bytes() <= engine.undo_budget, "history fits the budget");
    assert_eq!(kept.len(), 2, "only the two newest steps fit: {kept:?}");
    assert_eq!(kept, ["Clone stroke", "Blur"]);
    // Labels still follow their entries: undo the newest and it is "Blur" again on redo.
    assert!(engine.undo(&mut doc));
    assert_eq!(engine.history()[1], ("Blur".to_string(), true));
    assert!(engine.redo(&mut doc));
    assert_eq!(names(&engine), ["Clone stroke", "Blur"]);
}

#[test]
fn history_survives_set_resolution() {
    let Some((mut engine, mut doc)) = setup() else { return };
    let base = add(&mut engine, &mut doc, LayerKind::Paint);
    stroke(&mut engine, base, 90.0, "Paint stroke");
    stroke(&mut engine, base, 150.0, "Smudge");
    let before = names(&engine);
    engine.set_resolution(128);
    assert_eq!(names(&engine), before, "labels survive a resolution change");
    assert!(engine.undo(&mut doc), "the resampled steps still undo");
    assert!(engine.jump_to(&mut doc, 0), "and jump back to the start");
    assert_eq!(engine.undo_len().0, 0);
    assert_eq!(names(&engine), before);
    println!("resolution test: history {before:?} kept at 128");
}
