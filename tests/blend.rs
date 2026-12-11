//! Blend modes: the 22 color modes, the per-channel (roughness, metallic, height) modes, folders
//! and merge down. References are computed here in f64 from the formulas in the docs of
//! `BlendMode` / `ScalarBlend`. Colors are blended in the stored sRGB values, like the composite
//! always did.

use half::f16;
use std::path::Path;
use texforge::document::*;
use texforge::engine::{Engine, LayerPixels};
use texforge::mesh::Mesh;

const RES: u32 = 128;
const TOL: f32 = 0.004;

fn engine() -> Option<Engine> {
    let Ok((device, queue, _)) = texforge::headless_device() else {
        eprintln!("no GPU adapter, skipping");
        return None;
    };
    let mesh = Mesh::load(Path::new("tests/fixtures/torus.obj")).unwrap();
    Some(Engine::new(device, queue, mesh, RES))
}

fn push(engine: &mut Engine, doc: &mut Document, layer: Layer) -> LayerId {
    let id = layer.id;
    engine.add_layer(&layer);
    doc.layers.push(layer);
    doc.selected = Some(id);
    id
}

/// A fill layer with the color, and roughness / metallic / height all enabled.
fn fill(doc: &mut Document, color: [f32; 3]) -> Layer {
    let mut l = doc.new_layer(LayerKind::Fill);
    l.fill = Material { color, roughness: 0.3, metallic: 0.2, height: 0.5, enabled: [true, true, true, true], ..Default::default() };
    l
}

/// Composites and samples the material at the middle: (color, rough, metal, height).
fn sample(engine: &mut Engine, doc: &Document) -> ([f32; 3], f32, f32, f32) {
    engine.composite(doc);
    engine.sample_material([0.5, 0.5])
}

// ---- Reference color formulas (f64, sRGB values) -----------------------------------------

fn overlay(a: f64, b: f64) -> f64 {
    if a < 0.5 {
        2.0 * a * b
    } else {
        1.0 - 2.0 * (1.0 - a) * (1.0 - b)
    }
}

fn dodge(a: f64, b: f64) -> f64 {
    if b >= 1.0 {
        1.0
    } else {
        (a / (1.0 - b)).min(1.0)
    }
}

fn burn(a: f64, b: f64) -> f64 {
    if a >= 1.0 {
        1.0
    } else if b <= 0.0 {
        0.0
    } else {
        1.0 - ((1.0 - a) / b).min(1.0)
    }
}

fn soft_light(a: f64, b: f64) -> f64 {
    let d = if a <= 0.25 { ((16.0 * a - 12.0) * a + 4.0) * a } else { a.sqrt() };
    if b <= 0.5 {
        a - (1.0 - 2.0 * b) * a * (1.0 - a)
    } else {
        a + (2.0 * b - 1.0) * (d - a)
    }
}

fn divide(a: f64, b: f64) -> f64 {
    if b == 0.0 {
        if a > 0.0 {
            1.0
        } else {
            0.0
        }
    } else {
        (a / b).min(1.0)
    }
}

/// The separable modes, per channel.
fn separable(mode: BlendMode, a: f64, b: f64) -> f64 {
    let clamp = |v: f64| v.clamp(0.0, 1.0);
    match mode {
        BlendMode::Normal => b,
        BlendMode::Multiply => a * b,
        BlendMode::Screen => a + b - a * b,
        BlendMode::Overlay => overlay(a, b),
        BlendMode::Add => clamp(a + b),
        BlendMode::Darken => a.min(b),
        BlendMode::Lighten => a.max(b),
        BlendMode::ColorDodge => dodge(a, b),
        BlendMode::ColorBurn => burn(a, b),
        BlendMode::LinearBurn => clamp(a + b - 1.0),
        BlendMode::SoftLight => soft_light(a, b),
        BlendMode::HardLight => overlay(b, a),
        BlendMode::VividLight => {
            if b <= 0.5 {
                burn(a, 2.0 * b)
            } else {
                dodge(a, 2.0 * b - 1.0)
            }
        }
        BlendMode::LinearLight => clamp(a + 2.0 * b - 1.0),
        BlendMode::Difference => (a - b).abs(),
        BlendMode::Exclusion => a + b - 2.0 * a * b,
        BlendMode::Subtract => (a - b).max(0.0),
        BlendMode::Divide => divide(a, b),
        _ => unreachable!("non-separable"),
    }
}

