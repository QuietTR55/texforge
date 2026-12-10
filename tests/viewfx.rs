//! Viewport polish: the ground plane (shadow catcher), the viewport screenshot, and the
//! persisted display settings. Painting must be unaffected by all of them.

use glam::Vec3;
use std::collections::HashSet;
use texforge::camera::OrbitCamera;
use texforge::display_prefs::DisplayPrefs;
use texforge::document::*;
use texforge::engine::{BackgroundMode, Dab, Engine, EnvPreset, ViewSettings};
use texforge::mesh::Mesh;

const SIZE: u32 = 192;

fn sphere_engine() -> Option<Engine> {
    let Ok((device, queue, _)) = texforge::headless_device() else {
        eprintln!("no GPU adapter, skipping");
        return None;
    };
    Some(Engine::new(device, queue, Mesh::sphere(48, 24), 128))
}

fn torus_engine() -> Option<Engine> {
    let Ok((device, queue, _)) = texforge::headless_device() else {
        eprintln!("no GPU adapter, skipping");
        return None;
    };
    let mesh = Mesh::load(std::path::Path::new("tests/fixtures/torus.obj")).unwrap();
    Some(Engine::new(device, queue, mesh, 128))
}

fn render(engine: &mut Engine, cam: &OrbitCamera, settings: &ViewSettings) -> Vec<u8> {
    engine.render_viewport(cam, SIZE, SIZE, settings);
    engine.read_viewport().expect("viewport rendered").2
}

fn luma(px: &[u8], i: usize) -> f32 {
    0.299 * px[i * 4] as f32 + 0.587 * px[i * 4 + 1] as f32 + 0.114 * px[i * 4 + 2] as f32
}

/// Screen pixel (x, y) of a world point, for a square viewport of `SIZE`.
fn project(cam: &OrbitCamera, p: Vec3) -> (usize, usize) {
    let ndc = cam.view_proj(1.0).project_point3(p);
    let x = ((ndc.x * 0.5 + 0.5) * SIZE as f32).clamp(0.0, SIZE as f32 - 1.0) as usize;
    let y = ((0.5 - ndc.y * 0.5) * SIZE as f32).clamp(0.0, SIZE as f32 - 1.0) as usize;
    (x, y)
}

/// Shadows from a light nearly straight above, over a flat background color.
fn shadow_view(ground: bool) -> ViewSettings {
    ViewSettings {
        background: BackgroundMode::Color,
        bg_color: [0.5, 0.5, 0.5],
        shadows: true,
        shadow_strength: 1.0,
        light_auto: false,
        light_yaw: 0.0,
        light_pitch: 1.5,
        ground,
        ground_shadow_opacity: 1.0,
        ..ViewSettings::default()
    }
}

fn paint_dab(engine: &mut Engine, id: LayerId, x: f32, y: f32, radius: f32) {
    let brush = texforge::document::Brush { radius, hardness: 1.0, flow: 1.0, ..Default::default() };
    assert!(engine.begin_stroke(id, PaintTarget::Content));
    engine.stroke_dabs(&[Dab { x, y, radius, strength: 1.0, angle: 0.0 }], &brush, Tool::Paint);
    engine.end_stroke();
}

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

fn opaque_texels(engine: &Engine, id: LayerId) -> Vec<u8> {
    engine.read_layer(id).unwrap().a
}

