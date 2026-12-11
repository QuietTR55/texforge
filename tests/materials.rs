//! Image-based / procedural fills, smart materials and the material browser's engine side.

use std::path::{Path, PathBuf};
use texforge::document::*;
use texforge::engine::Engine;
use texforge::mesh::Mesh;
use texforge::project::{load_project, save_project, MeshSource};
use texforge::smart_material::{base64_decode, base64_encode, builtin, pick_layers, Scope, SmartMaterial};

const RES: u32 = 64;

fn make_engine() -> Option<Engine> {
    let Ok((device, queue, _)) = texforge::headless_device() else {
        eprintln!("no GPU adapter, skipping");
        return None;
    };
    let mesh = Mesh::load(Path::new("tests/fixtures/torus.obj")).unwrap();
    Some(Engine::new(device, queue, mesh, RES))
}

fn scratch(name: &str) -> PathBuf {
    let d = Path::new(env!("CARGO_TARGET_TMPDIR")).join(name);
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// A size×size image whose pixel at (x, y) is unique-ish and known: r = 4x, g = 4y, b = 2(x+y).
fn gradient_png(dir: &Path, name: &str, size: u32) -> PathBuf {
    let k = 256 / size;
    let img = image::RgbaImage::from_fn(size, size, |x, y| image::Rgba([(x * k) as u8, (y * k) as u8, ((x + y) * k / 2) as u8, 255]));
    let p = dir.join(name);
    img.save(&p).unwrap();
    p
}

fn texel(size: u32, x: u32, y: u32) -> [f32; 3] {
    let k = 256 / size;
    [(x * k) as f32 / 255.0, (y * k) as f32 / 255.0, ((x + y) * k / 2) as f32 / 255.0]
}

fn image_fill(doc: &mut Document, engine: &mut Engine, id: ImageId) -> LayerId {
    let mut fill = doc.new_layer(LayerKind::Fill);
    fill.sources.channels[0].kind = SourceKind::Image;
    fill.sources.channels[0].image = Some(id);
    engine.add_layer(&fill);
    let lid = fill.id;
    doc.layers.push(fill);
    lid
}

fn color_at(engine: &Engine, x: u32, y: u32) -> [f32; 3] {
    engine.sample_material([(x as f32 + 0.5) / RES as f32, (y as f32 + 0.5) / RES as f32]).0
}

/// Fraction of texels whose color is within `tol` of what `expect(x, y)` says.
fn match_fraction(engine: &Engine, tol: f32, expect: impl Fn(u32, u32) -> [f32; 3]) -> f32 {
    let (a, _) = engine.read_material();
    let mut ok = 0;
    for y in 0..RES {
        for x in 0..RES {
            let i = ((y * RES + x) * 4) as usize;
            let e = expect(x, y);
            if (0..3).all(|c| (a[i + c].to_f32() - e[c]).abs() <= tol) {
                ok += 1;
            }
        }
    }
    ok as f32 / (RES * RES) as f32
}

#[test]
fn uv_image_fill_reproduces_the_image() {
    let Some(mut engine) = make_engine() else { return };
    let dir = scratch("uv_image");
    let img = engine.import_image_file(&gradient_png(&dir, "grad.png", RES)).unwrap();
    let mut doc = Document::default();
    image_fill(&mut doc, &mut engine, img);
    engine.composite(&doc);
    let frac = match_fraction(&engine, 2.5 / 255.0, |x, y| texel(RES, x, y));
    assert!(frac > 0.9, "only {frac} of the texels reproduce the image");
    // A spot check through the sampling API.
    let c = color_at(&engine, 20, 40);
    let e = texel(RES, 20, 40);
    assert!((0..3).all(|i| (c[i] - e[i]).abs() < 0.01), "{c:?} vs {e:?}");
}

#[test]
fn uv_tiling_repeats_the_image() {
    let Some(mut engine) = make_engine() else { return };
    let dir = scratch("uv_tiling");
    let img = engine.import_image_file(&gradient_png(&dir, "grad.png", 32)).unwrap();
    let mut doc = Document::default();
    let id = image_fill(&mut doc, &mut engine, img);
    doc.layer_mut(id).unwrap().sources.tiling = [2.0, 2.0];
    engine.composite(&doc);
    // Two tiles across a 64 texel map: texel (x, y) shows image texel (x % 32, y % 32).
    let frac = match_fraction(&engine, 2.5 / 255.0, |x, y| texel(32, x % 32, y % 32));
    assert!(frac > 0.9, "only {frac} of the texels tile correctly");
    // Changing the setting re-resolves the layer.
    doc.layer_mut(id).unwrap().sources.tiling = [1.0, 1.0];
    engine.composite(&doc);
    let c = color_at(&engine, 40, 10);
    let e = texel(32, 20, 5); // 40/64*32, 10/64*32
    assert!((0..3).all(|i| (c[i] - e[i]).abs() < 0.03), "{c:?} vs {e:?}");
}

#[test]
fn scalar_channels_use_image_luminance_and_constants_still_work() {
    let Some(mut engine) = make_engine() else { return };
    let dir = scratch("scalar");
    let gray = image::GrayImage::from_pixel(8, 8, image::Luma([204]));
    let p = dir.join("gray.png");
    gray.save(&p).unwrap();
    let img = engine.import_image_file(&p).unwrap();
    let mut doc = Document::default();
    let mut fill = doc.new_layer(LayerKind::Fill);
    fill.fill = Material { color: [0.1, 0.2, 0.3], roughness: 0.25, metallic: 0.5, height: 0.5, enabled: [true, true, true, false], ..Default::default() };
    fill.sources.channels[1].kind = SourceKind::Image;
    fill.sources.channels[1].image = Some(img);
    engine.add_layer(&fill);
    doc.layers.push(fill);
    engine.composite(&doc);
    let (c, r, m, _) = engine.sample_material([0.4, 0.4]);
    assert!((r - 0.8).abs() < 0.01, "roughness from the image: {r}");
    assert!((m - 0.5).abs() < 0.01, "metallic stays constant: {m}");
    assert!((c[0] - 0.1).abs() < 0.01 && (c[2] - 0.3).abs() < 0.01, "{c:?}");
}

#[test]
fn triplanar_and_procedural_fills_vary_across_the_surface() {
    let Some(mut engine) = make_engine() else { return };
    let dir = scratch("triplanar");
    let img = engine.import_image_file(&gradient_png(&dir, "grad.png", 32)).unwrap();
    let mut doc = Document::default();
    let id = image_fill(&mut doc, &mut engine, img);
    {
        let l = doc.layer_mut(id).unwrap();
        l.sources.projection = Projection::Triplanar;
        l.sources.triplanar_scale = 1.0;
    }
    engine.composite(&doc);
    let spread = |engine: &Engine| {
        let (a, _) = engine.read_material();
        let vals: Vec<f32> = a.chunks(4).map(|c| c[0].to_f32()).collect();
        let mean = vals.iter().sum::<f32>() / vals.len() as f32;
        (vals.iter().map(|v| (v - mean).powi(2)).sum::<f32>() / vals.len() as f32).sqrt()
    };
    let s = spread(&engine);
    assert!(s > 0.05, "triplanar output is flat (std dev {s})");
    // The sphere-ish torus has points whose normals favor different axes, so the result isn't
    // just the UV mapping: it must differ from the UV projection of the same image.
    doc.layer_mut(id).unwrap().sources.projection = Projection::Uv;
    engine.composite(&doc);
    let (uv_a, _) = engine.read_material();
    doc.layer_mut(id).unwrap().sources.projection = Projection::Triplanar;
    engine.composite(&doc);
    let (tri_a, _) = engine.read_material();
    let diff = uv_a.iter().zip(&tri_a).filter(|(a, b)| (a.to_f32() - b.to_f32()).abs() > 0.02).count();
    assert!(diff > uv_a.len() / 4, "triplanar should differ from UV: {diff}");

    // Procedural roughness, one of each pattern.
    for kind in ProceduralKind::ALL {
        let mut doc = Document::default();
        let mut fill = doc.new_layer(LayerKind::Fill);
        fill.sources.channels[1] = ChannelSource { kind: SourceKind::Procedural, procedural: kind, scale: 10.0, ..Default::default() };
        engine.add_layer(&fill);
        doc.layers.push(fill);
        engine.composite(&doc);
        let (_, b) = engine.read_material();
        let r: Vec<f32> = b.chunks(4).map(|c| c[0].to_f32()).collect();
        let (lo, hi) = r.iter().fold((1.0f32, 0.0f32), |(lo, hi), v| (lo.min(*v), hi.max(*v)));
        assert!(hi - lo > 0.3, "{kind:?} pattern is flat: {lo}..{hi}");
    }
}

#[test]
fn project_save_copies_images_and_restores_the_fill() {
    let Some(mut engine) = make_engine() else { return };
    let dir = scratch("project_src");
    let img = engine.import_image_file(&gradient_png(&dir, "grad.png", RES)).unwrap();
    let mut doc = Document::default();
    let lid = image_fill(&mut doc, &mut engine, img);
    doc.layer_mut(lid).unwrap().sources.tiling = [1.0, 1.0];
    engine.composite(&doc);
    let before = color_at(&engine, 30, 12);

    let proj = scratch("proj.tfproj");
    let src = MeshSource::File(Path::new("tests/fixtures/torus.obj").canonicalize().unwrap());
    save_project(&proj, &engine, &doc, &src).unwrap();
    assert!(proj.join("images/image_1.png").exists(), "the image is copied into the project");
    // The project must not depend on the original file any more.
    std::fs::remove_file(dir.join("grad.png")).unwrap();

    let p = load_project(&proj).unwrap();
    assert_eq!(p.doc.layers, doc.layers);
    assert_eq!(p.images.len(), 1);
    let (device, queue, _) = texforge::headless_device().unwrap();
    let mut engine2 = Engine::new(device, queue, p.mesh_source.load().unwrap(), p.resolution);
    engine2.clear_all_layers();
    assert!(p.install_images(&mut engine2).is_empty());
    for l in &p.doc.layers {
        engine2.add_layer(l);
    }
    engine2.composite(&p.doc);
    let after = color_at(&engine2, 30, 12);
    assert_eq!(before, after, "the restored fill composites the same");
}

#[test]
fn old_projects_without_sources_still_load() {
    // A layer written before `sources` existed.
    let json = r#"{"id":3,"name":"Fill 1","kind":"Fill","visible":true,"opacity":1.0,"blend":"Normal",
        "height_add":false,"fill":{"color":[0.5,0.5,0.5],"roughness":0.5,"metallic":0.0,"height":0.5,"enabled":[true,true,true,false]},
        "generator":{"mode":"None","level":0.5,"contrast":0.6,"noise_scale":6.0,"noise_amount":0.3,"invert":false}}"#;
    let l: Layer = serde_json::from_str(json).unwrap();
    assert_eq!(l.sources, FillSources::default());
    assert!(!l.sources.is_textured());
}