// W3C non-separable helpers.
fn lum(c: [f64; 3]) -> f64 {
    0.3 * c[0] + 0.59 * c[1] + 0.11 * c[2]
}

fn sat(c: [f64; 3]) -> f64 {
    c.iter().cloned().fold(f64::MIN, f64::max) - c.iter().cloned().fold(f64::MAX, f64::min)
}

fn clip(c: [f64; 3]) -> [f64; 3] {
    let l = lum(c);
    let n = c.iter().cloned().fold(f64::MAX, f64::min);
    let x = c.iter().cloned().fold(f64::MIN, f64::max);
    let mut o = c;
    if n < 0.0 {
        o = o.map(|v| l + (v - l) * l / (l - n));
    }
    if x > 1.0 {
        o = o.map(|v| l + (v - l) * (1.0 - l) / (x - l));
    }
    o
}

fn set_lum(c: [f64; 3], l: f64) -> [f64; 3] {
    let d = l - lum(c);
    clip(c.map(|v| v + d))
}

fn set_sat(c: [f64; 3], s: f64) -> [f64; 3] {
    let mx = c.iter().cloned().fold(f64::MIN, f64::max);
    let mn = c.iter().cloned().fold(f64::MAX, f64::min);
    if mx - mn <= 1e-9 {
        return [0.0; 3];
    }
    c.map(|v| (v - mn) * s / (mx - mn))
}

/// A color mode on a base `a` and a source `b`.
fn reference(mode: BlendMode, a: [f32; 3], b: [f32; 3]) -> [f64; 3] {
    let (a, b) = (a.map(f64::from), b.map(f64::from));
    match mode {
        BlendMode::Hue => set_lum(set_sat(b, sat(a)), lum(a)),
        BlendMode::Saturation => set_lum(set_sat(a, sat(b)), lum(a)),
        BlendMode::Color => set_lum(b, lum(a)),
        BlendMode::Luminosity => set_lum(a, lum(b)),
        _ => [0, 1, 2].map(|i| separable(mode, a[i], b[i])),
    }
}

// ---- Reference scalar formulas -----------------------------------------------------------

fn scalar_ref(mode: ScalarBlend, a: f32, b: f32) -> f32 {
    let (a, b) = (f64::from(a), f64::from(b));
    let v = match mode {
        ScalarBlend::Normal => b,
        ScalarBlend::Multiply => a * b,
        ScalarBlend::Add => a + b,
        ScalarBlend::Subtract => a - b,
        ScalarBlend::Min => a.min(b),
        ScalarBlend::Max => a.max(b),
        ScalarBlend::Screen => a + b - a * b,
        ScalarBlend::Overlay => overlay(a, b),
    };
    v.clamp(0.0, 1.0) as f32
}

/// Height: Add and Subtract act on the offset from the neutral 0.5.
fn height_ref(mode: ScalarBlend, a: f32, b: f32) -> f32 {
    match mode {
        ScalarBlend::Add => (a + (b - 0.5)).clamp(0.0, 1.0),
        ScalarBlend::Subtract => (a - (b - 0.5)).clamp(0.0, 1.0),
        m => scalar_ref(m, a, b),
    }
}

fn assert_color(got: [f32; 3], want: [f64; 3], what: &str) {
    for i in 0..3 {
        assert!(got[i].is_finite(), "{what}: NaN/inf in {got:?}");
        let d = (f64::from(got[i]) - want[i]).abs();
        assert!(d <= f64::from(TOL), "{what}: got {got:?}, want {want:?}");
    }
}

