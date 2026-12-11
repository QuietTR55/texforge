//! Viewport post effects: bloom, vignette and color grading, and their interaction with
//! transparency and painting.

use std::path::Path;
use texforge::camera::OrbitCamera;
use texforge::document::*;
use texforge::engine::{Dab, Engine, ViewSettings};
use texforge::mesh::Mesh;

const W: u32 = 192;
const H: u32 = 192;

/// Engine on the torus with one fill layer, emissive on or off. None without a GPU.
fn setup(emissive: [f32; 3]) -> Option<(Engine, Document, Layer)> {
    let Ok((device, queue, _)) = texforge::headless_device() else {
        eprintln!("no GPU adapter, skipping");
        return None;
    };
    let mesh = Mesh::load(Path::new("tests/fixtures/torus.obj")).unwrap();
    let mut engine = Engine::new(device, queue, mesh, 256);
    let mut doc = Document::default();
    let mut layer = doc.new_layer(LayerKind::Fill);
    layer.fill.color = [0.5, 0.5, 0.5];
    layer.fill.emissive = emissive;
    layer.fill.enabled_ext = [true, false];
    engine.add_layer(&layer);
    doc.layers.push(layer.clone());
    engine.composite(&doc);
    Some((engine, doc, layer))
}

fn camera(engine: &Engine) -> OrbitCamera {
    let mut cam = OrbitCamera::default();
    engine.frame_mesh(&mut cam, W as f32 / H as f32);
    cam
}

fn luma(p: &image::Rgba<u8>) -> f32 {
    0.2126 * p[0] as f32 + 0.7152 * p[1] as f32 + 0.0722 * p[2] as f32
}

fn max_diff(a: &image::RgbaImage, b: &image::RgbaImage) -> u8 {
    a.pixels().zip(b.pixels()).flat_map(|(p, q)| (0..4).map(move |c| p[c].abs_diff(q[c]))).max().unwrap_or(0)
}

#[test]
fn post_chain_with_neutral_settings_matches_plain_render() {
    let Some((mut engine, _doc, _)) = setup([0.0; 3]) else { return };
    let cam = camera(&engine);
    let plain = engine.render_viewport_image(&cam, W, H, &ViewSettings::default());
    // A tint of 1e-6 is invisible but switches the post pass on, so it must reproduce the plain image.
    let forced = ViewSettings { grade_tint: 1e-6, ..ViewSettings::default() };
    let post = engine.render_viewport_image(&cam, W, H, &forced);
    let d = max_diff(&plain, &post);
    println!("post chain with neutral settings: max channel difference {d}/255");
    assert!(d <= 1, "neutral post chain drifts by {d}/255");
    // Zero-strength bloom and vignette are also neutral.
    let zero = ViewSettings { bloom: true, bloom_intensity: 0.0, vignette: 0.0, ..ViewSettings::default() };
    let d = max_diff(&plain, &engine.render_viewport_image(&cam, W, H, &zero));
    assert!(d <= 1, "zero-intensity bloom drifts by {d}/255");
}

#[test]
fn emissive_patch_glows_into_the_background_only_with_bloom() {
    let Some((mut engine, mut doc, _)) = setup([6.0, 3.0, 0.5]) else { return };
    let cam = camera(&engine);
    let lit = ViewSettings::default();
    let glow = ViewSettings { bloom: true, bloom_intensity: 1.0, bloom_radius: 2.0, ..ViewSettings::default() };
    let with_emissive_plain = engine.render_viewport_image(&cam, W, H, &lit);
    let with_emissive_bloom = engine.render_viewport_image(&cam, W, H, &glow);
    // The same scene without emission, to find the background.
    doc.layers[0].fill.emissive = [0.0; 3];
    engine.composite(&doc);
    let no_emissive = engine.render_viewport_image(&cam, W, H, &lit);
    let no_emissive_bloom = engine.render_viewport_image(&cam, W, H, &glow);

    // Without bloom, emission changes only the mesh pixels. With bloom, the background next to
    // the glow gets brighter than in the emissive-free bloom render.
    let mut mesh_changed = 0;
    let mut bg_brighter_with_bloom = 0;
    for (x, y, p) in with_emissive_plain.enumerate_pixels() {
        let mesh_pixel = no_emissive.get_pixel(x, y) != p;
        if mesh_pixel {
            mesh_changed += 1;
        }
    }
    for (x, y, p) in with_emissive_bloom.enumerate_pixels() {
        let base = no_emissive_bloom.get_pixel(x, y);
        let background = no_emissive.get_pixel(x, y) == with_emissive_plain.get_pixel(x, y);
        if background && luma(p) > luma(base) + 2.0 {
            bg_brighter_with_bloom += 1;
        }
    }
    assert!(mesh_changed > 50, "the emissive mesh should show: {mesh_changed} pixels changed");
    println!("emissive: mesh pixels {mesh_changed}, background pixels brightened by bloom {bg_brighter_with_bloom}");
    assert!(bg_brighter_with_bloom > 20, "bloom should brighten background pixels next to the glow: {bg_brighter_with_bloom}");
}

