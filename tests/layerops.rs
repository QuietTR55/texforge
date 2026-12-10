//! Layer and mask operations: copy / paste, mask baking, mask from alpha, mask import and
//! export, rasterizing a fill, and the locks.

use half::f16;
use std::path::{Path, PathBuf};
use texforge::document::*;
use texforge::engine::{Engine, LayerPixels};
use texforge::mesh::Mesh;

const RES: u32 = 128;

fn engine_at(res: u32) -> Option<Engine> {
    let Ok((device, queue, _)) = texforge::headless_device() else {
        eprintln!("no GPU adapter, skipping");
        return None;
    };
    let mesh = Mesh::load(Path::new("tests/fixtures/torus.obj")).unwrap();
    Some(Engine::new(device, queue, mesh, res))
}

fn engine() -> Option<Engine> {
    engine_at(RES)
}

/// Adds `layer` to the document and the engine (on top of the stack), selecting it.
fn push(engine: &mut Engine, doc: &mut Document, layer: Layer) -> LayerId {
    let id = layer.id;
    engine.add_layer(&layer);
    doc.layers.push(layer);
    doc.selected = Some(id);
    id
}

fn fill(doc: &mut Document, color: [f32; 3], opacity: f32) -> Layer {
    let mut l = doc.new_layer(LayerKind::Fill);
    l.fill = Material { color, roughness: 0.3, metallic: 0.2, height: 0.5, enabled: [true, true, true, false], ..Default::default() };
    l.opacity = opacity;
    l
}

fn f16_bytes(v: &[f32]) -> Vec<u8> {
    let h: Vec<f16> = v.iter().map(|&x| f16::from_f32(x)).collect();
    bytemuck::cast_slice(&h).to_vec()
}

/// Creates a layer of `kind` and adds it on top.
fn add(engine: &mut Engine, doc: &mut Document, kind: LayerKind) -> LayerId {
    let l = doc.new_layer(kind);
    push(engine, doc, l)
}

/// A paint layer with a color that fades in from left to right (alpha = x).
fn write_gradient_paint(engine: &mut Engine, id: LayerId) {
    let n = RES as usize;
    let (mut a, mut b, mut h) = (Vec::new(), Vec::new(), Vec::new());
    for _y in 0..n {
        for x in 0..n {
            a.extend([200, 40, 40, (x * 255 / (n - 1)) as u8]);
            b.extend([100, 30, 255, 255]);
            h.extend([0.7, 1.0]);
        }
    }
    engine.write_layer(id, &LayerPixels { size: RES, a, b, h: f16_bytes(&h), mask: vec![255; n * n], ..Default::default() });
}

fn composite_material(engine: &mut Engine, doc: &Document) -> Vec<f32> {
    engine.composite(doc);
    let (m0, m1) = engine.read_material();
    m0.iter().chain(m1.iter()).map(|v| v.to_f32()).collect()
}

fn max_diff(a: &[f32], b: &[f32]) -> f32 {
    a.iter().zip(b).map(|(x, y)| (x - y).abs()).fold(0.0, f32::max)
}

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join("texforge_layerops_tests");
    std::fs::create_dir_all(&dir).unwrap();
    dir.join(name)
}

#[test]
fn copy_paste_paint_layer_copies_pixels_and_undoes() {
    let Some(mut engine) = engine() else { return };
    let mut doc = Document::default();
    let id = add(&mut engine, &mut doc, LayerKind::Paint);
    write_gradient_paint(&mut engine, id);
    engine.composite(&doc);

    let clip = engine.copy_layers(&doc, id).unwrap();
    assert_eq!(clip.layers.len(), 1);
    let new = engine.paste_layers(&mut doc, &clip).unwrap();
    assert_eq!(new.len(), 1);
    assert_ne!(new[0], id, "pasted layer must get a new id");
    assert_eq!(doc.selected, Some(new[0]));
    assert_eq!(doc.layers.len(), 2);

    let orig = engine.read_layer(id).unwrap();
    let copy = engine.read_layer(new[0]).unwrap();
    assert!(orig.a == copy.a && orig.b == copy.b && orig.h == copy.h && orig.mask == copy.mask, "pasted pixels differ");

    assert!(engine.undo(&mut doc));
    assert_eq!(doc.layers.len(), 1, "undo removes the pasted layer");
    assert!(engine.read_layer(new[0]).is_none(), "its GPU layer is parked in the undo step");
    assert!(engine.redo(&mut doc));
    assert_eq!(doc.layers.len(), 2, "redo brings it back");
}

