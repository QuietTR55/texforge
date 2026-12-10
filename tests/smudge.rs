//! Smudge and blur brushes: they read the layer's current content during the stroke.

use std::path::Path;
use texforge::camera::OrbitCamera;
use texforge::document::*;
use texforge::engine::{Dab, Engine, UvView, ViewSettings};
use texforge::mesh::Mesh;

const RES: u32 = 256;

/// Torus engine with one selected paint layer. None without a GPU.
fn setup() -> Option<(Engine, Document, LayerId)> {
    let Ok((device, queue, _)) = texforge::headless_device() else {
        eprintln!("no GPU adapter, skipping");
        return None;
    };
    let mesh = Mesh::load(Path::new("tests/fixtures/torus.obj")).unwrap();
    let mut engine = Engine::new(device, queue, mesh, RES);
    let mut doc = Document::default();
    let layer = doc.new_layer(LayerKind::Paint);
    let id = layer.id;
    engine.add_layer(&layer);
    doc.layers.push(layer);
    doc.selected = Some(id);
    engine.composite(&doc);
    Some((engine, doc, id))
}

/// The 2D view: the texture fills 512 px, 2 px per texel.
fn square_view() -> UvView {
    UvView { offset: [0.0, 0.0], scale: 512.0, width: 512, height: 512 }
}

fn dab(x: f32, y: f32, radius: f32) -> Dab {
    Dab { x, y, radius, strength: 1.0, angle: 0.0 }
}

/// Hard, full-strength brush with the given blur radius (at 1024 px).
fn brush(radius: f32, blur_radius: f32) -> Brush {
    Brush { radius, hardness: 1.0, flow: 1.0, blur_radius, ..Brush::default() }
}

/// Red channel of texel (x, y) of the color layer.
fn red(a: &[u8], x: usize, y: usize) -> u8 {
    a[(y * RES as usize + x) * 4]
}

/// Sets every texel's color to `value(x)` (gray, fully opaque).
fn write_columns(engine: &mut Engine, id: LayerId, value: impl Fn(usize) -> u8) {
    let mut px = engine.read_layer(id).unwrap();
    for (i, texel) in px.a.chunks_mut(4).enumerate() {
        let v = value(i % RES as usize);
        texel.copy_from_slice(&[v, v, v, 255]);
    }
    engine.write_layer(id, &px);
}

/// Begins a stroke in the 2D view, runs `f` for the dabs, and ends it.
fn stroke_2d(engine: &mut Engine, id: LayerId, target: PaintTarget, mut f: impl FnMut(&mut Engine)) {
    assert!(engine.begin_stroke_uv(id, target, &square_view()));
    f(engine);
    engine.end_stroke();
}

#[test]
fn blur_softens_the_border_and_leaves_far_texels_alone() {
    let Some((mut engine, mut doc, id)) = setup() else { return };
    // Black left half, white right half.
    write_columns(&mut engine, id, |x| if x < 128 { 0 } else { 255 });
    let before = engine.read_layer(id).unwrap().a;

    let b = brush(12.0, 12.0);
    stroke_2d(&mut engine, id, PaintTarget::Content, |e| {
        e.stroke_dabs(&[dab(256.0, 256.0, 12.0)], &b, Tool::Blur);
    });
    let after = engine.read_layer(id).unwrap().a;

    let (l, r) = (red(&after, 127, 128), red(&after, 128, 128));
    assert!((51..=204).contains(&l), "texel left of the border became {l}");
    assert!((51..=204).contains(&r), "texel right of the border became {r}");
    assert!(l > 0 && r < 255, "the border is softened on both sides");
    // Far from the stroke nothing changes, bit for bit.
    for y in 0..RES as usize {
        for x in 0..RES as usize {
            let far = (x as f32 - 128.0).hypot(y as f32 - 128.0) > 12.0;
            let i = (y * RES as usize + x) * 4;
            if far {
                assert_eq!(&after[i..i + 4], &before[i..i + 4], "texel ({x}, {y}) changed");
            }
        }
    }

    // One stroke is one undo step.
    assert!(engine.undo(&mut doc));
    assert_eq!(engine.read_layer(id).unwrap().a, before);
    assert!(engine.redo(&mut doc));
    assert_eq!(engine.read_layer(id).unwrap().a, after);
}

