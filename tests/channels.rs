//! Emissive and opacity channels: data-model side (serde compatibility, view modes) and the GPU
//! path (strokes, fills, layer operations, the viewport). Smart materials and project/export
//! paths are covered elsewhere.
use std::path::Path;
use texforge::camera::OrbitCamera;
use texforge::document::*;
use texforge::engine::brush::clone_offset_uv_for_stroke;
use texforge::engine::{BackgroundMode, Dab, Engine, OpacityMode, UvView, ViewSettings};
use texforge::mesh::Mesh;

const RES: u32 = 256;
const SIZE: u32 = 160;

#[test]
fn material_json_without_ext_fields_loads_with_defaults() {
    // A Material as older projects wrote it: no emissive / opacity / enabled_ext.
    let old = r#"{"color":[0.1,0.2,0.3],"roughness":0.7,"metallic":1.0,"height":0.25,"enabled":[true,false,true,false]}"#;
    let m: Material = serde_json::from_str(old).unwrap();
    assert_eq!(m.color, [0.1, 0.2, 0.3]);
    assert_eq!(m.roughness, 0.7);
    assert_eq!(m.enabled, [true, false, true, false]);
    assert_eq!(m.emissive, [0.0; 3]);
    assert_eq!(m.opacity, 1.0);
    assert_eq!(m.enabled_ext, [false, false]);
}

#[test]
fn material_ext_fields_round_trip() {
    let m = Material { emissive: [1.0, 0.25, 0.0], opacity: 0.3, enabled_ext: [true, true], ..Material::default() };
    let json = serde_json::to_string(&m).unwrap();
    let back: Material = serde_json::from_str(&json).unwrap();
    assert_eq!(back, m);
}

#[test]
fn fill_layer_with_ext_material_survives_layer_json() {
    let mut doc = Document::default();
    let mut layer = doc.new_layer(LayerKind::Fill);
    layer.fill.emissive = [0.5, 0.5, 0.0];
    layer.fill.opacity = 0.3;
    layer.fill.enabled_ext = [true, true];
    let json = serde_json::to_string(&layer).unwrap();
    let back: Layer = serde_json::from_str(&json).unwrap();
    assert_eq!(back.fill.emissive, [0.5, 0.5, 0.0]);
    assert_eq!(back.fill.opacity, 0.3);
    assert_eq!(back.fill.enabled_ext, [true, true]);
}

#[test]
fn view_modes_list_emissive_and_opacity() {
    assert!(ViewMode::ALL.contains(&ViewMode::Emissive));
    assert!(ViewMode::ALL.contains(&ViewMode::Opacity));
    assert_eq!(ViewMode::Emissive.index(), 9);
    assert_eq!(ViewMode::Emissive.label(), "Emissive");
    assert_eq!(ViewMode::Opacity.index(), 10);
}

// ---- GPU path ---------------------------------------------------------------------------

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

/// A brush that writes emissive (and not opacity).
fn emissive_brush(rgb: [f32; 3]) -> Brush {
    let mut b = Brush { radius: 10.0, hardness: 1.0, flow: 1.0, ..Default::default() };
    b.material.emissive = rgb;
    b.material.enabled_ext = [true, false];
    b
}

fn plain_brush() -> Brush {
    Brush { radius: 10.0, hardness: 1.0, flow: 1.0, ..Default::default() }
}

fn dab_at_uv(view: &UvView, uv: [f32; 2], radius_texels: f32) -> Dab {
    let p = view.uv_to_px(uv);
    Dab { x: p[0], y: p[1], radius: radius_texels * view.texel_px(RES), strength: 1.0, angle: 0.0 }
}

/// One 2D-view stroke at `uv` with `brush` and `tool`.
fn stroke(engine: &mut Engine, id: LayerId, uv: [f32; 2], brush: &Brush, tool: Tool) {
    let view = square_view();
    assert!(engine.begin_stroke_uv(id, PaintTarget::Content, &view));
    engine.stroke_dabs(&[dab_at_uv(&view, uv, 8.0)], brush, tool);
    engine.end_stroke();
}

