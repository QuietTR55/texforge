//! Brush presets, pen pressure, stencils and the clone tool.

use std::path::Path;
use texforge::alpha::Rng;
use texforge::camera::OrbitCamera;
use texforge::document::*;
use texforge::engine::brush::{StencilImage, StencilParams};
use texforge::engine::{Dab, Engine, ViewSettings};
use texforge::mesh::Mesh;
use texforge::presets::*;

const VIEW: u32 = 256;

/// Torus engine with one paint layer and a viewport render to paint through. None without a GPU.
fn setup() -> Option<(Engine, Document, LayerId)> {
    let Ok((device, queue, _)) = texforge::headless_device() else {
        eprintln!("no GPU adapter, skipping");
        return None;
    };
    let mesh = Mesh::load(Path::new("tests/fixtures/torus.obj")).unwrap();
    let mut engine = Engine::new(device, queue, mesh, 256);
    let mut doc = Document::default();
    let layer = doc.new_layer(LayerKind::Paint);
    let id = layer.id;
    engine.add_layer(&layer);
    doc.layers.push(layer);
    doc.selected = Some(id);
    engine.composite(&doc);
    let cam = OrbitCamera { yaw: 0.0, pitch: 0.6, ..OrbitCamera::default() };
    engine.render_viewport(&cam, VIEW, VIEW, &ViewSettings::default());
    Some((engine, doc, id))
}

fn hard_brush() -> Brush {
    Brush { radius: 25.0, hardness: 1.0, flow: 1.0, ..Brush::default() }
}

fn stroke(engine: &mut Engine, id: LayerId, dabs: &[Dab], brush: &Brush, tool: Tool) {
    assert!(engine.begin_stroke(id, PaintTarget::Content));
    engine.stroke_dabs(dabs, brush, tool);
    engine.end_stroke();
}

fn dab(x: f32, y: f32, radius: f32) -> Dab {
    Dab { x, y, radius, strength: 1.0, angle: 0.0 }
}

/// Indices of texels whose alpha exceeds `min`.
fn painted(engine: &Engine, id: LayerId, min: u8) -> Vec<usize> {
    engine.read_layer(id).unwrap().a.chunks(4).enumerate().filter(|(_, c)| c[3] > min).map(|(i, _)| i).collect()
}

fn max_alpha(engine: &Engine, id: LayerId) -> u8 {
    engine.read_layer(id).unwrap().a.chunks(4).map(|c| c[3]).max().unwrap()
}

fn scratch_dir(name: &str) -> std::path::PathBuf {
    let d = Path::new(env!("CARGO_TARGET_TMPDIR")).join(name);
    let _ = std::fs::remove_dir_all(&d);
    d
}

// ---------------------------------------------------------------------------------------------
// Presets

#[test]
fn presets_survive_a_json_round_trip() {
    let dir = scratch_dir("brush_presets");
    let mut brush = Brush { radius: 77.0, hardness: 0.2, flow: 0.35, symmetry: [true, false, true], ..Brush::default() };
    brush.pressure_size = true;
    brush.pressure_min = 0.25;
    brush.pressure_curve = 1.7;
    brush.flow_jitter = 0.4;
    brush.material.color = [0.1, 0.2, 0.3];
    let a = BrushPreset::capture("My brush: 1", &brush, AlphaRef::Builtin("Grunge".into()), Tool::Erase, 12.0);
    let b = BrushPreset::capture("Image one", &brush, AlphaRef::Image("/some/where/stamp.png".into()), Tool::Paint, 0.0);
    save_preset(&dir, &a).unwrap();
    save_preset(&dir, &b).unwrap();
    std::fs::write(dir.join("junk.json"), "not json").unwrap();
    let loaded = load_presets(&dir);
    assert_eq!(loaded.len(), 2, "the broken file is skipped");
    assert_eq!(loaded[0], b);
    assert_eq!(loaded[1], a);
    delete_preset(&dir, "Image one").unwrap();
    assert_eq!(load_presets(&dir), vec![a.clone()]);

    // Applying restores the brush, and a missing file only fails when the alpha is loaded.
    let mut other = Brush::default();
    a.apply_to(&mut other);
    assert_eq!(other, brush);
    assert!(b.alpha.load().is_err());
    assert!(a.alpha.load().unwrap().is_some());
}

