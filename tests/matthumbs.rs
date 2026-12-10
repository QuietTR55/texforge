//! Material thumbnails: the preview renderer shows the material on a sphere, is deterministic,
//! tells materials apart, and leaves the painting engine untouched.

use std::path::Path;
use texforge::document::*;
use texforge::engine::{Dab, Engine, ViewSettings};
use texforge::mesh::Mesh;
use texforge::camera::OrbitCamera;
use texforge::thumbs::{fill_material, ThumbRenderer, THUMB_SIZE};

fn gpu() -> Option<(texforge::wgpu::Device, texforge::wgpu::Queue)> {
    match texforge::headless_device() {
        Ok((d, q, _)) => Some((d, q)),
        Err(_) => {
            eprintln!("no GPU adapter, skipping");
            None
        }
    }
}

const VIEW: u32 = 256;

/// Torus engine with one paint layer, rendered once so painting has a view to project through.
fn paint_setup(device: &texforge::wgpu::Device, queue: &texforge::wgpu::Queue) -> (Engine, Document, LayerId) {
    let mesh = Mesh::load(Path::new("tests/fixtures/torus.obj")).unwrap();
    let mut engine = Engine::new(device.clone(), queue.clone(), mesh, 256);
    let mut doc = Document::default();
    let layer = doc.new_layer(LayerKind::Paint);
    let id = layer.id;
    engine.add_layer(&layer);
    doc.layers.push(layer);
    doc.selected = Some(id);
    engine.composite(&doc);
    let cam = OrbitCamera { yaw: 0.0, pitch: 0.6, ..OrbitCamera::default() };
    engine.render_viewport(&cam, VIEW, VIEW, &ViewSettings::default());
    (engine, doc, id)
}

fn stroke(engine: &mut Engine, id: LayerId, x: f32, y: f32) {
    let brush = Brush { radius: 25.0, hardness: 1.0, flow: 1.0, ..Brush::default() };
    let dabs = [Dab { x, y, radius: 25.0, strength: 1.0, angle: 0.0 }];
    assert!(engine.begin_stroke(id, PaintTarget::Content), "stroke started");
    engine.stroke_dabs(&dabs, &brush, Tool::Paint);
    engine.end_stroke();
}

#[test]
fn red_metal_thumbnail_is_red_at_the_center_and_transparent_outside() {
    let Some((device, queue)) = gpu() else { return };
    let mut thumbs = ThumbRenderer::new(device, queue);
    let img = thumbs.render(&fill_material("Red metal", [0.8, 0.05, 0.05], 0.4, 1.0)).unwrap();
    assert_eq!(img.dimensions(), (THUMB_SIZE, THUMB_SIZE));
    let c = img.get_pixel(THUMB_SIZE / 2, THUMB_SIZE / 2).0;
    assert_eq!(c[3], 255, "the sphere covers the center");
    assert!(c[0] > c[1] + 40 && c[0] > c[2] + 40, "center is reddish, got {c:?}");
    let corner = img.get_pixel(0, 0).0;
    assert_eq!(corner[3], 0, "background corner is transparent, got {corner:?}");
    println!("red metal center {c:?}, corner {corner:?}");
}

#[test]
fn different_materials_give_different_thumbnails() {
    let Some((device, queue)) = gpu() else { return };
    let mut thumbs = ThumbRenderer::new(device, queue);
    let red = thumbs.render(&fill_material("Red metal", [0.8, 0.05, 0.05], 0.4, 1.0)).unwrap();
    let blue = thumbs.render(&fill_material("Blue plastic", [0.05, 0.1, 0.8], 0.6, 0.0)).unwrap();
    let differing = red.pixels().zip(blue.pixels()).filter(|(a, b)| a != b).count();
    assert!(differing > 200, "materials look alike ({differing} pixels differ)");
    println!("{differing} of {} pixels differ", THUMB_SIZE * THUMB_SIZE);
}

#[test]
fn same_material_renders_identical_pixels() {
    let Some((device, queue)) = gpu() else { return };
    let mut thumbs = ThumbRenderer::new(device, queue);
    let sm = fill_material("Gold", [1.0, 0.77, 0.34], 0.25, 1.0);
    let first = thumbs.render(&sm).unwrap();
    // Something else in between must not leak into the next render.
    thumbs.render(&fill_material("Rubber", [0.09, 0.09, 0.09], 0.9, 0.0)).unwrap();
    let second = thumbs.render(&sm).unwrap();
    assert!(first.as_raw() == second.as_raw(), "same material, different pixels");
    println!("deterministic: {} bytes identical", first.as_raw().len());
}

#[test]
fn preview_renderer_leaves_the_painting_engine_untouched() {
    let Some((device, queue)) = gpu() else { return };

    // Reference: two strokes, no preview.
    let (mut plain, _, id) = paint_setup(&device, &queue);
    stroke(&mut plain, id, 90.0, 120.0);
    stroke(&mut plain, id, 160.0, 130.0);
    let want = plain.read_layer(id).unwrap();
    let painted = want.a.chunks(4).filter(|c| c[3] > 0).count();
    assert!(painted > 0, "the reference stroke painted something");

    // Same strokes with a preview render in between.
    let (mut with, _, id2) = paint_setup(&device, &queue);
    stroke(&mut with, id2, 90.0, 120.0);
    let mut thumbs = ThumbRenderer::new(device.clone(), queue.clone());
    thumbs.render(&fill_material("Red metal", [0.8, 0.05, 0.05], 0.4, 1.0)).unwrap();
    stroke(&mut with, id2, 160.0, 130.0);
    let got = with.read_layer(id2).unwrap();

    assert!(want.a == got.a, "color pixels changed by the preview render");
    assert!(want.b == got.b, "material pixels changed by the preview render");
    assert!(want.mask == got.mask, "mask changed by the preview render");
    println!("painting identical with a preview in between ({painted} painted texels)");
}