#[test]
fn smart_material_file_round_trip() {
    let Some(mut engine) = make_engine() else { return };
    let dir = scratch("smart_rt");
    let img = engine.import_image_file(&gradient_png(&dir, "grad.png", 16)).unwrap();
    let mut doc = Document::default();
    let paint = doc.new_layer(LayerKind::Paint);
    engine.add_layer(&paint);
    doc.layers.push(paint);
    let lid = image_fill(&mut doc, &mut engine, img);
    {
        let l = doc.layer_mut(lid).unwrap();
        l.name = "Brick".into();
        l.generator.mode = MaskGenerator::Edges;
        l.opacity = 0.7;
        l.sources.tiling = [3.0, 2.0];
    }
    let mut adj = doc.new_layer(LayerKind::Adjustment);
    adj.adjust.hue = 0.1;
    engine.add_layer(&adj);
    doc.layers.push(adj);

    let layers = pick_layers(&doc, Scope::AllEffects);
    assert_eq!(layers.len(), 2);
    doc.selected = doc.layers.last().map(|l| l.id);
    // The paint layer at index 0 is not part of this material (paint is covered by limits2.rs).
    let sm = SmartMaterial::from_layers(&engine, "Test material", &doc.layers[1..]).unwrap();
    assert_eq!(sm.layers.len(), 2);
    assert!(sm.pixels.is_empty(), "no painted masks, so no stored pixels");
    assert_eq!(sm.images.len(), 1);
    let path = dir.join("test.tfmat");
    sm.save(&path).unwrap();
    let back = SmartMaterial::load(&path).unwrap();
    assert_eq!(back, sm);
    // A paint layer alone is accepted now: its pixels are stored.
    let paint_only = SmartMaterial::from_layers(&engine, "x", &doc.layers[..1]).unwrap();
    assert_eq!(paint_only.pixels.len(), 1);

    // Applying it to a fresh engine registers the embedded image.
    let Some(mut other) = make_engine() else { return };
    let mut doc2 = Document::default();
    let ids = back.apply(&mut other, &mut doc2).unwrap();
    assert_eq!(ids.len(), 2);
    let brick = doc2.layer(ids[0]).unwrap();
    assert_eq!(brick.name, "Brick");
    assert_eq!(brick.sources.tiling, [3.0, 2.0]);
    let new_img = brick.sources.channels[0].image.unwrap();
    assert_eq!(other.image(new_img).unwrap().name, "grad.png");
    other.composite(&doc2);
}

