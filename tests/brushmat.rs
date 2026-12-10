//! Textured brush materials: a brush whose sources are images or patterns paints those
//! values (`engine/brushmat.rs`, `apply.wgsl`).

use std::io::Cursor;
use std::path::Path;
use texforge::camera::OrbitCamera;
use texforge::document::*;
use texforge::engine::{Dab, Engine, UvView, ViewSettings};
use texforge::mesh::Mesh;

const RES: u32 = 256;

fn setup() -> Option<(Engine, Document, LayerId, Mesh)> {
    let Ok((device, queue, _)) = texforge::headless_device() else {
        eprintln!("no GPU adapter, skipping");
        return None;
    };
    let mesh = Mesh::load(Path::new("tests/fixtures/torus.obj")).unwrap();
    let mut engine = Engine::new(device, queue, Mesh::load(Path::new("tests/fixtures/torus.obj")).unwrap(), RES);
    let mut doc = Document::default();
    let layer = doc.new_layer(LayerKind::Paint);
    let id = layer.id;
    engine.add_layer(&layer);
    doc.layers.push(layer);
    doc.selected = Some(id);
    engine.composite(&doc);
    Some((engine, doc, id, mesh))
}

/// 8x8 pixel checkerboard of red and blue, PNG encoded.
fn checker_png() -> Vec<u8> {
    let img = image::RgbaImage::from_fn(8, 8, |x, y| if (x + y) % 2 == 0 { image::Rgba([255, 0, 0, 255]) } else { image::Rgba([0, 0, 255, 255]) });
    let mut buf = Vec::new();
    img.write_to(&mut Cursor::new(&mut buf), image::ImageFormat::Png).unwrap();
    buf
}

fn register_checker(engine: &mut Engine) -> ImageId {
    engine.import_image_bytes("checker.png", checker_png()).unwrap()
}

fn red_brush() -> Brush {
    let mut b = Brush { radius: 40.0, hardness: 1.0, flow: 1.0, ..Brush::default() };
    b.material.color = [1.0, 0.0, 0.0];
    b
}

/// Full-coverage 2D view: the texture fills 512 px, 2 px per texel.
fn square_view() -> UvView {
    UvView { offset: [0.0, 0.0], scale: 512.0, width: 512, height: 512 }
}

fn dab(x: f32, y: f32, radius: f32) -> Dab {
    Dab { x, y, radius, strength: 1.0, angle: 0.0 }
}

/// A 2D stroke covering the middle of the texture (texels 64..192).
fn uv_stroke(engine: &mut Engine, id: LayerId, brush: &Brush) {
    assert!(engine.begin_stroke_uv(id, PaintTarget::Content, &square_view()));
    engine.stroke_dabs(&[dab(256.0, 256.0, 200.0)], brush, Tool::Paint);
    engine.end_stroke();
}

fn texel_rgb(px: &texforge::engine::LayerPixels, x: u32, y: u32) -> [u8; 4] {
    let i = ((y * RES + x) * 4) as usize;
    [px.a[i], px.a[i + 1], px.a[i + 2], px.a[i + 3]]
}

fn is_red(c: [u8; 4]) -> bool {
    c[3] > 128 && c[0] > 200 && c[2] < 60
}

fn is_blue(c: [u8; 4]) -> bool {
    c[3] > 128 && c[2] > 200 && c[0] < 60
}

#[test]
fn default_sources_paint_exactly_the_flat_material() {
    let Some((mut engine, mut doc, id, _)) = setup() else { return };
    let flat = red_brush();
    uv_stroke(&mut engine, id, &flat);
    let flat_px = engine.read_layer(id).unwrap();
    assert!(engine.undo(&mut doc));
    // Explicit default sources take the same path as no sources at all.
    let explicit = Brush { sources: FillSources::default(), ..red_brush() };
    uv_stroke(&mut engine, id, &explicit);
    let px = engine.read_layer(id).unwrap();
    assert_eq!(px.a, flat_px.a);
    assert_eq!(px.b, flat_px.b);
    assert_eq!(px.h, flat_px.h);
    assert_eq!(engine.brush_material_resolves(), 0, "flat brushes never resolve");
    // The flat stroke really is red.
    assert!(is_red(texel_rgb(&flat_px, 128, 128)));
}

