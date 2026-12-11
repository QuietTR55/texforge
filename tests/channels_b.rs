//! Emissive and opacity, phase B: project files, export, fill image sources, rasterize,
//! smart materials.
use std::path::{Path, PathBuf};
use texforge::camera::OrbitCamera;
use texforge::document::*;
use texforge::engine::{Dab, Engine, LayerPixels, Padding, UvView, ViewSettings};
use texforge::export::{export_textures, ExportSettings};
use texforge::mesh::Mesh;
use texforge::project::{load_project, save_project, MeshSource};
use texforge::smart_material::SmartMaterial;

const RES: u32 = 256;

fn scratch_dir(name: &str) -> PathBuf {
    let d = Path::new(env!("CARGO_TARGET_TMPDIR")).join("channels_b").join(name);
    let _ = std::fs::remove_dir_all(&d);
    d
}

/// Engine on the torus with one selected paint layer. None without a GPU.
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
    engine.render_viewport(&OrbitCamera::default(), 256, 256, &ViewSettings::default());
    Some((engine, doc, id))
}

/// A big stroke over the middle of the screen with the given material channels.
fn paint(engine: &mut Engine, doc: &Document, id: LayerId, emissive: [f32; 3], opacity: Option<f32>) {
    let mut brush = Brush { radius: 90.0, hardness: 1.0, flow: 1.0, ..Brush::default() };
    brush.material.emissive = emissive;
    brush.material.enabled_ext = [emissive != [0.0; 3], opacity.is_some()];
    if let Some(o) = opacity {
        brush.material.opacity = o;
    }
    assert!(engine.begin_stroke(id, PaintTarget::Content));
    engine.stroke_dabs(&[Dab { x: 128.0, y: 128.0, radius: 90.0, strength: 1.0, angle: 0.0 }], &brush, Tool::Paint);
    engine.end_stroke();
    engine.composite(doc);
}

/// Texel values are rounded through f16 and 8-bit storage, so compare within a small tolerance.
fn assert_close<T: Copy + Into<i32>>(got: &[T], want: &[i32], tol: i32, what: &str) {
    let got: Vec<i32> = got.iter().map(|v| (*v).into()).collect();
    for (g, w) in got.iter().zip(want) {
        assert!((g - w).abs() <= tol, "{what}: got {got:?}, want {want:?}");
    }
}

fn center_index() -> usize {
    ((RES / 2) * RES + RES / 2) as usize
}

#[test]
fn project_round_trip_keeps_emissive_and_opacity_pixels() {
    let Some((mut engine, mut doc, id)) = setup() else { return };
    paint(&mut engine, &doc, id, [1.0, 0.5, 0.0], Some(0.25));
    doc.layers[0].name = "painted".into();
    let before = engine.read_layer(id).unwrap();
    assert_close(&before.e[center_index() * 4..center_index() * 4 + 4], &[255, 128, 0, 255], 2, "emissive painted");
    assert_close(&[before.o[center_index() * 2]], &[64], 2, "opacity 0.25 painted");

    let dir = scratch_dir("round_trip");
    let mesh = MeshSource::File(std::fs::canonicalize("tests/fixtures/torus.obj").unwrap());
    save_project(&dir, &engine, &doc, &mesh).unwrap();
    assert!(dir.join(format!("layer_{id}.e.png")).exists(), "emissive file written");
    assert!(dir.join(format!("layer_{id}.o.png")).exists(), "opacity file written");

    let loaded = load_project(&dir).unwrap();
    let px: &LayerPixels = &loaded.pixels[&id];
    assert_eq!(px.e, before.e, "emissive pixels survive save and load");
    assert_eq!(px.o, before.o, "opacity pixels survive save and load");
}