#[test]
fn color_modes_match_the_reference_formulas() {
    // Two components at 0 and 1 in each pair, plus a flat-gray pair for the non-separable modes.
    let pairs: [([f32; 3], [f32; 3]); 4] = [
        ([0.2, 0.7, 0.0], [0.6, 0.3, 1.0]),
        ([0.0, 1.0, 0.5], [1.0, 0.0, 0.5]),
        ([0.9, 0.4, 1.0], [0.1, 1.0, 0.0]),
        ([0.5, 1.0, 0.0], [0.5, 0.0, 1.0]),
    ];
    let Some(mut engine) = engine() else { return };
    let mut doc = Document::default();
    let base = fill(&mut doc, pairs[0].0);
    let base = push(&mut engine, &mut doc, base);
    let top = fill(&mut doc, pairs[0].1);
    let top = push(&mut engine, &mut doc, top);
    for (a, b) in pairs {
        doc.layer_mut(base).unwrap().fill.color = a;
        doc.layer_mut(top).unwrap().fill.color = b;
        for mode in BlendMode::ALL.into_iter().skip(1) {
            doc.layer_mut(top).unwrap().blend = mode;
            let (color, ..) = sample(&mut engine, &doc);
            assert_color(color, reference(mode, a, b), &format!("{mode:?} a={a:?} b={b:?}"));
        }
        // Normal is the source itself.
        doc.layer_mut(top).unwrap().blend = BlendMode::Normal;
        let (color, ..) = sample(&mut engine, &doc);
        assert_color(color, reference(BlendMode::Normal, a, b), "Normal");
    }
}

#[test]
fn color_modes_stay_finite_at_black_and_white() {
    // Every combination of 0 and 1 in the components: division and burn/dodge by 0 or 1 must
    // give finite values that match the reference.
    let Some(mut engine) = engine() else { return };
    let mut doc = Document::default();
    let base = fill(&mut doc, [0.0; 3]);
    let base = push(&mut engine, &mut doc, base);
    let top = fill(&mut doc, [0.0; 3]);
    let top = push(&mut engine, &mut doc, top);
    for bits in 0..64u32 {
        let v = |i: u32| if bits >> i & 1 == 1 { 1.0f32 } else { 0.0 };
        let (a, b) = ([v(0), v(1), v(2)], [v(3), v(4), v(5)]);
        doc.layer_mut(base).unwrap().fill.color = a;
        doc.layer_mut(top).unwrap().fill.color = b;
        for mode in BlendMode::ALL.into_iter().skip(1) {
            doc.layer_mut(top).unwrap().blend = mode;
            let (color, ..) = sample(&mut engine, &doc);
            assert_color(color, reference(mode, a, b), &format!("{mode:?} a={a:?} b={b:?}"));
        }
    }
}

#[test]
fn scalar_channel_modes_match_the_reference() {
    let pairs = [(0.3f32, 0.6f32), (0.0, 1.0), (1.0, 0.25), (0.8, 0.8)];
    let Some(mut engine) = engine() else { return };
    let mut doc = Document::default();
    let base = fill(&mut doc, [0.5, 0.5, 0.5]);
    let base = push(&mut engine, &mut doc, base);
    let top = fill(&mut doc, [0.5, 0.5, 0.5]);
    let top = push(&mut engine, &mut doc, top);
    for (base_v, top_v) in pairs {
        {
            let l = doc.layer_mut(base).unwrap();
            l.fill.roughness = base_v;
            l.fill.metallic = base_v;
            l.fill.height = base_v;
        }
        {
            let l = doc.layer_mut(top).unwrap();
            l.fill.roughness = top_v;
            l.fill.metallic = top_v;
            l.fill.height = top_v;
        }
        for mode in ScalarBlend::ALL {
            doc.layer_mut(top).unwrap().channel_blend = ChannelBlend { rough: mode, metal: mode, height: mode, ..Default::default() };
            let (_, r, m, h) = sample(&mut engine, &doc);
            let (wr, wh) = (scalar_ref(mode, base_v, top_v), height_ref(mode, base_v, top_v));
            let what = format!("{mode:?} base={base_v} top={top_v}");
            assert!((r - wr).abs() <= TOL, "rough {what}: {r} vs {wr}");
            assert!((m - wr).abs() <= TOL, "metal {what}: {m} vs {wr}");
            assert!((h - wh).abs() <= TOL, "height {what}: {h} vs {wh}");
        }
    }
}

