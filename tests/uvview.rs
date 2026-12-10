//! The 2D texture view: pan/zoom math, rendering, and painting in UV space.

use std::path::Path;
use texforge::camera::OrbitCamera;
use texforge::document::*;
use texforge::engine::{Dab, Engine, UvMode, UvView, UvViewOptions, ViewSettings};
use texforge::mesh::Mesh;

const RES: u32 = 256;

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

fn red_brush(radius: f32) -> Brush {
    let mut b = Brush { radius, hardness: 1.0, flow: 1.0, ..Brush::default() };
    b.material.color = [1.0, 0.0, 0.0];
    b
}

/// The 2D view the painting tests use: the texture fills a 512 px square, 2 px per texel.
fn square_view() -> UvView {
    UvView { offset: [0.0, 0.0], scale: 512.0, width: 512, height: 512 }
}

/// Texels of the layer whose alpha is set, as (x, y).
fn painted(engine: &Engine, id: LayerId) -> Vec<(i32, i32)> {
    let px = engine.read_layer(id).unwrap();
    px.a.chunks(4)
        .enumerate()
        .filter(|(_, c)| c[3] > 128)
        .map(|(i, _)| ((i % RES as usize) as i32, (i / RES as usize) as i32))
        .collect()
}

fn dab(x: f32, y: f32, radius: f32) -> Dab {
    Dab { x, y, radius, strength: 1.0, angle: 0.0 }
}

#[test]
fn view_math_round_trips_and_zooms_around_the_cursor() {
    let mut v = UvView::fit(800, 600);
    // Centered square with a margin.
    assert!(v.scale < 600.0 && v.scale > 400.0);
    let mid = v.uv_to_px([0.5, 0.5]);
    assert!((mid[0] - 400.0).abs() < 1e-3 && (mid[1] - 300.0).abs() < 1e-3);
    let p = [123.0, 456.0];
    let back = v.uv_to_px(v.px_to_uv(p));
    assert!((back[0] - p[0]).abs() < 1e-3 && (back[1] - p[1]).abs() < 1e-3);

    let cursor = [500.0, 200.0];
    let uv_before = v.px_to_uv(cursor);
    v.zoom_at(cursor, 3.0, RES);
    let uv_after = v.px_to_uv(cursor);
    assert!((uv_before[0] - uv_after[0]).abs() < 1e-5 && (uv_before[1] - uv_after[1]).abs() < 1e-5);
    assert!(v.scale > 3.0 * 400.0);
    // The zoom is bounded.
    v.zoom_at(cursor, 1e9, RES);
    assert!(v.scale <= RES as f32 * 64.0 + 1.0);
    v.zoom_at(cursor, 1e-9, RES);
    assert!(v.scale >= 32.0 - 1e-3);
    // Panning moves the image 1:1.
    let before = v.uv_to_px([0.25, 0.25]);
    v.pan(10.0, -5.0);
    let after = v.uv_to_px([0.25, 0.25]);
    assert!((after[0] - before[0] - 10.0).abs() < 1e-3 && (after[1] - before[1] + 5.0).abs() < 1e-3);
}

#[test]
fn dab_in_uv_space_paints_around_the_texel_it_is_over() {
    let Some((mut engine, _doc, id)) = setup() else { return };
    // No 3D render happened: painting in 2D must not need a camera.
    let view = square_view();
    let brush = red_brush(10.0);
    assert!(engine.begin_stroke_uv(id, PaintTarget::Content, &view));
    assert!(engine.is_uv_stroke());
    // UV (0.25, 0.5) is texel (64, 128); a 20 px radius is 10 texels.
    let center = view.uv_to_px([0.25, 0.5]);
    engine.stroke_dabs(&[dab(center[0], center[1], 20.0)], &brush, Tool::Paint);
    engine.end_stroke();
    assert!(!engine.is_uv_stroke());

    let texels = painted(&engine, id);
    assert!(texels.len() > 250 && texels.len() < 380, "disc of radius 10 texels, got {}", texels.len());
    assert!(texels.contains(&(64, 128)));
    for &(x, y) in &texels {
        let d = (((x - 64) * (x - 64) + (y - 128) * (y - 128)) as f32).sqrt();
        assert!(d <= 11.0, "texel ({x},{y}) is {d} from the dab");
    }
    // Nothing on the far side of the texture.
    assert!(!texels.iter().any(|&(x, _)| x > 100));
    // The stroke is red.
    let px = engine.read_layer(id).unwrap();
    let i = (128 * RES as usize + 64) * 4;
    assert_eq!(&px.a[i..i + 4], &[255, 0, 0, 255]);
}

