//! The per-layer generator buffer reuse (`Engine::gen_group`) must not change any result. Each
//! checkpoint compares the long-lived engine, which rewrites its reused buffers, with a fresh
//! engine built from the same document, bit for bit.

use half::f16;
use texforge::document::*;
use texforge::engine::Engine;
use texforge::mesh::Mesh;
use texforge::wgpu;

const RES: u32 = 64;

/// False (with a note) when there is no GPU adapter.
fn device() -> Option<(wgpu::Device, wgpu::Queue)> {
    match texforge::headless_device() {
        Ok((d, q, _)) => Some((d, q)),
        Err(_) => {
            eprintln!("no GPU adapter, skipping");
            None
        }
    }
}

fn png(rgb: [u8; 3]) -> Vec<u8> {
    let mut out = Vec::new();
    let img = image::RgbaImage::from_fn(8, 8, |x, y| image::Rgba([rgb[0] ^ (x as u8 * 16), rgb[1], rgb[2] ^ (y as u8 * 16), 255]));
    img.write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Png).unwrap();
    out
}

/// Images the document refers to: (id, bytes). Registered in every engine under the same id.
type Images = Vec<(ImageId, Vec<u8>)>;

/// A 12-layer stack covering every path that builds a generator group: procedural and image
/// fills, a world gradient, a folder with members, an anchor paint layer read by a fill, a
/// mask stack, a filter and an adjustment.
fn stack(doc: &mut Document, images: &Images) -> Vec<Layer> {
    let mut out = Vec::new();
    let mut paint = doc.new_layer(LayerKind::Paint);
    paint.anchor = true;
    let anchor_id = paint.id;
    out.push(paint);
    let mut noise = doc.new_layer(LayerKind::Fill);
    noise.generator.mode = MaskGenerator::Noise;
    noise.fill = Material { color: [0.1, 0.6, 0.2], roughness: 0.3, metallic: 0.0, height: 0.5, enabled: [true; 4], ..Default::default() };
    noise.mask_stack.push(MaskEffect { generator: GeneratorParams { mode: MaskGenerator::Cavity, ..Default::default() }, op: MaskOp::Multiply, ..Default::default() });
    out.push(noise);
    let mut grad = doc.new_layer(LayerKind::Fill);
    grad.generator.mode = MaskGenerator::WorldGradient;
    grad.world.axis = [0.0, 1.0, 0.0];
    grad.fill = Material { color: [0.8, 0.2, 0.1], roughness: 0.5, metallic: 0.0, height: 0.5, enabled: [true; 4], ..Default::default() };
    out.push(grad);
    out.push(doc.new_layer(LayerKind::Adjustment));
    let mut img = doc.new_layer(LayerKind::Fill);
    img.generator.mode = MaskGenerator::Cavity;
    img.sources.channel_mut(0).kind = SourceKind::Image;
    img.sources.channel_mut(0).image = Some(images[0].0);
    img.fill = Material { color: [1.0, 1.0, 1.0], roughness: 0.4, metallic: 0.0, height: 0.5, enabled: [true; 4], ..Default::default() };
    out.push(img);
    let folder = doc.new_layer(LayerKind::Folder);
    let fid = folder.id;
    out.push(folder);
    for i in 0..2 {
        let mut m = doc.new_layer(LayerKind::Fill);
        m.generator.mode = if i == 0 { MaskGenerator::Edges } else { MaskGenerator::Top };
        m.fill = Material { color: [0.3, 0.3, 0.9], roughness: 0.6, metallic: 0.2, height: 0.5, enabled: [true; 4], ..Default::default() };
        m.parent = Some(fid);
        out.push(m);
    }
    let mut anchored = doc.new_layer(LayerKind::Fill);
    anchored.generator.mode = MaskGenerator::Anchor;
    anchored.world.anchor_layer = Some(anchor_id);
    anchored.fill = Material { color: [0.9, 0.9, 0.1], roughness: 0.5, metallic: 0.0, height: 0.5, enabled: [true; 4], ..Default::default() };
    out.push(anchored);
    let mut blur = doc.new_layer(LayerKind::Filter);
    blur.filter.radius = 3.0;
    out.push(blur);
    let mut multi = doc.new_layer(LayerKind::Fill);
    multi.generator.mode = MaskGenerator::Gradient;
    multi.mask_stack.push(MaskEffect { generator: GeneratorParams { mode: MaskGenerator::Noise, ..Default::default() }, op: MaskOp::Add, ..Default::default() });
    multi.mask_stack.push(MaskEffect { generator: GeneratorParams { mode: MaskGenerator::Top, ..Default::default() }, op: MaskOp::Max, ..Default::default() });
    multi.fill = Material { color: [0.5, 0.5, 0.5], roughness: 0.7, metallic: 0.0, height: 0.5, enabled: [true; 4], ..Default::default() };
    out.push(multi);
    let mut tail = doc.new_layer(LayerKind::Fill);
    tail.generator.mode = MaskGenerator::Edges;
    tail.fill = Material { color: [0.2, 0.8, 0.8], roughness: 0.2, metallic: 0.5, height: 0.5, enabled: [true; 4], ..Default::default() };
    out.push(tail);
    out
}