#[test]
fn vignette_darkens_corners_more_than_the_center() {
    let Some((mut engine, _doc, _)) = setup([0.0; 3]) else { return };
    let cam = camera(&engine);
    let plain = engine.render_viewport_image(&cam, W, H, &ViewSettings::default());
    let vig = ViewSettings { vignette: 0.8, vignette_softness: 0.5, ..ViewSettings::default() };
    let dark = engine.render_viewport_image(&cam, W, H, &vig);
    let (c, k) = (W / 2, H / 2);
    let center_ratio = luma(dark.get_pixel(c, k)) / luma(plain.get_pixel(c, k)).max(1.0);
    let corner_ratio = luma(dark.get_pixel(2, 2)) / luma(plain.get_pixel(2, 2)).max(1.0);
    println!("vignette: center ratio {center_ratio:.3}, corner ratio {corner_ratio:.3}");
    assert!(center_ratio > 0.97, "center should stay bright: {center_ratio}");
    assert!(corner_ratio < 0.5, "corners should darken: {corner_ratio}");
}

#[test]
fn transparent_beauty_shot_keeps_corner_alpha_with_bloom() {
    // Emissive within the editor's 0..1 range, default bloom, a viewport-sized image: the glow
    // fades out well before the corners, which stay transparent. (At 192 px the five-level
    // bloom chain spans the whole frame.)
    let Some((mut engine, mut doc, _)) = setup([1.0, 0.5, 0.1]) else { return };
    let cam = camera(&engine);
    let glow = ViewSettings { bloom: true, vignette: 0.3, ..ViewSettings::default() };
    let (bw, bh) = (768, 768);
    let big = engine.render_viewport_image_with(&cam, bw, bh, &glow, true);
    for (x, y) in [(0, 0), (bw - 1, 0), (0, bh - 1), (bw - 1, bh - 1)] {
        assert_eq!(big.get_pixel(x, y)[3], 0, "corner ({x},{y}) must stay transparent: {:?}", big.get_pixel(x, y).0);
    }
    doc.layers[0].fill.emissive = [6.0, 3.0, 0.5];
    engine.composite(&doc);
    let img = engine.render_viewport_image_with(&cam, W, H, &glow, true);
    let mesh_alpha = img.pixels().filter(|p| p[3] == 255).count();
    println!("transparent beauty shot: {mesh_alpha} opaque pixels");
    assert!(mesh_alpha > 500, "the mesh must stay opaque");
    // Strong, wide bloom reaches the background: there the glow raises alpha, so it survives
    // compositing (a glow pixel's alpha covers its brightest channel).
    let strong = ViewSettings { bloom: true, bloom_intensity: 2.0, bloom_radius: 3.0, ..ViewSettings::default() };
    let img = engine.render_viewport_image_with(&cam, W, H, &strong, true);
    let mut glowing = 0;
    for p in img.pixels() {
        let m = p[0].max(p[1]).max(p[2]);
        if m > 8 {
            glowing += 1;
            assert!(p[3] as i32 >= m as i32 - 2, "glow pixel {:?} has too little alpha", p.0);
        }
    }
    assert!(glowing > 1000, "strong bloom should light the background: {glowing}");
    // Drawing again afterwards still works with the same engine.
    doc.layers[0].fill.emissive = [0.0; 3];
    engine.composite(&doc);
    let _ = engine.render_viewport_image_with(&cam, W, H, &glow, true);
}

#[test]
fn painting_after_a_bloom_render_is_unchanged() {
    let Some((mut engine, mut doc, _)) = setup([0.0; 3]) else { return };
    let layer = doc.new_layer(LayerKind::Paint);
    let id = layer.id;
    engine.add_layer(&layer);
    doc.layers.push(layer);
    doc.selected = Some(id);
    engine.composite(&doc);
    let cam = camera(&engine);
    let brush = Brush { radius: 40.0, hardness: 1.0, flow: 1.0, ..Brush::default() };
    let stroke = |engine: &mut Engine| {
        assert!(engine.begin_stroke(id, PaintTarget::Content));
        engine.stroke_dabs(&[Dab { x: 96.0, y: 96.0, radius: 40.0, strength: 1.0, angle: 0.0 }], &brush, Tool::Paint);
        engine.end_stroke();
        engine.read_layer(id).unwrap().a
    };
    engine.render_viewport(&cam, W, H, &ViewSettings::default());
    let plain = stroke(&mut engine);
    assert!(engine.undo(&mut doc));
    let glow = ViewSettings { bloom: true, bloom_intensity: 1.0, vignette: 0.5, grade_contrast: 1.3, ..ViewSettings::default() };
    engine.render_viewport(&cam, W, H, &glow);
    let after_post = stroke(&mut engine);
    let painted = after_post.chunks(4).filter(|c| c[3] > 250).count();
    println!("painted texels after bloom render: {painted}");
    assert!(painted > 100, "the stroke should land on the mesh");
    assert_eq!(plain, after_post, "painting through a post-processed render must not change");
}