#[test]
fn applying_a_smart_material_is_one_undo_step() {
    let Some(mut engine) = make_engine() else { return };
    let mut doc = Document::default();
    let base = doc.new_layer(LayerKind::Paint);
    engine.add_layer(&base);
    doc.selected = Some(base.id);
    doc.layers.push(base);
    let top = doc.new_layer(LayerKind::Fill);
    engine.add_layer(&top);
    doc.layers.push(top);
    engine.composite(&doc);
    let original: Vec<LayerId> = doc.layers.iter().map(|l| l.id).collect();

    let materials = builtin();
    assert_eq!(materials.len(), 13);
    let gold = &materials[4];
    let n = gold.layers.len();
    let rev = engine.revision;
    let ids = gold.apply(&mut engine, &mut doc).unwrap();
    assert_eq!(ids.len(), n);
    assert!(engine.revision > rev);
    assert_eq!(doc.layers.len(), 2 + n);
    // Inserted above the selected layer, below the other one.
    assert_eq!(doc.layers[0].id, original[0]);
    assert_eq!(doc.layers[1].id, ids[0]);
    assert_eq!(doc.layers[n].id, ids[n - 1]);
    assert_eq!(doc.layers[n + 1].id, original[1]);
    assert_eq!(doc.selected, ids.last().copied());
    assert!(ids.iter().all(|id| engine.layers.contains_key(id)));
    engine.composite(&doc);
    let (c, _, m, _) = engine.sample_material([0.5, 0.5]);
    assert!(m > 0.5 || c[0] > 0.0, "{c:?} {m}");

    assert!(engine.undo(&mut doc));
    assert_eq!(doc.layers.iter().map(|l| l.id).collect::<Vec<_>>(), original, "one undo removes every layer");
    assert_eq!(doc.selected, Some(original[0]));
    assert!(ids.iter().all(|id| !engine.layers.contains_key(id)));
    assert!(engine.redo(&mut doc));
    assert_eq!(doc.layers.len(), 2 + n);
    assert!(ids.iter().all(|id| engine.layers.contains_key(id)));
    engine.composite(&doc);
}

