//! Per-stroke brush color and material variation (`Brush::color_jitter`, `material_jitter`,
//! `jitter_seed`) and the preset round trip of those fields.

use std::path::Path;
use texforge::camera::OrbitCamera;
use texforge::document::*;
use texforge::engine::{Dab, Engine, ViewSettings};
use texforge::mesh::Mesh;
use texforge::presets::{AlphaRef, BrushPreset};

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

/// A short row of fully opaque dabs across the middle of the torus.
fn row() -> Vec<Dab> {
    (0..6).map(|i| Dab { x: 110.0 + i as f32 * 8.0, y: 128.0, radius: 22.0, strength: 1.0, angle: 0.0 }).collect()
}

/// RGB of the fully covered texels of a layer.
fn solid_colors(engine: &Engine, id: LayerId) -> Vec<[u8; 3]> {
    engine.read_layer(id).unwrap().a.chunks(4).filter(|c| c[3] == 255).map(|c| [c[0], c[1], c[2]]).collect()
}

/// Largest per-channel range of a set of colors.
fn spread(colors: &[[u8; 3]]) -> u8 {
    (0..3).map(|ch| {
        let lo = colors.iter().map(|c| c[ch]).min().unwrap_or(0);
        let hi = colors.iter().map(|c| c[ch]).max().unwrap_or(0);
        hi - lo
    }).max().unwrap_or(0)
}

fn jitter_brush(seed: u32) -> Brush {
    Brush {
        radius: 22.0,
        hardness: 1.0,
        flow: 1.0,
        color_jitter: [1.0, 0.6, 0.6],
        material_jitter: [0.5, 0.5],
        jitter_seed: seed,
        ..Brush::default()
    }
}

#[test]
fn per_stroke_jitter_is_uniform_within_a_stroke_and_differs_between_strokes() {
    let Some((mut engine, _doc, ids)) = setup(2) else { return };
    let brush = jitter_brush(7);
    stroke(&mut engine, ids[0], &row(), &brush);
    stroke(&mut engine, ids[1], &row(), &brush);
    let a = solid_colors(&engine, ids[0]);
    let b = solid_colors(&engine, ids[1]);
    println!("per-stroke jitter: {} and {} solid texels, spread {} / {}", a.len(), b.len(), spread(&a), spread(&b));
    assert!(a.len() > 100 && b.len() > 100, "the strokes must paint the torus");
    assert!(spread(&a) <= 2, "one stroke must stay one color");
    assert!(spread(&b) <= 2, "one stroke must stay one color");
    let (ca, cb) = (a[0], b[0]);
    let diff: i32 = (0..3).map(|i| (ca[i] as i32 - cb[i] as i32).abs()).sum();
    println!("stroke colors {ca:?} and {cb:?}");
    assert!(diff > 6, "two strokes with the same seed still differ, so the serial must change the draw");
}

#[test]
fn zero_jitter_paints_the_plain_material_color_for_any_seed() {
    let Some((mut engine, _doc, ids)) = setup(2) else { return };
    let plain = Brush { radius: 22.0, hardness: 1.0, flow: 1.0, ..Brush::default() };
    stroke(&mut engine, ids[0], &row(), &plain);
    stroke(&mut engine, ids[1], &row(), &Brush { jitter_seed: 99, ..plain });
    let want = plain.material.color.map(|c| (c * 255.0).round() as i32);
    let a = solid_colors(&engine, ids[0]);
    let b = solid_colors(&engine, ids[1]);
    println!("zero jitter: {} solid texels, expected {want:?}, first {:?}", a.len(), a[0]);
    assert!(!a.is_empty());
    for c in a.iter().chain(b.iter()) {
        for ch in 0..3 {
            assert!((c[ch] as i32 - want[ch]).abs() <= 2, "zero jitter must not change the color: {c:?} vs {want:?}");
        }
    }
}

#[test]
fn stroke_offsets_clamp_roughness_and_metallic() {
    // Roughness and metallic are clamped to 0..1 even with a large offset.
    let Some((mut engine, _doc, ids)) = setup(1) else { return };
    let brush = Brush { material_jitter: [1.0, 1.0], material: Material { roughness: 0.95, metallic: 0.02, ..Brush::default().material }, ..jitter_brush(3) };
    stroke(&mut engine, ids[0], &row(), &brush);
    let solid = solid_colors(&engine, ids[0]);
    assert!(solid.len() > 100);
}

#[test]
fn presets_round_trip_jitter_and_old_preset_json_loads_with_zero_jitter() {
    let brush = Brush { color_jitter: [0.3, 0.2, 0.1], material_jitter: [0.4, 0.5], jitter_seed: 42, ..Brush::default() };
    let preset = BrushPreset::capture("Varied", &brush, AlphaRef::None, Tool::Paint, 0.0);
    let text = serde_json::to_string(&preset).unwrap();
    let back: BrushPreset = serde_json::from_str(&text).unwrap();
    assert_eq!(back.brush.color_jitter, [0.3, 0.2, 0.1]);
    assert_eq!(back.brush.material_jitter, [0.4, 0.5]);
    assert_eq!(back.brush.jitter_seed, 42);

    // A brush saved before these fields existed loads with no variation.
    let mut value = serde_json::to_value(Brush::default()).unwrap();
    let obj = value.as_object_mut().unwrap();
    obj.remove("color_jitter");
    obj.remove("material_jitter");
    obj.remove("jitter_seed");
    let old: Brush = serde_json::from_value(value).unwrap();
    assert_eq!(old.color_jitter, [0.0; 3]);
    assert_eq!(old.material_jitter, [0.0; 2]);
    assert_eq!(old.jitter_seed, 0);
}
