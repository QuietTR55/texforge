//! Features from different subsystems working together: baked AO in exports, bake-driven
//! generators inside folders, image fills in a folder, and merge-down of an image fill.

use std::path::Path;
use texforge::document::*;
use texforge::engine::bake::BakeSettings;
use texforge::engine::Engine;
use texforge::export::*;
use texforge::export_template::{Channel, ExportTemplate, OutputFile};
use texforge::mesh::{Mesh, Vertex};

fn gpu() -> Option<(texforge::wgpu::Device, texforge::wgpu::Queue)> {
    match texforge::headless_device() {
        Ok((d, q, _)) => Some((d, q)),
        Err(_) => {
            eprintln!("no GPU adapter, skipping");
            None
        }
    }
}

fn scratch_dir(name: &str) -> std::path::PathBuf {
    let d = Path::new(env!("CARGO_TARGET_TMPDIR")).join("cross").join(name);
    let _ = std::fs::remove_dir_all(&d);
    d
}

/// A floor (u 0.04..0.46) meeting a wall (u 0.54..0.96) at a right angle: the floor next to
/// the wall (u ≈ 0.06) is a crease, its far end (u ≈ 0.44) is open.
fn corner_mesh() -> Mesh {
    let mut vertices = Vec::new();
    let mut indices = Vec::new();
    let mut quad = |pos: [[f32; 3]; 4], normal: [f32; 3], u0: f32| {
        let base = vertices.len() as u32;
        let uvs = [[u0, 0.04], [u0 + 0.42, 0.04], [u0 + 0.42, 0.96], [u0, 0.96]];
        for (p, uv) in pos.iter().zip(uvs) {
            vertices.push(Vertex { pos: *p, normal, uv, ..Default::default() });
        }
        indices.extend_from_slice(&[base, base + 1, base + 2, base, base + 2, base + 3]);
    };
    quad([[0.0, 0.0, -0.5], [1.0, 0.0, -0.5], [1.0, 0.0, 0.5], [0.0, 0.0, 0.5]], [0.0, 1.0, 0.0], 0.04);
    quad([[0.0, 1.0, -0.5], [0.0, 0.0, -0.5], [0.0, 0.0, 0.5], [0.0, 1.0, 0.5]], [1.0, 0.0, 0.0], 0.54);
    let mut m = Mesh::new("corner", vertices, indices);
    m.finalize();
    m
}

fn quick() -> BakeSettings {
    BakeSettings { samples: 128, depth_size: 512, ..BakeSettings::default() }
}

fn ao_template() -> ExportTemplate {
    let mut t = ExportTemplate::new("ao only");
    t.files.push(OutputFile::gray("AO", Channel::Ao));
    t
}

fn gray_at(path: &Path, uv: [f32; 2]) -> u8 {
    let img = image::open(path).unwrap().to_luma8();
    let (w, h) = img.dimensions();
    img.get_pixel(((uv[0] * w as f32) as u32).min(w - 1), ((uv[1] * h as f32) as u32).min(h - 1)).0[0]
}

#[test]
fn export_ao_channel_is_white_until_baked_then_follows_the_bake() {
    let Some((device, queue)) = gpu() else { return };
    let mut engine = Engine::new(device, queue, corner_mesh(), 256);
    let doc = Document::default();
    engine.composite(&doc);
    let s = ExportSettings::default();

    let files = export_template(&engine, &scratch_dir("unbaked"), "t", &ao_template(), &s).unwrap();
    assert_eq!(gray_at(&files[0], [0.06, 0.5]), 255, "no bake: AO exports white");

    engine.bake_blocking(quick());
    let files = export_template(&engine, &scratch_dir("baked"), "t", &ao_template(), &s).unwrap();
    let (crease, open) = (gray_at(&files[0], [0.06, 0.5]), gray_at(&files[0], [0.44, 0.5]));
    eprintln!("exported AO: crease {crease}, open {open}");
    assert!(crease + 25 < open, "crease ({crease}) should export darker than the open floor ({open})");
}

