//! Mesh map baking (AO, thickness) and the generators that use them.

use std::path::Path;
use texforge::camera::OrbitCamera;
use texforge::document::*;
use texforge::engine::bake::{load_bakes, BakeSettings, BakeImages};
use texforge::engine::{Engine, ViewSettings};
use texforge::mesh::{Mesh, Vertex};
use texforge::project::{load_project, save_project, MeshSource};

fn gpu() -> Option<(texforge::wgpu::Device, texforge::wgpu::Queue)> {
    match texforge::headless_device() {
        Ok((d, q, _)) => Some((d, q)),
        Err(_) => {
            eprintln!("no GPU adapter, skipping");
            None
        }
    }
}

fn scratch_dir(name: &str) -> std::path::PathBuf {
    let d = Path::new(env!("CARGO_TARGET_TMPDIR")).join(name);
    let _ = std::fs::remove_dir_all(&d);
    d
}

/// A floor and a wall meeting at a right angle, as two UV islands: the floor in u 0.04..0.46
/// and the wall in u 0.54..0.96. The floor is open at its other three sides.
fn corner_mesh() -> Mesh {
    let mut vertices = Vec::new();
    let mut indices = Vec::new();
    let mut quad = |pos: [[f32; 3]; 4], normal: [f32; 3], u0: f32| {
        let base = vertices.len() as u32;
        let uvs = [[u0, 0.04], [u0 + 0.42, 0.04], [u0 + 0.42, 0.96], [u0, 0.96]];
        for (p, uv) in pos.iter().zip(uvs) {
            vertices.push(Vertex { pos: *p, normal, uv, ..Default::default() });
        }
        indices.extend_from_slice(&[base, base + 1, base + 2, base, base + 2, base + 3]);
    };
    // Floor y = 0, u along x (from the wall), v along z.
    quad([[-1.0, 0.0, -1.0], [1.0, 0.0, -1.0], [1.0, 0.0, 1.0], [-1.0, 0.0, 1.0]], [0.0, 1.0, 0.0], 0.04);
    // Wall x = -1, u along y, v along z.
    quad([[-1.0, 0.0, -1.0], [-1.0, 1.0, -1.0], [-1.0, 1.0, 1.0], [-1.0, 0.0, 1.0]], [1.0, 0.0, 0.0], 0.54);
    let mut m = Mesh { name: "corner".into(), vertices, indices };
    m.finalize();
    m
}

/// A sphere squashed to a quarter of its height: thin at the poles, thick across the rim.
fn flat_sphere() -> Mesh {
    let mut m = Mesh::sphere(64, 32);
    for v in &mut m.vertices {
        v.pos[1] *= 0.25;
        let n = glam::Vec3::new(v.normal[0], v.normal[1] / 0.25, v.normal[2]).normalize();
        v.normal = n.into();
    }
    m.finalize();
    m
}

fn at(img: &BakeImages, map: &[f32], uv: [f32; 2]) -> f32 {
    let n = img.size as usize;
    let (x, y) = (((uv[0] * n as f32) as usize).min(n - 1), ((uv[1] * n as f32) as usize).min(n - 1));
    map[y * n + x]
}

fn quick() -> BakeSettings {
    BakeSettings { samples: 128, depth_size: 512, ..BakeSettings::default() }
}

#[test]
fn ao_is_darker_in_a_crease_than_in_the_open() {
    let Some((device, queue)) = gpu() else { return };
    let mut engine = Engine::new(device, queue, corner_mesh(), 256);
    assert!(!engine.bake_status().ao);
    engine.bake_blocking(quick());
    assert!(engine.bake_status().ao && !engine.bake_status().thickness);
    let img = engine.read_bake_images();
    let crease = at(&img, &img.ao, [0.06, 0.5]);
    let open = at(&img, &img.ao, [0.44, 0.5]);
    let wall = at(&img, &img.ao, [0.75, 0.5]);
    eprintln!("AO: crease {crease:.3}, open floor {open:.3}, wall {wall:.3}");
    assert!(crease < open - 0.1, "crease {crease} should be darker than open floor {open}");
    assert!(crease < 0.7 && crease > 0.3, "crease AO {crease}");
    assert!(open > 0.7, "open floor AO {open}");
    assert!(wall > 0.7, "wall AO {wall} (it sees the whole open side)");
}

#[test]
fn ao_of_a_convex_shape_is_clean() {
    let Some((device, queue)) = gpu() else { return };
    let mut engine = Engine::new(device, queue, Mesh::sphere(64, 32), 128);
    engine.bake_blocking(quick());
    let img = engine.read_bake_images();
    // Every texel of the sphere's single UV island sees the whole sky: no self-shadow acne.
    let dark = img.ao.iter().filter(|&&a| a < 0.9).count();
    assert!(dark < img.ao.len() / 100, "{dark} texels darker than 0.9 on a convex shape");
}

