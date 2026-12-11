//! Normal channel: layer normals from image fills and painted strokes, the whiteout combine,
//! export, project files, and undo of a textured normal brush.
use std::path::{Path, PathBuf};
use texforge::camera::OrbitCamera;
use texforge::document::*;
use texforge::engine::{Dab, Engine, LayerPixels, Padding, ViewSettings};
use texforge::export::{export_textures, ExportSettings};
use texforge::mesh::Mesh;
use texforge::project::{load_project, save_project, MeshSource};

const RES: u32 = 256;

fn scratch_dir(name: &str) -> PathBuf {
    let d = Path::new(env!("CARGO_TARGET_TMPDIR")).join("normalch").join(name);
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

/// A solid 4x4 image with the given rgb (the normal map encoding: 128 = flat).
fn tilt_image(engine: &mut Engine, rgb: [u8; 3]) -> ImageId {
    let mut png = Vec::new();
    let img = image::RgbaImage::from_pixel(4, 4, image::Rgba([rgb[0], rgb[1], rgb[2], 255]));
    img.write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
    engine.import_image_bytes("tilt.png", png).unwrap()
}

/// A normal-only fill layer whose normal map is `img`.
fn normal_fill(doc: &mut Document, img: ImageId, blend: NormalBlend) -> Layer {
    let mut layer = doc.new_layer(LayerKind::Fill);
    layer.sources.normal = ChannelSource { kind: SourceKind::Image, image: Some(img), ..Default::default() };
    layer.channel_blend.normal = blend;
    assert!(layer.sources.is_textured());
    layer
}

/// Decodes an encoded normal byte to -1..1.
fn decode(v: u8) -> f32 {
    v as f32 / 255.0 * 2.0 - 1.0
}

/// A big stroke over the middle of the screen with the given brush.
fn paint(engine: &mut Engine, doc: &Document, id: LayerId, brush: &Brush) {
    assert!(engine.begin_stroke(id, PaintTarget::Content));
    engine.stroke_dabs(&[Dab { x: 128.0, y: 128.0, radius: 90.0, strength: 1.0, angle: 0.0 }], brush, Tool::Paint);
    engine.end_stroke();
    engine.composite(doc);
}

fn normal_brush() -> Brush {
    Brush { radius: 90.0, hardness: 1.0, flow: 1.0, normal: true, normal_tilt: [0.75, 0.5], ..Brush::default() }
}

fn center_index() -> usize {
    ((RES / 2) * RES + RES / 2) as usize
}

#[test]
fn normal_fill_composites_its_tilt_into_the_material() {
    let Some((mut engine, mut doc, _)) = setup() else { return };
    // Encoded (0.75, 0.5) is the tilt (0.5, 0).
    let img = tilt_image(&mut engine, [192, 128, 0]);
    let layer = normal_fill(&mut doc, img, NormalBlend::Normal);
    engine.add_layer(&layer);
    doc.layers.push(layer);
    engine.composite(&doc);
    let n = engine.sample_normal([0.5, 0.5]);
    assert!((n[0] - 0.5).abs() < 0.01 && n[1].abs() < 0.01, "tilt (0.5, 0): {n:?}");
    println!("normal fill composites to {n:?}");
}

#[test]
fn combine_layer_adds_its_tilt_by_whiteout_and_normal_mode_replaces_it() {
    let Some((mut engine, mut doc, _)) = setup() else { return };
    let (ra, rb) = ([153u8, 128, 0], [128u8, 166, 0]);
    let a = tilt_image(&mut engine, ra);
    let b = tilt_image(&mut engine, rb);
    let below = normal_fill(&mut doc, a, NormalBlend::Normal);
    engine.add_layer(&below);
    doc.layers.push(below);
    let above = normal_fill(&mut doc, b, NormalBlend::Combine);
    engine.add_layer(&above);
    doc.layers.push(above);
    engine.composite(&doc);

    // Whiteout: n = normalize(a.xy + b.xy, a.z * b.z), keeping xy.
    let (ax, ay) = (decode(ra[0]), decode(ra[1]));
    let (bx, by) = (decode(rb[0]), decode(rb[1]));
    let az = (1.0 - ax * ax - ay * ay).sqrt();
    let bz = (1.0 - bx * bx - by * by).sqrt();
    let (sx, sy, sz) = (ax + bx, ay + by, az * bz);
    let len = (sx * sx + sy * sy + sz * sz).sqrt();
    let want = [sx / len, sy / len];
    let got = engine.sample_normal([0.5, 0.5]);
    assert!((got[0] - want[0]).abs() < 0.01 && (got[1] - want[1]).abs() < 0.01, "whiteout {want:?}, got {got:?}");
    println!("whiteout combine: want {want:?}, got {got:?}");

    // Normal mode on the top layer: its tilt replaces the one below.
    // The top layer is the last one pushed (the first is the tilt below it).
    let top = doc.layers.len() - 1;
    doc.layers[top].channel_blend.normal = NormalBlend::Normal;
    engine.composite(&doc);
    let got = engine.sample_normal([0.5, 0.5]);
    assert!((got[0] - bx).abs() < 0.01 && (got[1] - by).abs() < 0.01, "normal mode replaces: {got:?}");
}

#[test]
fn textured_normal_brush_stroke_writes_normals_and_undoes() {
    let Some((mut engine, mut doc, id)) = setup() else { return };
    let img = tilt_image(&mut engine, [192, 128, 0]);
    let mut brush = Brush { radius: 90.0, hardness: 1.0, flow: 1.0, normal: true, ..Brush::default() };
    brush.sources.normal = ChannelSource { kind: SourceKind::Image, image: Some(img), ..Default::default() };
    paint(&mut engine, &doc, id, &brush);

    let c = center_index() * 4;
    let painted = engine.read_layer(id).unwrap();
    assert!(painted.n[c + 3] > 250, "normal coverage painted: {}", painted.n[c + 3]);
    assert!((painted.n[c] as i32 - 192).abs() <= 2 && (painted.n[c + 1] as i32 - 128).abs() <= 2, "brush normal {:?}", &painted.n[c..c + 2]);
    let n = engine.sample_normal([0.5, 0.5]);
    assert!((n[0] - 0.5).abs() < 0.01 && n[1].abs() < 0.01, "composited tilt {n:?}");

    assert!(engine.undo(&mut doc), "the stroke is one undo step");
    let undone = engine.read_layer(id).unwrap();
    assert_eq!(undone.n[c + 3], 0, "undo clears the normal coverage");
    assert!(engine.redo(&mut doc));
    let redone = engine.read_layer(id).unwrap();
    assert_eq!(redone.n, painted.n, "redo restores the painted normal");
}

#[test]
fn exported_normal_map_changes_only_where_the_normal_reaches() {
    let Some((mut engine, doc, id)) = setup() else { return };
    let s = ExportSettings { padding: Padding::Pixels(0), ..ExportSettings::default() };
    let find = |files: &[PathBuf]| files.iter().find(|p| p.file_name().unwrap().to_string_lossy().contains("Normal")).unwrap().clone();
    let flat = export_textures(&engine, &scratch_dir("normal_flat"), "t", &s).unwrap();
    let flat = image::open(find(&flat)).unwrap().to_rgb8();

    paint(&mut engine, &doc, id, &normal_brush());
    let painted = export_textures(&engine, &scratch_dir("normal_painted"), "t", &s).unwrap();
    let painted = image::open(find(&painted)).unwrap().to_rgb8();

    let mat = engine.read_material_normal();
    let (mut changed, mut untouched) = (0, 0);
    for i in 0..(RES * RES) as usize {
        let (x, y) = ((i % RES as usize) as u32, (i / RES as usize) as u32);
        if mat[i * 2].to_f32() == 0.0 && mat[i * 2 + 1].to_f32() == 0.0 {
            assert_eq!(flat.get_pixel(x, y), painted.get_pixel(x, y), "texel {i} has no normal and must not change");
            untouched += 1;
        } else if flat.get_pixel(x, y) != painted.get_pixel(x, y) {
            changed += 1;
        }
    }
    assert!(changed > 100, "the painted normal shows in the map: {changed} texels");
    assert!(untouched > 100, "texels away from the stroke keep the flat normal: {untouched}");
    println!("normal export: {changed} texels changed, {untouched} untouched");
}

#[test]
fn old_project_without_normal_file_loads_empty() {
    let Some((mut engine, doc, id)) = setup() else { return };
    paint(&mut engine, &doc, id, &normal_brush());
    let before = engine.read_layer(id).unwrap();
    let dir = scratch_dir("old_project");
    let mesh = MeshSource::File(std::fs::canonicalize("tests/fixtures/torus.obj").unwrap());
    save_project(&dir, &engine, &doc, &mesh).unwrap();
    assert!(dir.join(format!("layer_{id}.n.png")).exists(), "normal file written");
    // Simulate a project saved before the normal channel existed.
    std::fs::remove_file(dir.join(format!("layer_{id}.n.png"))).unwrap();

    let loaded = load_project(&dir).expect("old project loads");
    let px: &LayerPixels = &loaded.pixels[&id];
    assert!(px.n.is_empty(), "no N file gives an empty normal");
    assert_eq!(px.a, before.a, "the color is still there");

    let mut engine2 = Engine::new(engine.device.clone(), engine.queue.clone(), loaded.mesh, loaded.resolution);
    let doc2 = loaded.doc;
    let new_id = doc2.layers[0].id;
    engine2.add_layer(&doc2.layers[0]);
    engine2.write_layer(new_id, px);
    engine2.composite(&doc2);
    assert_eq!(engine2.sample_normal([0.5, 0.5]), [0.0, 0.0], "old layers add no normal");
}

#[test]
fn project_round_trip_keeps_normal_pixels() {
    let Some((mut engine, doc, id)) = setup() else { return };
    paint(&mut engine, &doc, id, &normal_brush());
    let before = engine.read_layer(id).unwrap();
    let dir = scratch_dir("round_trip");
    let mesh = MeshSource::File(std::fs::canonicalize("tests/fixtures/torus.obj").unwrap());
    save_project(&dir, &engine, &doc, &mesh).unwrap();
    let loaded = load_project(&dir).unwrap();
    assert_eq!(loaded.pixels[&id].n, before.n, "normal pixels survive save and load");
}

#[test]
fn directx_normal_source_flips_green() {
    let Some((mut engine, mut doc, _)) = setup() else { return };
    // Encoded (0.5, 0.75) is the tilt (0, 0.5) as stored; a DirectX map means (0, -0.5).
    let img = tilt_image(&mut engine, [128, 192, 0]);
    let layer = normal_fill(&mut doc, img, NormalBlend::Normal);
    let id = layer.id;
    engine.add_layer(&layer);
    doc.layers.push(layer);
    engine.composite(&doc);
    let gl = engine.sample_normal([0.5, 0.5]);
    assert!(gl[0].abs() < 0.01 && (gl[1] - 0.5).abs() < 0.01, "OpenGL map as stored: {gl:?}");
    doc.layers.iter_mut().find(|l| l.id == id).unwrap().sources.normal.invert = true;
    engine.composite(&doc);
    let dx = engine.sample_normal([0.5, 0.5]);
    assert!(dx[0].abs() < 0.01 && (dx[1] + 0.5).abs() < 0.01, "DirectX map flips green: {dx:?}");
}
