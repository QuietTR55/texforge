//! Per-dab color and material variation (`Brush::jitter_per_dab`, `engine/dabjit.rs`): each dab
//! of a stroke draws its own offsets, the stroke is one undo step, and the brush preview shows it.

use std::path::Path;
use texforge::brush_preview::BrushPreview;
use texforge::camera::OrbitCamera;
use texforge::document::*;
use texforge::engine::{Dab, Engine, ViewSettings};
use texforge::mesh::Mesh;

const VIEW: u32 = 256;

/// Torus engine with `layers` empty paint layers and a viewport render to paint through.
/// None without a GPU.
fn setup(layers: usize) -> Option<(Engine, Document, Vec<LayerId>)> {
    let Ok((device, queue, _)) = texforge::headless_device() else {
        eprintln!("no GPU adapter, skipping");
        return None;
    };
    let mesh = Mesh::load(Path::new("tests/fixtures/torus.obj")).unwrap();
    let mut engine = Engine::new(device, queue, mesh, 256);
    let mut doc = Document::default();
    let mut ids = Vec::new();
    for _ in 0..layers {
        let layer = doc.new_layer(LayerKind::Paint);
        ids.push(layer.id);
        engine.add_layer(&layer);
        doc.layers.push(layer);
    }
    doc.selected = ids.first().copied();
    engine.composite(&doc);
    let cam = OrbitCamera { yaw: 0.0, pitch: 0.6, ..OrbitCamera::default() };
    engine.render_viewport(&cam, VIEW, VIEW, &ViewSettings::default());
    Some((engine, doc, ids))
}

fn stroke(engine: &mut Engine, id: LayerId, dabs: &[Dab], brush: &Brush) {
    assert!(engine.begin_stroke(id, PaintTarget::Content));
    engine.stroke_dabs(dabs, brush, Tool::Paint);
    engine.end_stroke();
}

/// A long row of fully opaque dabs across the torus, from left to right.
fn long_row() -> Vec<Dab> {
    (0..16).map(|i| Dab { x: 60.0 + i as f32 * 10.0, y: 128.0, radius: 22.0, strength: 1.0, angle: 0.0 }).collect()
}

/// RGB of the fully covered texels of a layer.
fn solid_colors(engine: &Engine, id: LayerId) -> Vec<[u8; 3]> {
    engine.read_layer(id).unwrap().a.chunks(4).filter(|c| c[3] == 255).map(|c| [c[0], c[1], c[2]]).collect()
}

/// Largest per-channel range of a set of values.
fn spread_of(values: impl Iterator<Item = u8> + Clone) -> u8 {
    let lo = values.clone().min().unwrap_or(0);
    let hi = values.max().unwrap_or(0);
    hi - lo
}

/// Largest per-channel range of a set of colors.
fn spread(colors: &[[u8; 3]]) -> u8 {
    (0..3).map(|ch| spread_of(colors.iter().map(|c| c[ch]))).max().unwrap_or(0)
}

/// Number of color groups: a color joins the first group whose representative is within 10 in
/// every channel, otherwise it starts a new group.
fn clusters(colors: &[[u8; 3]]) -> usize {
    let mut reps: Vec<[u8; 3]> = Vec::new();
    for c in colors {
        let near = reps.iter().any(|r| (0..3).all(|i| (c[i] as i32 - r[i] as i32).abs() <= 10));
        if !near {
            reps.push(*c);
        }
    }
    reps.len()
}

fn base_brush(seed: u32) -> Brush {
    let mut brush = Brush {
        radius: 22.0,
        hardness: 1.0,
        flow: 1.0,
        color_jitter: [1.0, 0.6, 0.6],
        material_jitter: [0.5, 0.5],
        jitter_seed: seed,
        ..Brush::default()
    };
    brush.material.color = [0.7, 0.2, 0.2];
    brush
}

#[test]
fn per_dab_stroke_shows_several_colors_along_its_length() {
    let Some((mut engine, _doc, ids)) = setup(2) else { return };
    let per_dab = Brush { jitter_per_dab: true, ..base_brush(7) };
    stroke(&mut engine, ids[0], &long_row(), &per_dab);
    stroke(&mut engine, ids[1], &long_row(), &base_brush(7));
    let a = solid_colors(&engine, ids[0]);
    let b = solid_colors(&engine, ids[1]);
    let (ca, cb) = (clusters(&a), clusters(&b));
    println!("per-dab: {} solid texels, spread {}, {ca} color groups; per-stroke: spread {}, {cb} groups", a.len(), spread(&a), spread(&b));
    assert!(a.len() > 500, "the stroke must paint the torus");
    assert!(ca >= 3, "a per-dab stroke must show at least 3 colors along its length, got {ca}");
    assert!(spread(&b) <= 2, "the per-stroke control must stay one color");
}

#[test]
fn flag_off_strokes_stay_one_color_per_stroke() {
    let Some((mut engine, _doc, ids)) = setup(2) else { return };
    let brush = base_brush(7);
    assert!(!brush.jitter_per_dab);
    stroke(&mut engine, ids[0], &long_row(), &brush);
    stroke(&mut engine, ids[1], &long_row(), &brush);
    let (a, b) = (solid_colors(&engine, ids[0]), solid_colors(&engine, ids[1]));
    println!("flag off: {} and {} solid texels, spread {} / {}", a.len(), b.len(), spread(&a), spread(&b));
    assert!(a.len() > 500 && b.len() > 500);
    assert!(spread(&a) <= 2, "the per-stroke path must keep one stroke one color");
    assert!(spread(&b) <= 2, "the per-stroke path must keep one stroke one color");
}