#[test]
fn dab_follows_the_view_pan_and_zoom() {
    let Some((mut engine, _doc, id)) = setup() else { return };
    // 4 px per texel, shifted so that UV (0.5, 0.5) = texel (128, 128) is at pixel (300, 200).
    let view = UvView { offset: [300.0 - 512.0, 200.0 - 512.0], scale: 1024.0, width: 600, height: 400 };
    let brush = red_brush(10.0);
    assert!(engine.begin_stroke_uv(id, PaintTarget::Content, &view));
    engine.stroke_dabs(&[dab(300.0, 200.0, 40.0)], &brush, Tool::Paint); // 40 px = 10 texels
    engine.end_stroke();
    let texels = painted(&engine, id);
    assert!(texels.contains(&(128, 128)));
    let (sx, sy) = texels.iter().fold((0, 0), |a, t| (a.0 + t.0, a.1 + t.1));
    let n = texels.len() as i32;
    assert!((sx / n - 128).abs() <= 1 && (sy / n - 128).abs() <= 1, "centroid {} {}", sx / n, sy / n);
    assert!(texels.iter().all(|&(x, y)| ((x - 128).pow(2) + (y - 128).pow(2)) <= 11 * 11));
}

#[test]
fn uv_stroke_undoes_and_redoes() {
    let Some((mut engine, mut doc, id)) = setup() else { return };
    let view = square_view();
    let brush = red_brush(10.0);
    assert!(engine.begin_stroke_uv(id, PaintTarget::Content, &view));
    engine.stroke_dabs(&[dab(256.0, 256.0, 30.0)], &brush, Tool::Paint);
    engine.end_stroke();
    let before = painted(&engine, id).len();
    assert!(before > 100);
    let rev = engine.revision;
    assert!(engine.undo(&mut doc));
    assert_eq!(painted(&engine, id).len(), 0);
    assert!(engine.redo(&mut doc));
    assert_eq!(painted(&engine, id).len(), before);
    assert!(engine.revision > rev);
}

#[test]
fn uv_stroke_edits_show_in_the_composite() {
    let Some((mut engine, doc, id)) = setup() else { return };
    let view = square_view();
    assert!(engine.begin_stroke_uv(id, PaintTarget::Content, &view));
    engine.stroke_dabs(&[dab(256.0, 256.0, 30.0)], &red_brush(10.0), Tool::Paint);
    engine.end_stroke();
    assert!(engine.composite_dirty);
    engine.composite(&doc);
    let (color, _, _, _) = engine.sample_material([0.5, 0.5]);
    assert!(color[0] > 0.95 && color[1] < 0.05, "composite {color:?}");
}

#[test]
fn painting_in_uv_space_ignores_what_the_3d_camera_sees() {
    let Some((mut engine, mut doc, id)) = setup() else { return };
    engine.render_viewport(&OrbitCamera::default(), 256, 256, &ViewSettings::default());
    let brush = Brush { radius: 400.0, hardness: 1.0, flow: 1.0, ..Brush::default() };
    // A 3D dab covering the whole viewport only reaches the surface the camera sees.
    assert!(engine.begin_stroke(id, PaintTarget::Content));
    engine.stroke_dabs(&[dab(128.0, 128.0, 400.0)], &brush, Tool::Paint);
    engine.end_stroke();
    let visible = painted(&engine, id);
    assert!(!visible.is_empty() && visible.len() < (RES * RES) as usize * 3 / 4, "visible {}", visible.len());
    assert!(engine.undo(&mut doc));
    assert!(painted(&engine, id).is_empty());

    // A texel the camera could not reach, with its neighbours also hidden.
    let seen: std::collections::HashSet<(i32, i32)> = visible.into_iter().collect();
    let hidden = (20..RES as i32 - 20)
        .flat_map(|y| (20..RES as i32 - 20).map(move |x| (x, y)))
        .find(|&(x, y)| (-8..=8).all(|d| !seen.contains(&(x + d, y)) && !seen.contains(&(x, y + d))))
        .expect("the torus has hidden texels");
    let view = square_view();
    let c = view.uv_to_px([(hidden.0 as f32 + 0.5) / RES as f32, (hidden.1 as f32 + 0.5) / RES as f32]);
    assert!(engine.begin_stroke_uv(id, PaintTarget::Content, &view));
    engine.stroke_dabs(&[dab(c[0], c[1], 12.0)], &red_brush(6.0), Tool::Paint);
    engine.end_stroke();
    let texels = painted(&engine, id);
    assert!(texels.contains(&hidden), "hidden texel {hidden:?} was not painted");
    assert!(texels.len() > 60, "{}", texels.len());

    // 3D painting still works (and still occludes) after a 2D stroke.
    engine.render_viewport(&OrbitCamera::default(), 256, 256, &ViewSettings::default());
    assert!(engine.begin_stroke(id, PaintTarget::Content));
    assert!(!engine.is_uv_stroke());
    engine.stroke_dabs(&[dab(128.0, 128.0, 400.0)], &brush, Tool::Paint);
    engine.end_stroke();
    let all = painted(&engine, id).len();
    assert!(all > texels.len() && all < (RES * RES) as usize * 3 / 4 + texels.len(), "{all}");
}

/// Reads one pixel of the rendered 2D view.
fn pixel(img: &(u32, u32, Vec<u8>), x: u32, y: u32) -> [u8; 3] {
    let i = ((y * img.0 + x) * 4) as usize;
    [img.2[i], img.2[i + 1], img.2[i + 2]]
}

