//! High-poly AO, curvature, ID and mesh map export (the maps beyond the normal, see hpbake.rs).

use glam::Vec3;
use std::path::PathBuf;
use texforge::document::*;
use texforge::engine::bake::BakeSettings;
use texforge::engine::Engine;
use texforge::hpbake::{bake_maps, HpBakeSettings, HpMaps, HpWant};
use texforge::idmap::{id_color, IdSource};
use texforge::mesh::{Mesh, Vertex};
use texforge::mesh_maps::{export_mesh_maps, NormalConvention};
use texforge::project::{load_project, save_project, MeshSource};

fn vertex(pos: [f32; 3], normal: [f32; 3], uv: [f32; 2]) -> Vertex {
    Vertex { pos, normal, uv, tangent: [1.0, 0.0, 0.0, -1.0], curvature: 0.5, color: [0.0; 3] }
}

/// Grid over x, y in [-1, 1] at z = height(x, y), UV = image convention (as in hpbake.rs).
fn grid(res: usize, height: impl Fn(f32, f32) -> (f32, Vec3)) -> Mesh {
    let mut vertices = Vec::new();
    for j in 0..=res {
        for i in 0..=res {
            let x = -1.0 + 2.0 * i as f32 / res as f32;
            let y = -1.0 + 2.0 * j as f32 / res as f32;
            let (z, n) = height(x, y);
            vertices.push(vertex([x, y, z], n.normalize().into(), [(x + 1.0) * 0.5, 1.0 - (y + 1.0) * 0.5]));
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

fn flat(_: f32, _: f32) -> (f32, Vec3) {
    (0.0, Vec3::Z)
}

/// Convex ridge along y at x = 0: z = 0.3 * exp(-x² / 0.05), with its exact normal.
fn ridge(x: f32, _y: f32) -> (f32, Vec3) {
    let a = 0.05;
    let z = 0.3 * (-x * x / a).exp();
    let slope = -2.0 * x / a * z;
    (z, Vec3::new(-slope, 0.0, 1.0))
}

/// The flat floor plus a wall at x = 1 that rises to z = 0.6, facing the floor.
fn floor_with_wall() -> Mesh {
    let floor = grid(16, flat);
    let mut vertices = floor.vertices.clone();
    let mut indices = floor.indices.clone();
    let base = vertices.len() as u32;
    let n = [-1.0, 0.0, 0.0];
    vertices.push(vertex([1.0, -1.0, 0.0], n, [0.0, 0.0]));
    vertices.push(vertex([1.0, 1.0, 0.0], n, [0.0, 0.0]));
    vertices.push(vertex([1.0, 1.0, 0.6], n, [0.0, 0.0]));
    vertices.push(vertex([1.0, -1.0, 0.6], n, [0.0, 0.0]));
    indices.extend([base, base + 1, base + 2, base, base + 2, base + 3]);
    Mesh::new("wall", vertices, indices)
}

fn at(map: &[f32], n: usize, x: f32, y: f32) -> f32 {
    let i = (((x + 1.0) * 0.5) * n as f32) as usize;
    let j = (((1.0 - y) * 0.5) * n as f32) as usize;
    map[j.min(n - 1) * n + i.min(n - 1)]
}

fn settings() -> HpBakeSettings {
    HpBakeSettings { front: 0.5, rear: 0.5, ao_samples: 64, ..Default::default() }
}

fn ao_only() -> HpWant {
    HpWant { normal: false, ao: true, ids: false }
}

fn scratch_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("texforge_hpbake2_{}_{name}", std::process::id()));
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
fn ao_is_darker_next_to_a_wall_than_far_from_it() {
    let n = 128;
    let maps: HpMaps = bake_maps(&grid(16, flat), &floor_with_wall(), n as u32, &settings(), ao_only(), None, None).unwrap();
    let ao = maps.ao.unwrap();
    let near = at(&ao, n, 0.9, 0.0);
    let far = at(&ao, n, -0.9, 0.0);
    eprintln!("AO next to the wall {near:.3}, far {far:.3}");
    assert!(far > 0.97, "texels far from the wall should be open: {far}");
    assert!(near < far - 0.3, "texels next to the wall should be darker: near {near}, far {far}");
}

#[test]
fn ao_is_one_under_an_open_high_poly() {
    let n = 128;
    let maps = bake_maps(&grid(16, flat), &grid(16, flat), n, &settings(), ao_only(), None, None).unwrap();
    let ao = maps.ao.unwrap();
    // Covered texels are the ones the low mesh rasterizes; uncovered ones are filled from them.
    let covered: Vec<f32> = ao.iter().copied().filter(|v| *v != 1.0).collect();
    assert!(covered.is_empty(), "open quad should give AO 1 everywhere, found {} other texels", covered.len());
}

#[test]
fn ao_bake_is_deterministic() {
    let n = 128;
    let (low, high) = (grid(16, flat), floor_with_wall());
    let a = bake_maps(&low, &high, n, &settings(), ao_only(), None, None).unwrap().ao.unwrap();
    let b = bake_maps(&low, &high, n, &settings(), ao_only(), None, None).unwrap().ao.unwrap();
    assert!(a == b, "two bakes of the same input differ");
}

#[test]
fn high_poly_ao_feeds_the_bake_maps_and_an_auto_bake_keeps_it() {
    let Some(mut engine) = flat_engine(128) else { return };
    engine.hp.settings = settings();
    engine.hp.want = HpWant { normal: true, ao: true, ids: false };
    assert!(engine.hp_bake_blocking(&floor_with_wall()));
    assert!(engine.bake_status().ao, "high-poly AO should mark AO as baked");
    assert!(engine.ao_from_high_poly());
    let before = engine.read_bake_images().ao;
    let n = 128;
    let near = at(&before, n, 0.9, 0.0);
    let far = at(&before, n, -0.9, 0.0);
    assert!(near < far - 0.3, "AO map should carry the wall: near {near}, far {far}");

    // The AO dirt generator reads the same bakes map, so it sees the high-poly AO as well.
    let mut doc = Document::default();
    let mut layer = doc.new_layer(LayerKind::Fill);
    layer.fill = Material { color: [1.0, 1.0, 1.0], enabled: [true, false, false, false], ..Material::default() };
    layer.generator = GeneratorParams { mode: MaskGenerator::AoDirt, level: 0.7, contrast: 0.9, noise_scale: 6.0, noise_amount: 0.0, invert: false };
    engine.add_layer(&layer);
    doc.layers.push(layer);
    engine.composite(&doc);
    let dirt_near = engine.sample_material([0.95, 0.5]).0[0];
    let dirt_far = engine.sample_material([0.05, 0.5]).0[0];
    assert!(dirt_near > dirt_far, "AO dirt should follow the wall: near {dirt_near}, far {dirt_far}");

    // An automatic low-poly AO bake does not replace it...
    engine.start_bake(BakeSettings { ao: true, thickness: false, ..Default::default() }, true);
    assert!(engine.bake_status().progress.is_none(), "auto bake should have nothing to do");
    assert!(engine.ao_from_high_poly());
    assert_eq!(engine.read_bake_images().ao, before);

    // ...but a manual one does.
    engine.bake_blocking(BakeSettings { ao: true, thickness: false, samples: 16, ..Default::default() });
    assert!(!engine.ao_from_high_poly());
    assert_ne!(engine.read_bake_images().ao, before);
}

#[test]
fn curvature_follows_a_ridge_and_drives_the_edges_generator() {
    let Some(mut engine) = flat_engine(128) else { return };
    engine.hp.settings = HpBakeSettings { front: 0.5, rear: 0.5, ..Default::default() };
    engine.hp.want = HpWant { normal: true, ao: false, ids: false };
    assert!(engine.hp_bake_blocking(&grid(64, ridge)));
    assert!(engine.has_hp_curvature());
    let curv = engine.read_hp_curvature().unwrap();
    let n = 128;
    let column = |x: f32| -> f32 { (0..n).map(|j| at(&curv, n, x, (j as f32 + 0.5) / n as f32 * 2.0 - 1.0)).fold(0.0, f32::max) };
    let ridge_top = column(0.0);
    eprintln!("ridge curvature {ridge_top:.3}");
    assert!(ridge_top > 0.6, "convex ridge should read convex: {ridge_top}");
    for x in [-0.8, 0.8] {
        let flat_v = at(&curv, n, x, 0.0);
        assert!((flat_v - 0.5).abs() < 0.02, "flat ground should be ~0.5, got {flat_v} at x={x}");
    }

    // Edges reads the curvature: on the ridge it responds, on flat ground it does not.
    let mut doc = Document::default();
    let mut layer = doc.new_layer(LayerKind::Fill);
    layer.fill = Material { color: [1.0, 1.0, 1.0], enabled: [true, false, false, false], ..Material::default() };
    layer.generator = GeneratorParams { mode: MaskGenerator::Edges, level: 0.5, contrast: 0.9, noise_scale: 6.0, noise_amount: 0.0, invert: false };
    engine.add_layer(&layer);
    doc.layers.push(layer);
    engine.composite(&doc);
    let on_ridge = engine.sample_material([0.5, 0.5]).0[0];
    let on_flat = engine.sample_material([0.1, 0.5]).0[0];
    eprintln!("edges: ridge {on_ridge:.3}, flat {on_flat:.3}");
    assert!(on_ridge > on_flat + 0.2, "Edges should respond to the ridge: {on_ridge} vs {on_flat}");

    // Turning the setting off restores the vertex curvature (flat here, so the ridge is gone).
    engine.hp.settings.curvature = false;
    engine.set_baked_normal(128, engine.read_baked_normal().unwrap());
    assert!(!engine.has_hp_curvature());
}

#[test]
fn id_follows_high_poly_materials_and_survives_a_project() {
    let Some(mut engine) = flat_engine(128) else { return };
    // Two materials: the triangles of the cells in the right half (x > 0) are material 1.
    let mut high = grid(16, flat);
    high.face_material = (0..high.triangle_count()).map(|f| (((f / 2) % 16) >= 8) as u32).collect();
    engine.hp.settings = settings();
    engine.hp.want = HpWant { normal: true, ao: false, ids: true };
    assert!(engine.hp_bake_blocking(&high));
    assert_eq!(engine.id_source(), IdSource::HighPoly);
    let n = 128;
    let ids = engine.read_id_map();
    let at_id = |x: f32, y: f32| {
        let i = (((x + 1.0) * 0.5) * n as f32) as usize;
        let j = (((1.0 - y) * 0.5) * n as f32) as usize;
        ids[j.min(n - 1) * n + i.min(n - 1)]
    };
    let (left, right) = (at_id(-0.5, 0.0), at_id(0.5, 0.0));
    assert_eq!(left[3], 255, "left half should carry an id");
    assert_eq!(right[3], 255, "right half should carry an id");
    assert_eq!(&left[..3], &id_color(0), "left half is material 0");
    assert_eq!(&right[..3], &id_color(1), "right half is material 1");

    let dir = scratch_dir("id_project");
    save_project(&dir, &engine, &Document::default(), &MeshSource::Builtin("cube".into())).unwrap();
    assert!(dir.join("bake_id.png").exists(), "a high-poly ID map is saved as an image");
    let loaded = load_project(&dir).unwrap();
    assert_eq!(loaded.id.source, IdSource::HighPoly);
    assert!(loaded.id.image.is_some(), "saved ID image missing");
    engine.set_id_data(&loaded.id);
    assert_eq!(engine.read_id_map(), ids, "ID map changed across the project round trip");
}

#[test]
fn export_mesh_maps_writes_the_maps_at_full_size() {
    let Some(mut engine) = flat_engine(128) else { return };
    engine.hp.settings = settings();
    engine.hp.want = HpWant { normal: true, ao: true, ids: true };
    assert!(engine.hp_bake_blocking(&ridge_high()));
    let dir = scratch_dir("export");
    let files = export_mesh_maps(&engine, &dir, NormalConvention::OpenGl).unwrap();
    let names: Vec<String> = files.iter().map(|p| p.file_name().unwrap().to_string_lossy().into_owned()).collect();
    for want in ["grid_normal.png", "grid_ao.png", "grid_curvature.png", "grid_id.png", "grid_position.png", "grid_world_normal.png"] {
        assert!(names.iter().any(|n| n == want), "missing {want} in {names:?}");
    }
    for p in &files {
        let img = image::open(p).unwrap();
        assert_eq!((img.width(), img.height()), (128, 128), "{}", p.display());
    }
    // DirectX flips the green channel: the file is written under its own name.
    let dx = export_mesh_maps(&engine, &dir, NormalConvention::DirectX).unwrap();
    assert!(dx.iter().any(|p| p.file_name().unwrap() == "grid_normal_directx.png"));
}

/// High poly for the export test: the ridge over a 64-cell grid, with a material per half.
fn ridge_high() -> Mesh {
    let mut high = grid(64, ridge);
    high.face_material = (0..high.triangle_count()).map(|f| (((f / 2) % 64) >= 32) as u32).collect();
    high
}

#[test]
fn changing_mesh_or_resolution_drops_the_high_poly_maps() {
    let Some(mut engine) = flat_engine(64) else { return };
    engine.hp.settings = settings();
    engine.hp.want = HpWant { normal: true, ao: true, ids: true };
    assert!(engine.hp_bake_blocking(&ridge_high()));
    assert!(engine.ao_from_high_poly() && engine.has_hp_curvature());
    assert_eq!(engine.id_source(), IdSource::HighPoly);

    engine.set_resolution(128);
    assert!(!engine.ao_from_high_poly(), "set_resolution should drop the AO");
    assert!(!engine.has_hp_curvature(), "set_resolution should drop the curvature");
    assert_eq!(engine.id_source(), IdSource::None, "set_resolution should drop the ID map");

    assert!(engine.hp_bake_blocking(&ridge_high()));
    engine.set_mesh(grid(16, flat));
    assert!(!engine.ao_from_high_poly(), "set_mesh should drop the AO");
    assert!(!engine.has_hp_curvature(), "set_mesh should drop the curvature");
    assert_eq!(engine.id_source(), IdSource::None, "set_mesh should drop the ID map");
}

/// Timing check, not part of the regular run: 1024² × 48 rays against a ~200k-triangle high
/// poly. Run with `cargo test --release --test hpbake2 -- --ignored --nocapture`.
#[test]
#[ignore]
fn timing_200k_triangles_at_1024() {
    let bumpy = |x: f32, y: f32| {
        let z = 0.05 * (x * 23.0).sin() * (y * 17.0).cos();
        (z, Vec3::new(-0.05 * 23.0 * (x * 23.0).cos() * (y * 17.0).cos(), 0.05 * 17.0 * (x * 23.0).sin() * (y * 17.0).sin(), 1.0))
    };
    let high = grid(316, bumpy);
    assert!(high.triangle_count() > 190_000);
    let low = grid(16, flat);
    let s = HpBakeSettings { front: 0.2, rear: 0.2, ao_samples: 48, ..Default::default() };
    let t = std::time::Instant::now();
    let maps = bake_maps(&low, &high, 1024, &s, HpWant { normal: true, ao: true, ids: true }, None, None).unwrap();
    eprintln!("1024^2 x 48 rays, {} triangles: {:.2?}", high.triangle_count(), t.elapsed());
    assert!(maps.ao.is_some());
}