/// Emissive rgb and opacity at a UV, after compositing `doc`.
fn ext_at(engine: &mut Engine, doc: &Document, uv: [f32; 2]) -> ([f32; 3], f32) {
    engine.composite(doc);
    engine.sample_material_ext(uv)
}

/// The emissive texel (rgba8) at the center of a layer.
fn center_e(engine: &Engine, id: LayerId) -> [u8; 4] {
    let px = engine.read_layer(id).unwrap();
    let i = ((RES / 2) * RES + RES / 2) as usize * 4;
    [px.e[i], px.e[i + 1], px.e[i + 2], px.e[i + 3]]
}

#[test]
fn emissive_stroke_composites_and_undo_redo_restores_it() {
    let Some((mut engine, mut doc, id)) = setup() else { return };
    stroke(&mut engine, id, [0.5, 0.5], &emissive_brush([1.0, 0.0, 0.0]), Tool::Paint);

    let (c, o) = ext_at(&mut engine, &doc, [0.5, 0.5]);
    assert!(c[0] > 0.9 && c[1] < 0.05 && c[2] < 0.05, "emissive red in the stroke: {c:?}");
    assert!((o - 1.0).abs() < 0.01, "opacity stays 1 where nothing sets it: {o}");
    let (c, _) = ext_at(&mut engine, &doc, [0.1, 0.9]);
    assert!(c.iter().all(|v| *v < 0.01), "black outside the stroke: {c:?}");

    assert!(engine.undo(&mut doc));
    let (c, _) = ext_at(&mut engine, &doc, [0.5, 0.5]);
    assert!(c.iter().all(|v| *v < 0.01), "undo removes the emissive: {c:?}");

    assert!(engine.redo(&mut doc));
    let (c, _) = ext_at(&mut engine, &doc, [0.5, 0.5]);
    assert!(c[0] > 0.9 && c[1] < 0.05, "redo brings it back: {c:?}");
}

#[test]
fn fill_opacity_applies_only_when_enabled() {
    let Some((mut engine, mut doc, _)) = setup() else { return };
    let mut layer = doc.new_layer(LayerKind::Fill);
    layer.fill = Material {
        color: [0.5, 0.5, 0.5],
        enabled: [true, false, false, false],
        opacity: 0.3,
        enabled_ext: [false, true],
        ..Default::default()
    };
    let fid = layer.id;
    engine.add_layer(&layer);
    doc.layers.push(layer);
    let (_, o) = ext_at(&mut engine, &doc, [0.5, 0.5]);
    assert!((o - 0.3).abs() < 0.01, "enabled fill sets opacity 0.3: {o}");

    let idx = doc.index_of(fid).unwrap();
    doc.layers[idx].fill.enabled_ext = [false, false];
    let (_, o) = ext_at(&mut engine, &doc, [0.5, 0.5]);
    assert!((o - 1.0).abs() < 0.01, "disabled fill leaves opacity at 1: {o}");
}

#[test]
fn erase_clears_emissive_coverage() {
    let Some((mut engine, doc, id)) = setup() else { return };
    stroke(&mut engine, id, [0.5, 0.5], &emissive_brush([1.0, 1.0, 0.0]), Tool::Paint);
    assert!(center_e(&engine, id)[3] > 200, "painted");
    stroke(&mut engine, id, [0.5, 0.5], &plain_brush(), Tool::Erase);
    assert_eq!(center_e(&engine, id)[3], 0, "erase cleared the emissive coverage");
    let (c, _) = ext_at(&mut engine, &doc, [0.5, 0.5]);
    assert!(c.iter().all(|v| *v < 0.01), "composite shows no emissive after erase: {c:?}");
}