fn near(a: [u8; 3], b: [u8; 3], tol: i32) -> bool {
    a.iter().zip(b).all(|(x, y)| (*x as i32 - y as i32).abs() <= tol)
}

#[test]
fn uv_view_render_maps_texels_to_pixels_with_pan_and_zoom() {
    let Some((mut engine, doc, id)) = setup() else { return };
    // Paint a red disc of 15 texels around UV (0.5, 0.5).
    let paint_view = square_view();
    assert!(engine.begin_stroke_uv(id, PaintTarget::Content, &paint_view));
    engine.stroke_dabs(&[dab(256.0, 256.0, 30.0)], &red_brush(15.0), Tool::Paint);
    engine.end_stroke();
    engine.composite(&doc);

    // 2 px per texel, panned so UV (0, 0) is at pixel (40, -150) of a 400x200 target.
    let view = UvView { offset: [40.0, -150.0], scale: 512.0, width: 400, height: 200 };
    engine.render_uv_view(&view, &UvViewOptions::default());
    let img = engine.read_uv_view().unwrap();
    assert_eq!((img.0, img.1), (400, 200));
    let at = |u: f32, v: f32| {
        let p = view.uv_to_px([u, v]);
        (p[0].round() as u32, p[1].round() as u32)
    };
    // UV (0.5, 0.5) -> pixel (296, 106): red.
    let (x, y) = at(0.5, 0.5);
    assert_eq!((x, y), (296, 106));
    assert!(near(pixel(&img, x, y), [255, 0, 0], 3), "{:?}", pixel(&img, x, y));
    // 25 px away is still inside the 30 px disc, 45 px away is outside it.
    assert!(near(pixel(&img, x - 25, y), [255, 0, 0], 3));
    assert!(near(pixel(&img, x, y + 25), [255, 0, 0], 3));
    let outside = pixel(&img, x + 45, y);
    assert!(!near(outside, [255, 0, 0], 40), "{outside:?}");
    // Unpainted texture is the neutral gray of an empty composite.
    let (gx, gy) = at(0.8, 0.5);
    let gray = pixel(&img, gx, gy);
    assert!(near(gray, [gray[0]; 3], 2) && gray[0] > 90, "{gray:?}");
    // Left of the texture is the dark surround.
    assert!(pixel(&img, 10, 106)[0] < 40);

    // Zoom in 2x around the red dab's center: it stays under the cursor and grows.
    let mut zoomed = view;
    zoomed.zoom_at([296.0, 106.0], 2.0, RES);
    engine.render_uv_view(&zoomed, &UvViewOptions::default());
    let img2 = engine.read_uv_view().unwrap();
    assert!(near(pixel(&img2, 296, 106), [255, 0, 0], 3));
    assert!(near(pixel(&img2, 296 + 50, 106), [255, 0, 0], 3), "disc is now 60 px in radius");
    assert!(!near(pixel(&img2, 296 + 70, 106), [255, 0, 0], 40));
}

#[test]
fn uv_view_wireframe_and_modes() {
    let Some((mut engine, doc, id)) = setup() else { return };
    let view = UvView::fit(300, 300);
    let base = UvViewOptions::default();
    engine.render_uv_view(&view, &base);
    let plain = engine.read_uv_view().unwrap().2;
    engine.render_uv_view(&view, &UvViewOptions { wireframe: true, ..base });
    let wired = engine.read_uv_view().unwrap().2;
    let changed = plain.chunks(4).zip(wired.chunks(4)).filter(|(a, b)| a != b).count();
    assert!(changed > 200, "wireframe should draw lines, changed {changed}");
    let first_gen = engine.uv_view_generation();
    engine.render_uv_view(&view, &base);
    assert_eq!(engine.uv_view_generation(), first_gen, "same size keeps the texture");
    engine.render_uv_view(&UvView::fit(310, 300), &base);
    assert!(engine.uv_view_generation() > first_gen, "a new size recreates it");

    // The mask view shows the selected layer's mask: erasing it on the mask goes black.
    let view = square_view();
    assert!(engine.begin_stroke_uv(id, PaintTarget::Mask, &view));
    engine.stroke_dabs(&[dab(256.0, 256.0, 40.0)], &Brush { hardness: 1.0, flow: 1.0, ..Brush::default() }, Tool::Erase);
    engine.end_stroke();
    engine.composite(&doc);
    let opts = UvViewOptions { mode: UvMode::LayerMask, layer: Some(id), ..base };
    engine.render_uv_view(&view, &opts);
    let img = engine.read_uv_view().unwrap();
    assert!(near(pixel(&img, 256, 256), [0, 0, 0], 3), "{:?}", pixel(&img, 256, 256));
    assert!(near(pixel(&img, 400, 256), [255, 255, 255], 3), "{:?}", pixel(&img, 400, 256));
    // Every mode renders.
    for mode in UvMode::ALL {
        engine.render_uv_view(&view, &UvViewOptions { mode, layer: Some(id), ..base });
        assert!(engine.read_uv_view().is_some());
    }
}