#[test]
fn paste_folder_copies_members_with_remapped_parents() {
    let Some(mut engine) = engine() else { return };
    let mut doc = Document::default();
    let folder = doc.new_layer(LayerKind::Folder);
    let fid = folder.id;
    push(&mut engine, &mut doc, folder);
    let mut m1 = doc.new_layer(LayerKind::Paint);
    m1.parent = Some(fid);
    let m1id = m1.id;
    push(&mut engine, &mut doc, m1);
    write_gradient_paint(&mut engine, m1id);
    let mut m2 = fill(&mut doc, [0.5, 0.2, 0.1], 1.0);
    m2.parent = Some(fid);
    push(&mut engine, &mut doc, m2);
    let outside = doc.new_layer(LayerKind::Paint);
    push(&mut engine, &mut doc, outside);
    doc.selected = Some(fid);

    let clip = engine.copy_layers(&doc, fid).unwrap();
    assert_eq!(clip.layers.len(), 3, "folder plus its two members");
    let top_before = doc.layers.len();
    let ids = engine.paste_layers(&mut doc, &clip).unwrap();
    assert_eq!(doc.layers.len(), top_before + 3);
    let new_folder = doc.layer(ids[0]).unwrap();
    assert_eq!(new_folder.kind, LayerKind::Folder);
    for &m in &ids[1..] {
        let l = doc.layer(m).unwrap();
        assert_eq!(l.parent, Some(ids[0]), "members point at the pasted folder");
        assert_eq!(doc.folder_of(l), Some(ids[0]));
    }
    // The pasted paint member has the original pixels.
    let orig = engine.read_layer(m1id).unwrap();
    let copy = engine.read_layer(ids[1]).unwrap();
    assert!(orig.a == copy.a, "member pixels copied");
    // Undo removes all three again.
    assert!(engine.undo(&mut doc));
    assert_eq!(doc.layers.len(), top_before);
}

#[test]
fn paste_into_another_project_and_resolution() {
    let Some(mut engine) = engine() else { return };
    let mut doc = Document::default();
    let id = add(&mut engine, &mut doc, LayerKind::Paint);
    write_gradient_paint(&mut engine, id);
    let clip = engine.copy_layers(&doc, id).unwrap();
    drop(engine);

    // A new session at a different resolution: the pixels are resampled to it.
    let Some(mut other) = engine_at(64) else { return };
    let mut doc2 = Document::default();
    let new = other.paste_layers(&mut doc2, &clip).unwrap();
    let px = other.read_layer(new[0]).unwrap();
    assert_eq!(px.size, 64);
    assert_eq!(px.a.len(), 64 * 64 * 4);
    // The fade still runs left to right.
    let alpha_at = |x: usize| px.a[(x) * 4 + 3];
    assert!(alpha_at(0) < 8 && alpha_at(63) > 247, "gradient survives resampling: {} {}", alpha_at(0), alpha_at(63));
}

#[test]
fn invert_clear_and_undo_mask() {
    let Some(mut engine) = engine() else { return };
    let mut doc = Document::default();
    let id = add(&mut engine, &mut doc, LayerKind::Paint);
    engine.sync_locks(&doc);
    engine.mask_op(id, None);
    assert!(engine.read_layer(id).unwrap().mask.iter().all(|&v| v == 0), "invert of a white mask is black");
    assert!(engine.undo(&mut doc));
    assert!(engine.read_layer(id).unwrap().mask.iter().all(|&v| v == 255), "undo restores white");
    engine.mask_op(id, Some(0.0));
    assert!(engine.read_layer(id).unwrap().mask.iter().all(|&v| v == 0));
    engine.mask_op(id, Some(1.0));
    assert!(engine.read_layer(id).unwrap().mask.iter().all(|&v| v == 255));
}

