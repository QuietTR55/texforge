//! The procedural pattern library: every kind renders, the periodic patterns repeat, the new
//! built-in smart materials apply, and procedural kinds survive the smart material file format.

use std::path::Path;
use texforge::document::*;
use texforge::engine::Engine;
use texforge::mesh::Mesh;
use texforge::smart_material::{builtin, SmartMaterial};

const RES: u32 = 64;

fn make_engine() -> Option<Engine> {
    let Ok((device, queue, _)) = texforge::headless_device() else {
        eprintln!("no GPU adapter, skipping");
        return None;
    };
    let mesh = Mesh::load(Path::new("tests/fixtures/torus.obj")).unwrap();
    Some(Engine::new(device, queue, mesh, RES))
}

/// The roughness channel of a fill layer driven by `kind` at `scale`, one value per texel
/// (row-major, RES wide).
fn pattern_map(engine: &mut Engine, kind: ProceduralKind, scale: f32, projection: Projection) -> Vec<f32> {
    let mut doc = Document::default();
    let mut fill = doc.new_layer(LayerKind::Fill);
    fill.sources.projection = projection;
    fill.sources.channels[1] = ChannelSource { kind: SourceKind::Procedural, procedural: kind, scale, ..Default::default() };
    engine.add_layer(&fill);
    doc.layers.push(fill);
    engine.composite(&doc);
    let (_, b) = engine.read_material();
    b.chunks(4).map(|c| c[0].to_f32()).collect()
}

#[test]
fn every_kind_renders_a_varied_pattern() {
    let Some(mut engine) = make_engine() else { return };
    let mut checked = 0;
    for proj in [Projection::Uv, Projection::Triplanar] {
        for kind in ProceduralKind::ALL {
            let v = pattern_map(&mut engine, kind, 10.0, proj);
            assert_eq!(v.len(), (RES * RES) as usize);
            assert!(v.iter().all(|x| x.is_finite() && (0.0..=1.0).contains(x)), "{kind:?} {proj:?}: out of 0..1");
            let n = v.len() as f32;
            let mean = v.iter().sum::<f32>() / n;
            let var = v.iter().map(|x| (x - mean) * (x - mean)).sum::<f32>() / n;
            let (lo, hi) = v.iter().fold((1.0f32, 0.0f32), |(lo, hi), x| (lo.min(*x), hi.max(*x)));
            assert!(hi > lo, "{kind:?} {proj:?} is constant");
            assert!(var.sqrt() > 0.03, "{kind:?} {proj:?}: stdev {} too small", var.sqrt());
            assert!((0.02..=0.98).contains(&mean), "{kind:?} {proj:?}: mean {mean} out of range");
            checked += 1;
        }
    }
    eprintln!("checked {checked} kind/projection pairs");
    assert_eq!(checked, 2 * ProceduralKind::ALL.len());
}

#[test]
fn periodic_patterns_repeat_along_x() {
    let Some(mut engine) = make_engine() else { return };
    type Mark = fn(f32) -> bool;
    // (kind, scale in UV space, mark): one period is RES / scale texels.
    let cases: [(ProceduralKind, f32, Mark); 3] = [
        // Dark grout / mortar.
        // Mortar and grout are thin lines: a few texels per period at this resolution.
        (ProceduralKind::Bricks, 2.0, |v| v < 0.4),
        (ProceduralKind::Tiles, 2.0, |v| v < 0.4),
        // Bands.
        (ProceduralKind::Stripes, 8.0, |v| v > 0.5),
    ];
    for (kind, scale, is_mark) in cases {
        let period = (RES as f32 / scale) as usize;
        let v = pattern_map(&mut engine, kind, scale, Projection::Uv);
        let w = RES as usize;
        let mark: Vec<bool> = v.iter().map(|x| is_mark(*x)).collect();
        let marked = mark.iter().filter(|m| **m).count() as f32 / mark.len() as f32;
        assert!((0.03..0.7).contains(&marked), "{kind:?}: marked fraction {marked}");
        let mut mismatch = 0;
        let mut total = 0;
        for y in 0..w {
            for x in 0..w - period {
                total += 1;
                if mark[y * w + x] != mark[y * w + x + period] {
                    mismatch += 1;
                }
            }
        }
        let frac = mismatch as f32 / total as f32;
        eprintln!("{kind:?}: marked {marked:.2}, x-period mismatch {frac:.4}");
        assert!(frac < 0.02, "{kind:?} does not repeat every {period} texels: {frac}");
    }
}

#[test]
fn new_builtin_smart_materials_apply_and_change_the_material() {
    let Some(mut engine) = make_engine() else { return };
    // Baseline: an empty document.
    engine.composite(&Document::default());
    let (base, _) = engine.read_material();
    let materials = builtin();
    // The six added with the patterns (later built-ins are tested where they were added).
    let new: Vec<SmartMaterial> = materials.into_iter().skip(6).take(6).collect();
    assert_eq!(new.len(), 6);
    for sm in new {
        let mut doc = Document::default();
        let ids = sm.apply(&mut engine, &mut doc).unwrap();
        assert_eq!(ids.len(), sm.layers.len(), "{}", sm.name);
        engine.composite(&doc);
        let (color, rough) = engine.read_material();
        assert!(color.iter().chain(rough.iter()).all(|v| v.to_f32().is_finite()), "{}: non-finite output", sm.name);
        let differs = base
            .iter()
            .zip(&color)
            .filter(|(a, b)| (a.to_f32() - b.to_f32()).abs() > 0.02)
            .count();
        let frac = differs as f32 / color.len() as f32;
        eprintln!("{}: {} layers, {:.0}% of the color differs from empty", sm.name, sm.layers.len(), frac * 100.0);
        assert!(frac > 0.1, "{}: barely differs from an empty material ({frac})", sm.name);
    }
}

#[test]
fn every_procedural_kind_round_trips_through_a_smart_material_file() {
    let mut sm = builtin().remove(6);
    let template = sm.layers[0].clone();
    sm.layers = ProceduralKind::ALL
        .iter()
        .map(|&kind| {
            let mut l = template.clone();
            l.sources.channels[0] = ChannelSource { kind: SourceKind::Procedural, procedural: kind, scale: 12.0, ..Default::default() };
            l
        })
        .collect();
    let json = serde_json::to_string(&sm).unwrap();
    let back: SmartMaterial = serde_json::from_str(&json).unwrap();
    assert_eq!(back, sm);
    for (l, kind) in back.layers.iter().zip(ProceduralKind::ALL) {
        assert_eq!(l.sources.channels[0].procedural, kind);
    }
    eprintln!("round-tripped {} procedural kinds", ProceduralKind::ALL.len());
}