#[test]
fn thickness_orders_thick_and_thin_parts() {
    let Some((device, queue)) = gpu() else { return };
    let mut engine = Engine::new(device, queue, flat_sphere(), 256);
    engine.bake_blocking(BakeSettings { ao: false, thickness: true, ..quick() });
    let s = engine.bake_status();
    assert!(s.thickness && !s.ao);
    let img = engine.read_bake_images();
    let pole = at(&img, &img.thickness, [0.25, 0.06]);
    let rim = at(&img, &img.thickness, [0.25, 0.5]);
    eprintln!("thickness: pole {pole:.3}, rim {rim:.3}");
    // The squashed sphere is thickest through its middle and tapers towards the rim.
    assert!(rim > 0.0 && pole > rim + 0.1, "pole {pole} vs rim {rim}");
    // AO wasn't baked: its map keeps the default.
    assert!(img.ao.iter().all(|&a| (a - 1.0).abs() < 1e-3));
    // A full sphere is thicker through its middle than the squashed one.
    let (device, queue) = gpu().unwrap();
    let mut round = Engine::new(device, queue, Mesh::sphere(64, 32), 256);
    round.bake_blocking(BakeSettings { ao: false, thickness: true, ..quick() });
    let r = round.read_bake_images();
    let round_pole = at(&r, &r.thickness, [0.25, 0.06]);
    eprintln!("thickness: sphere pole {round_pole:.3}");
    assert!(round_pole > pole + 0.1, "sphere {round_pole} vs squashed {pole}");
}

#[test]
fn baking_one_map_keeps_the_other() {
    let Some((device, queue)) = gpu() else { return };
    let mut engine = Engine::new(device, queue, corner_mesh(), 128);
    engine.bake_blocking(quick());
    let ao = engine.read_bake_images().ao;
    engine.bake_blocking(BakeSettings { ao: false, thickness: true, ..quick() });
    let s = engine.bake_status();
    assert!(s.ao && s.thickness);
    let after = engine.read_bake_images();
    let worst = ao.iter().zip(&after.ao).map(|(a, b)| (a - b).abs()).fold(0.0, f32::max);
    assert!(worst < 2e-3, "AO changed by {worst}");
}

/// Composites one fill layer (white, masked by `generator`) over the default gray, and
/// returns the red channel at each UV.
fn generated(engine: &mut Engine, g: GeneratorParams, world: WorldGenParams, uvs: &[[f32; 2]]) -> Vec<f32> {
    engine.clear_all_layers();
    let mut doc = Document::default();
    let mut layer = doc.new_layer(LayerKind::Fill);
    layer.fill = Material { color: [1.0, 1.0, 1.0], enabled: [true, false, false, false], ..Material::default() };
    layer.generator = g;
    layer.world = world;
    engine.add_layer(&layer);
    doc.layers.push(layer);
    engine.composite(&doc);
    uvs.iter().map(|&uv| engine.sample_material(uv).0[0]).collect()
}

fn gen(mode: MaskGenerator, level: f32) -> GeneratorParams {
    GeneratorParams { mode, level, contrast: 0.9, noise_scale: 6.0, noise_amount: 0.0, invert: false }
}

#[test]
fn ao_dirt_and_thickness_generators_follow_the_bakes() {
    let Some((device, queue)) = gpu() else { return };
    let mut engine = Engine::new(device, queue, corner_mesh(), 256);
    engine.bake_blocking(quick());
    let uvs = [[0.06, 0.5], [0.44, 0.5]];
    let v = generated(&mut engine, gen(MaskGenerator::AoDirt, 0.7), WorldGenParams::default(), &uvs);
    eprintln!("AO dirt: crease {:.3}, open {:.3}", v[0], v[1]);
    assert!(v[0] > 0.9 && v[1] < 0.6, "AO dirt should cover the crease only: {v:?}");

    let (device, queue) = gpu().unwrap();
    let mut engine = Engine::new(device, queue, flat_sphere(), 256);
    engine.bake_blocking(BakeSettings { ao: false, thickness: true, ..quick() });
    let uvs = [[0.25, 0.06], [0.25, 0.5]];
    let img = engine.read_bake_images();
    let (pole, rim) = (at(&img, &img.thickness, uvs[0]), at(&img, &img.thickness, uvs[1]));
    let mid = (pole + rim) / 2.0;
    let v = generated(&mut engine, gen(MaskGenerator::Thickness, 1.0 - mid), WorldGenParams::default(), &uvs);
    eprintln!("thickness gen: pole {:.3}, rim {:.3}", v[0], v[1]);
    assert!(v[0] > 0.9 && v[1] < 0.6, "thick middle should be masked in, thin rim out: {v:?}");
}

