use glam::Vec3;
use std::path::{Path, PathBuf};
use texforge::document::Document;
use texforge::engine::Engine;
use texforge::export::{export_textures, ExportSettings, MapKind};
use texforge::hpbake::{bake_normal_map, HpBakeSettings};
use texforge::mesh::{Mesh, Vertex};
use texforge::project::{load_project, save_project, MeshSource};

/// Grid over x, y in [-1, 1] at z = height(x, y). UV = ((x+1)/2, 1-(y+1)/2): image convention,
/// so +U is +X and +V (image down) is -Y. Tangent = +X with handedness -1: for N = +Z,
/// B = cross(N, T) * -1 = cross(Z, X) * -1 = -Y, which is +V. Consistent with the frame.
fn grid(res: usize, height: impl Fn(f32, f32) -> (f32, Vec3)) -> Mesh {
    let mut vertices = Vec::new();
    for j in 0..=res {
        for i in 0..=res {
            let x = -1.0 + 2.0 * i as f32 / res as f32;
            let y = -1.0 + 2.0 * j as f32 / res as f32;
            let (z, n) = height(x, y);
            vertices.push(Vertex {
                pos: [x, y, z],
                normal: n.normalize().into(),
                uv: [(x + 1.0) * 0.5, 1.0 - (y + 1.0) * 0.5],
                tangent: [1.0, 0.0, 0.0, -1.0],
                color: [0.0; 3],
                curvature: 0.5,
            });
        }
    }
    let mut indices = Vec::new();
    let row = res as u32 + 1;
    for j in 0..res as u32 {
        for i in 0..res as u32 {
            let a = j * row + i;
            let (b, c, d) = (a + 1, a + row, a + row + 1);
            indices.extend([a, b, d, a, d, c]);
        }
    }
    Mesh::new("grid", vertices, indices)
}

/// Analytic dome: z = 0.3 * exp(-(x² + y²) / 0.2), with its exact normal.
fn dome(x: f32, y: f32) -> (f32, Vec3) {
    let e = (-(x * x + y * y) / 0.2).exp();
    let z = 0.3 * e;
    // dz/dx = -z * 2x / 0.2, dz/dy likewise
    let (gx, gy) = (-z * 2.0 * x / 0.2, -z * 2.0 * y / 0.2);
    (z, Vec3::new(-gx, -gy, 1.0))
}

fn flat(_: f32, _: f32) -> (f32, Vec3) {
    (0.0, Vec3::Z)
}

/// Encoded normal of the texel whose center is at (x, y) in [-1, 1] mesh space.
fn texel_at(out: &[[f32; 3]], n: usize, x: f32, y: f32) -> [f32; 3] {
    let i = (((x + 1.0) * 0.5) * n as f32) as usize;
    let j = (((1.0 - y) * 0.5) * n as f32) as usize;
    out[j.min(n - 1) * n + i.min(n - 1)]
}

fn decode(c: [f32; 3]) -> Vec3 {
    Vec3::new(c[0] * 2.0 - 1.0, c[1] * 2.0 - 1.0, c[2] * 2.0 - 1.0)
}

fn dome_settings() -> HpBakeSettings {
    // The dome is 0.3 high, so the ray needs room in front of and behind the flat low surface.
    HpBakeSettings { front: 0.5, rear: 0.5, smooth_low_normals: true, ..Default::default() }
}