#[test]
fn old_brush_files_without_new_fields_still_load() {
    // A preset written before pressure and flow jitter existed.
    let json = r#"{ "name": "Old", "brush": { "radius": 12.0, "hardness": 0.9 } }"#;
    let p: BrushPreset = serde_json::from_str(json).unwrap();
    assert_eq!(p.brush.radius, 12.0);
    assert_eq!(p.brush.flow_jitter, 0.0);
    assert!(!p.brush.pressure_size);
}

#[test]
fn builtin_presets_are_distinct_and_load() {
    let presets = builtin_presets();
    assert_eq!(presets.len(), 8);
    let mut names: Vec<&str> = presets.iter().map(|p| p.name.as_str()).collect();
    names.sort();
    names.dedup();
    assert_eq!(names.len(), 8);
    for p in &presets {
        p.alpha.load().unwrap_or_else(|e| panic!("{}: {e:#}", p.name));
        let json = serde_json::to_string(p).unwrap();
        assert_eq!(&serde_json::from_str::<BrushPreset>(&json).unwrap(), p);
    }
    let mut brush = Brush::default();
    brush.material.color = [0.3, 0.4, 0.5];
    let eraser = presets.iter().find(|p| p.name == "Eraser").unwrap();
    eraser.apply_to(&mut brush);
    assert_eq!(eraser.tool, Some(Tool::Erase));
    assert_eq!(brush.material.color, [0.3, 0.4, 0.5], "built-in presets keep the paint color");
    let bump = presets.iter().find(|p| p.name == "Height bump").unwrap();
    bump.apply_to(&mut brush);
    assert_eq!(brush.material.enabled, [false, false, false, true]);
}

// ---------------------------------------------------------------------------------------------
// Dab shaping

#[test]
fn pressure_maps_through_min_and_curve() {
    let mut b = Brush { pressure_min: 0.2, pressure_curve: 1.0, ..Brush::default() };
    assert_eq!(b.pressure_factor(1.0), 1.0, "a mouse reports full pressure");
    assert!((b.pressure_factor(0.0) - 0.2).abs() < 1e-6);
    assert!((b.pressure_factor(0.5) - 0.6).abs() < 1e-6);
    b.pressure_curve = 2.0;
    assert!(b.pressure_factor(0.5) < 0.6);
}

#[test]
fn pressure_scales_dab_size_and_flow_only_when_enabled() {
    let mut rng = Rng(1);
    let mut b = Brush { flow: 0.8, pressure_min: 0.0, ..Brush::default() };
    let (d, _) = b.make_dab(&mut rng, [10.0, 10.0], 40.0, [1.0, 0.0], 0.25);
    assert_eq!((d.radius, d.strength), (40.0, 0.8), "pressure is ignored until enabled");
    b.pressure_size = true;
    b.pressure_flow = true;
    let (d, _) = b.make_dab(&mut rng, [10.0, 10.0], 40.0, [1.0, 0.0], 0.25);
    assert!((d.radius - 10.0).abs() < 1e-4 && (d.strength - 0.2).abs() < 1e-6, "{d:?}");
    let (d, _) = b.make_dab(&mut rng, [10.0, 10.0], 40.0, [1.0, 0.0], 1.0);
    assert_eq!((d.radius, d.strength), (40.0, 0.8));
}