#[test]
fn world_gradient_follows_its_axis_and_offset() {
    let Some((device, queue)) = gpu() else { return };
    let mut engine = Engine::new(device, queue, Mesh::sphere(64, 32), 128);
    // Sphere UVs: v = 0 is the top pole, v = 1 the bottom.
    let uvs = [[0.3, 0.06], [0.3, 0.94]];
    let up = generated(&mut engine, gen(MaskGenerator::WorldGradient, 0.5), WorldGenParams::default(), &uvs);
    assert!(up[0] > 0.9 && up[1] < 0.6, "up axis: {up:?}");
    let down = WorldGenParams { axis: [0.0, -1.0, 0.0], ..WorldGenParams::default() };
    let v = generated(&mut engine, gen(MaskGenerator::WorldGradient, 0.5), down, &uvs);
    assert!(v[0] < 0.6 && v[1] > 0.9, "down axis: {v:?}");
    // Shifting the ramp up past the top pole leaves nothing masked in.
    let shifted = WorldGenParams { axis_offset: 0.9, axis_range: 0.05, ..WorldGenParams::default() };
    let v = generated(&mut engine, gen(MaskGenerator::WorldGradient, 0.5), shifted, &uvs);
    assert!(v[0] > 0.9, "pole is above the offset: {v:?}");
    let v = generated(&mut engine, gen(MaskGenerator::WorldGradient, 0.5), shifted, &[[0.3, 0.5]]);
    assert!(v[0] < 0.6, "equator is below the offset: {v:?}");
}

#[test]
fn light_generator_masks_surfaces_facing_the_light() {
    let Some((device, queue)) = gpu() else { return };
    let mut engine = Engine::new(device, queue, Mesh::sphere(64, 32), 128);
    // Sphere normal at v = 0.5: (-cos(2 pi u), 0, sin(2 pi u)).
    let uvs = [[0.5, 0.5], [0.0, 0.5], [0.25, 0.5]];
    let w = WorldGenParams { light_dir: [1.0, 0.0, 0.0], ..WorldGenParams::default() };
    let v = generated(&mut engine, gen(MaskGenerator::Light, 0.5), w, &uvs);
    assert!(v[0] > 0.9 && v[1] < 0.6, "facing +x is lit, facing -x is dark: {v:?}");
    let w = WorldGenParams { light_dir: [-1.0, 0.0, 0.0], ..WorldGenParams::default() };
    let v = generated(&mut engine, gen(MaskGenerator::Light, 0.5), w, &uvs);
    assert!(v[0] < 0.6 && v[1] > 0.9, "mirrored light: {v:?}");
}

#[test]
fn edge_wear_hits_edges_at_a_world_space_width() {
    let Some((device, queue)) = gpu() else { return };
    let mut engine = Engine::new(device, queue, Mesh::rounded_cube(64, 0.12), 512);
    // Face 0 occupies u, v in 0..1/3; its border is the bevel.
    let uvs = [[1.0 / 6.0, 1.0 / 6.0], [0.025, 1.0 / 6.0]];
    let narrow = WorldGenParams { edge_width: 0.06, ao_influence: 0.0, ..WorldGenParams::default() };
    let v = generated(&mut engine, gen(MaskGenerator::EdgeWear, 0.5), narrow, &uvs);
    eprintln!("edge wear: face {:.3}, edge {:.3}", v[0], v[1]);
    assert!(v[1] > 0.9 && v[0] < 0.6, "worn edge, clean face: {v:?}");
    // The width is in world units: a wider setting reaches farther from the edge (here on
    // the flat face, a few texels past the bevel).
    let away = [[0.045, 1.0 / 6.0]];
    let narrow = WorldGenParams { edge_width: 0.03, ao_influence: 0.0, ..WorldGenParams::default() };
    let a = generated(&mut engine, gen(MaskGenerator::EdgeWear, 0.95), narrow, &away)[0];
    let wide = WorldGenParams { edge_width: 0.15, ao_influence: 0.0, ..WorldGenParams::default() };
    let b = generated(&mut engine, gen(MaskGenerator::EdgeWear, 0.95), wide, &away)[0];
    eprintln!("edge wear away from the edge: narrow {a:.3}, wide {b:.3}");
    assert!(a < 0.6 && b > 0.9, "wider wear should reach farther: narrow {a}, wide {b}");
}