#[test]
fn dome_tilts_the_normal_outward_in_tangent_space() {
    let low = grid(16, flat);
    let high = grid(64, dome);
    let n = 128;
    let out = bake_normal_map(&low, &high, n, &dome_settings(), None, None).unwrap();

    // Far from the dome the surface is flat: (0.5, 0.5, 1.0).
    let far = texel_at(&out, n as usize, 0.9, 0.9);
    for (c, want) in far.iter().zip([0.5, 0.5, 1.0]) {
        assert!((c - want).abs() < 0.02, "far texel {far:?}");
    }
    // At x = 0.5 the dome slope is about 0.43 (dz/dx), so the outward normal leans ~0.43 toward +X.
    // +U side (x > 0): tangent-x comes out positive, i.e. encoded above 0.5.
    let plus = decode(texel_at(&out, n as usize, 0.5, 0.0));
    assert!(plus.x > 0.3, "+U side normal {plus:?}");
    assert!(plus.y.abs() < 0.05, "no slope along V at y = 0: {plus:?}");
    // -U side leans the other way.
    let minus = decode(texel_at(&out, n as usize, -0.5, 0.0));
    assert!(minus.x < -0.3, "-U side normal {minus:?}");
    // y = -0.5 is the +V side (image down is -Y). The outward normal leans toward -Y there,
    // which is +V, so tangent-y (along B = +V) comes out positive.
    let v_side = decode(texel_at(&out, n as usize, 0.0, -0.5));
    assert!(v_side.y > 0.3, "+V side normal {v_side:?}");
}

#[test]
fn baking_a_mesh_against_itself_gives_flat_normals() {
    let mesh = grid(24, dome);
    let n = 96;
    let settings = HpBakeSettings::default();
    let out = bake_normal_map(&mesh, &mesh, n, &settings, None, None).unwrap();
    // Same surface on both sides: every texel's high normal equals its low normal, which is
    // (0, 0, 1) in its own frame. Tolerance covers the ray landing a little off the texel.
    let mut checked = 0;
    for y in [-0.6f32, -0.2, 0.0, 0.3, 0.6] {
        for x in [-0.6f32, -0.2, 0.0, 0.3, 0.6] {
            let d = decode(texel_at(&out, n as usize, x, y));
            assert!((d - Vec3::Z).length() < 0.05, "at ({x}, {y}): {d:?}");
            checked += 1;
        }
    }
    assert_eq!(checked, 25);
}

#[test]
fn bake_reports_progress_and_respects_cancel() {
    use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
    let low = grid(8, flat);
    let high = grid(8, dome);
    let progress = AtomicU32::new(0);
    let out = bake_normal_map(&low, &high, 64, &HpBakeSettings::default(), Some(&progress), None);
    assert!(out.is_some());
    assert_eq!(progress.load(Ordering::Relaxed), 64);
    let cancel = AtomicBool::new(true);
    assert!(bake_normal_map(&low, &high, 64, &HpBakeSettings::default(), None, Some(&cancel)).is_none());
}

#[test]
fn high_poly_loads_into_the_low_poly_space() {
    let path = Path::new("tests/fixtures/torus.obj");
    let low = Mesh::load(path).unwrap();
    let (center, scale) = low.normalization;
    assert!(scale > 0.0 && scale != 1.0, "torus should have been normalized, got {scale}");
    let high = Mesh::load_with_transform(path, center, scale).unwrap();
    assert_eq!(low.vertices.len(), high.vertices.len());
    for (a, b) in low.vertices.iter().zip(&high.vertices) {
        assert_eq!(a.pos, b.pos);
    }
    // A different transform really changes the positions: half the scale doubles them.
    let doubled = Mesh::load_with_transform(path, center, scale * 0.5).unwrap();
    for (a, b) in low.vertices.iter().zip(&doubled.vertices) {
        assert!((Vec3::from(a.pos) * 2.0 - Vec3::from(b.pos)).length() < 1e-4);
    }
}

fn scratch_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("texforge_hpbake_{}_{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    dir
}

/// Engine on the flat grid at `res`. None if there is no GPU.
fn flat_engine(res: u32) -> Option<Engine> {
    let Ok((device, queue, _)) = texforge::headless_device() else {
        eprintln!("no GPU adapter, skipping");
        return None;
    };
    Some(Engine::new(device, queue, grid(16, flat), res))
}