#[test]
fn spacing_follows_the_jittered_size_and_flow_jitter_varies_strength() {
    let mut rng = Rng(7);
    let b = Brush { spacing: 0.5, size_jitter: 0.8, flow_jitter: 0.9, flow: 1.0, ..Brush::default() };
    let mut seen = Vec::new();
    for _ in 0..50 {
        let (d, step) = b.make_dab(&mut rng, [0.0, 0.0], 50.0, [1.0, 0.0], 1.0);
        assert!((step - (d.radius * 0.5).max(1.0)).abs() < 1e-4, "step {step} for radius {}", d.radius);
        assert!(d.radius <= 50.0 && d.strength <= 1.0 && d.strength >= 0.09);
        seen.push((d.radius, d.strength));
    }
    let (lo, hi) = seen.iter().fold((f32::MAX, 0.0f32), |(l, h), s| (l.min(s.0), h.max(s.0)));
    assert!(hi - lo > 10.0, "sizes should vary: {lo}..{hi}");
    let (lo, hi) = seen.iter().fold((f32::MAX, 0.0f32), |(l, h), s| (l.min(s.1), h.max(s.1)));
    assert!(hi - lo > 0.3, "flow should vary: {lo}..{hi}");
}

#[test]
fn pressure_scales_painted_coverage_on_the_gpu() {
    let Some((mut engine, mut doc, id)) = setup() else { return };
    let mut rng = Rng(3);
    let mut b = hard_brush();
    b.pressure_size = true;
    b.pressure_flow = true;
    b.pressure_min = 0.0;
    let mut paint = |engine: &mut Engine, pressure: f32| {
        let (d, _) = b.make_dab(&mut rng, [128.0, 128.0], 40.0, [1.0, 0.0], pressure);
        stroke(engine, id, &[d], &b, Tool::Paint);
        let n = painted(engine, id, 20).len();
        let a = max_alpha(engine, id);
        assert!(engine.undo(&mut doc));
        (n, a)
    };
    let (full_n, full_a) = paint(&mut engine, 1.0);
    let (light_n, light_a) = paint(&mut engine, 0.4);
    assert!(full_n > 200, "full pressure paints: {full_n}");
    assert!(full_a > 250);
    assert!(light_n < full_n / 2, "light pressure paints a smaller area: {light_n} vs {full_n}");
    assert!((90..115).contains(&light_a), "flow 0.4 gives alpha ~102, got {light_a}");
}

// ---------------------------------------------------------------------------------------------
// Stencil

#[test]
fn stencil_masks_out_part_of_a_stroke() {
    let Some((mut engine, mut doc, id)) = setup() else { return };
    let brush = hard_brush();
    let big = [dab(128.0, 128.0, 60.0)];
    stroke(&mut engine, id, &big, &brush, Tool::Paint);
    let open = painted(&engine, id, 200);
    assert!(engine.undo(&mut doc));
    assert!(open.len() > 400, "baseline stroke: {}", open.len());

    // Left half white, right half black, centered on the dab: only the left half paints.
    let img = StencilImage::from_pixels("half", 2, 1, vec![255, 0]);
    engine.set_stencil(Some(&img));
    let params = StencilParams { center: [128.0, 128.0], size: [120.0, 120.0], ..StencilParams::default() };
    engine.set_stencil_params(Some(params));
    stroke(&mut engine, id, &big, &brush, Tool::Paint);
    let half = painted(&engine, id, 200);
    assert!(engine.undo(&mut doc));
    assert!(!half.is_empty());
    assert!(half.len() < open.len() * 7 / 10 && half.len() > open.len() / 5, "left half only: {} of {}", half.len(), open.len());
    assert!(half.iter().all(|i| open.contains(i)), "the stencil only removes paint");

    // Inverted: the other half.
    engine.set_stencil_params(Some(StencilParams { invert: true, ..params }));
    stroke(&mut engine, id, &big, &brush, Tool::Paint);
    let other = painted(&engine, id, 200);
    assert!(engine.undo(&mut doc));
    assert!(!other.is_empty() && other.iter().all(|i| !half.contains(i)), "inverted stencil paints the other side");

    // Tiling repeats it: a 30 px tile (15 white, 15 black) covers the whole dab with stripes.
    engine.set_stencil_params(Some(StencilParams { size: [30.0, 30.0], tile: true, ..params }));
    stroke(&mut engine, id, &big, &brush, Tool::Paint);
    let tiled = painted(&engine, id, 200);
    assert!(engine.undo(&mut doc));
    assert!(tiled.len() < open.len() * 7 / 10 && tiled.len() > open.len() / 5, "tiled stripes: {} of {}", tiled.len(), open.len());
    assert_ne!(tiled, half);

    // Switching it off (or removing the image) restores the full stroke.
    engine.set_stencil_params(None);
    stroke(&mut engine, id, &big, &brush, Tool::Paint);
    assert_eq!(painted(&engine, id, 200), open);
    assert!(engine.undo(&mut doc));
    engine.set_stencil_params(Some(params));
    engine.set_stencil(None);
    assert!(!engine.has_stencil());
    stroke(&mut engine, id, &big, &brush, Tool::Paint);
    assert_eq!(painted(&engine, id, 200), open);
}