#[test]
fn neutral_height_is_unchanged_by_add_and_old_height_add_still_adds() {
    let Some(mut engine) = engine() else { return };
    let mut doc = Document::default();
    let mut base = fill(&mut doc, [0.5, 0.5, 0.5]);
    base.fill.height = 0.3;
    push(&mut engine, &mut doc, base);
    let mut top = fill(&mut doc, [0.5, 0.5, 0.5]);
    top.fill.height = 0.5;
    top.channel_blend.height = ScalarBlend::Add;
    let top = push(&mut engine, &mut doc, top);
    let (_, _, _, h) = sample(&mut engine, &doc);
    assert!((h - 0.3).abs() <= TOL, "neutral Add changed height: {h}");

    doc.layer_mut(top).unwrap().fill.height = 0.8;
    let (_, _, _, h) = sample(&mut engine, &doc);
    assert!((h - 0.6).abs() <= TOL, "Add of 0.8 on 0.3: {h}");

    // The old flag: height_add with the height mode left at Normal adds.
    {
        let l = doc.layer_mut(top).unwrap();
        l.channel_blend.height = ScalarBlend::Normal;
        l.height_add = true;
    }
    let (_, _, _, h) = sample(&mut engine, &doc);
    assert!((h - 0.6).abs() <= TOL, "legacy height_add: {h}");

    // An explicit height mode wins over the flag.
    doc.layer_mut(top).unwrap().channel_blend.height = ScalarBlend::Multiply;
    let (_, _, _, h) = sample(&mut engine, &doc);
    assert!((h - 0.24).abs() <= TOL, "Multiply wins over height_add: {h}");
}

#[test]
fn opacity_scales_a_channel_blend() {
    let Some(mut engine) = engine() else { return };
    let mut doc = Document::default();
    let mut base = fill(&mut doc, [0.5, 0.5, 0.5]);
    base.fill.roughness = 0.3;
    push(&mut engine, &mut doc, base);
    let mut top = fill(&mut doc, [0.5, 0.5, 0.5]);
    top.fill.roughness = 0.6;
    top.opacity = 0.5;
    top.channel_blend.rough = ScalarBlend::Add;
    push(&mut engine, &mut doc, top);
    let (_, r, ..) = sample(&mut engine, &doc);
    assert!((r - 0.6).abs() <= TOL, "Add at 50%: {r}");
}

#[test]
fn old_layer_json_loads_with_default_channel_blend() {
    let mut doc = Document::default();
    let l = fill(&mut doc, [0.5, 0.5, 0.5]);
    let mut v = serde_json::to_value(&l).unwrap();
    v.as_object_mut().unwrap().remove("channel_blend");
    let old: Layer = serde_json::from_value(v).expect("old layer JSON");
    assert_eq!(old.channel_blend, ChannelBlend::default());
    assert_eq!(old.height_blend(), ScalarBlend::Normal);

    let mut v = serde_json::to_value(&l).unwrap();
    v.as_object_mut().unwrap().insert("height_add".into(), true.into());
    v.as_object_mut().unwrap().remove("channel_blend");
    let old: Layer = serde_json::from_value(v).unwrap();
    assert_eq!(old.height_blend(), ScalarBlend::Add, "height_add reads as Add");

    // Names of the first modes are unchanged; the new ones are plain names.
    assert_eq!(serde_json::to_string(&BlendMode::Multiply).unwrap(), "\"Multiply\"");
    assert_eq!(serde_json::to_string(&BlendMode::SoftLight).unwrap(), "\"SoftLight\"");
    assert_eq!(BlendMode::Add.index(), 4);
    assert_eq!(BlendMode::Luminosity.index(), 21);
}