#[test]
fn baked_ao_shades_the_viewport() {
    let Some((device, queue)) = gpu() else { return };
    let mut engine = Engine::new(device, queue, corner_mesh(), 128);
    let mut doc = Document::default();
    let layer = doc.new_layer(LayerKind::Paint);
    engine.add_layer(&layer);
    doc.layers.push(layer);
    engine.composite(&doc);
    let cam = OrbitCamera::default();
    let lum = |e: &mut Engine| {
        e.render_viewport(&cam, 128, 128, &ViewSettings::default());
        let (_, _, px) = e.read_viewport().unwrap();
        px.chunks(4).map(|c| c[0] as u64 + c[1] as u64 + c[2] as u64).sum::<u64>()
    };
    let before = lum(&mut engine);
    engine.bake_blocking(quick());
    engine.composite(&doc);
    let after = lum(&mut engine);
    assert_ne!(before, after, "the viewport should pick up the baked AO");
}

#[test]
fn bakes_survive_save_and_load_and_old_projects_still_open() {
    let Some((device, queue)) = gpu() else { return };
    let mut engine = Engine::new(device, queue, Mesh::sphere(96, 48), 128);
    let mut doc = Document::default();
    let layer = doc.new_layer(LayerKind::Paint);
    engine.add_layer(&layer);
    doc.layers.push(layer);
    engine.bake_blocking(BakeSettings { thickness: true, ..quick() });
    let before = engine.read_bake_images();

    let dir = scratch_dir("bakes.tfproj");
    save_project(&dir, &engine, &doc, &MeshSource::Builtin("sphere".into())).unwrap();
    assert!(dir.join("bake_ao.png").exists() && dir.join("bake_thickness.png").exists());

    let p = load_project(&dir).unwrap();
    assert!(!p.bakes.is_empty());
    assert_eq!(p.bakes.settings.map(|s| s.samples), Some(128));
    let (device, queue) = gpu().unwrap();
    let mut e2 = Engine::new(device, queue, p.mesh.clone(), p.resolution);
    assert!(!e2.bake_status().ao);
    e2.set_baked(&p.bakes);
    let s = e2.bake_status();
    assert!(s.ao && s.thickness);
    let after = e2.read_bake_images();
    let worst = |a: &[f32], b: &[f32]| a.iter().zip(b).map(|(x, y)| (x - y).abs()).fold(0.0, f32::max);
    assert!(worst(&before.ao, &after.ao) < 2e-3);
    assert!(worst(&before.thickness, &after.thickness) < 2e-3);

    // Changing the mesh or the resolution drops the bakes: they no longer fit.
    e2.set_mesh(Mesh::sphere(32, 16));
    assert!(!e2.bake_status().ao && !e2.bake_status().thickness);
    e2.set_baked(&p.bakes);
    assert!(e2.bake_status().ao);
    e2.set_resolution(64);
    assert!(!e2.bake_status().ao);
    e2.set_baked(&p.bakes);
    assert!(!e2.bake_status().ao, "maps of another size are ignored");

    // A project saved without bakes (or by an older version) loads with none.
    std::fs::remove_file(dir.join("bake_ao.png")).unwrap();
    std::fs::remove_file(dir.join("bake_thickness.png")).unwrap();
    std::fs::remove_file(dir.join("bake.json")).unwrap();
    let old = load_project(&dir).unwrap();
    assert!(old.bakes.is_empty());
    assert!(load_bakes(&dir).is_empty());
    assert_eq!(old.doc.layers.len(), 1);

    // Saving over a project drops the files of maps that are no longer baked.
    let (device, queue) = gpu().unwrap();
    let mut e3 = Engine::new(device, queue, p.mesh, p.resolution);
    e3.set_baked(&p.bakes);
    save_project(&dir, &e3, &doc, &MeshSource::Builtin("sphere".into())).unwrap();
    e3.set_mesh(Mesh::sphere(32, 16));
    save_project(&dir, &e3, &doc, &MeshSource::Builtin("sphere".into())).unwrap();
    assert!(!dir.join("bake_ao.png").exists());
    assert!(load_project(&dir).unwrap().bakes.is_empty());
}

#[test]
fn older_generator_params_and_layers_still_deserialize() {
    // A layer as an earlier version saved it: no `world` section.
    let mut doc = Document::default();
    let layer = doc.new_layer(LayerKind::Fill);
    let mut v = serde_json::to_value(&layer).unwrap();
    v.as_object_mut().unwrap().remove("world");
    let back: Layer = serde_json::from_value(v).unwrap();
    assert_eq!(back.world, WorldGenParams::default());
}
