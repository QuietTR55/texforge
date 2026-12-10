//! The clone tool and stencils in the 2D (UV) view, plus a check that the 3D stencil
//! placement is independent of the 2D one.

use std::path::Path;
use texforge::document::*;
use texforge::engine::brush::{clone_offset_uv_for_stroke, StencilImage, StencilParams};
use texforge::engine::{Dab, Engine, UvView};
use texforge::mesh::Mesh;

const RES: u32 = 256;

/// Engine on the torus fixture with one selected paint layer, or None without a GPU.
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

/// 2 px per texel, texture at the origin: UV (u, v) is pixel (512 u, 512 v).
fn square_view() -> UvView {
    UvView { offset: [0.0, 0.0], scale: 512.0, width: 512, height: 512 }
}

fn paint_brush(rgb: [f32; 3]) -> texforge::document::Brush {
    let mut b = texforge::document::Brush { radius: 10.0, hardness: 1.0, flow: 1.0, ..Default::default() };
    b.material.color = rgb;
    b
}

fn dab_at_uv(view: &UvView, uv: [f32; 2], radius_texels: f32) -> Dab {
    let p = view.uv_to_px(uv);
    Dab { x: p[0], y: p[1], radius: radius_texels * view.texel_px(RES), strength: 1.0, angle: 0.0 }
}

/// Paints a red disc at `uv` on the layer (the clone source).
fn paint_red_disc(engine: &mut Engine, id: LayerId, uv: [f32; 2]) {
    let view = square_view();
    assert!(engine.begin_stroke_uv(id, PaintTarget::Content, &view));
    engine.stroke_dabs(&[dab_at_uv(&view, uv, 8.0)], &paint_brush([1.0, 0.0, 0.0]), Tool::Paint);
    engine.end_stroke();
}

/// Pixel index of texel (x, y) in a layer readback.
fn texel(x: u32, y: u32) -> usize {
    (y * RES + x) as usize * 4
}

/// Texel of UV (u, v).
fn uv_texel(uv: [f32; 2]) -> (u32, u32) {
    ((uv[0] * RES as f32) as u32, (uv[1] * RES as f32) as u32)
}

/// Whether texel (x, y) of the layer is painted (alpha over half).
fn is_painted(engine: &Engine, id: LayerId, x: u32, y: u32) -> bool {
    engine.read_layer(id).unwrap().a[texel(x, y) + 3] > 128
}

#[test]
fn clone_in_2d_copies_the_source_uv_to_the_stroke() {
    let Some((mut engine, mut doc, id)) = setup() else { return };
    paint_red_disc(&mut engine, id, [0.2, 0.2]);
    let src_texel = uv_texel([0.2, 0.2]);
    assert!(is_painted(&engine, id, src_texel.0, src_texel.1));

    // Source at UV (0.2, 0.2), painting at (0.7, 0.7): source = dst + (-0.5, -0.5).
    let offset = clone_offset_uv_for_stroke([0.2, 0.2], [0.7, 0.7], None, false);
    assert!((offset[0] + 0.5).abs() < 1e-6 && (offset[1] + 0.5).abs() < 1e-6);
    engine.set_clone_offset_uv(Some(offset));

    let view = square_view();
    assert!(engine.begin_stroke_uv(id, PaintTarget::Content, &view));
    engine.stroke_dabs(&[dab_at_uv(&view, [0.7, 0.7], 8.0)], &paint_brush([0.0, 1.0, 0.0]), Tool::Clone);
    engine.end_stroke();

    let dst = uv_texel([0.7, 0.7]);
    let px = engine.read_layer(id).unwrap();
    let i = texel(dst.0, dst.1);
    assert_eq!(&px.a[i..i + 4], &[255, 0, 0, 255], "red appears at the destination");
    // Far from both: nothing.
    assert!(!is_painted(&engine, id, uv_texel([0.1, 0.9]).0, uv_texel([0.1, 0.9]).1));
    // The source itself is untouched.
    assert!(is_painted(&engine, id, src_texel.0, src_texel.1));

    // Undo restores the destination.
    assert!(engine.undo(&mut doc));
    assert!(!is_painted(&engine, id, dst.0, dst.1));
}

