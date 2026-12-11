//! Mask effects: blur, levels, grow / shrink, sharpen and gradient (`engine/maskfx.rs`).

use std::path::Path;
use texforge::document::*;
use texforge::engine::Engine;
use texforge::mesh::Mesh;

const RES: u32 = 128;

/// One effect call under test: runs on the engine and document, returns whether it applied.
type MaskOp = Box<dyn Fn(&mut Engine, &Document) -> bool>;

fn engine() -> Option<Engine> {
    let Ok((device, queue, _)) = texforge::headless_device() else {
        eprintln!("no GPU adapter, skipping");
        return None;
    };
    let mesh = Mesh::load(Path::new("tests/fixtures/torus.obj")).unwrap();
    Some(Engine::new(device, queue, mesh, RES))
}

fn add(engine: &mut Engine, doc: &mut Document, kind: LayerKind) -> LayerId {
    let layer = doc.new_layer(kind);
    let id = layer.id;
    engine.add_layer(&layer);
    doc.layers.push(layer);
    doc.selected = Some(id);
    id
}

/// Writes the mask with `f(x, y)`, row-major.
fn set_mask(engine: &mut Engine, id: LayerId, f: impl Fn(u32, u32) -> u8) {
    let mut px = engine.read_layer(id).expect("layer pixels");
    for y in 0..RES {
        for x in 0..RES {
            px.mask[(y * RES + x) as usize] = f(x, y);
        }
    }
    engine.write_layer(id, &px);
}

fn mask(engine: &Engine, id: LayerId) -> Vec<u8> {
    engine.read_layer(id).expect("layer pixels").mask
}

fn at(m: &[u8], x: u32, y: u32) -> u8 {
    m[(y * RES + x) as usize]
}

fn square(x: u32, y: u32) -> u8 {
    if (40..=60).contains(&x) && (40..=60).contains(&y) { 255 } else { 0 }
}

#[test]
fn blur_softens_hard_edge_and_keeps_mean() {
    let Some(mut e) = engine() else { return };
    let mut doc = Document::default();
    let id = add(&mut e, &mut doc, LayerKind::Paint);
    set_mask(&mut e, id, |x, _| if x >= 64 { 255 } else { 0 });
    let before = mask(&e, id);
    assert!(e.mask_blur(&doc, id, 4.0));
    let after = mask(&e, id);
    assert_ne!(before, after, "blur changed nothing: the GPU pass did not run");
    // Intermediate values across the edge, hard values far from it.
    assert!(at(&after, 63, 64) > 0 && at(&after, 63, 64) < 255, "no intermediate value at the edge: {}", at(&after, 63, 64));
    assert!(at(&after, 64, 64) > 0 && at(&after, 64, 64) < 255);
    assert!(at(&after, 2, 64) <= 2 && at(&after, 125, 64) >= 253);
    let mean = |m: &[u8]| m.iter().map(|&v| v as f64).sum::<f64>() / m.len() as f64;
    let (mb, ma) = (mean(&before), mean(&after));
    assert!((ma - mb).abs() / mb < 0.03, "mean drifted: {mb} -> {ma}");
    println!("blur: edge {} {}, mean {mb:.2} -> {ma:.2}", at(&after, 63, 64), at(&after, 64, 64));
}

#[test]
fn levels_maps_known_inputs() {
    let Some(mut e) = engine() else { return };
    let mut doc = Document::default();
    let id = add(&mut e, &mut doc, LayerKind::Paint);
    // Columns 0..5 hold 0, 51 (0.2), 128 (0.5), 204 (0.8), 255.
    let col = [0u8, 51, 128, 204, 255];
    set_mask(&mut e, id, |x, _| if (x as usize) < col.len() { col[x as usize] } else { 0 });
    assert!(e.mask_levels(&doc, id, [0.2, 0.8], 1.0, [0.0, 1.0]));
    let m = mask(&e, id);
    let expect = [0.0, 0.0, 0.5, 1.0, 1.0];
    for (x, ex) in expect.iter().enumerate() {
        let got = at(&m, x as u32, 5) as f32 / 255.0;
        assert!((got - ex).abs() < 0.012, "column {x}: got {got}, expected {ex}");
    }
    // Output window: [0.25, 0.75] maps 0.5 to 0.5 and 1.0 to 0.75.
    assert!(e.mask_levels(&doc, id, [0.0, 1.0], 1.0, [0.25, 0.75]));
    let m = mask(&e, id);
    assert!((at(&m, 4, 5) as f32 / 255.0 - 0.75).abs() < 0.012, "out white: {}", at(&m, 4, 5));
    assert!((at(&m, 0, 5) as f32 / 255.0 - 0.25).abs() < 0.012, "out black: {}", at(&m, 0, 5));
    println!("levels: ok");
}

#[test]
fn grow_and_shrink_by_n_texels() {
    let Some(mut e) = engine() else { return };
    let mut doc = Document::default();
    let id = add(&mut e, &mut doc, LayerKind::Paint);
    set_mask(&mut e, id, square);
    assert!(e.mask_grow(&doc, id, 3));
    let m = mask(&e, id);
    assert!(at(&m, 36, 50) <= 1 && at(&m, 37, 50) >= 254, "grow left: {} {}", at(&m, 36, 50), at(&m, 37, 50));
    assert!(at(&m, 63, 50) >= 254 && at(&m, 64, 50) <= 1, "grow right");
    assert!(at(&m, 50, 36) <= 1 && at(&m, 50, 37) >= 254, "grow top");
    assert!(at(&m, 50, 63) >= 254 && at(&m, 50, 64) <= 1, "grow bottom");
    // Shrink by 3 from the original square leaves 43..=57.
    set_mask(&mut e, id, square);
    assert!(e.mask_grow(&doc, id, -3));
    let m = mask(&e, id);
    assert!(at(&m, 42, 50) <= 1 && at(&m, 43, 50) >= 254, "shrink left");
    assert!(at(&m, 57, 50) >= 254 && at(&m, 58, 50) <= 1, "shrink right");
    assert!(!e.mask_grow(&doc, id, 0), "zero grow is a no-op");
    println!("grow/shrink: ok");
}