#[test]
fn mask_from_alpha_copies_coverage() {
    let Some(mut engine) = engine() else { return };
    let mut doc = Document::default();
    let id = add(&mut engine, &mut doc, LayerKind::Paint);
    write_gradient_paint(&mut engine, id);
    assert!(engine.mask_from_alpha(&doc, id));
    let mask = engine.read_layer(id).unwrap().mask;
    let n = RES as usize;
    for x in [0usize, 40, 90, 127] {
        let expect = (x * 255 / (n - 1)) as i32;
        let got = mask[x] as i32;
        assert!((got - expect).abs() <= 1, "x={x}: mask {got} vs alpha {expect}");
    }
    assert!(engine.undo(&mut doc));
    assert!(engine.read_layer(id).unwrap().mask.iter().all(|&v| v == 255));
}

#[test]
fn bake_generators_into_mask_keeps_composite() {
    let Some(mut engine) = engine() else { return };
    let mut doc = Document::default();
    let mut l = fill(&mut doc, [0.8, 0.3, 0.1], 1.0);
    l.generator.mode = MaskGenerator::Noise;
    l.generator.noise_scale = 6.0;
    l.generator.noise_amount = 0.5;
    let id = push(&mut engine, &mut doc, l);
    engine.sync_locks(&doc);
    let before = composite_material(&mut engine, &doc);

    assert!(engine.bake_generators(&mut doc, id));
    let layer = doc.layer(id).unwrap();
    assert_eq!(layer.generator.mode, MaskGenerator::None);
    assert!(layer.mask_stack.is_empty());
    let after = composite_material(&mut engine, &doc);
    let d = max_diff(&before, &after);
    assert!(d < 0.02, "composite changed by {d} after the bake");

    let mask = engine.read_layer(id).unwrap().mask;
    let (lo, hi) = (mask.iter().min().copied().unwrap(), mask.iter().max().copied().unwrap());
    assert!(hi - lo > 20, "the mask holds the noise values ({lo}..{hi})");

    // One undo step brings back the generator and the white mask.
    assert!(engine.undo(&mut doc));
    assert_eq!(doc.layer(id).unwrap().generator.mode, MaskGenerator::Noise);
    assert!(engine.read_layer(id).unwrap().mask.iter().all(|&v| v == 255));
}

#[test]
fn bake_refuses_paint_and_plain_layers() {
    let Some(mut engine) = engine() else { return };
    let mut doc = Document::default();
    let paint = add(&mut engine, &mut doc, LayerKind::Paint);
    assert!(!engine.bake_generators(&mut doc, paint));
    let f = fill(&mut doc, [0.5; 3], 1.0);
    let plain = push(&mut engine, &mut doc, f);
    let undo = engine.undo_len();
    assert!(!engine.bake_generators(&mut doc, plain), "no generator to bake");
    assert_eq!(engine.undo_len(), undo, "nothing recorded");
}

#[test]
fn export_content_and_mask_write_pngs() {
    let Some(mut engine) = engine() else { return };
    let mut doc = Document::default();
    let id = add(&mut engine, &mut doc, LayerKind::Paint);
    write_gradient_paint(&mut engine, id);
    let base = scratch("content.png");
    let files = engine.export_layer_content(id, &base, true).unwrap();
    assert_eq!(files.len(), 4, "color plus roughness, metallic and height");
    let img = image::open(&base).unwrap().to_rgba8();
    assert_eq!(img.dimensions(), (RES, RES));
    assert_eq!(img.get_pixel(0, 0).0, [200, 40, 40, 0]);
    assert_eq!(img.get_pixel(RES - 1, 0).0[3], 255);
    let rough = image::open(scratch("content_roughness.png")).unwrap().to_luma8();
    assert_eq!(rough.get_pixel(5, 5).0[0], 100);
    let height = image::open(scratch("content_height.png")).unwrap().to_luma16();
    assert_eq!(height.dimensions(), (RES, RES));
    assert!((height.get_pixel(3, 3).0[0] as f32 - 0.7 * 65535.0).abs() < 300.0);

    engine.mask_op(id, Some(0.5));
    let mpath = scratch("mask.png");
    engine.export_layer_mask(id, &mpath).unwrap();
    let m = image::open(&mpath).unwrap().to_luma8();
    assert_eq!(m.dimensions(), (RES, RES));
    assert!((m.get_pixel(7, 7).0[0] as i32 - 128).abs() <= 1);
}