#[test]
fn duplicate_and_merge_down_carry_emissive() {
    let Some((mut engine, mut doc, id)) = setup() else { return };
    stroke(&mut engine, id, [0.5, 0.5], &emissive_brush([1.0, 0.0, 0.0]), Tool::Paint);

    let dup = doc.new_layer(LayerKind::Paint);
    let dup_id = dup.id;
    engine.duplicate_layer(id, &dup);
    doc.layers.push(dup);
    let e = center_e(&engine, dup_id);
    assert!(e[0] > 250 && e[3] > 250, "duplicate keeps the emissive: {e:?}");

    // Merge an empty paint layer above the painted one: the red survives the merge.
    let upper = doc.new_layer(LayerKind::Paint);
    let upper_id = upper.id;
    engine.add_layer(&upper);
    doc.layers.push(upper);
    assert!(Engine::can_merge_down(&doc, upper_id));
    let merged = engine.merge_down(&mut doc, upper_id).expect("merged");
    let e = center_e(&engine, merged);
    assert!(e[0] > 250 && e[3] > 250, "merge keeps the emissive: {e:?}");
}

#[test]
fn folder_composite_carries_emissive() {
    let Some((mut engine, mut doc, id)) = setup() else { return };
    stroke(&mut engine, id, [0.5, 0.5], &emissive_brush([0.0, 1.0, 0.0]), Tool::Paint);
    let folder = doc.new_layer(LayerKind::Folder);
    let fid = folder.id;
    engine.add_layer(&folder);
    doc.layers.insert(0, folder);
    let idx = doc.index_of(id).unwrap();
    doc.layers[idx].parent = Some(fid);

    let (c, _) = ext_at(&mut engine, &doc, [0.5, 0.5]);
    assert!(c[1] > 0.9 && c[0] < 0.05, "the folder's member emits green: {c:?}");
}

#[test]
fn set_resolution_resamples_emissive() {
    let Some((mut engine, doc, id)) = setup() else { return };
    stroke(&mut engine, id, [0.5, 0.5], &emissive_brush([1.0, 0.0, 0.0]), Tool::Paint);
    engine.set_resolution(128);
    let (c, _) = ext_at(&mut engine, &doc, [0.5, 0.5]);
    assert!(c[0] > 0.9 && c[1] < 0.05, "emissive survives the resolution change: {c:?}");
}

#[test]
fn smudge_blur_and_clone_keep_emissive_where_untouched() {
    let Some((mut engine, doc, id)) = setup() else { return };
    stroke(&mut engine, id, [0.2, 0.2], &emissive_brush([1.0, 0.0, 0.0]), Tool::Paint);

    // Smudge and blur far from the emissive stroke, with motion so the smudge has work to do.
    let view = square_view();
    for tool in [Tool::Smudge, Tool::Blur] {
        assert!(engine.begin_stroke_uv(id, PaintTarget::Content, &view));
        let dabs = [dab_at_uv(&view, [0.8, 0.8], 8.0), dab_at_uv(&view, [0.82, 0.8], 8.0)];
        engine.stroke_dabs(&dabs, &plain_brush(), tool);
        engine.end_stroke();
    }
    let (c, _) = ext_at(&mut engine, &doc, [0.2, 0.2]);
    assert!(c[0] > 0.9 && c[1] < 0.05, "smudge and blur leave the far emissive alone: {c:?}");

    // Clone the emissive stroke onto a second spot: the copy carries the emissive too.
    engine.set_clone_offset_uv(Some(clone_offset_uv_for_stroke([0.2, 0.2], [0.6, 0.6], None, false)));
    stroke(&mut engine, id, [0.6, 0.6], &emissive_brush([1.0, 0.0, 0.0]), Tool::Clone);
    engine.set_clone_offset_uv(None);
    let (c, _) = ext_at(&mut engine, &doc, [0.6, 0.6]);
    assert!(c[0] > 0.9, "the clone copied the emissive: {c:?}");
    let (c, _) = ext_at(&mut engine, &doc, [0.2, 0.2]);
    assert!(c[0] > 0.9, "the clone source keeps its emissive: {c:?}");
}