#[test]
fn sharpen_increases_edge_contrast() {
    let Some(mut e) = engine() else { return };
    let mut doc = Document::default();
    let id = add(&mut e, &mut doc, LayerKind::Paint);
    set_mask(&mut e, id, |x, _| if x >= 64 { 150 } else { 100 });
    let before = mask(&e, id);
    assert!(e.mask_sharpen(&doc, id, 1.0));
    let after = mask(&e, id);
    let (c0, c1) = (at(&before, 63, 64) as i32, at(&before, 64, 64) as i32);
    let (s0, s1) = (at(&after, 63, 64) as i32, at(&after, 64, 64) as i32);
    assert!(s1 - s0 > c1 - c0, "edge contrast {} -> {}", c1 - c0, s1 - s0);
    println!("sharpen: edge contrast {} -> {}", c1 - c0, s1 - s0);
}

#[test]
fn gradient_runs_from_zero_to_one() {
    let Some(mut e) = engine() else { return };
    let mut doc = Document::default();
    let id = add(&mut e, &mut doc, LayerKind::Paint);
    assert!(e.mask_gradient(&doc, id, [0.0, 0.5], [1.0, 0.5]));
    let m = mask(&e, id);
    assert!(at(&m, 0, 10) <= 2, "start: {}", at(&m, 0, 10));
    assert!(at(&m, RES - 1, 10) >= 253, "end: {}", at(&m, RES - 1, 10));
    assert!((at(&m, RES / 2, 10) as i32 - 128).abs() <= 3, "middle: {}", at(&m, RES / 2, 10));
    assert!(!e.mask_gradient(&doc, id, [0.3, 0.3], [0.3, 0.3]), "degenerate gradient refused");
    println!("gradient: start {} middle {} end {}", at(&m, 0, 10), at(&m, RES / 2, 10), at(&m, RES - 1, 10));
}

#[test]
fn each_effect_is_one_undo_step_with_label() {
    let Some(mut e) = engine() else { return };
    let mut doc = Document::default();
    let id = add(&mut e, &mut doc, LayerKind::Paint);
    // A mid-grey square: 0 and 255 are fixed points of levels, so they would hide a no-op.
    set_mask(&mut e, id, |x, y| if square(x, y) > 0 { 180 } else { 0 });
    let ops: Vec<(&str, MaskOp)> = vec![
        ("Mask blur", Box::new(move |e, d| e.mask_blur(d, id, 3.0))),
        ("Mask levels", Box::new(move |e, d| e.mask_levels(d, id, [0.1, 0.9], 1.5, [0.0, 1.0]))),
        ("Mask grow", Box::new(move |e, d| e.mask_grow(d, id, 2))),
        ("Mask shrink", Box::new(move |e, d| e.mask_grow(d, id, -2))),
        ("Mask sharpen", Box::new(move |e, d| e.mask_sharpen(d, id, 0.8))),
        ("Mask gradient", Box::new(move |e, d| e.mask_gradient(d, id, [0.0, 0.0], [0.0, 1.0]))),
    ];
    for (label, op) in ops {
        let before = mask(&e, id);
        let rev = e.revision;
        let undo_before = e.undo_len().0;
        assert!(op(&mut e, &doc), "{label} refused");
        assert!(e.revision > rev, "{label} did not bump revision");
        assert_eq!(e.undo_len().0, undo_before + 1, "{label} is not one undo step");
        assert_ne!(mask(&e, id), before, "{label} changed nothing");
        assert!(e.history().iter().any(|(l, _)| l.contains(label)), "{label} missing from history");
        assert!(e.undo(&mut doc));
        assert_eq!(mask(&e, id), before, "{label}: undo did not restore the mask");
        println!("{label}: one undo step, restored");
    }
}

#[test]
fn locked_layer_is_refused() {
    let Some(mut e) = engine() else { return };
    let mut doc = Document::default();
    let id = add(&mut e, &mut doc, LayerKind::Paint);
    set_mask(&mut e, id, square);
    doc.layer_mut(id).unwrap().locked = true;
    e.sync_locks(&doc);
    let before = mask(&e, id);
    let undo_before = e.undo_len().0;
    assert!(!e.mask_blur(&doc, id, 3.0));
    assert!(!e.mask_levels(&doc, id, [0.0, 1.0], 1.0, [0.0, 1.0]));
    assert!(!e.mask_grow(&doc, id, 2));
    assert!(!e.mask_sharpen(&doc, id, 1.0));
    assert!(!e.mask_gradient(&doc, id, [0.0, 0.0], [1.0, 0.0]));
    assert_eq!(mask(&e, id), before, "locked mask changed");
    assert_eq!(e.undo_len().0, undo_before, "locked op pushed history");
    println!("locked: all five refused");
}

#[test]
fn effects_work_on_fill_layer_mask() {
    let Some(mut e) = engine() else { return };
    let mut doc = Document::default();
    let id = add(&mut e, &mut doc, LayerKind::Fill);
    set_mask(&mut e, id, square);
    let before = mask(&e, id);
    assert!(e.mask_grow(&doc, id, 2), "grow refused on fill mask");
    let after = mask(&e, id);
    assert!(at(&after, 38, 50) >= 254 && at(&after, 37, 50) <= 1, "fill grow edge");
    assert_ne!(before, after);
    println!("fill mask: grow ok");
}