#[test]
fn smudge_drags_content_along_the_stroke_only() {
    let Some((mut engine, mut doc, id)) = setup() else { return };
    // A white band (texels 120..200) on black. The stroke starts in the band and moves right
    // into the black, one texel per dab batch, the way mouse moves arrive.
    write_columns(&mut engine, id, |x| if (120..200).contains(&x) { 255 } else { 0 });
    let before = engine.read_layer(id).unwrap().a;

    let b = brush(10.0, 6.0);
    stroke_2d(&mut engine, id, PaintTarget::Content, |e| {
        for t in 150..=230 {
            e.stroke_dabs(&[dab(2.0 * t as f32, 256.0, 10.0)], &b, Tool::Smudge);
        }
    });
    let after = engine.read_layer(id).unwrap().a;

    let lighter = (205..=215).filter(|&x| red(&after, x, 128) > 40).count();
    assert!(lighter >= 5, "black texels along the stroke should lighten, {lighter} did");
    // Texels behind the start, opposite to the motion, are untouched.
    for x in 0..=100 {
        assert_eq!(red(&after, x, 128), 0, "texel {x} behind the stroke start changed");
    }
    // Texels the stroke never reached are untouched too.
    for x in 240..RES as usize {
        assert_eq!(red(&after, x, 128), red(&before, x, 128));
    }

    assert!(engine.undo(&mut doc));
    assert_eq!(engine.read_layer(id).unwrap().a, before, "undo restores the layer exactly");
    assert!(engine.redo(&mut doc));
    assert_eq!(engine.read_layer(id).unwrap().a, after);
}

#[test]
fn locked_layer_refuses_smudge_and_blur() {
    let Some((mut engine, mut doc, id)) = setup() else { return };
    write_columns(&mut engine, id, |x| if x < 128 { 0 } else { 255 });
    let before = engine.read_layer(id).unwrap().a;
    doc.layer_mut(id).unwrap().locked = true;
    engine.sync_locks(&doc);
    let b = brush(12.0, 12.0);
    assert!(!engine.begin_stroke_uv(id, PaintTarget::Content, &square_view()));
    assert!(!engine.is_stroking());
    engine.stroke_dabs(&[dab(256.0, 256.0, 12.0)], &b, Tool::Blur);
    engine.end_stroke();
    assert_eq!(engine.read_layer(id).unwrap().a, before);
}

#[test]
fn blur_works_on_the_mask() {
    let Some((mut engine, mut doc, id)) = setup() else { return };
    let mut px = engine.read_layer(id).unwrap();
    for (i, m) in px.mask.iter_mut().enumerate() {
        *m = if i % (RES as usize) < 128 { 0 } else { 255 };
    }
    engine.write_layer(id, &px);
    let before = engine.read_layer(id).unwrap().mask;

    let b = brush(12.0, 12.0);
    stroke_2d(&mut engine, id, PaintTarget::Mask, |e| {
        e.stroke_dabs(&[dab(256.0, 256.0, 12.0)], &b, Tool::Blur);
    });
    let after = engine.read_layer(id).unwrap().mask;
    let at = |m: &[u8], x: usize| m[128 * RES as usize + x];
    assert!((51..=204).contains(&at(&after, 127)), "mask texel left of the border: {}", at(&after, 127));
    assert!((51..=204).contains(&at(&after, 128)), "mask texel right of the border: {}", at(&after, 128));
    assert_eq!(at(&after, 20), 0);
    assert_eq!(at(&after, 230), 255);

    assert!(engine.undo(&mut doc));
    assert_eq!(engine.read_layer(id).unwrap().mask, before);
    assert!(engine.redo(&mut doc));
    assert_eq!(engine.read_layer(id).unwrap().mask, after);
}

#[test]
fn blur_stroke_in_the_3d_view_changes_texels_without_errors() {
    let Some((mut engine, mut doc, id)) = setup() else { return };
    let cam = OrbitCamera { yaw: 0.0, pitch: 0.6, ..OrbitCamera::default() };
    engine.render_viewport(&cam, 256, 256, &ViewSettings::default());
    write_columns(&mut engine, id, |x| if x < 128 { 0 } else { 255 });
    let before = engine.read_layer(id).unwrap().a;

    let b = Brush { radius: 40.0, hardness: 1.0, flow: 1.0, blur_radius: 24.0, ..Brush::default() };
    assert!(engine.begin_stroke(id, PaintTarget::Content));
    for k in 0..4 {
        engine.stroke_dabs(&[dab(110.0 + 20.0 * k as f32, 128.0, 40.0)], &b, Tool::Blur);
    }
    engine.end_stroke();
    let after = engine.read_layer(id).unwrap().a;
    let changed = before.chunks(4).zip(after.chunks(4)).filter(|(p, q)| p != q).count();
    assert!(changed > 20, "3D blur changed {changed} texels");
    assert!(engine.undo(&mut doc));
    assert_eq!(engine.read_layer(id).unwrap().a, before);
}