#[test]
fn image_source_paints_the_checker_pattern_inside_the_stroke_only() {
    let Some((mut engine, _doc, id, _)) = setup() else { return };
    let img = register_checker(&mut engine);
    let mut brush = red_brush();
    brush.sources.channels[0] = ChannelSource { kind: SourceKind::Image, image: Some(img), ..Default::default() };
    brush.sources.tiling = [4.0, 4.0];
    uv_stroke(&mut engine, id, &brush);
    let px = engine.read_layer(id).unwrap();

    // Both checker colors appear inside the stroke.
    let (mut reds, mut blues) = (0, 0);
    for y in 0..RES {
        for x in 0..RES {
            let c = texel_rgb(&px, x, y);
            if is_red(c) {
                reds += 1;
            } else if is_blue(c) {
                blues += 1;
            }
        }
    }
    assert!(reds > 500 && blues > 500, "reds {reds} blues {blues}");

    // The 8x8 image covers 8 texels per cell (4 tiles of 64 texels). Block centers alternate
    // along both axes, away from the stroke edge.
    for by in 0..4u32 {
        for bx in 0..4u32 {
            // Cell centers: texel = 8k + 4 (one image pixel is 8 texels at tiling 4).
            let (x, y) = (76 + bx * 16, 76 + by * 16);
            let c = texel_rgb(&px, x, y);
            let right = texel_rgb(&px, x + 8, y);
            let down = texel_rgb(&px, x, y + 8);
            assert!(is_red(c) || is_blue(c), "block center {x},{y}: {c:?}");
            assert_ne!(is_red(c), is_red(right), "neighbours along x differ at {x},{y}");
            assert_ne!(is_red(c), is_red(down), "neighbours along y differ at {x},{y}");
        }
    }

    // Outside the stroke nothing is painted.
    assert_eq!(texel_rgb(&px, 4, 4)[3], 0);
    assert_eq!(texel_rgb(&px, RES - 4, RES - 4)[3], 0);
}

#[test]
fn procedural_roughness_varies_across_the_stroke() {
    let Some((mut engine, _doc, id, _)) = setup() else { return };
    let mut brush = red_brush();
    brush.sources.channels[1] = ChannelSource { kind: SourceKind::Procedural, scale: 8.0, ..Default::default() };
    uv_stroke(&mut engine, id, &brush);
    let px = engine.read_layer(id).unwrap();
    let rough: Vec<u8> = (0..RES * RES).filter(|i| px.a[(*i * 4 + 3) as usize] > 128).map(|i| px.b[(i * 4) as usize]).collect();
    assert!(!rough.is_empty());
    let (lo, hi) = (rough.iter().min().unwrap(), rough.iter().max().unwrap());
    assert!(hi - lo > 60, "roughness spread {lo}..{hi}");
}

#[test]
fn triplanar_image_stroke_in_3d_paints_both_colors() {
    let Some((mut engine, mut doc, id, _)) = setup() else { return };
    let img = register_checker(&mut engine);
    let mut brush = red_brush();
    brush.radius = 30.0;
    brush.sources.channels[0] = ChannelSource { kind: SourceKind::Image, image: Some(img), ..Default::default() };
    brush.sources.projection = Projection::Triplanar;
    brush.sources.triplanar_scale = 4.0;
    engine.render_viewport(&OrbitCamera::default(), 256, 256, &ViewSettings::default());
    assert!(engine.begin_stroke(id, PaintTarget::Content));
    engine.stroke_dabs(&[dab(128.0, 128.0, 60.0)], &brush, Tool::Paint);
    engine.end_stroke();
    let px = engine.read_layer(id).unwrap();
    let painted: Vec<[u8; 4]> = px.a.chunks(4).filter(|c| c[3] > 128).map(|c| [c[0], c[1], c[2], c[3]]).collect();
    assert!(painted.len() > 200, "painted {}", painted.len());
    assert!(painted.iter().any(|c| is_red(*c)) && painted.iter().any(|c| is_blue(*c)), "both checker colors");
    assert!(engine.undo(&mut doc));
}

