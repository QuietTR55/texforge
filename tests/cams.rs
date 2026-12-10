//! Camera bookmarks (serde, project round trip, old files), smooth camera moves, turntable
//! frames, the transparent-background beauty render, and that renders don't change painting.

use std::f32::consts::{FRAC_PI_2, TAU};
use std::path::{Path, PathBuf};
use texforge::camera::{blend, CameraBookmark, OrbitCamera};
use texforge::document::*;
use texforge::engine::{Dab, Engine, ViewSettings};
use texforge::mesh::Mesh;
use texforge::project::{load_project, save_project_full, MeshSource};
use texforge::turntable::{frame_file_name, turntable_camera, turntable_settings};

fn scratch_dir(name: &str) -> PathBuf {
    let d = Path::new(env!("CARGO_TARGET_TMPDIR")).join("cams").join(name);
    let _ = std::fs::remove_dir_all(&d);
    d
}

/// Engine on `mesh` with one paint layer, composited and with the viewport rendered once
/// (painting needs that render). None if there is no GPU.
fn setup(mesh: Mesh, res: u32) -> Option<(Engine, Document, LayerId)> {
    let Ok((device, queue, _)) = texforge::headless_device() else {
        eprintln!("no GPU adapter, skipping");
        return None;
    };
    let mut engine = Engine::new(device, queue, mesh, res);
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

/// One big stroke in the middle of the screen, then a composite.
fn stroke_center(engine: &mut Engine, doc: &Document, id: LayerId) {
    let mut brush = Brush { radius: 90.0, hardness: 1.0, flow: 1.0, ..Brush::default() };
    brush.material.enabled = [true, true, true, true];
    assert!(engine.begin_stroke(id, PaintTarget::Content));
    engine.stroke_dabs(&[Dab { x: 128.0, y: 128.0, radius: 90.0, strength: 1.0, angle: 0.0 }], &brush, Tool::Paint);
    engine.end_stroke();
    engine.composite(doc);
}

// ------------------------------------------------------------------------------------------
// Bookmarks and camera moves (CPU only)

#[test]
fn bookmark_round_trips_through_json() {
    let cam = OrbitCamera { yaw: 1.2, pitch: -0.3, distance: 2.5, target: glam::Vec3::new(0.1, -0.2, 0.3), fov_y: 0.6, ortho: true };
    let list = vec![CameraBookmark::capture("Front", &cam), CameraBookmark::capture("Top", &OrbitCamera::default())];
    let text = serde_json::to_string(&list).unwrap();
    let back: Vec<CameraBookmark> = serde_json::from_str(&text).unwrap();
    assert_eq!(back, list);
    assert_eq!(back[0].name, "Front");
    assert_eq!(back[0].camera(), cam);
}

#[test]
fn blend_reaches_the_target_exactly_and_turns_the_short_way() {
    let a = OrbitCamera { yaw: 350f32.to_radians(), ..OrbitCamera::default() };
    let b = OrbitCamera { yaw: 10f32.to_radians(), pitch: 0.1, target: glam::Vec3::X, ..OrbitCamera::default() };
    assert_eq!(blend(&a, &b, 1.0), b);
    assert_eq!(blend(&a, &b, 2.0), b);
    // Halfway through a 20° turn across 0° the yaw is about 0°, not about 180°.
    let mid = blend(&a, &b, 0.5).yaw.rem_euclid(TAU);
    assert!(mid < 1e-3 || mid > TAU - 1e-3, "mid yaw {mid}");
}

#[test]
fn blend_is_monotonic_in_yaw_for_a_quarter_turn() {
    let a = OrbitCamera { yaw: 0.0, ..OrbitCamera::default() };
    let b = OrbitCamera { yaw: FRAC_PI_2, ..OrbitCamera::default() };
    let mut last = f32::NEG_INFINITY;
    for i in 0..=100 {
        let yaw = blend(&a, &b, i as f32 / 100.0).yaw;
        assert!(yaw >= last, "yaw went back at step {i}: {yaw} < {last}");
        last = yaw;
    }
    assert!((last - FRAC_PI_2).abs() < 1e-6);
}

#[test]
fn turntable_frames_orbit_the_base_view() {
    let base = OrbitCamera { yaw: 0.5, ..OrbitCamera::default() };
    assert_eq!(turntable_camera(&base, 0, 8), base);
    assert!((turntable_camera(&base, 2, 8).yaw - (0.5 + FRAC_PI_2)).abs() < 1e-6);
    let s = ViewSettings::default();
    assert_eq!(turntable_settings(&s, 3, 8, false).env_rotation, s.env_rotation);
    assert!((turntable_settings(&s, 2, 8, true).env_rotation - (s.env_rotation + FRAC_PI_2)).abs() < 1e-6);
    assert_eq!(frame_file_name(0), "turntable_0001.png");
    assert_eq!(frame_file_name(71), "turntable_0072.png");
}

// ------------------------------------------------------------------------------------------
// Project file (GPU: saving writes the layer textures)

#[test]
fn project_keeps_bookmarks_and_references_and_old_files_load() {
    let Some((engine, doc, _)) = setup(Mesh::sphere(32, 16), 64) else { return };
    let dir = scratch_dir("project");
    let cams = vec![CameraBookmark::capture("Side", &OrbitCamera { yaw: 1.0, ..OrbitCamera::default() })];
    let refs = vec![PathBuf::from("/nonexistent/ref.png")];
    save_project_full(&dir, &engine, &doc, &MeshSource::Builtin("sphere".into()), None, &cams, &refs).unwrap();
    let loaded = load_project(&dir).unwrap();
    assert_eq!(loaded.cameras, cams);
    assert_eq!(loaded.references, refs);

    // A project written before bookmarks existed has neither key.
    let path = dir.join("project.json");
    let mut json: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    json.as_object_mut().unwrap().remove("cameras");
    json.as_object_mut().unwrap().remove("references");
    std::fs::write(&path, serde_json::to_string(&json).unwrap()).unwrap();
    let old = load_project(&dir).unwrap();
    assert!(old.cameras.is_empty());
    assert!(old.references.is_empty());
}

// ------------------------------------------------------------------------------------------
// Renders (GPU)

#[test]
fn turntable_frame_zero_is_the_plain_render_and_frames_differ() {
    let Some((mut engine, _, _)) = setup(Mesh::sphere(32, 16), 64) else { return };
    let base = OrbitCamera::default();
    let settings = ViewSettings::default();
    let plain = engine.render_viewport_image(&base, 128, 128, &settings);
    let frame0 = engine.render_viewport_image(&turntable_camera(&base, 0, 4), 128, 128, &turntable_settings(&settings, 0, 4, false));
    assert_eq!(frame0.dimensions(), (128, 128));
    assert_eq!(frame0.as_raw(), plain.as_raw());
    let half = engine.render_viewport_image(&turntable_camera(&base, 2, 4), 128, 128, &turntable_settings(&settings, 2, 4, false));
    assert_eq!(half.dimensions(), (128, 128));
    assert_ne!(half.as_raw(), plain.as_raw(), "a half turn should show another side");
}

#[test]
fn transparent_beauty_render_clears_only_the_background() {
    let Some((mut engine, _, _)) = setup(Mesh::sphere(48, 24), 128) else { return };
    let cam = OrbitCamera::default();
    let settings = ViewSettings::default();
    let img = engine.render_viewport_image_with(&cam, 128, 96, &settings, true);
    assert_eq!(img.get_pixel(0, 0)[3], 0, "corner should be transparent");
    assert_eq!(img.get_pixel(64, 48)[3], 255, "mesh center should be opaque");
    // The default render keeps the background opaque.
    let opaque = engine.render_viewport_image_with(&cam, 128, 96, &settings, false);
    assert_eq!(opaque.get_pixel(0, 0)[3], 255);
}

#[test]
fn turntable_render_does_not_change_painting() {
    let Some((mut plain, doc, id)) = setup(Mesh::sphere(32, 16), 64) else { return };
    stroke_center(&mut plain, &doc, id);
    let expected = plain.read_layer(id).unwrap().a;

    let Some((mut engine, doc, id)) = setup(Mesh::sphere(32, 16), 64) else { return };
    let base = OrbitCamera::default();
    for f in 0..3 {
        let _ = engine.render_viewport_image(&turntable_camera(&base, f, 3), 96, 96, &turntable_settings(&ViewSettings::default(), f, 3, true));
    }
    let _ = engine.render_viewport_image_with(&base, 128, 128, &ViewSettings::default(), true);
    stroke_center(&mut engine, &doc, id);
    let got = engine.read_layer(id).unwrap().a;
    assert!(expected.iter().any(|&v| v != 0), "the stroke should paint something");
    assert!(expected == got, "renders changed the painted pixels");
}