#[test]
fn ground_shows_the_mesh_shadow_and_nothing_else() {
    let Some(mut engine) = sphere_engine() else { return };
    let mut cam = OrbitCamera::default();
    engine.frame_mesh(&mut cam, 1.0);
    let (center, radius) = engine.mesh_bounds();
    let low_y = engine.mesh.vertices.iter().map(|v| v.pos[1]).fold(f32::MAX, f32::min);
    let off = render(&mut engine, &cam, &shadow_view(false));
    let on = render(&mut engine, &cam, &shadow_view(true));

    // Directly under the sphere the ground is shadowed; a point a bit more than a radius away
    // on the ground is not, and it shows the background.
    let under = project(&cam, Vec3::new(center.x, low_y, center.z));
    let side = Vec3::new(center.x + 1.8 * radius, low_y, center.z);
    let far = project(&cam, side);
    let corner = (SIZE as usize - 2, SIZE as usize - 2);
    let at = |(x, y): (usize, usize)| y * SIZE as usize + x;
    let darker = |p: (usize, usize)| luma(&off, at(p)) - luma(&on, at(p));
    assert!(darker(far).abs() < 3.0, "far ground must match the background: {}", darker(far));
    assert!(luma(&off, at(far)) - luma(&off, at(corner)) < 3.0);
    // The darkest ground pixel is the shadow under the mesh: a clear step darker than the far ground.
    let (dx, dy) = (0..SIZE as usize * SIZE as usize).map(|i| (i % SIZE as usize, i / SIZE as usize)).max_by(|a, b| darker(*a).total_cmp(&darker(*b))).unwrap();
    assert!(darker((dx, dy)) > 40.0, "no shadow on the ground: {}", darker((dx, dy)));
    assert!(darker((dx, dy)) > darker(far) + 40.0);
    // The darkest visible ground is in the mesh's shadow, around its base: within about one
    // on-screen radius of the point under the center.
    let (right, _, _) = cam.basis();
    let center_px = project(&cam, center);
    let edge_px = project(&cam, center + right * radius);
    let screen_radius = (((edge_px.0 as f32) - center_px.0 as f32).powi(2) + ((edge_px.1 as f32) - center_px.1 as f32).powi(2)).sqrt();
    let dist = (((dx as f32) - under.0 as f32).powi(2) + ((dy as f32) - under.1 as f32).powi(2)).sqrt();
    eprintln!("shadow at {dist:.1} px from the contact point, sphere radius {screen_radius:.1} px");
    assert!(dist < 1.5 * screen_radius, "the darkest ground should be under the mesh: {dist} px away");
}

#[test]
fn ground_off_leaves_the_background_untouched() {
    let Some(mut engine) = sphere_engine() else { return };
    let mut cam = OrbitCamera::default();
    engine.frame_mesh(&mut cam, 1.0);
    let (center, radius) = engine.mesh_bounds();
    let low_y = engine.mesh.vertices.iter().map(|v| v.pos[1]).fold(f32::MAX, f32::min);
    let plain = render(&mut engine, &cam, &ViewSettings { ground: false, ..shadow_view(false) });
    let grid = render(&mut engine, &cam, &ViewSettings { ground: true, ground_grid: true, ..shadow_view(true) });
    let far = project(&cam, Vec3::new(center.x + 1.8 * radius, low_y, center.z));
    let i = far.1 * SIZE as usize + far.0;
    assert!(luma(&plain, i) > 60.0 && luma(&plain, i) < 200.0, "background pixel expected");
    // With the ground off, shadows stay off too: nothing darkens the background.
    let corner = (SIZE as usize - 2) * SIZE as usize + SIZE as usize - 2;
    assert!((luma(&plain, i) - luma(&plain, corner)).abs() < 3.0);
    // The grid is faint, but it does draw something on the plane.
    let gridded = (0..SIZE as usize * SIZE as usize).filter(|&i| (luma(&plain, i) - luma(&grid, i)).abs() > 3.0).count();
    assert!(gridded > 50, "grid lines expected: {gridded}");
}

#[test]
fn painting_is_identical_with_the_ground_on() {
    // The ground is not mesh: a stroke lands on exactly the same texels with it on or off.
    let painted = |ground: bool| -> Vec<u8> {
        let Some(mut engine) = sphere_engine() else { return Vec::new() };
        let (_doc, id) = add_paint_layer(&mut engine);
        let mut cam = OrbitCamera::default();
        engine.frame_mesh(&mut cam, 1.0);
        render(&mut engine, &cam, &shadow_view(ground));
        paint_dab(&mut engine, id, 96.0, 150.0, 60.0);
        opaque_texels(&engine, id)
    };
    let (off, on) = (painted(false), painted(true));
    if off.is_empty() {
        return; // no GPU adapter
    }
    assert!(off.chunks(4).any(|c| c[3] > 250), "the stroke must paint something");
    assert!(off == on, "the ground changed what painting hits");
}