#[test]
fn polygon_fill_paints_the_texture() {
    let Some((mut engine, mut doc, id, mesh)) = setup() else { return };
    let img = register_checker(&mut engine);
    let mut brush = red_brush();
    brush.sources.channels[0] = ChannelSource { kind: SourceKind::Image, image: Some(img), ..Default::default() };
    brush.sources.tiling = [4.0, 4.0];
    let faces: Vec<u32> = (0..(mesh.indices.len() / 3) as u32).collect();
    assert!(engine.fill_faces(id, PaintTarget::Content, &faces, &brush, false));
    let px = engine.read_layer(id).unwrap();
    let painted: Vec<[u8; 4]> = px.a.chunks(4).filter(|c| c[3] > 128).map(|c| [c[0], c[1], c[2], c[3]]).collect();
    assert!(painted.len() > 1000);
    let reds = painted.iter().filter(|c| is_red(**c)).count();
    let blues = painted.iter().filter(|c| is_blue(**c)).count();
    assert!(reds > 100 && blues > 100, "reds {reds} blues {blues}");
    assert!(engine.undo(&mut doc));
}

#[test]
fn changing_sources_re_resolves_and_unchanged_sources_do_not() {
    let Some((mut engine, mut doc, id, _)) = setup() else { return };
    let img = register_checker(&mut engine);
    let mut brush = red_brush();
    brush.sources.channels[0] = ChannelSource { kind: SourceKind::Image, image: Some(img), ..Default::default() };
    brush.sources.tiling = [4.0, 4.0];
    uv_stroke(&mut engine, id, &brush);
    assert_eq!(engine.brush_material_resolves(), 1);
    assert!(engine.undo(&mut doc));
    uv_stroke(&mut engine, id, &brush);
    assert_eq!(engine.brush_material_resolves(), 1, "same sources: no re-render");
    assert!(engine.undo(&mut doc));

    // New tiling: the stroke changes (the new pattern is resolved, not the old one).
    let before = engine.read_layer(id).unwrap();
    brush.sources.tiling = [1.0, 1.0];
    uv_stroke(&mut engine, id, &brush);
    assert_eq!(engine.brush_material_resolves(), 2);
    let px = engine.read_layer(id).unwrap();
    assert_ne!(px.a, before.a, "new tiling paints a different pattern");
    assert!(engine.undo(&mut doc));

    // A different image is another resolve.
    let other = engine.import_image_bytes("solid.png", {
        let mut buf = Vec::new();
        image::RgbaImage::from_pixel(4, 4, image::Rgba([0, 255, 0, 255])).write_to(&mut Cursor::new(&mut buf), image::ImageFormat::Png).unwrap();
        buf
    }).unwrap();
    brush.sources.channels[0].image = Some(other);
    uv_stroke(&mut engine, id, &brush);
    assert_eq!(engine.brush_material_resolves(), 3);
    let px = engine.read_layer(id).unwrap();
    let c = texel_rgb(&px, 128, 128);
    assert!(c[1] > 200 && c[0] < 60, "green {c:?}");
}

#[test]
fn missing_image_falls_back_to_the_flat_material() {
    let Some((mut engine, mut doc, id, _)) = setup() else { return };
    let mut brush = red_brush();
    brush.sources.channels[0] = ChannelSource { kind: SourceKind::Image, image: Some(987_654), ..Default::default() };
    uv_stroke(&mut engine, id, &brush);
    let px = engine.read_layer(id).unwrap();
    assert!(is_red(texel_rgb(&px, 128, 128)), "falls back to the constant red");
    assert!(engine.undo(&mut doc));
}