#[test]
fn old_project_without_emissive_and_opacity_files_loads_empty() {
    let Some((mut engine, doc, id)) = setup() else { return };
    paint(&mut engine, &doc, id, [0.0; 3], None);
    let before = engine.read_layer(id).unwrap();
    let dir = scratch_dir("old_project");
    let mesh = MeshSource::File(std::fs::canonicalize("tests/fixtures/torus.obj").unwrap());
    save_project(&dir, &engine, &doc, &mesh).unwrap();
    // Simulate a project saved before the channels existed.
    std::fs::remove_file(dir.join(format!("layer_{id}.e.png"))).unwrap();
    std::fs::remove_file(dir.join(format!("layer_{id}.o.png"))).unwrap();

    let loaded = load_project(&dir).expect("old project loads");
    let px = &loaded.pixels[&id];
    assert!(px.e.is_empty() && px.o.is_empty(), "no E/O files gives empty channels");
    assert_eq!(px.a, before.a, "the color is still there");

    // Engine side: the empty channels are accepted and read as the blank layer.
    let mut engine2 = Engine::new(engine.device.clone(), engine.queue.clone(), loaded.mesh, loaded.resolution);
    let doc2 = loaded.doc;
    let new_id = doc2.layers[0].id;
    engine2.add_layer(&doc2.layers[0]);
    engine2.write_layer(new_id, px);
    engine2.composite(&doc2);
    assert_eq!(engine2.sample_material_ext([0.5, 0.5]), ([0.0; 3], 1.0), "old layers add no emissive or opacity");
}

#[test]
fn export_writes_emissive_and_opacity_files_with_the_painted_values() {
    let Some((mut engine, doc, id)) = setup() else { return };
    paint(&mut engine, &doc, id, [1.0, 0.5, 0.0], Some(0.0));
    let dir = scratch_dir("export");
    let files = export_textures(&engine, &dir, "t", &ExportSettings::default()).unwrap();
    let emissive = files.iter().find(|p| p.ends_with("t_Emissive.png")).expect("emissive file written");
    let opacity = files.iter().find(|p| p.ends_with("t_Opacity.png")).expect("opacity file written");

    let e = image::open(emissive).unwrap().to_rgb8();
    let c = e.get_pixel(RES / 2, RES / 2).0;
    assert_close(&c, &[255, 128, 0], 2, "emissive center");

    let o = image::open(opacity).unwrap().to_luma8();
    assert_eq!(o.get_pixel(RES / 2, RES / 2).0[0], 0, "painted opacity 0 at the center");
    assert_eq!(o.get_pixel(2, 2).0[0], 255, "nothing covers the corner: opacity 1");

    // The base files are still there.
    assert!(files.iter().any(|p| p.ends_with("t_BaseColor.png")));
}

#[test]
fn plain_material_exports_only_the_preset_files() {
    let Some((mut engine, doc, id)) = setup() else { return };
    paint(&mut engine, &doc, id, [0.0; 3], None);
    let dir = scratch_dir("plain");
    let s = ExportSettings::default();
    let files = export_textures(&engine, &dir, "t", &s).unwrap();
    let names: Vec<String> = files.iter().map(|p| p.file_name().unwrap().to_string_lossy().into_owned()).collect();
    assert!(!names.iter().any(|n| n.contains("Emissive") || n.contains("Opacity")), "no extra files: {names:?}");
    // Same list as the preset template itself.
    let t = s.active_template();
    assert_eq!(names.len(), t.files.len(), "exactly the template's files");
}

#[test]
fn fill_with_emissive_image_source_resolves_the_image() {
    let Some((mut engine, mut doc, _)) = setup() else { return };
    let mut png = Vec::new();
    let img = image::RgbaImage::from_pixel(4, 4, image::Rgba([255, 0, 0, 255]));
    img.write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
    let img_id = engine.import_image_bytes("red.png", png).unwrap();

    let mut layer = doc.new_layer(LayerKind::Fill);
    layer.fill = Material { color: [0.2, 0.2, 0.2], enabled: [true, false, false, false], enabled_ext: [true, false], ..Default::default() };
    layer.sources.ext_channels[0] = ChannelSource { kind: SourceKind::Image, image: Some(img_id), ..Default::default() };
    assert!(layer.sources.is_textured());
    assert_eq!(layer.sources.image_ids(), vec![img_id]);
    engine.add_layer(&layer);
    doc.layers.push(layer);
    engine.composite(&doc);
    let (e, o) = engine.sample_material_ext([0.5, 0.5]);
    assert!(e[0] > 0.95 && e[1] < 0.05 && e[2] < 0.05, "image gives red emissive: {e:?}");
    assert!((o - 1.0).abs() < 0.01, "opacity untouched: {o}");
    println!("fill emissive from image: {e:?}");
}

