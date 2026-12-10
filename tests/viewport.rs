//! Viewport rendering and camera: environments, HDRI loading, shadows, SSAO, tone mapping,
//! orthographic painting and framing.

use glam::Vec3;
use std::path::Path;
use texforge::camera::OrbitCamera;
use texforge::document::*;
use texforge::engine::{BackgroundMode, Dab, Engine, EnvPreset, ToneMap, ViewSettings};
use texforge::mesh::Mesh;

const SIZE: u32 = 192;

fn engine_on(mesh_path: &str, res: u32) -> Option<Engine> {
    let Ok((device, queue, _)) = texforge::headless_device() else {
        eprintln!("no GPU adapter, skipping");
        return None;
    };
    let mesh = Mesh::load(Path::new(mesh_path)).unwrap();
    Some(Engine::new(device, queue, mesh, res))
}

fn render(engine: &mut Engine, cam: &OrbitCamera, settings: &ViewSettings) -> Vec<u8> {
    engine.render_viewport(cam, SIZE, SIZE, settings);
    engine.read_viewport().expect("viewport rendered").2
}

fn mean(px: &[u8]) -> f32 {
    px.chunks(4).map(|c| c[0] as f32 + c[1] as f32 + c[2] as f32).sum::<f32>() / (px.len() / 4) as f32 / 3.0
}

/// Pixels whose color differs by more than a few levels.
fn differing(a: &[u8], b: &[u8]) -> usize {
    a.chunks(4).zip(b.chunks(4)).filter(|(p, q)| (0..3).any(|i| p[i].abs_diff(q[i]) > 3)).count()
}

/// A Paint layer on the engine, selected in a fresh document.
fn add_paint_layer(engine: &mut Engine) -> (Document, LayerId) {
    let mut doc = Document::default();
    let layer = doc.new_layer(LayerKind::Paint);
    let id = layer.id;
    engine.add_layer(&layer);
    doc.layers.push(layer);
    doc.selected = Some(id);
    engine.composite(&doc);
    (doc, id)
}

/// Covers the whole mesh with a matte light-grey fill, so lighting differences show.
fn fill_grey(engine: &mut Engine) {
    let mut doc = Document::default();
    let mut layer = doc.new_layer(LayerKind::Fill);
    layer.fill.color = [0.8, 0.8, 0.8];
    layer.fill.roughness = 0.6;
    layer.fill.metallic = 0.0;
    layer.fill.enabled = [true, true, true, false];
    engine.add_layer(&layer);
    doc.layers.push(layer);
    engine.composite(&doc);
}

fn opaque_texels(engine: &Engine, id: LayerId) -> Vec<(u32, u32)> {
    let res = engine.res;
    let px = engine.read_layer(id).unwrap();
    px.a.chunks(4).enumerate().filter(|(_, c)| c[3] > 250).map(|(i, _)| (i as u32 % res, i as u32 / res)).collect()
}

fn paint_dab(engine: &mut Engine, id: LayerId, x: f32, y: f32, radius: f32) {
    let brush = Brush { radius, hardness: 1.0, flow: 1.0, ..Brush::default() };
    assert!(engine.begin_stroke(id, PaintTarget::Content));
    engine.stroke_dabs(&[Dab { x, y, radius, strength: 1.0, angle: 0.0 }], &brush, Tool::Paint);
    engine.end_stroke();
}

#[test]
fn every_builtin_environment_lights_the_model() {
    let Some(mut engine) = engine_on("tests/fixtures/torus.obj", 128) else { return };
    let cam = OrbitCamera::default();
    let mut images = Vec::new();
    for env in [EnvPreset::Studio, EnvPreset::Sky, EnvPreset::Neutral] {
        let px = render(&mut engine, &cam, &ViewSettings { env, ..ViewSettings::default() });
        let m = mean(&px);
        assert!(m > 8.0 && m < 245.0, "{env:?} mean brightness {m}");
        // The model itself (screen center) is lit, not black.
        let c = (SIZE / 2 * SIZE + SIZE / 2) as usize * 4;
        assert!(px[c] as u32 + px[c + 1] as u32 + px[c + 2] as u32 > 30, "{env:?} center pixel {:?}", &px[c..c + 3]);
        images.push(px);
    }
    assert!(differing(&images[0], &images[1]) > 1000, "studio and sky should look different");
    assert!(differing(&images[0], &images[2]) > 1000, "studio and neutral should look different");
}