/// A new engine on `mesh` at `res` with the images and layers of `doc`, composited.
fn fresh(dq: &(wgpu::Device, wgpu::Queue), mesh: Mesh, res: u32, doc: &Document, images: &Images) -> Vec<f16> {
    let mut engine = Engine::new(dq.0.clone(), dq.1.clone(), mesh, res);
    for (id, bytes) in images {
        engine.register_image(*id, "img.png", bytes.clone()).unwrap();
    }
    for l in &doc.layers {
        engine.add_layer(l);
    }
    engine.composite(doc);
    bits(&engine)
}

fn bits(engine: &Engine) -> Vec<f16> {
    let (a, b) = engine.read_material();
    a.into_iter().chain(b).collect()
}

/// Compares the reused engine with a fresh one. Both must hold the same content exactly.
fn check(what: &str, reused: &mut Engine, dq: &(wgpu::Device, wgpu::Queue), mesh: Mesh, res: u32, doc: &Document, images: &Images) {
    reused.composite(doc);
    let got = bits(reused);
    let want = fresh(dq, mesh, res, doc, images);
    assert_eq!(got.len(), want.len());
    let differs = got.iter().zip(&want).filter(|(a, b)| a.to_bits() != b.to_bits()).count();
    assert_eq!(differs, 0, "{what}: {differs} texels differ from a fresh engine");
    let lit = got.iter().filter(|v| v.to_f32() != 0.0).count();
    assert!(lit > 0, "{what}: the composite is empty, the test proves nothing");
    println!("{what}: {} values identical to a fresh engine ({lit} non-zero)", got.len());
}

#[test]
fn reused_generator_buffers_match_fresh_engine() {
    let Some(dq) = device() else { return };
    let mut doc = Document::default();
    let mut images: Images = Vec::new();
    let mut reused = Engine::new(dq.0.clone(), dq.1.clone(), Mesh::sphere(48, 48), RES);
    let id = reused.import_image_bytes("a.png", png([200, 90, 30])).unwrap();
    images.push((id, png([200, 90, 30])));
    for l in stack(&mut doc, &images) {
        reused.add_layer(&l);
        doc.layers.push(l);
    }
    doc.selected = doc.layers.first().map(|l| l.id);
    let sphere = || Mesh::sphere(48, 48);
    check("12-layer stack", &mut reused, &dq, sphere(), RES, &doc, &images);

    // A fill parameter edit reaches the composite.
    let fill_at = doc.layers.iter().position(|l| l.kind == LayerKind::Fill && l.generator.mode == MaskGenerator::Noise).unwrap();
    doc.layers[fill_at].fill.color = [0.9, 0.1, 0.7];
    check("fill color edit", &mut reused, &dq, sphere(), RES, &doc, &images);

    // Undo and redo of an undoable layer change.
    let before = doc.layers.clone();
    let sel = doc.selected;
    let mut extra = doc.new_layer(LayerKind::Fill);
    extra.generator.mode = MaskGenerator::Cavity;
    reused.add_layer(&extra);
    doc.layers.push(extra);
    reused.record_layers(&doc, before, sel);
    check("after adding a layer", &mut reused, &dq, sphere(), RES, &doc, &images);
    assert!(reused.undo(&mut doc));
    check("after undo", &mut reused, &dq, sphere(), RES, &doc, &images);
    assert!(reused.redo(&mut doc));
    check("after redo", &mut reused, &dq, sphere(), RES, &doc, &images);

    // Swapping the image a fill reads.
    let new_bytes = png([30, 200, 90]);
    let id2 = reused.import_image_bytes("b.png", new_bytes.clone()).unwrap();
    images.push((id2, new_bytes));
    let img_at = doc.layers.iter().position(|l| l.sources.channel(0).kind == SourceKind::Image).unwrap();
    doc.layers[img_at].sources.channel_mut(0).image = Some(id2);
    check("image swap", &mut reused, &dq, sphere(), RES, &doc, &images);

    // Resolution change.
    reused.set_resolution(96);
    check("set_resolution 96", &mut reused, &dq, sphere(), 96, &doc, &images);

    // Mesh change.
    reused.set_mesh(Mesh::sphere(24, 24));
    check("set_mesh", &mut reused, &dq, Mesh::sphere(24, 24), 96, &doc, &images);
}