#[test]
fn rasterize_fill_keeps_emissive_and_opacity() {
    let Some((mut engine, mut doc, _)) = setup() else { return };
    let mut layer = doc.new_layer(LayerKind::Fill);
    layer.fill = Material {
        color: [0.2, 0.2, 0.2],
        enabled: [true, false, false, false],
        emissive: [0.0, 1.0, 0.0],
        enabled_ext: [true, true],
        opacity: 0.5,
        ..Default::default()
    };
    let fid = layer.id;
    engine.add_layer(&layer);
    doc.layers.push(layer);
    doc.selected = Some(fid);
    let paint_id = engine.rasterize_fill(&mut doc, fid).expect("rasterized");
    let px = engine.read_layer(paint_id).unwrap();
    let i = center_index() * 4;
    assert_eq!(&px.e[i..i + 4], &[0, 255, 0, 255], "emissive kept");
    assert_close(&[px.o[center_index() * 2]], &[128], 2, "opacity 0.5 kept");
    assert_eq!(px.o[center_index() * 2 + 1], 255, "covered");
    println!("rasterized emissive {:?} opacity {}", &px.e[i..i + 4], px.o[center_index() * 2]);
}

#[test]
fn smart_material_round_trips_emissive_and_opacity_sources() {
    let Some((mut engine, mut doc, _)) = setup() else { return };
    let mut png = Vec::new();
    image::RgbaImage::from_pixel(2, 2, image::Rgba([0, 0, 255, 255])).write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
    let img_id = engine.import_image_bytes("blue.png", png).unwrap();
    let mut layer = doc.new_layer(LayerKind::Fill);
    layer.fill = Material { emissive: [0.1, 0.2, 0.3], opacity: 0.4, enabled_ext: [true, true], ..Default::default() };
    layer.sources.ext_channels[1] = ChannelSource { kind: SourceKind::Image, image: Some(img_id), invert: true, ..Default::default() };
    let sm = SmartMaterial::from_layers(&engine, "ext test", std::slice::from_ref(&layer)).unwrap();
    assert_eq!(sm.images.len(), 1, "the opacity image travels with the material");

    let dir = scratch_dir("smart");
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("ext.tfmat");
    sm.save(&path).unwrap();
    let back = SmartMaterial::load(&path).unwrap();
    assert_eq!(back, sm, "file round trip is exact");
    let l = &back.layers[0];
    assert_eq!(l.fill.emissive, [0.1, 0.2, 0.3]);
    assert_eq!(l.fill.opacity, 0.4);
    assert_eq!(l.fill.enabled_ext, [true, true]);
    assert_eq!(l.sources.ext_channels[1].kind, SourceKind::Image);
    assert!(l.sources.ext_channels[1].invert);
}

#[test]
fn emissive_only_export_has_no_opacity_file_at_any_padding() {
    // Texels no island reaches must stay opaque when the padding is changed; a zero there
    // would make the Opacity file look cut out.
    let Some((mut engine, doc, id)) = setup() else { return };
    let mut glow = Brush { radius: 60.0, hardness: 1.0, flow: 1.0, ..Brush::default() };
    glow.material.emissive = [1.0, 0.6, 0.1];
    glow.material.enabled_ext = [true, false];
    let uv_view = UvView { offset: [0.0, 0.0], scale: 256.0, width: 256, height: 256 };
    assert!(engine.begin_stroke_uv(id, PaintTarget::Content, &uv_view));
    engine.stroke_dabs(&[Dab { x: 128.0, y: 128.0, radius: 60.0, strength: 1.0, angle: 0.0 }], &glow, Tool::Paint);
    engine.end_stroke();
    engine.composite(&doc);
    for padding in [Padding::Pixels(0), Padding::Pixels(2), Padding::Infinite] {
        let ext = engine.read_material_ext_padded(padding);
        let min_opacity = ext.chunks(4).map(|c| c[3].to_f32()).fold(1.0f32, f32::min);
        assert!(min_opacity > 0.999, "{padding:?}: opacity {min_opacity} somewhere with nothing cut out");
        let dir = scratch_dir(&format!("no_opacity_{padding:?}").replace(['(', ')'], "_"));
        let s = ExportSettings { padding, ..Default::default() };
        let files = export_textures(&engine, &dir, "t", &s).unwrap();
        assert!(files.iter().any(|p| p.ends_with("t_Emissive.png")), "{padding:?}: emissive file");
        assert!(!files.iter().any(|p| p.ends_with("t_Opacity.png")), "{padding:?}: no opacity file");
    }
}