// ---- Viewport ---------------------------------------------------------------------------

fn render(engine: &mut Engine, cam: &OrbitCamera, settings: &ViewSettings) -> Vec<u8> {
    engine.render_viewport(cam, SIZE, SIZE, settings);
    engine.read_viewport().expect("viewport rendered").2
}

fn mean(px: &[u8]) -> f32 {
    px.chunks(4).map(|c| c[0] as f32 + c[1] as f32 + c[2] as f32).sum::<f32>() / (px.len() / 4) as f32 / 3.0
}

/// Pixels whose color differs by more than a few levels.
fn differing(a: &[u8], b: &[u8]) -> usize {
    a.chunks(4).zip(b.chunks(4)).filter(|(p, q)| (0..3).any(|i| p[i].abs_diff(q[i]) > 3)).count()
}

/// Engine on the torus with one fill layer built by `f`, composited, or None without a GPU.
fn viewport_with_fill(f: impl Fn(&mut Material)) -> Option<(Engine, Document)> {
    let Ok((device, queue, _)) = texforge::headless_device() else {
        eprintln!("no GPU adapter, skipping");
        return None;
    };
    let mesh = Mesh::load(Path::new("tests/fixtures/torus.obj")).unwrap();
    let mut engine = Engine::new(device, queue, mesh, 128);
    let mut doc = Document::default();
    let mut layer = doc.new_layer(LayerKind::Fill);
    layer.fill = Material { color: [0.2, 0.2, 0.2], enabled: [true, false, false, false], ..Default::default() };
    f(&mut layer.fill);
    engine.add_layer(&layer);
    doc.layers.push(layer);
    engine.composite(&doc);
    Some((engine, doc))
}

#[test]
fn emissive_fill_is_brighter_in_the_viewport() {
    let cam = OrbitCamera::default();
    let Some((mut engine, _)) = viewport_with_fill(|_| {}) else { return };
    let base = render(&mut engine, &cam, &ViewSettings::default());

    let Some((mut engine, _)) = viewport_with_fill(|m| {
        m.emissive = [1.0, 0.5, 0.0];
        m.enabled_ext = [true, false];
    }) else {
        return;
    };
    let lit = render(&mut engine, &cam, &ViewSettings::default());
    assert!(differing(&base, &lit) > 300, "the emissive changes the mesh pixels");
    assert!(mean(&lit) > mean(&base) + 1.0, "emissive is added light: {} vs {}", mean(&lit), mean(&base));
}

#[test]
fn zero_opacity_is_cut_out_and_the_background_shows_through() {
    let cam = OrbitCamera::default();
    let settings = ViewSettings { background: BackgroundMode::Color, bg_color: [0.2, 0.4, 0.6], ..Default::default() };
    let Some((mut engine, _)) = viewport_with_fill(|m| {
        m.opacity = 0.0;
        m.enabled_ext = [false, true];
    }) else {
        return;
    };
    let cut = render(&mut engine, &cam, &settings);
    let ignored = render(&mut engine, &cam, &ViewSettings { opacity_mode: OpacityMode::Ignore, ..settings });

    // Cut out: no pixel leaves the plain background, so the mesh is gone entirely.
    let bg = [cut[0], cut[1], cut[2]];
    let off_bg = |px: &[u8]| px.chunks(4).filter(|p| (0..3).any(|i| p[i].abs_diff(bg[i]) > 3)).count();
    assert_eq!(off_bg(&cut), 0, "cut out: only the background shows");
    // Ignored: the mesh is drawn over the background.
    assert!(off_bg(&ignored) > 1000, "ignoring opacity draws the mesh: {}", off_bg(&ignored));
}
