//! Procedural patterns as layer masks (`MaskGenerator::Pattern`): the primary generator and
//! mask-stack entries, the reworked built-in smart materials, and old project files.

use std::path::{Path, PathBuf};
use texforge::camera::OrbitCamera;
use texforge::document::*;
use texforge::engine::bake::BakeSettings;
use texforge::engine::{Engine, ViewSettings};
use texforge::mesh::Mesh;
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

/// A flat fill layer of `color`, added to the engine and the document.
fn add_fill(engine: &mut Engine, doc: &mut Document, color: [f32; 3]) -> LayerId {
    let mut l = doc.new_layer(LayerKind::Fill);
    l.fill = Material { color, enabled: [true, false, false, false], ..Default::default() };
    engine.add_layer(&l);
    let id = l.id;
    doc.layers.push(l);
    id
}

/// The composited base color of every texel as (rgb, covered), row-major.
fn composite_rgb(engine: &mut Engine, doc: &Document) -> Vec<([f32; 3], bool)> {
    engine.composite(doc);
    let (a, _) = engine.read_material();
    a.chunks(4).map(|c| ([c[0].to_f32(), c[1].to_f32(), c[2].to_f32()], c[3].to_f32() > 0.5)).collect()
}

/// The fraction of covered texels whose red channel is high (the top layer's color is red,
/// the base is grey). Returns (fraction, covered count).
fn red_fraction(px: &[([f32; 3], bool)]) -> (f32, usize) {
    let covered: Vec<_> = px.iter().filter(|(_, c)| *c).collect();
    let red = covered.iter().filter(|(c, _)| c[0] > 0.5).count();
    (red as f32 / covered.len().max(1) as f32, covered.len())
}

/// A red layer over a grey base, masked by `pattern` (the top layer's generator).
fn masked_top(engine: &mut Engine, gen: GeneratorParams, world: WorldGenParams) -> Vec<([f32; 3], bool)> {
    let mut doc = Document::default();
    add_fill(engine, &mut doc, [0.2, 0.2, 0.2]);
    let top = add_fill(engine, &mut doc, [0.9, 0.1, 0.1]);
    let l = doc.layers.iter_mut().find(|l| l.id == top).unwrap();
    l.generator = gen;
    l.world = world;
    composite_rgb(engine, &doc)
}

fn pattern_gen(invert: bool) -> GeneratorParams {
    GeneratorParams { mode: MaskGenerator::Pattern, level: 0.5, contrast: 0.9, noise_scale: 6.0, noise_amount: 0.0, invert }
}

fn pattern_world(kind: ProceduralKind, scale: f32, uv: bool) -> WorldGenParams {
    WorldGenParams { pattern: kind, pattern_scale: scale, pattern_uv: uv, ..Default::default() }
}

#[test]
fn pattern_mode_is_appended_and_labelled() {
    // Later generators are appended after Pattern.
    assert!(MaskGenerator::ALL.len() >= 14);
    assert_eq!(MaskGenerator::ALL[13], MaskGenerator::Pattern);
    assert_eq!(MaskGenerator::Pattern.index(), 13);
    assert_eq!(MaskGenerator::Anchor.index(), 12);
    assert!(!MaskGenerator::Pattern.label().is_empty());
}

#[test]
fn pattern_mask_splits_two_materials() {
    let Some(mut engine) = make_engine() else { return };
    for kind in [ProceduralKind::Checker, ProceduralKind::Stripes] {
        for uv in [true, false] {
            let px = masked_top(&mut engine, pattern_gen(false), pattern_world(kind, 4.0, uv));
            let (frac, covered) = red_fraction(&px);
            eprintln!("{kind:?} uv={uv}: red {frac:.3} of {covered} covered texels");
            assert!(covered > 0, "no covered texels");
            assert!((0.2..0.8).contains(&frac), "{kind:?} uv={uv}: red fraction {frac}");
            let inv = masked_top(&mut engine, pattern_gen(true), pattern_world(kind, 4.0, uv));
            let (inv_frac, _) = red_fraction(&inv);
            assert!((frac + inv_frac - 1.0).abs() < 0.1, "{kind:?} uv={uv}: invert did not flip ({frac} vs {inv_frac})");
        }
    }
}

#[test]
fn checker_uv_is_half_and_half() {
    let Some(mut engine) = make_engine() else { return };
    let px = masked_top(&mut engine, pattern_gen(false), pattern_world(ProceduralKind::Checker, 4.0, true));
    let (frac, _) = red_fraction(&px);
    eprintln!("checker UV red fraction {frac:.3}");
    assert!((0.4..=0.6).contains(&frac), "checker should take about half the texels, got {frac}");
}

