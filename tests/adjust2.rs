//! Adjustment layers (gradient map, color balance, invert, posterize, threshold) and the new
//! filters (noise, warp, directional blur). Colors are the stored sRGB 0..1 values, as in the
//! other adjustments: nothing is linearized.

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

/// A uniform fill: color 0..1, roughness 0.3, metallic 0.2, height 0.5.
fn fill(doc: &mut Document, color: [f32; 3]) -> Layer {
    let mut l = doc.new_layer(LayerKind::Fill);
    l.fill = Material { color, roughness: 0.3, metallic: 0.2, height: 0.5, enabled: [true, true, true, false], ..Default::default() };
    l
}

fn f16_bytes(v: &[(f32, f32)]) -> Vec<u8> {
    let h: Vec<f16> = v.iter().flat_map(|&(a, b)| [f16::from_f32(a), f16::from_f32(b)]).collect();
    bytemuck::cast_slice(&h).to_vec()
}

/// A paint layer over the whole texture; `f(x, y)` gives its color.
fn paint(engine: &mut Engine, doc: &mut Document, f: impl Fn(u32, u32) -> [f32; 3]) -> LayerId {
    let l = doc.new_layer(LayerKind::Paint);
    let id = push(engine, doc, l);
    let n = RES as usize;
    let (mut a, mut b, mut h) = (Vec::new(), Vec::new(), Vec::new());
    for y in 0..RES {
        for x in 0..RES {
            let c = f(x, y);
            a.extend([(c[0] * 255.0) as u8, (c[1] * 255.0) as u8, (c[2] * 255.0) as u8, 255]);
            b.extend([77, 51, 255, 255]);
            h.push((0.5, 1.0));
        }
    }
    engine.write_layer(id, &LayerPixels { size: RES, a, b, h: f16_bytes(&h), mask: vec![255; n * n], ..Default::default() });
    id
}

fn filter(doc: &mut Document, kind: FilterKind) -> Layer {
    let mut l = doc.new_layer(LayerKind::Filter);
    l.filter = FilterSettings { kind, ..Default::default() };
    l.fill.enabled = [true, true, true, false];
    l
}

fn adjustment(doc: &mut Document) -> Layer {
    doc.new_layer(LayerKind::Adjustment)
}

/// The composited material (color and the other channels), as f16 values.
fn material(engine: &mut Engine, doc: &Document) -> Vec<f32> {
    engine.composite(doc);
    let (a, b) = engine.read_material();
    a.iter().chain(b.iter()).map(|v| v.to_f32()).collect()
}

fn max_diff(a: &[f32], b: &[f32]) -> f32 {
    a.iter().zip(b).map(|(x, y)| (x - y).abs()).fold(0.0, f32::max)
}

fn mean(a: &[f32]) -> f32 {
    a.iter().sum::<f32>() / a.len() as f32
}

fn color_at(engine: &Engine, x: f32, y: f32) -> [f32; 3] {
    engine.sample_material([x, y]).0
}

fn approx(a: [f32; 3], b: [f32; 3], tol: f32) -> bool {
    a.iter().zip(b).all(|(x, y)| (x - y).abs() <= tol)
}

#[test]
fn default_adjustment_leaves_the_layers_below_unchanged() {
    let Some(mut engine) = engine() else { return };
    let mut doc = Document::default();
    let base = fill(&mut doc, [0.2, 0.4, 0.6]);
    push(&mut engine, &mut doc, base);
    let without = material(&mut engine, &doc);
    let adj = adjustment(&mut doc);
    push(&mut engine, &mut doc, adj);
    let with = material(&mut engine, &doc);
    assert!(max_diff(&without, &with) < 1e-3, "neutral adjustment changed the composite by {}", max_diff(&without, &with));
    assert!(approx(color_at(&engine, 0.3, 0.4), [0.2, 0.4, 0.6], 0.01));
}