#[test]
fn loads_an_hdr_file_as_the_environment() {
    let Some(mut engine) = engine_on("tests/fixtures/torus.obj", 128) else { return };
    // A small equirect: dim blue sky with a very bright spot.
    let dir = std::env::temp_dir().join(format!("texforge_hdr_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("testsky.hdr");
    let (w, h) = (128usize, 64usize);
    let pixels: Vec<image::Rgb<f32>> = (0..w * h)
        .map(|i| {
            let (x, y) = (i % w, i / w);
            if (x as i32 - 40).abs() < 4 && (y as i32 - 14).abs() < 4 {
                image::Rgb([60.0, 55.0, 45.0])
            } else {
                image::Rgb([0.2, 0.3 + 0.3 * (1.0 - y as f32 / h as f32), 0.6])
            }
        })
        .collect();
    let file = std::fs::File::create(&path).unwrap();
    image::codecs::hdr::HdrEncoder::new(file).encode(&pixels, w, h).unwrap();

    let cam = OrbitCamera::default();
    let studio = render(&mut engine, &cam, &ViewSettings::default());
    // Without a loaded image, Custom falls back to Studio.
    let fallback = render(&mut engine, &cam, &ViewSettings { env: EnvPreset::Custom, ..ViewSettings::default() });
    assert_eq!(differing(&studio, &fallback), 0);

    assert_eq!(engine.load_environment(&path).unwrap(), "testsky");
    assert_eq!(engine.custom_environment_name(), Some("testsky"));
    let custom = render(&mut engine, &cam, &ViewSettings { env: EnvPreset::Custom, ..ViewSettings::default() });
    assert!(mean(&custom) > 8.0, "custom environment renders black");
    assert!(differing(&studio, &custom) > 1000);
    // The bright spot is the dominant light, so the background can show the environment too.
    let bg = render(
        &mut engine,
        &cam,
        &ViewSettings { env: EnvPreset::Custom, background: BackgroundMode::Environment, ..ViewSettings::default() },
    );
    assert!(differing(&custom, &bg) > 5000, "environment background should replace the gradient");
    // A missing file is an error, not a panic.
    assert!(engine.load_environment(&dir.join("nope.hdr")).is_err());
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn background_blur_and_solid_color() {
    let Some(mut engine) = engine_on("tests/fixtures/torus.obj", 128) else { return };
    let cam = OrbitCamera::default();
    let base = ViewSettings { env: EnvPreset::Sky, background: BackgroundMode::Environment, ..ViewSettings::default() };
    let sharp = render(&mut engine, &cam, &base);
    let blurred = render(&mut engine, &cam, &ViewSettings { bg_blur: 1.0, ..base });
    assert!(differing(&sharp, &blurred) > 1000, "blur should change the background");
    let solid = render(
        &mut engine,
        &cam,
        &ViewSettings { background: BackgroundMode::Color, bg_color: [1.0, 0.0, 0.0], ..base },
    );
    // Corner pixel is pure sRGB red.
    assert!(solid[0] > 240 && solid[1] < 10 && solid[2] < 10, "{:?}", &solid[..4]);
}

#[test]
fn shadows_change_the_image() {
    let Some(mut engine) = engine_on("tests/fixtures/torus.obj", 128) else { return };
    fill_grey(&mut engine);
    // Look down on the ring while a low light shines across it: its tube shades the hole.
    let cam = OrbitCamera { yaw: 2.7, pitch: 0.9, ..OrbitCamera::default() };
    for env in [EnvPreset::Sky, EnvPreset::Studio] {
        let lit = ViewSettings { env, light_auto: false, light_yaw: 2.3, light_pitch: 0.4, ..ViewSettings::default() };
        let off = render(&mut engine, &cam, &lit);
        let on = render(&mut engine, &cam, &ViewSettings { shadows: true, ..lit });
        let n = differing(&off, &on);
        assert!(n > 100, "{env:?}: shadows changed only {n} pixels");
        // Shadows only remove light.
        assert!(mean(&on) < mean(&off), "{env:?}");
        // The light direction moves the shadows.
        let moved = render(&mut engine, &cam, &ViewSettings { shadows: true, light_yaw: -1.0, ..lit });
        assert!(differing(&on, &moved) > 100, "{env:?}: a different light direction should move the shadows");
        // With the environment's own light and strength 0, turning shadows on changes nothing.
        let auto = ViewSettings { env, ..ViewSettings::default() };
        let plain = render(&mut engine, &cam, &auto);
        let none = render(&mut engine, &cam, &ViewSettings { shadows: true, shadow_strength: 0.0, ..auto });
        assert!(differing(&none, &plain) < 20, "{env:?}: {}", differing(&none, &plain));
    }
    // The environment's own key light works as the shadow caster too.
    let auto = render(&mut engine, &cam, &ViewSettings { env: EnvPreset::Studio, shadows: true, ..ViewSettings::default() });
    assert!(mean(&auto) > 8.0);
}

#[test]
fn ssao_darkens_creases_and_tone_maps_differ() {
    let Some(mut engine) = engine_on("tests/fixtures/corner.obj", 128) else { return };
    fill_grey(&mut engine);
    // A floor meeting a wall: the crease must darken, nothing else may brighten.
    let cam = OrbitCamera { yaw: 0.4, pitch: 0.6, ..OrbitCamera::default() };
    let base = ViewSettings::default();
    let off = render(&mut engine, &cam, &base);
    let on = render(&mut engine, &cam, &ViewSettings { ssao: true, ..base });
    assert!(differing(&off, &on) > 200, "SSAO changed {} pixels", differing(&off, &on));
    assert!(mean(&on) < mean(&off));
    assert!(off.chunks(4).zip(on.chunks(4)).all(|(a, b)| b[1] <= a[1] + 1), "SSAO must only darken");
    for tone_map in [ToneMap::Filmic, ToneMap::Linear] {
        let t = render(&mut engine, &cam, &ViewSettings { tone_map, ..base });
        assert!(differing(&off, &t) > 1000, "{tone_map:?}");
        assert!(mean(&t) > 5.0, "{tone_map:?}");
    }
}

#[test]
fn effects_do_not_change_what_painting_hits() {
    // Painting goes through the depth of the main pass; shadows and SSAO must not touch it.
    let Some(mut engine) = engine_on("tests/fixtures/torus.obj", 128) else { return };
    let (mut doc, id) = add_paint_layer(&mut engine);
    let cam = OrbitCamera { yaw: 0.0, pitch: 0.9, ..OrbitCamera::default() };
    let mut counts = Vec::new();
    for effects in [false, true] {
        engine.render_viewport(&cam, SIZE, SIZE, &ViewSettings { ssao: effects, shadows: effects, ..ViewSettings::default() });
        paint_dab(&mut engine, id, 96.0, 96.0, 40.0);
        counts.push(opaque_texels(&engine, id).len());
        assert!(engine.undo(&mut doc));
    }
    assert!(counts[0] > 50, "{counts:?}");
    assert_eq!(counts[0], counts[1], "effects must not change what painting hits");
}

#[test]
fn painting_through_an_orthographic_camera_hits_the_right_uv_area() {
    // The plane faces +Z with UVs across it; look straight at it.
    let Some(mut engine) = engine_on("tests/fixtures/plane.gltf", 256) else { return };
    let (mut doc, id) = add_paint_layer(&mut engine);
    let size = SIZE as f32;
    for ortho in [false, true] {
        let cam = OrbitCamera { yaw: 0.0, pitch: 0.0, distance: 3.0, ortho, ..OrbitCamera::default() };
        engine.render_viewport(&cam, SIZE, SIZE, &ViewSettings::default());
        // Where the plane is under three screen points, found by ray casting through the same camera.
        let target = (0.4 * size, 0.6 * size);
        let (o, d) = cam.ray(target.0, target.1, size, size);
        if ortho {
            assert!((d - Vec3::NEG_Z).length() < 1e-4, "ortho rays are parallel to the view axis: {d:?}");
        }
        let hit = engine.mesh.raycast(o, d).expect("plane under the dab");
        paint_dab(&mut engine, id, target.0, target.1, 14.0);
        let texels = opaque_texels(&engine, id);
        assert!(texels.len() > 30, "ortho={ortho}: painted {}", texels.len());
        let n = texels.len() as f32;
        let cx = texels.iter().map(|t| t.0 as f32 + 0.5).sum::<f32>() / n / engine.res as f32;
        let cy = texels.iter().map(|t| t.1 as f32 + 0.5).sum::<f32>() / n / engine.res as f32;
        assert!(
            (cx - hit.uv[0]).abs() < 0.03 && (cy - hit.uv[1]).abs() < 0.03,
            "ortho={ortho}: painted around ({cx:.3}, {cy:.3}), expected {:?}",
            hit.uv
        );
        // Radius 14 px of a ~2 px/unit... the painted patch is compact, not the whole plane.
        assert!(n < (engine.res * engine.res) as f32 * 0.4);
        assert!(engine.undo(&mut doc));
    }
}

#[test]
fn orthographic_painting_respects_occlusion() {
    let Some(mut engine) = engine_on("tests/fixtures/torus.obj", 128) else { return };
    let (_doc, id) = add_paint_layer(&mut engine);
    let cam = OrbitCamera { ortho: true, ..OrbitCamera::default() };
    let px = render(&mut engine, &cam, &ViewSettings::default());
    assert!(mean(&px) > 8.0);
    // A huge dab over the whole screen still only reaches what the camera sees.
    paint_dab(&mut engine, id, 96.0, 96.0, 400.0);
    let painted = opaque_texels(&engine, id).len();
    assert!(painted > 1000, "{painted}");
    assert!(painted < 128 * 128 * 6 / 10, "back faces and hidden parts must stay clean: {painted}");
}

#[test]
fn orthographic_view_differs_from_perspective() {
    let Some(mut engine) = engine_on("tests/fixtures/torus.obj", 128) else { return };
    let persp = OrbitCamera::default();
    let ortho = OrbitCamera { ortho: true, ..persp };
    let a = render(&mut engine, &persp, &ViewSettings::default());
    let b = render(&mut engine, &ortho, &ViewSettings::default());
    assert!(differing(&a, &b) > 500);
    assert!(mean(&b) > 8.0);
    // Zoom still scales an orthographic view.
    let near = OrbitCamera { distance: 1.5, ..ortho };
    let c = render(&mut engine, &near, &ViewSettings::default());
    assert!(differing(&b, &c) > 500);
}

fn bounds_in_view(engine: &Engine, cam: &OrbitCamera, aspect: f32) -> (f32, f32) {
    let vp = cam.view_proj(aspect);
    let (mut max_ndc, mut min_extent): (f32, f32) = (0.0, f32::MAX);
    let (mut lo, mut hi) = (glam::Vec2::splat(f32::MAX), glam::Vec2::splat(f32::MIN));
    for v in &engine.mesh.vertices {
        let p = vp.project_point3(Vec3::from(v.pos));
        max_ndc = max_ndc.max(p.x.abs()).max(p.y.abs());
        assert!(p.z > 0.0 && p.z < 1.0, "vertex outside the depth range: {p:?}");
        lo = lo.min(p.truncate());
        hi = hi.max(p.truncate());
    }
    min_extent = min_extent.min((hi.x - lo.x).max(hi.y - lo.y));
    (max_ndc, min_extent)
}

#[test]
fn frame_mesh_puts_the_mesh_inside_the_view() {
    let Some(engine) = engine_on("tests/fixtures/torus.obj", 64) else { return };
    for ortho in [false, true] {
        for aspect in [1.0f32, 1.8, 0.6] {
            // Start somewhere awkward: panned away and zoomed way in.
            let mut cam = OrbitCamera { ortho, target: Vec3::new(3.0, -2.0, 1.0), distance: 0.3, yaw: 1.2, ..OrbitCamera::default() };
            engine.frame_mesh(&mut cam, aspect);
            let (max_ndc, extent) = bounds_in_view(&engine, &cam, aspect);
            assert!(max_ndc <= 1.0, "ortho={ortho} aspect={aspect}: mesh pokes out of view ({max_ndc})");
            assert!(max_ndc > 0.45 && extent > 0.9, "ortho={ortho} aspect={aspect}: mesh too small in view ({max_ndc}, {extent})");
        }
    }
}

#[test]
fn focusing_a_pixel_moves_the_orbit_target_onto_the_surface() {
    let Some(engine) = engine_on("tests/fixtures/torus.obj", 64) else { return };
    let mut cam = OrbitCamera { yaw: 0.0, pitch: 0.0, ..OrbitCamera::default() };
    let before = cam;
    // The corner of the view sees nothing.
    assert!(!engine.focus_point_under(&mut cam, 2.0, 2.0, 200.0, 200.0));
    assert_eq!(cam, before);
    assert!(engine.focus_point_under(&mut cam, 150.0, 100.0, 200.0, 200.0));
    assert!(cam.target.x > 0.1, "{:?}", cam.target);
    // The target is on the mesh: a ray from the camera to it hits the mesh there.
    let (o, d) = (cam.eye(), (cam.target - cam.eye()).normalize());
    let hit = engine.mesh.raycast(o, d).unwrap();
    assert!((hit.distance - (cam.target - o).length()).abs() < 0.05, "target is not on the surface");
}

#[test]
fn field_of_view_changes_the_perspective_view() {
    let Some(mut engine) = engine_on("tests/fixtures/torus.obj", 64) else { return };
    let a = OrbitCamera::default();
    let b = OrbitCamera { fov_y: 70f32.to_radians(), ..a };
    let (pa, pb) = (render(&mut engine, &a, &ViewSettings::default()), render(&mut engine, &b, &ViewSettings::default()));
    assert!(differing(&pa, &pb) > 500);
}
