//! Smart masks: save/load, anchors stripped, apply as one undo step, locked layers refused,
//! every built-in producing a partial mask on the rounded cube, and old library folders.

use texforge::document::*;
use texforge::engine::bake::BakeSettings;
use texforge::camera::OrbitCamera;
use texforge::engine::{Engine, ViewSettings};
use texforge::mesh::Mesh;
use texforge::smart_mask::{self, SmartMask};

fn gpu() -> Option<(texforge::wgpu::Device, texforge::wgpu::Queue)> {
    match texforge::headless_device() {
        Ok((d, q, _)) => Some((d, q)),
        Err(_) => {
            eprintln!("no GPU adapter, skipping");
            None
        }
    }
}

fn scratch(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("texforge-smartmask-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// A fill layer with a Cavity generator, an anchor reference and a two-entry mask stack.
fn masked_layer(doc: &mut Document) -> Layer {
    let anchor = doc.new_layer(LayerKind::Paint).id;
    let mut l = doc.new_layer(LayerKind::Fill);
    l.generator = GeneratorParams { mode: MaskGenerator::Cavity, level: 0.4, ..GeneratorParams::default() };
    l.world.anchor_layer = Some(anchor);
    l.color_select.colors = vec![[0.2, 0.4, 0.6]];
    let mut e = MaskEffect::default();
    e.world.anchor_layer = Some(anchor);
    l.mask_stack = vec![e, MaskEffect { op: MaskOp::Add, ..MaskEffect::default() }];
    l
}

#[test]
fn save_load_round_trip_keeps_the_setup() {
    let mut doc = Document::default();
    let layer = masked_layer(&mut doc);
    let sm = SmartMask::from_layer(&layer, "Round trip").unwrap();
    let path = scratch("roundtrip").join("rt.tfmask");
    sm.save(&path).unwrap();
    let back = SmartMask::load(&path).unwrap();
    assert_eq!(back, sm);
    assert_eq!(back.generator.mode, MaskGenerator::Cavity);
    assert_eq!(back.mask_stack.len(), 2);
    assert_eq!(back.color_select.colors, vec![[0.2, 0.4, 0.6]]);
    eprintln!("round trip ok: {} ({} stack entries)", back.name, back.mask_stack.len());
}

#[test]
fn anchors_are_stripped_on_save() {
    let mut doc = Document::default();
    let layer = masked_layer(&mut doc);
    assert!(layer.world.anchor_layer.is_some());
    let sm = SmartMask::from_layer(&layer, "Anchors").unwrap();
    assert_eq!(sm.world.anchor_layer, None);
    assert!(sm.mask_stack.iter().all(|e| e.world.anchor_layer.is_none()));
    let json = serde_json::to_string(&sm).unwrap();
    assert!(!json.contains("anchor_layer\":{") && !json.contains("anchor_layer\":\""), "{json}");
    // A layer without any generator has nothing to save.
    let plain = doc.new_layer(LayerKind::Fill);
    assert!(SmartMask::from_layer(&plain, "Empty").is_err());
}

#[test]
fn apply_replaces_the_setup_and_undo_restores_it() {
    let Some((device, queue)) = gpu() else { return };
    let mut engine = Engine::new(device, queue, Mesh::rounded_cube(32, 0.12), 128);
    let mut doc = Document::default();
    let layer = masked_layer(&mut doc);
    let id = layer.id;
    engine.add_layer(&layer);
    doc.layers.push(layer);
    doc.selected = Some(id);

    let sm = builtin("Edge wear (chipped)");
    sm.apply(&mut engine, &mut doc, id).unwrap();
    let l = doc.layer(id).unwrap();
    assert_eq!(l.generator.mode, MaskGenerator::Edges);
    assert_eq!(l.mask_stack.len(), sm.mask_stack.len());
    assert!(l.world.anchor_layer.is_none());
    assert!(l.color_select.colors.is_empty(), "the mask's color selection (none) replaces the layer's");
    let (undo_len, _) = engine.undo_len();
    assert!(undo_len >= 1);

    assert!(engine.undo(&mut doc), "apply must be undoable");
    let l = doc.layer(id).unwrap();
    assert_eq!(l.generator.mode, MaskGenerator::Cavity, "undo restores the previous generator");
    assert_eq!(l.mask_stack.len(), 2, "undo restores the previous stack");
    assert!(l.world.anchor_layer.is_some(), "undo restores the anchor reference");
    eprintln!("apply + undo ok");

    // Paint layers and locked layers are refused, and nothing changes.
    let mut paint = doc.new_layer(LayerKind::Paint);
    paint.name = "Paint".into();
    engine.add_layer(&paint);
    let pid = paint.id;
    doc.layers.push(paint);
    assert!(sm.apply(&mut engine, &mut doc, pid).is_err());
    doc.layer_mut(id).unwrap().locked = true;
    engine.sync_locks(&doc);
    let before = doc.layer(id).unwrap().generator;
    assert!(sm.apply(&mut engine, &mut doc, id).is_err(), "locked layers are refused");
    assert_eq!(doc.layer(id).unwrap().generator, before);
    eprintln!("paint and locked refusal ok");
}

/// Texels of a `res`² grid whose centers lie inside some UV island (the denominator for
/// coverage: texels outside every island are never painted or masked).
fn island_texels(mesh: &Mesh, res: u32) -> Vec<bool> {
    let mut inside = vec![false; (res * res) as usize];
    for f in 0..mesh.indices.len() / 3 {
        texforge::uv_stats::raster_triangle(texforge::uv_stats::face_uv(mesh, f), res, |x, y| {
            inside[(y * res + x) as usize] = true;
        });
    }
    inside
}

#[test]
fn every_builtin_makes_a_partial_mask_on_the_rounded_cube() {
    let Some((device, queue)) = gpu() else { return };
    let res = 256;
    let mesh = Mesh::rounded_cube(64, 0.12);
    let inside = island_texels(&mesh, res);
    let islands = inside.iter().filter(|&&b| b).count();
    assert!(islands > (res * res / 4) as usize, "the UVs must cover the texture: {islands} texels");
    let mut engine = Engine::new(device, queue, mesh, res);
    engine.bake_blocking(BakeSettings { samples: 128, depth_size: 512, ..BakeSettings::default() });
    let builtins = smart_mask::builtin();
    assert!(builtins.len() >= 8);
    // Cavity dirt needs concave areas, which the rounded cube doesn't have: it is checked on
    // a floor-and-wall corner below.
    for sm in builtins.iter().filter(|m| m.name != "Cavity dirt") {
        engine.clear_all_layers();
        let mut doc = Document::default();
        let layer = doc.new_layer(LayerKind::Fill);
        let id = layer.id;
        engine.add_layer(&layer);
        doc.layers.push(layer);
        doc.selected = Some(id);
        sm.apply(&mut engine, &mut doc, id).unwrap();
        engine.composite(&doc);
        assert!(engine.bake_generators(&mut doc, id), "{}: nothing baked", sm.name);
        let mask = engine.read_layer(id).unwrap().mask;
        let on = mask.iter().zip(&inside).filter(|(&v, &i)| i && v >= 128).count() as f64 / islands as f64;
        eprintln!("{:<26} coverage {:5.1}% of island texels", sm.name, on * 100.0);
        assert!((0.02..=0.98).contains(&on), "{}: coverage {on:.3} outside 2..98%", sm.name);
    }
}

#[test]
fn cavity_dirt_finds_the_inside_corner() {
    let Some((device, queue)) = gpu() else { return };
    let res = 256;
    // A floor meeting a wall: the corner between them is occluded, the open floor isn't.
    let mesh = Mesh::load(std::path::Path::new("tests/fixtures/corner.obj")).unwrap();
    let inside = island_texels(&mesh, res);
    let islands = inside.iter().filter(|&&b| b).count();
    let mut engine = Engine::new(device, queue, mesh, res);
    engine.bake_blocking(BakeSettings { samples: 128, depth_size: 512, ..BakeSettings::default() });
    let sm = smart_mask::builtin().into_iter().find(|m| m.name == "Cavity dirt").unwrap();
    let mut doc = Document::default();
    let layer = doc.new_layer(LayerKind::Fill);
    let id = layer.id;
    engine.add_layer(&layer);
    doc.layers.push(layer);
    doc.selected = Some(id);
    sm.apply(&mut engine, &mut doc, id).unwrap();
    engine.composite(&doc);
    assert!(engine.bake_generators(&mut doc, id));
    let mask = engine.read_layer(id).unwrap().mask;
    let on = mask.iter().zip(&inside).filter(|(&v, &i)| i && v >= 128).count() as f64 / islands as f64;
    eprintln!("Cavity dirt in the corner: {:.1}% of island texels", on * 100.0);
    assert!((0.02..=0.7).contains(&on), "cavity dirt coverage {on:.3}");
}

/// Renders every built-in over a grey base as a red fill, for eyeballing. Only runs with
/// TEXFORGE_RENDER_DIR set; writes `<dir>/mask-<n>.png`.
#[test]
fn render_builtins_when_asked() {
    let Ok(dir) = std::env::var("TEXFORGE_RENDER_DIR") else { return };
    let Some((device, queue)) = gpu() else { return };
    let dir = std::path::PathBuf::from(dir);
    std::fs::create_dir_all(&dir).unwrap();
    let res = 256;
    let mut engine = Engine::new(device, queue, Mesh::rounded_cube(64, 0.12), res);
    engine.bake_blocking(BakeSettings { samples: 128, depth_size: 512, ..BakeSettings::default() });
    for (n, sm) in smart_mask::builtin().iter().enumerate() {
        engine.clear_all_layers();
        let mut doc = Document::default();
        let mut base = doc.new_layer(LayerKind::Fill);
        base.name = "Grey".into();
        base.fill = Material { color: [0.5, 0.5, 0.5], roughness: 0.8, enabled: [true, false, false, false], ..Material::default() };
        let mut red = doc.new_layer(LayerKind::Fill);
        red.name = "Red".into();
        red.fill = Material { color: [1.0, 0.0, 0.0], roughness: 0.8, enabled: [true, false, false, false], ..Material::default() };
        let rid = red.id;
        engine.add_layer(&base);
        engine.add_layer(&red);
        doc.layers.push(base);
        doc.layers.push(red);
        doc.selected = Some(rid);
        sm.apply(&mut engine, &mut doc, rid).unwrap();
        engine.composite(&doc);
        engine.render_viewport(&OrbitCamera::default(), 512, 512, &ViewSettings::default());
        let (w, h, px) = engine.read_viewport().expect("viewport render");
        let path = dir.join(format!("mask-{n:02}-{}.png", sm.name.replace(|c: char| !c.is_alphanumeric(), "_")));
        image::save_buffer(&path, &px, w, h, image::ColorType::Rgba8).unwrap();
        eprintln!("wrote {} ({} {w}x{h})", path.display(), sm.name);
    }
}

#[test]
fn library_folder_works_with_only_old_files() {
    // Uses its own folder through the environment override, so it touches no real library.
    let dir = scratch("library");
    std::env::set_var("TEXFORGE_MATERIALS", &dir);
    // An old library: only a smart material file, no .tfmask files.
    std::fs::write(dir.join("old.tfmat"), "{}").unwrap();
    assert!(smart_mask::list_library().is_empty());

    let sm = builtin("Cavity dirt");
    let path = sm.save_to_library().unwrap();
    assert_eq!(path.extension().and_then(|e| e.to_str()), Some("tfmask"));
    let listed = smart_mask::list_library();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].name, "Cavity dirt");
    std::fs::remove_file(&path).unwrap();
    assert!(smart_mask::list_library().is_empty());
    std::env::remove_var("TEXFORGE_MATERIALS");
}

fn builtin(name: &str) -> SmartMask {
    smart_mask::builtin().into_iter().find(|m| m.name == name).unwrap()
}