#[test]
fn gradient_map_maps_luminance_through_the_stops() {
    let Some(mut engine) = engine() else { return };
    let mut doc = Document::default();
    let base = fill(&mut doc, [0.5; 3]);
    push(&mut engine, &mut doc, base);
    let mut adj = adjustment(&mut doc);
    // Default stops are black at 0 and white at 1; make the top one red.
    adj.adjust.gradient_enabled = true;
    adj.adjust.gradient[1].color = [1.0, 0.0, 0.0];
    push(&mut engine, &mut doc, adj);
    engine.composite(&doc);
    // Luminance of gray 0.5 is 0.5: halfway between black and red.
    let c = color_at(&engine, 0.3, 0.4);
    assert!(approx(c, [0.5, 0.0, 0.0], 0.01), "gradient black->red on 0.5 gray: {c:?}");

    // Turning the gradient off, or mixing it at 0, gives the input back.
    let idx = doc.layers.len() - 1;
    doc.layers[idx].adjust.gradient_mix = 0.0;
    engine.composite(&doc);
    assert!(approx(color_at(&engine, 0.3, 0.4), [0.5; 3], 0.01));
}

#[test]
fn color_balance_shadows_affect_dark_colors_more() {
    let Some(mut engine) = engine() else { return };
    for (gray, expect_red) in [(0.1, 0.1 + 0.8 * 0.3), (0.9, 0.9)] {
        let mut doc = Document::default();
        let base = fill(&mut doc, [gray; 3]);
        push(&mut engine, &mut doc, base);
        let mut adj = adjustment(&mut doc);
        adj.adjust.balance[0] = [0.3, 0.0, 0.0];
        push(&mut engine, &mut doc, adj);
        engine.composite(&doc);
        // Shadow weight at luminance l is (0.5 - l) * 2, clamped: 0.8 at 0.1, 0 at 0.9.
        let c = color_at(&engine, 0.3, 0.4);
        assert!((c[0] - expect_red).abs() < 0.02, "red at gray {gray}: {c:?}, expected {expect_red}");
        assert!((c[1] - gray).abs() < 0.02, "green should not move at gray {gray}: {c:?}");
    }
}

#[test]
fn invert_color_and_roughness() {
    let Some(mut engine) = engine() else { return };
    let mut doc = Document::default();
    let base = fill(&mut doc, [0.2, 0.4, 0.6]);
    push(&mut engine, &mut doc, base);
    let mut adj = adjustment(&mut doc);
    adj.adjust.invert = [true, false, false, false];
    push(&mut engine, &mut doc, adj);
    engine.composite(&doc);
    let c = color_at(&engine, 0.3, 0.4);
    assert!(approx(c, [0.8, 0.6, 0.4], 0.01), "invert color of (0.2,0.4,0.6): {c:?}");

    let mut doc = Document::default();
    let base = fill(&mut doc, [0.2, 0.4, 0.6]);
    push(&mut engine, &mut doc, base);
    let mut adj = adjustment(&mut doc);
    adj.adjust.invert = [false, true, false, false];
    push(&mut engine, &mut doc, adj);
    engine.composite(&doc);
    // The fill's roughness is 0.3.
    let (_, rough, _, _) = engine.sample_material([0.3, 0.4]);
    assert!((rough - 0.7).abs() < 0.01, "invert roughness 0.3: {rough}");
    assert!(approx(color_at(&engine, 0.3, 0.4), [0.2, 0.4, 0.6], 0.01), "roughness invert must not touch color");
}

#[test]
fn posterize_and_threshold() {
    let Some(mut engine) = engine() else { return };
    let mut doc = Document::default();
    let base = fill(&mut doc, [0.7; 3]);
    push(&mut engine, &mut doc, base);
    let mut adj = adjustment(&mut doc);
    adj.adjust.posterize = 2;
    push(&mut engine, &mut doc, adj);
    engine.composite(&doc);
    assert!(approx(color_at(&engine, 0.3, 0.4), [1.0; 3], 0.01), "posterize 2 levels on 0.7");

    let mut doc = Document::default();
    let base = fill(&mut doc, [0.3; 3]);
    push(&mut engine, &mut doc, base);
    let mut adj = adjustment(&mut doc);
    adj.adjust.threshold_enabled = true;
    adj.adjust.threshold = 0.5;
    push(&mut engine, &mut doc, adj);
    engine.composite(&doc);
    assert!(approx(color_at(&engine, 0.3, 0.4), [0.0; 3], 0.01), "threshold 0.5 on 0.3");
}