#[test]
fn aligned_offset_carries_over_and_unaligned_restarts() {
    // The helper is what the 2D panel uses for each stroke of a run.
    let first = clone_offset_uv_for_stroke([0.2, 0.2], [0.7, 0.7], None, true);
    assert_eq!(first, [-0.5, -0.5]);
    // Aligned: the second stroke keeps the first stroke's offset, wherever it starts.
    assert_eq!(clone_offset_uv_for_stroke([0.2, 0.2], [0.5, 0.5], Some(first), true), first);
    // Unaligned: each stroke measures from its own press point.
    assert_eq!(clone_offset_uv_for_stroke([0.2, 0.2], [0.5, 0.5], Some(first), false), [-0.3, -0.3]);

    // Pixels: an unaligned second stroke at (0.5, 0.5) reads the source at (0.2, 0.2).
    let Some((mut engine, _doc, id)) = setup() else { return };
    paint_red_disc(&mut engine, id, [0.2, 0.2]);
    let view = square_view();
    engine.set_clone_offset_uv(Some(clone_offset_uv_for_stroke([0.2, 0.2], [0.5, 0.5], None, false)));
    assert!(engine.begin_stroke_uv(id, PaintTarget::Content, &view));
    engine.stroke_dabs(&[dab_at_uv(&view, [0.5, 0.5], 4.0)], &paint_brush([0.0, 1.0, 0.0]), Tool::Clone);
    engine.end_stroke();
    let t = uv_texel([0.5, 0.5]);
    assert!(is_painted(&engine, id, t.0, t.1), "unaligned stroke restarted at its own press point");

    // Aligned, the same press point reads the old offset (-0.5, -0.5): source (0, 0), which is empty.
    let Some((mut engine, _doc, id)) = setup() else { return };
    paint_red_disc(&mut engine, id, [0.2, 0.2]);
    engine.set_clone_offset_uv(Some(first));
    assert!(engine.begin_stroke_uv(id, PaintTarget::Content, &view));
    engine.stroke_dabs(&[dab_at_uv(&view, [0.5, 0.5], 4.0)], &paint_brush([0.0, 1.0, 0.0]), Tool::Clone);
    engine.end_stroke();
    assert!(!is_painted(&engine, id, t.0, t.1), "aligned stroke kept the earlier offset");
}

#[test]
fn stencil_in_2d_masks_the_stroke_in_view_pixels() {
    let Some((mut engine, _doc, id)) = setup() else { return };
    // Black left half, white right half. Paint is blocked where the stencil is black.
    let img = StencilImage::from_pixels("half", 2, 1, vec![0, 255]);
    engine.set_stencil(Some(&img));
    // The stencil covers the whole 512 px view.
    engine.set_stencil_params_uv(Some(StencilParams { center: [256.0, 256.0], size: [512.0, 512.0], ..Default::default() }));
    let view = square_view();
    assert!(engine.begin_stroke_uv(id, PaintTarget::Content, &view));
    engine.stroke_dabs(&[Dab { x: 256.0, y: 256.0, radius: 150.0, strength: 1.0, angle: 0.0 }], &paint_brush([1.0, 0.0, 0.0]), Tool::Paint);
    engine.end_stroke();

    let px = engine.read_layer(id).unwrap();
    let painted: Vec<(u32, u32)> = (0..RES * RES)
        .filter(|i| px.a[*i as usize * 4 + 3] > 128)
        .map(|i| (i % RES, i / RES))
        .collect();
    assert!(painted.len() > 1000, "the right half is painted: {}", painted.len());
    assert!(painted.iter().all(|&(x, _)| x >= 127), "nothing paints on the black side");
    assert!(painted.iter().any(|&(x, _)| x >= 140), "the white side paints");
    // The stencil is per view: the 3D placement stays unset.
    assert!(engine.stencil_params(false).is_none());
    assert!(engine.stencil_params(true).is_some());
}

#[test]
fn stencil_3d_placement_is_unchanged_by_the_2d_one() {
    let Some((mut engine, _doc, _id)) = setup() else { return };
    let img = StencilImage::from_pixels("half", 2, 1, vec![0, 255]);
    engine.set_stencil(Some(&img));
    let three_d = StencilParams { center: [100.0, 80.0], size: [200.0, 200.0], rotation: 0.3, ..Default::default() };
    engine.set_stencil_params(Some(three_d));
    engine.set_stencil_params_uv(Some(StencilParams { center: [400.0, 300.0], size: [64.0, 64.0], ..Default::default() }));
    assert_eq!(engine.stencil_params(false), Some(three_d));
    // Removing the image clears both placements.
    engine.set_stencil(None);
    assert!(engine.stencil_params(false).is_none() && engine.stencil_params(true).is_none());
}

#[test]
fn locked_layer_takes_no_2d_clone() {
    let Some((mut engine, mut doc, id)) = setup() else { return };
    paint_red_disc(&mut engine, id, [0.2, 0.2]);
    doc.layer_mut(id).unwrap().locked = true;
    engine.sync_locks(&doc);
    let before = engine.read_layer(id).unwrap().a;
    engine.set_clone_offset_uv(Some([-0.5, -0.5]));
    let view = square_view();
    assert!(!engine.begin_stroke_uv(id, PaintTarget::Content, &view), "2D clone stroke on a locked layer");
    assert!(!engine.is_uv_stroke());
    assert_eq!(engine.read_layer(id).unwrap().a, before);
}