#[test]
fn every_builtin_smart_material_applies_and_composites() {
    let Some(mut engine) = make_engine() else { return };
    for sm in builtin() {
        let mut doc = Document::default();
        let ids = sm.apply(&mut engine, &mut doc).unwrap();
        assert_eq!(ids.len(), sm.layers.len(), "{}", sm.name);
        engine.composite(&doc);
        let (c, r, _, _) = engine.sample_material([0.5, 0.5]);
        assert!(c.iter().all(|v| v.is_finite()) && r.is_finite(), "{}: {c:?} {r}", sm.name);
        // They survive the file format too.
        let json = serde_json::to_string(&sm).unwrap();
        assert_eq!(serde_json::from_str::<SmartMaterial>(&json).unwrap(), sm);
    }
}

#[test]
fn base64_round_trips() {
    for n in 0..20usize {
        let data: Vec<u8> = (0..n).map(|i| (i * 37 + 11) as u8).collect();
        assert_eq!(base64_decode(&base64_encode(&data)).unwrap(), data, "length {n}");
    }
    assert_eq!(base64_encode(b"Man"), "TWFu");
    assert_eq!(base64_encode(b"Ma"), "TWE=");
}

#[test]
fn identical_images_share_one_registry_entry() {
    let Some(mut engine) = make_engine() else { return };
    let dir = scratch("dedup");
    let a = gradient_png(&dir, "a.png", 16);
    let b = dir.join("copy_of_a.png");
    std::fs::copy(&a, &b).unwrap();
    let ia = engine.import_image_file(&a).unwrap();
    assert_eq!(engine.import_image_file(&b).unwrap(), ia);
    assert_eq!(engine.import_image_file(&a).unwrap(), ia);
    assert_eq!(engine.images().len(), 1);
    assert!(engine.import_image_bytes("junk", vec![1, 2, 3]).is_err());
}
