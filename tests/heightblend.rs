//! Height blend masks (`MaskGenerator::HeightBlend`): a layer shows where its own height plus
//! the offset rises above the height of the stack below. Covers the offset, invert and
//! sharpness, mask-stack entries, painting below with and without the composite cache, the
//! built-in smart material and project round trips.

use std::path::Path;
use texforge::document::*;
use texforge::engine::{Engine, LayerPixels};
use texforge::mesh::Mesh;
use texforge::project::{load_project, save_project, MeshSource};
use texforge::smart_material::builtin;

const RES: u32 = 64;

fn make_engine() -> Option<Engine> {
    let Ok((device, queue, _)) = texforge::headless_device() else {
        eprintln!("no GPU adapter, skipping");
        return None;
    };
    let mesh = Mesh::load(Path::new("tests/fixtures/torus.obj")).unwrap();
    Some(Engine::new(device, queue, mesh, RES))
}

fn f16_bytes(v: &[f32]) -> Vec<u8> {
    let h: Vec<half::f16> = v.iter().flat_map(|&x| [half::f16::from_f32(x), half::f16::from_f32(1.0)]).collect();
    bytemuck::cast_slice(&h).to_vec()
}

/// A grey paint base whose height at column x is `height(x)` (0..1).
fn height_base(engine: &mut Engine, doc: &mut Document, height: impl Fn(u32) -> f32) -> LayerId {
    let l = doc.new_layer(LayerKind::Paint);
    let id = l.id;
    engine.add_layer(&l);
    doc.layers.push(l);
    write_base(engine, id, height);
    id
}

fn write_base(engine: &mut Engine, id: LayerId, height: impl Fn(u32) -> f32) {
    let n = (RES * RES) as usize;
    let mut a = Vec::with_capacity(n * 4);
    let mut b = Vec::with_capacity(n * 4);
    let mut h = Vec::with_capacity(n);
    for _y in 0..RES {
        for x in 0..RES {
            a.extend([51, 51, 51, 255]);
            b.extend([204, 0, 255, 255]);
            h.push(height(x));
        }
    }
    engine.write_layer(id, &LayerPixels { size: RES, a, b, h: f16_bytes(&h), mask: vec![255; n], ..Default::default() });
}

/// A red fill with a constant height of 0.5 on top of the stack.
fn top_fill(engine: &mut Engine, doc: &mut Document) -> LayerId {
    let mut l = doc.new_layer(LayerKind::Fill);
    l.fill = Material { color: [0.9, 0.1, 0.1], height: 0.5, enabled: [true, false, false, true], ..Default::default() };
    engine.add_layer(&l);
    let id = l.id;
    doc.layers.push(l);
    id
}

fn height_gen(level: f32, contrast: f32, invert: bool) -> GeneratorParams {
    GeneratorParams { mode: MaskGenerator::HeightBlend, level, contrast, noise_scale: 6.0, noise_amount: 0.0, invert }
}

/// The top layer's mask per texel (row-major), read back from the composite: the grey base
/// (0.2) turns red (0.9) where the mask is 1.
fn mask_of(engine: &mut Engine, doc: &Document) -> Vec<f32> {
    engine.composite(doc);
    let (a, _) = engine.read_material();
    a.chunks(4).map(|c| ((c[0].to_f32() - 0.2) / 0.7).clamp(0.0, 1.0)).collect()
}

/// Columns of the ramp: height(x) = x / RES, so every row has the same heights.
fn ramp(x: u32) -> f32 {
    (x as f32 + 0.5) / RES as f32
}

/// Base height of texel i (row-major) for the ramp above.
fn ramp_at(i: usize) -> f32 {
    ramp((i % RES as usize) as u32)
}

/// A doc with the ramp base and a top fill using `gen` as its primary generator.
fn ramp_stack(engine: &mut Engine, gen: GeneratorParams) -> (Document, LayerId) {
    let mut doc = Document::default();
    height_base(engine, &mut doc, ramp);
    let top = top_fill(engine, &mut doc);
    doc.layers.iter_mut().find(|l| l.id == top).unwrap().generator = gen;
    (doc, top)
}

#[test]
fn height_blend_is_appended_and_labelled() {
    assert_eq!(MaskGenerator::ALL.len(), 15);
    assert_eq!(MaskGenerator::HeightBlend.index(), 14);
    assert_eq!(MaskGenerator::Pattern.index(), 13);
    assert!(MaskGenerator::HeightBlend.label().contains("Height blend"));
}

#[test]
fn shows_where_the_layer_is_above_the_stack_below() {
    let Some(mut engine) = make_engine() else { return };
    let (doc, _) = ramp_stack(&mut engine, height_gen(0.5, 1.0, false));
    let m = mask_of(&mut engine, &doc);
    let (mut high, mut low, mut checked) = (0, 0, 0);
    for (i, &v) in m.iter().enumerate() {
        let h = ramp_at(i);
        if (h - 0.5).abs() < 0.05 {
            continue;
        }
        checked += 1;
        if h < 0.5 {
            assert!(v > 0.9, "texel with base {h} should show, got {v}");
            high += 1;
        } else {
            assert!(v < 0.1, "texel with base {h} should not show, got {v}");
            low += 1;
        }
    }
    println!("height blend: {checked} texels checked ({high} shown, {low} hidden)");
    assert!(high > 0 && low > 0);
}

#[test]
fn offset_moves_the_threshold() {
    let Some(mut engine) = make_engine() else { return };
    let count = |engine: &mut Engine, level: f32| {
        let (doc, _) = ramp_stack(engine, height_gen(level, 1.0, false));
        mask_of(engine, &doc).iter().filter(|&&v| v > 0.5).count()
    };
    let base = count(&mut engine, 0.5);
    let raised = count(&mut engine, 0.75);
    let lowered = count(&mut engine, 0.25);
    println!("visible texels: offset 0 {base}, +0.5 {raised}, -0.5 {lowered}");
    assert!(raised > base && base > lowered);
    assert_eq!(lowered, 0, "a -0.5 offset hides everything on a 0..1 ramp");
}