#[test]
fn ao_dirt_generator_works_on_a_fill_inside_a_folder() {
    let Some((device, queue)) = gpu() else { return };
    let mut engine = Engine::new(device, queue, corner_mesh(), 256);
    engine.bake_blocking(quick());
    let mut doc = Document::default();
    let folder = doc.new_layer(LayerKind::Folder);
    let fid = folder.id;
    engine.add_layer(&folder);
    doc.layers.push(folder);
    let mut dirt = doc.new_layer(LayerKind::Fill);
    dirt.parent = Some(fid);
    dirt.fill = Material { color: [1.0, 1.0, 1.0], enabled: [true, false, false, false], ..Material::default() };
    dirt.generator = GeneratorParams { mode: MaskGenerator::AoDirt, level: 0.7, contrast: 0.9, noise_scale: 6.0, noise_amount: 0.0, invert: false };
    engine.add_layer(&dirt);
    doc.layers.push(dirt);
    engine.composite(&doc);
    let crease = engine.sample_material([0.06, 0.5]).0[0];
    let open = engine.sample_material([0.44, 0.5]).0[0];
    eprintln!("AO dirt in a folder: crease {crease:.3}, open {open:.3}");
    assert!(crease > 0.9 && open < 0.6, "the folder must pass the baked maps to its members");
}

/// A 4×4 checker of pure red and pure blue, as PNG bytes.
fn checker_png() -> Vec<u8> {
    let img = image::RgbaImage::from_fn(4, 4, |x, y| if (x + y) % 2 == 0 { image::Rgba([255, 0, 0, 255]) } else { image::Rgba([0, 0, 255, 255]) });
    let mut out = std::io::Cursor::new(Vec::new());
    img.write_to(&mut out, image::ImageFormat::Png).unwrap();
    out.into_inner()
}

/// An image fill (UV projection, no tiling) of the checker: red on even texels.
fn image_fill(engine: &mut Engine, doc: &mut Document) -> Layer {
    let id = engine.import_image_bytes("checker.png", checker_png()).unwrap();
    let mut l = doc.new_layer(LayerKind::Fill);
    l.fill.enabled = [true, false, false, false];
    l.sources.channels[0].kind = SourceKind::Image;
    l.sources.channels[0].image = Some(id);
    l
}

#[test]
fn image_fills_composite_inside_folders_and_merge_down() {
    let Some((device, queue)) = gpu() else { return };
    let mut engine = Engine::new(device, queue, corner_mesh(), 256);
    let mut doc = Document::default();
    let base = doc.new_layer(LayerKind::Paint);
    let base_id = base.id;
    engine.add_layer(&base);
    doc.layers.push(base);
    let folder = doc.new_layer(LayerKind::Folder);
    let fid = folder.id;
    engine.add_layer(&folder);
    doc.layers.push(folder);
    let mut fill = image_fill(&mut engine, &mut doc);
    fill.parent = Some(fid);
    engine.add_layer(&fill);
    doc.layers.push(fill.clone());
    engine.composite(&doc);
    let sample = |engine: &Engine, uv: [f32; 2]| engine.sample_material(uv).0;
    // Texel (0, 0) of the checker is red, (1, 0) blue; both lie on the floor island.
    let (red, blue) = ([0.125, 0.125], [0.375, 0.125]);
    let (r, b) = (sample(&engine, red), sample(&engine, blue));
    assert!(r[0] > 0.9 && r[2] < 0.1, "red texel in folder: {r:?}");
    assert!(b[2] > 0.9 && b[0] < 0.1, "blue texel in folder: {b:?}");

    // Out of the folder, then merged into the paint layer below: the pixels stay.
    doc.layer_mut(fill.id).unwrap().parent = None;
    let fi = doc.index_of(fill.id).unwrap();
    let moved = doc.layers.remove(fi);
    let bi = doc.index_of(base_id).unwrap();
    doc.layers.insert(bi + 1, moved);
    engine.composite(&doc);
    let merged = engine.merge_down(&mut doc, fill.id).expect("merge down");
    assert!(doc.layer(fill.id).is_none() && doc.layer(merged).is_some());
    engine.composite(&doc);
    let (r, b) = (sample(&engine, red), sample(&engine, blue));
    assert!(r[0] > 0.9 && r[2] < 0.1, "red texel after merge: {r:?}");
    assert!(b[2] > 0.9 && b[0] < 0.1, "blue texel after merge: {b:?}");
}