// ---------------------------------------------------------------------------------------------
// Clone

fn texel_color(engine: &Engine, id: LayerId, i: usize) -> [u8; 4] {
    let a = engine.read_layer(id).unwrap().a;
    [a[i * 4], a[i * 4 + 1], a[i * 4 + 2], a[i * 4 + 3]]
}

#[test]
fn clone_copies_source_pixels_and_can_be_undone() {
    let Some((mut engine, mut doc, id)) = setup() else { return };
    // Paint the source in pure green, then clone it elsewhere with a *red* brush.
    let mut green = hard_brush();
    green.material.color = [0.0, 1.0, 0.0];
    let src = (110.0, 150.0);
    stroke(&mut engine, id, &[dab(src.0, src.1, 22.0)], &green, Tool::Paint);
    let source_texels = painted(&engine, id, 200);
    assert!(source_texels.len() > 100, "source: {}", source_texels.len());

    let mut red = hard_brush();
    red.material.color = [1.0, 0.0, 0.0];
    let dst = (150.0, 100.0);
    engine.set_clone_offset(Some([src.0 - dst.0, src.1 - dst.1]));
    stroke(&mut engine, id, &[dab(dst.0, dst.1, 22.0)], &red, Tool::Clone);
    let after = painted(&engine, id, 200);
    let new: Vec<usize> = after.iter().copied().filter(|i| !source_texels.contains(i)).collect();
    assert!(new.len() > 50, "clone painted {} new texels", new.len());
    assert!(source_texels.iter().all(|i| after.contains(i)), "the source is untouched");
    // Every new texel carries the source's green, none the brush's red.
    let a = engine.read_layer(id).unwrap().a;
    for &i in &new {
        let c = &a[i * 4..i * 4 + 4];
        assert!(c[1] > 200 && c[0] < 40, "texel {i} is {c:?}, expected the source's green");
    }

    // Undo restores the layer exactly.
    assert!(engine.undo(&mut doc));
    assert_eq!(painted(&engine, id, 200), source_texels);
    assert!(texel_color(&engine, id, source_texels[0])[3] > 200);
    assert!(engine.redo(&mut doc));
    assert_eq!(painted(&engine, id, 200), after);
}

#[test]
fn clone_without_a_source_or_on_a_mask_does_nothing() {
    let Some((mut engine, _doc, id)) = setup() else { return };
    let brush = hard_brush();
    stroke(&mut engine, id, &[dab(110.0, 150.0, 22.0)], &brush, Tool::Paint);
    let before = painted(&engine, id, 0);
    engine.set_clone_offset(None);
    stroke(&mut engine, id, &[dab(150.0, 100.0, 22.0)], &brush, Tool::Clone);
    assert_eq!(painted(&engine, id, 0), before, "no source set");
    engine.set_clone_offset(Some([-40.0, 50.0]));
    assert!(engine.begin_stroke(id, PaintTarget::Mask));
    engine.stroke_dabs(&[dab(150.0, 100.0, 22.0)], &brush, Tool::Clone);
    engine.end_stroke();
    assert_eq!(painted(&engine, id, 0), before, "clone doesn't touch masks");
}