#[test]
fn invert_flips_the_mask() {
    let Some(mut engine) = make_engine() else { return };
    let (doc, _) = ramp_stack(&mut engine, height_gen(0.5, 0.5, false));
    let plain = mask_of(&mut engine, &doc);
    let (doc, _) = ramp_stack(&mut engine, height_gen(0.5, 0.5, true));
    let inv = mask_of(&mut engine, &doc);
    let worst = plain.iter().zip(&inv).map(|(a, b)| (a + b - 1.0).abs()).fold(0.0f32, f32::max);
    println!("invert: worst a + b - 1 = {worst}");
    assert!(worst < 0.01);
}

#[test]
fn sharpness_narrows_the_transition() {
    let Some(mut engine) = make_engine() else { return };
    let soft = |engine: &mut Engine, contrast: f32| {
        let (doc, _) = ramp_stack(engine, height_gen(0.5, contrast, false));
        mask_of(engine, &doc).iter().filter(|&&v| v > 0.1 && v < 0.9).count()
    };
    let wide = soft(&mut engine, 0.0);
    let sharp = soft(&mut engine, 1.0);
    println!("intermediate texels: sharpness 0 {wide}, sharpness 1 {sharp}");
    assert!(wide > sharp && sharp < RES as usize);
}

#[test]
fn works_as_a_multiply_stack_entry() {
    let Some(mut engine) = make_engine() else { return };
    let (doc, _) = ramp_stack(&mut engine, height_gen(0.5, 1.0, false));
    let primary = mask_of(&mut engine, &doc);
    // The same generator as a stack entry on top of an empty primary (which is 1 everywhere).
    let (mut doc, top) = ramp_stack(&mut engine, GeneratorParams { mode: MaskGenerator::None, ..Default::default() });
    let l = doc.layers.iter_mut().find(|l| l.id == top).unwrap();
    l.mask_stack.push(MaskEffect { generator: height_gen(0.5, 1.0, false), op: MaskOp::Multiply, ..Default::default() });
    let stacked = mask_of(&mut engine, &doc);
    let worst = primary.iter().zip(&stacked).map(|(a, b)| (a - b).abs()).fold(0.0f32, f32::max);
    println!("stack entry: worst difference from primary = {worst}");
    assert!(worst < 0.01);
    assert!(primary.iter().any(|&v| v > 0.9) && primary.iter().any(|&v| v < 0.1));
}

#[test]
fn painting_below_updates_the_mask_with_and_without_cache() {
    let Some(mut engine) = make_engine() else { return };
    let mut results = Vec::new();
    for cache in [true, false] {
        engine.set_composite_cache(cache);
        let mut doc = Document::default();
        let base = height_base(&mut engine, &mut doc, ramp);
        let top = top_fill(&mut engine, &mut doc);
        doc.layers.iter_mut().find(|l| l.id == top).unwrap().generator = height_gen(0.5, 1.0, false);
        let before = mask_of(&mut engine, &doc);
        // Raise the base on the other half: the mask must follow.
        write_base(&mut engine, base, |x| 1.0 - ramp(x));
        let after = mask_of(&mut engine, &doc);
        let flipped = before.iter().zip(&after).enumerate().filter(|(i, (a, b))| (ramp_at(*i) - 0.5).abs() > 0.05 && (**a - **b).abs() > 0.5).count();
        println!("cache {cache}: {flipped} texels changed after painting the base");
        assert!(flipped > (RES * RES / 2) as usize / 2, "painting below did not reach the height blend");
        results.push(after);
    }
    engine.set_composite_cache(true);
    let worst = results[0].iter().zip(&results[1]).map(|(a, b)| (a - b).abs()).fold(0.0f32, f32::max);
    println!("cache on vs off: worst difference {worst}");
    assert!(worst < 0.01);
}

#[test]
fn project_round_trip_keeps_the_generator() {
    let Some(mut engine) = make_engine() else { return };
    let mut doc = Document::default();
    height_base(&mut engine, &mut doc, ramp);
    let top = top_fill(&mut engine, &mut doc);
    {
        let l = doc.layers.iter_mut().find(|l| l.id == top).unwrap();
        l.generator = height_gen(0.8, 0.3, true);
    }
    let dir = std::env::temp_dir().join(format!("texforge_heightblend_{}", std::process::id())).join("p.tfproj");
    save_project(&dir, &engine, &doc, &MeshSource::Builtin("cube".into())).unwrap();
    let loaded = load_project(&dir).unwrap();
    let l = loaded.doc.layers.iter().find(|l| l.id == top).unwrap();
    assert_eq!(l.generator.mode, MaskGenerator::HeightBlend);
    assert_eq!(l.generator.level, 0.8);
    assert_eq!(l.generator.contrast, 0.3);
    assert!(l.generator.invert);
    let _ = std::fs::remove_dir_all(dir.parent().unwrap());
}

#[test]
fn dirt_in_the_joints_smart_material_builds() {
    let sm = builtin().into_iter().find(|m| m.name == "Dirt in the joints").expect("built-in");
    let dirt = sm.layers.iter().find(|l| l.name == "Dirt in the joints").expect("dirt layer");
    assert_eq!(dirt.generator.mode, MaskGenerator::HeightBlend);
    assert!(sm.layers.iter().any(|l| l.name == "Brick relief"));
    println!("smart material layers: {}", sm.layers.len());
}