#[test]
fn locked_layers_refuse_polygon_fill_and_uv_strokes() {
    let Some((device, queue)) = gpu() else { return };
    let mut engine = Engine::new(device, queue, corner_mesh(), 128);
    let mut doc = Document::default();
    let mut layer = doc.new_layer(LayerKind::Paint);
    layer.locked = true;
    let id = layer.id;
    engine.add_layer(&layer);
    doc.layers.push(layer);
    engine.sync_locks(&doc);
    let brush = Brush::default();
    let all: Vec<u32> = (0..engine.mesh.triangle_count() as u32).collect();
    assert!(!engine.fill_faces(id, PaintTarget::Content, &all, &brush, false), "fill on a locked layer");
    let view = texforge::engine::UvView { offset: [0.0, 0.0], scale: 128.0, width: 128, height: 128 };
    assert!(!engine.begin_stroke_uv(id, PaintTarget::Content, &view), "2D stroke on a locked layer");

    doc.layer_mut(id).unwrap().locked = false;
    engine.sync_locks(&doc);
    assert!(engine.fill_faces(id, PaintTarget::Content, &all, &brush, false), "fill once unlocked");
}

/// An adjustment layer's generator shapes it exactly like a fill layer's: blackening white
/// through a noise generator must match a black fill through the same generator (the
/// generator used to be applied twice to adjustments, squaring it).
#[test]
fn adjustment_generator_matches_a_fill_generator() {
    let Some((device, queue)) = gpu() else { return };
    let mut engine = Engine::new(device, queue, corner_mesh(), 128);
    let generator = GeneratorParams { mode: MaskGenerator::Noise, level: 0.5, contrast: 0.3, noise_scale: 4.0, noise_amount: 1.0, invert: false };
    let mut doc = Document::default();
    let mut base = doc.new_layer(LayerKind::Fill);
    base.fill = Material { color: [1.0, 1.0, 1.0], enabled: [true, false, false, false], ..Material::default() };
    engine.add_layer(&base);
    doc.layers.push(base);
    let mut adj = doc.new_layer(LayerKind::Adjustment);
    adj.adjust.brightness = 0.0;
    adj.generator = generator;
    engine.add_layer(&adj);
    doc.layers.push(adj.clone());
    engine.composite(&doc);
    let uvs: Vec<[f32; 2]> = (0..16).map(|i| [0.06 + 0.025 * i as f32, 0.2 + 0.04 * i as f32]).collect();
    let with_adj: Vec<f32> = uvs.iter().map(|&uv| engine.sample_material(uv).0[0]).collect();

    doc.layers.retain(|l| l.id != adj.id);
    let mut black = doc.new_layer(LayerKind::Fill);
    black.fill = Material { color: [0.0, 0.0, 0.0], enabled: [true, false, false, false], ..Material::default() };
    black.generator = generator;
    engine.add_layer(&black);
    doc.layers.push(black);
    engine.composite(&doc);
    let with_fill: Vec<f32> = uvs.iter().map(|&uv| engine.sample_material(uv).0[0]).collect();
    let spread = with_fill.iter().cloned().fold(f32::MIN, f32::max) - with_fill.iter().cloned().fold(f32::MAX, f32::min);
    eprintln!("adjustment {with_adj:.3?}\nfill       {with_fill:.3?}");
    assert!(spread > 0.1, "the noise generator should vary across the samples");
    for (a, f) in with_adj.iter().zip(&with_fill) {
        assert!((a - f).abs() < 0.02, "adjustment {a:.3} vs fill {f:.3}");
    }
}