#[test]
fn per_dab_roughness_varies_along_the_stroke() {
    let Some((mut engine, _doc, ids)) = setup(1) else { return };
    let mut brush = Brush { material_jitter: [0.8, 0.0], jitter_per_dab: true, ..base_brush(3) };
    brush.material.color = [0.5, 0.5, 0.5];
    brush.material.roughness = 0.5;
    brush.color_jitter = [0.0; 3];
    stroke(&mut engine, ids[0], &long_row(), &brush);
    let px = engine.read_layer(ids[0]).unwrap();
    let rough: Vec<u8> = px.b.chunks(4).zip(px.a.chunks(4)).filter(|(_, a)| a[3] == 255).map(|(b, _)| b[0]).collect();
    let s = spread_of(rough.iter().copied());
    println!("per-dab roughness: {} solid texels, spread {s} of 255", rough.len());
    assert!(rough.len() > 500);
    assert!(s > 40, "roughness must vary per dab, spread {s}");
}

#[test]
fn zero_jitter_per_dab_equals_no_jitter() {
    let Some((mut engine, _doc, ids)) = setup(2) else { return };
    let plain = Brush { radius: 22.0, hardness: 1.0, flow: 1.0, ..Brush::default() };
    stroke(&mut engine, ids[0], &long_row(), &plain);
    stroke(&mut engine, ids[1], &long_row(), &Brush { jitter_per_dab: true, jitter_seed: 99, ..plain });
    let a = engine.read_layer(ids[0]).unwrap();
    let b = engine.read_layer(ids[1]).unwrap();
    println!("zero jitter per dab: {} solid texels compared", a.a.len() / 4);
    assert!(a.a == b.a && a.b == b.b, "zero jitter with per-dab on must paint the plain stroke");
}

#[test]
fn per_dab_stroke_is_one_undo_step() {
    let Some((mut engine, mut doc, ids)) = setup(1) else { return };
    let before = engine.read_layer(ids[0]).unwrap();
    let brush = Brush { jitter_per_dab: true, ..base_brush(5) };
    stroke(&mut engine, ids[0], &long_row(), &brush);
    assert!(engine.read_layer(ids[0]).unwrap().a != before.a, "the stroke must paint");
    assert!(engine.undo(&mut doc), "the stroke must be in the history");
    let after = engine.read_layer(ids[0]).unwrap();
    assert!(after.a == before.a && after.b == before.b, "one undo must restore the layer exactly");
    assert!(!engine.undo(&mut doc), "the stroke is a single step");
}

#[test]
fn brush_preview_shows_per_dab_variation() {
    let Ok((device, queue, _)) = texforge::headless_device() else {
        eprintln!("no GPU adapter, skipping");
        return;
    };
    let mut preview = BrushPreview::new(device, queue);
    let colors = |img: &image::RgbaImage| -> Vec<[u8; 3]> { img.pixels().filter(|p| p[3] == 255).map(|p| [p[0], p[1], p[2]]).collect() };
    let per_dab = preview.render(&Brush { jitter_per_dab: true, ..base_brush(11) }, None).unwrap();
    let per_stroke = preview.render(&base_brush(11), None).unwrap();
    let (cd, cs) = (colors(&per_dab), colors(&per_stroke));
    let (kd, ks) = (clusters(&cd), clusters(&cs));
    println!("preview: per-dab {} texels in {kd} color groups, per-stroke {} texels in {ks}", cd.len(), cs.len());
    assert!(cd.len() > 1000, "the preview must show the stroke");
    assert!(kd >= 3, "the per-dab preview must show several colors, got {kd}");
    assert!(ks <= 2, "the per-stroke preview must stay one color, got {ks}");
}

/// With `TEXFORGE_RENDER_DIR` set, paints per-dab strokes on the rounded cube and writes
/// `<dir>/dabjit.png` for a visual check.
#[test]
fn renders_per_dab_stroke_when_asked() {
    let Ok(dir) = std::env::var("TEXFORGE_RENDER_DIR") else { return };
    let Ok((device, queue, _)) = texforge::headless_device() else {
        eprintln!("no GPU adapter, skipping");
        return;
    };
    std::fs::create_dir_all(&dir).unwrap();
    let mut engine = Engine::new(device, queue, Mesh::rounded_cube(64, 0.12), 512);
    let mut doc = Document::default();
    let layer = doc.new_layer(LayerKind::Paint);
    let id = layer.id;
    engine.add_layer(&layer);
    doc.layers.push(layer);
    doc.selected = Some(id);
    engine.composite(&doc);
    let cam = OrbitCamera::default();
    engine.render_viewport(&cam, 512, 512, &ViewSettings::default());
    let mut brush = Brush { radius: 40.0, hardness: 0.8, flow: 1.0, jitter_per_dab: true, color_jitter: [0.8, 0.3, 0.2], material_jitter: [0.3, 0.1], jitter_seed: 4, ..Brush::default() };
    brush.material.color = [0.8, 0.35, 0.1];
    let dabs: Vec<Dab> = (0..40).map(|i| {
        let t = i as f32 / 39.0;
        Dab { x: 110.0 + t * 290.0, y: 256.0 + (t * std::f32::consts::TAU).sin() * 90.0, radius: 40.0, strength: 1.0, angle: 0.0 }
    }).collect();
    stroke(&mut engine, id, &dabs, &brush);
    engine.composite(&doc);
    engine.render_viewport(&cam, 512, 512, &ViewSettings::default());
    let (vw, vh, vp) = engine.read_viewport().unwrap();
    image::save_buffer(Path::new(&dir).join("dabjit.png"), &vp, vw, vh, image::ColorType::Rgba8).unwrap();
    println!("wrote {}/dabjit.png", dir);
}