#[test]
fn noise_is_deterministic_and_zero_amount_is_identity() {
    let Some(mut engine) = engine() else { return };
    let mut doc = Document::default();
    let l = paint(&mut engine, &mut doc, |x, y| if (x / 8 + y / 8) % 2 == 0 { [0.2; 3] } else { [0.8; 3] });
    let _ = l;
    let before = material(&mut engine, &doc);

    let mut f = filter(&mut doc, FilterKind::Noise);
    f.filter.strength = 0.0;
    push(&mut engine, &mut doc, f);
    let zero = material(&mut engine, &doc);
    assert!(max_diff(&before, &zero) < 1e-3, "noise amount 0 changed the composite by {}", max_diff(&before, &zero));

    let idx = doc.layers.len() - 1;
    doc.layers[idx].filter.strength = 0.5;
    doc.layers[idx].filter.monochrome = false;
    let a = material(&mut engine, &doc);
    let b = material(&mut engine, &doc);
    assert_eq!(a, b, "two composites of the same noise differ");
    assert!(max_diff(&before, &a) > 0.01, "noise changed nothing");
}

#[test]
fn warp_zero_is_identity_and_moves_a_checker() {
    let Some(mut engine) = engine() else { return };
    let mut doc = Document::default();
    paint(&mut engine, &mut doc, |x, y| if (x / 8 + y / 8) % 2 == 0 { [0.2; 3] } else { [0.8; 3] });
    let before = material(&mut engine, &doc);

    let mut f = filter(&mut doc, FilterKind::Warp);
    f.filter.radius = 0.0;
    push(&mut engine, &mut doc, f);
    let zero = material(&mut engine, &doc);
    assert!(max_diff(&before, &zero) < 1e-3, "warp amount 0 changed the composite by {}", max_diff(&before, &zero));

    let idx = doc.layers.len() - 1;
    // 40 texels at 1024 is 5 texels here: enough to move the 8-texel checker edges.
    doc.layers[idx].filter.radius = 40.0;
    let warped = material(&mut engine, &doc);
    assert!(max_diff(&before, &warped) > 0.2, "warp moved nothing");
    assert!((mean(&before) - mean(&warped)).abs() < 0.03, "warp changed the mean: {} vs {}", mean(&before), mean(&warped));
}

#[test]
fn directional_blur_blurs_across_its_angle_only() {
    let Some(mut engine) = engine() else { return };
    // A vertical edge (values change with x): blur along X must soften it.
    let mut doc = Document::default();
    paint(&mut engine, &mut doc, |x, _| if x < RES / 2 { [0.2; 3] } else { [0.8; 3] });
    let before = material(&mut engine, &doc);
    let mut f = filter(&mut doc, FilterKind::DirectionalBlur);
    f.filter.radius = 40.0;
    f.filter.angle = 0.0;
    push(&mut engine, &mut doc, f);
    let blurred = material(&mut engine, &doc);
    assert!(max_diff(&before, &blurred) > 0.1, "blur along X left a vertical edge sharp");

    // A horizontal edge (values change with y only): blur along X changes nothing.
    let mut doc = Document::default();
    paint(&mut engine, &mut doc, |_, y| if y < RES / 2 { [0.2; 3] } else { [0.8; 3] });
    let before = material(&mut engine, &doc);
    let mut f = filter(&mut doc, FilterKind::DirectionalBlur);
    f.filter.radius = 40.0;
    f.filter.angle = 0.0;
    push(&mut engine, &mut doc, f);
    let blurred = material(&mut engine, &doc);
    assert!(max_diff(&before, &blurred) < 0.01, "blur along X changed a horizontal edge by {}", max_diff(&before, &blurred));
}

#[test]
fn old_json_without_new_fields_loads_with_defaults() {
    let mut v = serde_json::to_value(Adjustments::default()).unwrap();
    for k in ["gradient_enabled", "gradient_mix", "gradient", "gradient_count", "balance", "invert", "posterize", "threshold_enabled", "threshold"] {
        v.as_object_mut().unwrap().remove(k);
    }
    let old: Adjustments = serde_json::from_value(v).unwrap();
    assert_eq!(old, Adjustments::default());
    assert!(!old.gradient_enabled);
    assert_eq!(old.gradient_count, 2);

    let mut v = serde_json::to_value(FilterSettings::default()).unwrap();
    for k in ["monochrome", "angle", "noise_scale", "warp_scale"] {
        v.as_object_mut().unwrap().remove(k);
    }
    let old: FilterSettings = serde_json::from_value(v).unwrap();
    assert_eq!(old, FilterSettings::default());
}