#[test]
fn folder_with_a_new_mode_and_a_channel_mode() {
    let Some(mut engine) = engine() else { return };
    let mut doc = Document::default();
    let base = fill(&mut doc, [0.6, 0.5, 0.4]);
    push(&mut engine, &mut doc, base);
    let mut p = fill(&mut doc, [0.2, 0.9, 0.5]);
    p.blend = BlendMode::Difference;
    p.channel_blend.rough = ScalarBlend::Multiply;
    p.fill.roughness = 0.4;
    p.opacity = 0.7;
    let p = push(&mut engine, &mut doc, p);
    let plain = sample(&mut engine, &doc);

    // The same layer inside a folder: the member is Normal, the folder carries the modes.
    {
        let l = doc.layer_mut(p).unwrap();
        l.blend = BlendMode::Normal;
        l.channel_blend.rough = ScalarBlend::Normal;
        l.opacity = 1.0;
    }
    let mut folder = doc.new_layer(LayerKind::Folder);
    folder.blend = BlendMode::Difference;
    folder.opacity = 0.7;
    folder.channel_blend.rough = ScalarBlend::Multiply;
    let fid = push(&mut engine, &mut doc, folder);
    doc.layer_mut(p).unwrap().parent = Some(fid);
    let grouped = sample(&mut engine, &doc);
    assert_color(grouped.0, plain.0.map(f64::from), "folder color vs outside");
    assert!((grouped.1 - plain.1).abs() <= 0.01, "folder rough {} vs {}", grouped.1, plain.1);
}

#[test]
fn merge_down_with_new_modes_matches_the_composite() {
    let Some(mut engine) = engine() else { return };
    let mut doc = Document::default();
    // A paint base with varied colors, roughness and metallic.
    let mut base = doc.new_layer(LayerKind::Paint);
    base.name = "base".into();
    let base = push(&mut engine, &mut doc, base);
    let n = RES as usize;
    let (mut a, mut b, mut h) = (Vec::new(), Vec::new(), Vec::new());
    for _ in 0..n {
        for x in 0..n {
            let t = x as f32 / n as f32;
            a.extend([(90.0 + 150.0 * t) as u8, 140, (200.0 - 120.0 * t) as u8, 255]);
            b.extend([(60.0 + 180.0 * t) as u8, 200, 255, 255]);
            h.extend(f16::from_f32(0.2 + 0.6 * t).to_le_bytes());
            h.extend(f16::from_f32(1.0).to_le_bytes());
        }
    }
    engine.write_layer(base, &LayerPixels { size: RES, a, b, h, mask: vec![255; n * n], ..Default::default() });

    let mut top = fill(&mut doc, [0.8, 0.3, 0.6]);
    top.blend = BlendMode::SoftLight;
    top.opacity = 0.7;
    top.fill.roughness = 0.35;
    top.channel_blend = ChannelBlend { rough: ScalarBlend::Multiply, metal: ScalarBlend::Max, height: ScalarBlend::Add, ..Default::default() };
    top.fill.height = 0.8;
    let top = push(&mut engine, &mut doc, top);

    engine.composite(&doc);
    let before = engine.read_material();
    let merged = engine.merge_down(&mut doc, top).expect("merge");
    assert!(doc.layer(merged).is_some());
    engine.composite(&doc);
    let after = engine.read_material();
    let diff = |x: &[f16], y: &[f16]| x.iter().zip(y).map(|(p, q)| (p.to_f32() - q.to_f32()).abs()).fold(0.0f32, f32::max);
    let (d0, d1) = (diff(&before.0, &after.0), diff(&before.1, &after.1));
    assert!(d0 <= 0.01 && d1 <= 0.01, "merge differs: {d0} / {d1}");
}