#[test]
fn pattern_stack_entry_restricts_primary() {
    let Some(mut engine) = make_engine() else { return };
    let top_gen = GeneratorParams { mode: MaskGenerator::Top, ..pattern_gen(false) };
    let top_only = masked_top(&mut engine, top_gen, WorldGenParams::default());
    let (top_frac, _) = red_fraction(&top_only);

    let mut doc = Document::default();
    add_fill(&mut engine, &mut doc, [0.2, 0.2, 0.2]);
    let top = add_fill(&mut engine, &mut doc, [0.9, 0.1, 0.1]);
    let l = doc.layers.iter_mut().find(|l| l.id == top).unwrap();
    l.generator = top_gen;
    l.mask_stack.push(MaskEffect {
        generator: pattern_gen(false),
        world: pattern_world(ProceduralKind::Stripes, 4.0, true),
        op: MaskOp::Multiply,
        opacity: 1.0,
        enabled: true,
    });
    let stacked = composite_rgb(&mut engine, &doc);
    let (frac, _) = red_fraction(&stacked);
    eprintln!("top only {top_frac:.3}, top x stripes {frac:.3}");
    assert!(top_frac > 0.05, "the Top generator should cover some texels");
    assert!(frac > 0.0, "the stack entry must not remove everything");
    assert!(frac < top_frac * 0.7, "Multiply with a pattern should restrict the top effect ({frac} vs {top_frac})");
}

/// Covered texels classified as rust (red well above blue) and as iron (neutral grey).
fn rust_and_iron(px: &[([f32; 3], bool)]) -> (f32, f32, usize) {
    let covered: Vec<_> = px.iter().filter(|(_, c)| *c).collect();
    let n = covered.len().max(1) as f32;
    let rust = covered.iter().filter(|(c, _)| c[0] - c[2] > 0.1).count() as f32;
    let iron = covered.iter().filter(|(c, _)| (c[0] - c[2]).abs() < 0.04 && c[0] > 0.1).count() as f32;
    (rust / n, iron / n, covered.len())
}

#[test]
fn leaking_rust_shows_iron_and_rust() {
    let Some(mut engine) = make_engine() else { return };
    let sm = builtin().into_iter().find(|m| m.name == "Leaking rust").expect("built-in");
    let mut doc = Document::default();
    sm.apply(&mut engine, &mut doc).unwrap();
    let px = composite_rgb(&mut engine, &doc);
    let (rust, iron, covered) = rust_and_iron(&px);
    eprintln!("Leaking rust: rust {rust:.3}, iron {iron:.3} of {covered} covered texels");
    assert!(rust > 0.15, "rust share {rust}");
    assert!(iron > 0.15, "iron share {iron}");
}

#[test]
fn old_project_json_loads_without_pattern_fields() {
    let mut layer = Document::default().new_layer(LayerKind::Fill);
    layer.generator = GeneratorParams::default();
    let mut v = serde_json::to_value(&layer).unwrap();
    // An older file: the world parameters have no pattern fields (or no world block at all).
    let world = v.get_mut("world").and_then(|w| w.as_object_mut()).expect("world block");
    for k in ["pattern", "pattern_scale", "pattern_uv"] {
        world.remove(k);
    }
    let back: Layer = serde_json::from_value(v.clone()).unwrap();
    assert_eq!(back.generator.mode, MaskGenerator::None);
    assert_eq!(back.world.pattern_scale, WorldGenParams::default().pattern_scale);
    v.as_object_mut().unwrap().remove("world");
    let bare: Layer = serde_json::from_value(v).unwrap();
    assert_eq!(bare.generator.mode, MaskGenerator::None);
    assert_eq!(bare.world.pattern, WorldGenParams::default().pattern);
}

/// Renders the three reworked smart materials on a rounded cube, only when
/// `TEXFORGE_RENDER_DIR` names a directory (for a visual check).
#[test]
fn renders_reworked_smart_materials() {
    let Some(dir) = std::env::var_os("TEXFORGE_RENDER_DIR").map(PathBuf::from) else { return };
    let Ok((device, queue, _)) = texforge::headless_device() else {
        eprintln!("no GPU adapter, skipping");
        return;
    };
    std::fs::create_dir_all(&dir).unwrap();
    let mut engine = Engine::new(device, queue, Mesh::rounded_cube(64, 0.12), 1024);
    engine.bake_blocking(BakeSettings::default());
    let cam = OrbitCamera::default();
    for name in ["Leaking rust", "Old bricks", "Ceramic tiles", "Dirt in the joints"] {
        let sm = builtin().into_iter().find(|m| m.name == name).expect("built-in");
        let mut doc = Document::default();
        sm.apply(&mut engine, &mut doc).unwrap();
        engine.composite(&doc);
        engine.render_viewport(&cam, 512, 512, &ViewSettings::default());
        let (w, h, px) = engine.read_viewport().expect("viewport");
        let file = dir.join(format!("{}.png", name.to_lowercase().replace(' ', "_")));
        image::RgbaImage::from_raw(w, h, px).unwrap().save(&file).unwrap();
        eprintln!("rendered {}", file.display());
    }
}