#[test]
fn baked_normal_changes_the_exported_normal_map() {
    let Some(mut engine) = flat_engine(128) else { return };
    let doc = Document::default();
    engine.composite(&doc);
    let settings = ExportSettings { maps: vec![MapKind::Normal], ..Default::default() };
    let dir = scratch_dir("export_plain");
    let plain = export_textures(&engine, &dir, "t", &settings).unwrap();
    let before = image::open(&plain[0]).unwrap().to_rgb8();

    engine.hp.settings = dome_settings();
    assert!(engine.hp_bake_blocking(&grid(64, dome)));
    let dir = scratch_dir("export_baked");
    let baked = export_textures(&engine, &dir, "t", &settings).unwrap();
    let after = image::open(&baked[0]).unwrap().to_rgb8();

    // Where the dome slopes (+U side), the baked export differs; on flat ground it does not.
    let (x, y) = (after.width() * 3 / 4, after.height() / 2);
    let (p, q) = (before.get_pixel(x, y), after.get_pixel(x, y));
    assert!(p != q, "dome slope pixel unchanged: {p:?}");
    assert!(q[0] > p[0] + 10, "+U slope should tilt the red channel up: {p:?} -> {q:?}");
    // Near the corner the dome is flat; only the baked texel's 8-bit rounding can differ.
    let (fx, fy) = (after.width() / 16, after.height() / 16);
    let (p, q) = (before.get_pixel(fx, fy), after.get_pixel(fx, fy));
    assert!((0..3).all(|k| (p[k] as i32 - q[k] as i32).abs() <= 2), "flat ground changed: {p:?} -> {q:?}");
}

#[test]
fn project_round_trip_keeps_the_baked_normal() {
    let Some(mut engine) = flat_engine(128) else { return };
    engine.hp.settings = HpBakeSettings { front: 0.3, rear: 0.2, smooth_low_normals: false, ..Default::default() };
    assert!(engine.hp_bake_blocking(&grid(64, dome)));
    let saved = engine.read_baked_normal().unwrap();

    let dir = scratch_dir("project");
    save_project(&dir, &engine, &Document::default(), &MeshSource::Builtin("cube".into())).unwrap();
    assert!(dir.join("bake_normal.png").exists());
    let loaded = load_project(&dir).unwrap();
    let (n, data, settings) = loaded.hp_bake.expect("baked normal saved");
    assert_eq!(n, 128);
    assert_eq!(settings, engine.hp.settings);
    assert_eq!(data.len(), saved.len());
    for (a, b) in data.iter().zip(&saved) {
        for k in 0..3 {
            assert!((a[k] - b[k]).abs() < 2.0 / 65535.0, "{a:?} vs {b:?}");
        }
    }

    // Without a baked normal, the files are gone again.
    engine.clear_baked_normal();
    save_project(&dir, &engine, &Document::default(), &MeshSource::Builtin("cube".into())).unwrap();
    assert!(!dir.join("bake_normal.png").exists());
    assert!(load_project(&dir).unwrap().hp_bake.is_none());
}

#[test]
fn changing_mesh_or_resolution_drops_the_baked_normal() {
    let Some(mut engine) = flat_engine(64) else { return };
    assert!(engine.hp_bake_blocking(&grid(32, dome)));
    assert!(engine.has_baked_normal());
    engine.set_resolution(128);
    assert!(!engine.has_baked_normal(), "set_resolution should drop the bake");

    assert!(engine.hp_bake_blocking(&grid(32, dome)));
    engine.set_mesh(grid(16, flat));
    assert!(!engine.has_baked_normal(), "set_mesh should drop the bake");
}

#[test]
fn background_bake_finishes_and_uploads() {
    let Some(mut engine) = flat_engine(64) else { return };
    engine.hp.settings = dome_settings();
    engine.start_hp_bake(grid(32, dome));
    let t = std::time::Instant::now();
    while engine.hp_bake_running() {
        engine.poll_hp_bake();
        assert!(t.elapsed().as_secs() < 60, "background bake did not finish");
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert!(engine.has_baked_normal());
}