#[test]
fn import_mask_from_gradient_png() {
    let Some(mut engine) = engine() else { return };
    let mut doc = Document::default();
    let id = add(&mut engine, &mut doc, LayerKind::Paint);
    let path = scratch("gradient.png");
    let img = image::GrayImage::from_fn(RES, RES, |x, _| image::Luma([(x * 255 / (RES - 1)) as u8]));
    img.save(&path).unwrap();
    engine.import_mask(&doc, id, &path, false).unwrap();
    let mask = engine.read_layer(id).unwrap().mask;
    let n = RES as usize;
    assert!(mask[0] < 8 && mask[n - 1] > 247, "dark on the left, bright on the right");
    assert!(mask[n / 4] < mask[n / 2] && mask[n / 2] < mask[3 * n / 4], "monotonic gradient");
    assert!(engine.undo(&mut doc));
    assert!(engine.read_layer(id).unwrap().mask.iter().all(|&v| v == 255));
}

#[test]
fn rasterize_fill_matches_its_composite() {
    let Some(mut engine) = engine() else { return };
    let mut doc = Document::default();
    // A paint layer below, so the blend has something to act on.
    add(&mut engine, &mut doc, LayerKind::Paint);
    let mut f = fill(&mut doc, [0.9, 0.4, 0.2], 0.8);
    f.generator.mode = MaskGenerator::Noise;
    f.generator.noise_scale = 5.0;
    f.generator.noise_amount = 0.5;
    f.name = "Rust".into();
    let id = push(&mut engine, &mut doc, f);
    engine.sync_locks(&doc);
    let before = composite_material(&mut engine, &doc);

    let new = engine.rasterize_fill(&mut doc, id).unwrap();
    let l = doc.layer(new).unwrap();
    assert_eq!(l.kind, LayerKind::Paint);
    assert_eq!(l.name, "Rust");
    assert!((l.opacity - 0.8).abs() < 1e-6);
    assert_eq!(doc.index_of(new), Some(1), "the paint layer takes the fill's place");
    let after = composite_material(&mut engine, &doc);
    let d = max_diff(&before, &after);
    assert!(d < 0.02, "rasterized composite differs by {d}");

    assert!(engine.undo(&mut doc));
    assert_eq!(doc.layer(id).unwrap().kind, LayerKind::Fill);
}

#[test]
fn locked_layers_refuse_writes() {
    let Some(mut engine) = engine() else { return };
    let mut doc = Document::default();
    let mut l = fill(&mut doc, [0.5; 3], 1.0);
    l.generator.mode = MaskGenerator::Noise;
    l.locked = true;
    let id = push(&mut engine, &mut doc, l);
    engine.sync_locks(&doc);
    let mut paint = doc.new_layer(LayerKind::Paint);
    paint.locked = true;
    let pid = push(&mut engine, &mut doc, paint);
    engine.sync_locks(&doc);
    let undo_before = engine.undo_len();

    assert!(!engine.bake_generators(&mut doc, id));
    assert!(!engine.mask_from_alpha(&doc, pid));
    assert!(!engine.mask_from_color_id(&doc, id));
    assert!(engine.import_mask(&doc, id, &scratch("gradient.png"), false).is_err());
    assert!(engine.rasterize_fill(&mut doc, id).is_none());
    engine.mask_op(pid, None);
    engine.mask_op(id, Some(0.0));
    assert!(engine.read_layer(pid).unwrap().mask.iter().all(|&v| v == 255));
    assert!(engine.read_layer(id).unwrap().mask.iter().all(|&v| v == 255));
    assert_eq!(doc.layer(id).unwrap().generator.mode, MaskGenerator::Noise, "bake didn't change the layer");
    assert_eq!(engine.undo_len(), undo_before, "refused operations record nothing");
    // Copying a locked layer is reading, so it still works.
    assert!(engine.copy_layers(&doc, pid).is_some());
}