#[test]
fn ground_does_not_hide_the_far_side_from_painting() {
    // A huge dab covers the whole screen; the back of the mesh must stay clean with the ground on.
    let Some(mut engine) = torus_engine() else { return };
    let (_doc, id) = add_paint_layer(&mut engine);
    let cam = OrbitCamera::default();
    render(&mut engine, &cam, &shadow_view(true));
    paint_dab(&mut engine, id, 96.0, 96.0, 400.0);
    let painted = opaque_texels(&engine, id).chunks(4).filter(|c| c[3] > 250).count();
    assert!(painted > 1000, "{painted}");
    assert!(painted < 128 * 128 * 6 / 10, "back faces must stay clean: {painted}");
}

#[test]
fn screenshot_has_the_requested_size_and_leaves_painting_alone() {
    let Some(mut reference) = torus_engine() else { return };
    let cam = OrbitCamera::default();
    let view = ViewSettings::default();
    let (_d1, id1) = add_paint_layer(&mut reference);
    render(&mut reference, &cam, &view);
    paint_dab(&mut reference, id1, 60.0, 90.0, 30.0);
    let expected: HashSet<usize> = opaque_texels(&reference, id1).chunks(4).enumerate().filter(|(_, c)| c[3] > 250).map(|(i, _)| i).collect();

    let mut engine = torus_engine().unwrap();
    let (_d2, id2) = add_paint_layer(&mut engine);
    render(&mut engine, &cam, &view);
    // A screenshot from another camera, at another size, must not replace the paint view.
    let other = OrbitCamera { yaw: cam.yaw + 1.0, ..cam };
    let img = engine.render_viewport_image(&other, 320, 200, &view);
    assert_eq!((img.width(), img.height()), (320, 200));
    let first = img.pixels().next().unwrap().0;
    assert!(img.pixels().filter(|p| p.0 != first).count() > 1000, "the image must not be one color");
    paint_dab(&mut engine, id2, 60.0, 90.0, 30.0);
    let got: HashSet<usize> = opaque_texels(&engine, id2).chunks(4).enumerate().filter(|(_, c)| c[3] > 250).map(|(i, _)| i).collect();
    assert!(!expected.is_empty());
    assert_eq!(got, expected, "painting after a screenshot must match painting without one");
    // The on-screen viewport is still the normal size afterwards.
    assert_eq!(engine.read_viewport().map(|(w, h, _)| (w, h)), Some((SIZE, SIZE)));
}

#[test]
fn display_prefs_round_trip_and_default_from_empty_json() {
    let prefs = DisplayPrefs {
        env: EnvPreset::Custom,
        hdri_path: Some(std::path::PathBuf::from("/tmp/sky.hdr")),
        env_rotation: 0.7,
        exposure: 2.5,
        background: BackgroundMode::Environment,
        bg_blur: 0.4,
        ground: true,
        ground_grid: true,
        ground_shadow_opacity: 0.3,
        shadows: true,
        ssao: true,
        ..DisplayPrefs::default()
    };
    let text = serde_json::to_string(&prefs).unwrap();
    let back: DisplayPrefs = serde_json::from_str(&text).unwrap();
    assert_eq!(back, prefs);
    let empty: DisplayPrefs = serde_json::from_str("{}").unwrap();
    assert_eq!(empty, DisplayPrefs::default());
    // Old storage without the ground fields still loads, with the ground off.
    let old: DisplayPrefs = serde_json::from_str(r#"{"exposure": 3.0}"#).unwrap();
    assert_eq!(old.exposure, 3.0);
    assert!(!old.ground);
    assert_eq!(DisplayPrefs::from_view(&prefs.to_view(), prefs.hdri_path.clone()), prefs);
}
