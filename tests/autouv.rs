//! Automatic UV unwrapping (`texforge::autouv`) and the loaders that call it.

use std::path::Path;
use texforge::autouv::{unwrap, UnwrapOptions};
use texforge::camera::OrbitCamera;
use texforge::document::*;
use texforge::engine::{Dab, Engine, ViewSettings};
use texforge::mesh::{Mesh, Vertex};

const RES: usize = 1024;

/// Unit-ish cube (side 2) with one normal per face and no UVs (all zero).
fn cube_no_uv() -> Mesh {
    let mut vertices = Vec::new();
    let mut indices = Vec::new();
    let faces: [([f32; 3], [[f32; 3]; 4]); 6] = [
        ([1.0, 0.0, 0.0], [[1.0, -1.0, -1.0], [1.0, 1.0, -1.0], [1.0, 1.0, 1.0], [1.0, -1.0, 1.0]]),
        ([-1.0, 0.0, 0.0], [[-1.0, -1.0, 1.0], [-1.0, 1.0, 1.0], [-1.0, 1.0, -1.0], [-1.0, -1.0, -1.0]]),
        ([0.0, 1.0, 0.0], [[-1.0, 1.0, -1.0], [-1.0, 1.0, 1.0], [1.0, 1.0, 1.0], [1.0, 1.0, -1.0]]),
        ([0.0, -1.0, 0.0], [[-1.0, -1.0, 1.0], [-1.0, -1.0, -1.0], [1.0, -1.0, -1.0], [1.0, -1.0, 1.0]]),
        ([0.0, 0.0, 1.0], [[1.0, -1.0, 1.0], [1.0, 1.0, 1.0], [-1.0, 1.0, 1.0], [-1.0, -1.0, 1.0]]),
        ([0.0, 0.0, -1.0], [[-1.0, -1.0, -1.0], [-1.0, 1.0, -1.0], [1.0, 1.0, -1.0], [1.0, -1.0, -1.0]]),
    ];
    for (n, quad) in faces {
        let base = vertices.len() as u32;
        for p in quad {
            vertices.push(Vertex { pos: p, normal: n, uv: [0.0, 0.0], ..Default::default() });
        }
        indices.extend_from_slice(&[base, base + 1, base + 2, base, base + 2, base + 3]);
    }
    Mesh::new("cube", vertices, indices)
}

/// The torus fixture with its UVs thrown away.
fn torus_no_uv() -> Mesh {
    let mut m = Mesh::load(Path::new("tests/fixtures/torus.obj")).unwrap();
    for v in &mut m.vertices {
        v.uv = [0.0, 0.0];
    }
    m
}

/// A UV sphere with its UVs thrown away.
fn sphere_no_uv() -> Mesh {
    let mut m = Mesh::sphere(48, 24);
    for v in &mut m.vertices {
        v.uv = [0.0, 0.0];
    }
    m
}

/// Counts, per texel of a `RES`² grid, how many triangles cover its center (strictly inside).
fn coverage_counts(m: &Mesh) -> Vec<u8> {
    let mut count = vec![0u8; RES * RES];
    let n = RES as f32;
    for t in m.indices.as_chunks::<3>().0 {
        let [a, b, c] = t.map(|k| m.vertices[k as usize].uv);
        let (a, b, c) = ([a[0] * n, a[1] * n], [b[0] * n, b[1] * n], [c[0] * n, c[1] * n]);
        let det = (b[0] - a[0]) * (c[1] - a[1]) - (c[0] - a[0]) * (b[1] - a[1]);
        if det.abs() < 1e-12 {
            continue;
        }
        let x0 = a[0].min(b[0]).min(c[0]).floor().max(0.0) as usize;
        let x1 = (a[0].max(b[0]).max(c[0]).ceil() as usize).min(RES - 1);
        let y0 = a[1].min(b[1]).min(c[1]).floor().max(0.0) as usize;
        let y1 = (a[1].max(b[1]).max(c[1]).ceil() as usize).min(RES - 1);
        for y in y0..=y1 {
            for x in x0..=x1 {
                let p = [x as f32 + 0.5, y as f32 + 0.5];
                let w0 = ((b[0] - p[0]) * (c[1] - p[1]) - (c[0] - p[0]) * (b[1] - p[1])) / det;
                let w1 = ((c[0] - p[0]) * (a[1] - p[1]) - (a[0] - p[0]) * (c[1] - p[1])) / det;
                let w2 = 1.0 - w0 - w1;
                if w0 > 0.0 && w1 > 0.0 && w2 > 0.0 {
                    let c = &mut count[y * RES + x];
                    *c = c.saturating_add(1);
                }
            }
        }
    }
    count
}

/// Checks every property the brief asks for. Returns the stretch factor (max/min of
/// UV area / world area over non-degenerate triangles).
fn check_unwrap(name: &str, src: &Mesh, max_overlap: f32, min_coverage: f32, max_stretch: f32) -> f32 {
    let out = unwrap(src, &UnwrapOptions::default());
    assert_eq!(out.indices.len(), src.indices.len(), "{name}: triangle count changed");
    assert_eq!(out.triangle_count(), src.triangle_count());
    for v in &out.vertices {
        assert!(v.uv[0] >= -1e-5 && v.uv[0] <= 1.0 + 1e-5 && v.uv[1] >= -1e-5 && v.uv[1] <= 1.0 + 1e-5, "{name}: uv {:?} outside [0,1]", v.uv);
    }
    // Every triangle has a positive UV area, and all share one winding.
    let mut signs = (0usize, 0usize);
    let (mut lo, mut hi) = (f32::MAX, f32::MIN);
    for (t, src_t) in out.indices.as_chunks::<3>().0.iter().zip(src.indices.as_chunks::<3>().0) {
        let [a, b, c] = t.map(|k| out.vertices[k as usize].uv);
        let uv_area2 = (b[0] - a[0]) * (c[1] - a[1]) - (c[0] - a[0]) * (b[1] - a[1]);
        let [pa, pb, pc] = src_t.map(|k| glam::Vec3::from(src.vertices[k as usize].pos));
        let world = 0.5 * (pb - pa).cross(pc - pa).length();
        // Triangles that are (nearly) degenerate in 3D, like the UV sphere's poles, can't keep
        // a measurable UV area: 1e-6 is far below the smallest real triangle in these meshes.
        if world <= 1e-6 {
            continue;
        }
        assert!(uv_area2.abs() > 1e-10, "{name}: degenerate UV triangle");
        if uv_area2 > 0.0 { signs.0 += 1 } else { signs.1 += 1 }
        {
            let ratio = uv_area2.abs() * 0.5 / world;
            lo = lo.min(ratio);
            hi = hi.max(ratio);
        }
    }
    assert!(signs.0 == 0 || signs.1 == 0, "{name}: mixed UV winding {signs:?}");
    let stretch = hi / lo;
    let counts = coverage_counts(&out);
    let covered = counts.iter().filter(|&&c| c > 0).count();
    let overlapped = counts.iter().filter(|&&c| c > 1).count();
    let coverage = covered as f32 / (RES * RES) as f32;
    let overlap = overlapped as f32 / covered.max(1) as f32;
    println!("{name}: coverage {coverage:.3}, overlap {overlap:.5}, stretch {stretch:.2}, faces {}", out.triangle_count());
    assert!(overlap <= max_overlap, "{name}: {:.4}% of covered texels overlap", overlap * 100.0);
    assert!(coverage > min_coverage, "{name}: coverage {coverage:.3}");
    assert!(stretch <= max_stretch, "{name}: stretch {stretch:.2}");
    stretch
}

#[test]
fn cube_unwraps_with_no_overlap_and_uniform_density() {
    // Every face of a cube is its own chart, so every face has the same scale.
    let stretch = check_unwrap("cube", &cube_no_uv(), 0.001, 0.6, 1.01);
    assert!(stretch < 1.01);
}

#[test]
fn torus_unwraps_with_no_overlap() {
    // Projection shrinks a face by cos(angle to the chart normal) and the angle limit is 66°,
    // so UV area / world area can vary by up to 1 / cos(66°)² ≈ 6 in theory. Charts here stay
    // near-planar, so 2.6 (about 1 / cos(66°)) is a generous bound in practice.
    // Coverage is lower than for the sphere: the torus charts are curved bands, and a band's
    // minimum bounding rectangle is roughly half empty. The skyline packer with 90° turns
    // reaches 0.52 here, so 0.48 is the bound.
    check_unwrap("torus", &torus_no_uv(), 0.001, 0.48, 2.6);
}

#[test]
fn sphere_unwraps_with_no_overlap() {
    check_unwrap("sphere", &sphere_no_uv(), 0.001, 0.6, 2.6);
}

#[test]
fn unwrap_is_deterministic_and_keeps_face_order() {
    let src = sphere_no_uv();
    let a = unwrap(&src, &UnwrapOptions::default());
    let b = unwrap(&src, &UnwrapOptions::default());
    assert_eq!(bytemuck_bytes(&a.vertices), bytemuck_bytes(&b.vertices));
    assert_eq!(a.indices, b.indices);
    for (t_out, t_src) in a.indices.as_chunks::<3>().0.iter().zip(src.indices.as_chunks::<3>().0) {
        for j in 0..3 {
            assert_eq!(a.vertices[t_out[j] as usize].pos, src.vertices[t_src[j] as usize].pos);
        }
    }
}

fn bytemuck_bytes(v: &[Vertex]) -> Vec<u8> {
    v.iter().flat_map(|v| v.pos.iter().chain(v.normal.iter()).flat_map(|f| f.to_le_bytes())).collect()
}

/// A UV-less OBJ with the sphere's positions and triangles, written to a scratch file.
fn write_obj_without_uvs(name: &str) -> std::path::PathBuf {
    let src = Mesh::sphere(24, 12);
    let mut text = String::new();
    for v in &src.vertices {
        text += &format!("v {} {} {}\n", v.pos[0], v.pos[1], v.pos[2]);
    }
    for t in src.indices.as_chunks::<3>().0 {
        text += &format!("f {} {} {}\n", t[0] + 1, t[1] + 1, t[2] + 1);
    }
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("autouv");
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join(name);
    std::fs::write(&path, text).unwrap();
    path
}

#[test]
fn obj_without_uvs_loads_with_generated_uvs() {
    let path = write_obj_without_uvs("sphere_no_vt.obj");
    let m = Mesh::load(&path).expect("OBJ without vt should load");
    assert!(m.uvs_generated, "the loader should report generated UVs");
    assert!(m.triangle_count() > 0);
    assert!(m.vertices.iter().all(|v| v.uv[0].is_finite() && v.uv[1].is_finite()));
    assert!(m.vertices.iter().any(|v| v.uv != [0.0, 0.0]), "UVs should not all be zero");
    check_unwrap("obj_no_vt", &m, 0.001, 0.4, 2.6);
    let torus = Mesh::load(Path::new("tests/fixtures/torus.obj")).unwrap();
    assert!(!torus.uvs_generated, "a mesh with UVs keeps them");
}

#[test]
fn generated_uvs_are_paintable() {
    let Ok((device, queue, _)) = texforge::headless_device() else {
        eprintln!("no GPU adapter, skipping");
        return;
    };
    let mesh = Mesh::load(&write_obj_without_uvs("sphere_paint.obj")).unwrap();
    assert!(mesh.uvs_generated);
    let mut engine = Engine::new(device, queue, mesh, 256);
    assert!(engine.uv_coverage() > 0.3, "coverage {}", engine.uv_coverage());
    let mut doc = Document::default();
    let layer = doc.new_layer(LayerKind::Paint);
    engine.add_layer(&layer);
    let id = layer.id;
    doc.layers.push(layer);
    engine.composite(&doc);
    engine.render_viewport(&OrbitCamera::default(), 256, 256, &ViewSettings::default());
    let brush = texforge::document::Brush { radius: 60.0, hardness: 1.0, flow: 1.0, ..Default::default() };
    assert!(engine.begin_stroke(id, PaintTarget::Content));
    engine.stroke_dabs(&[Dab { x: 128.0, y: 128.0, radius: 60.0, strength: 1.0, angle: 0.0 }], &brush, Tool::Paint);
    engine.end_stroke();
    let px = engine.read_layer(id).unwrap();
    let painted = px.a.chunks(4).filter(|c| c[3] > 250).count();
    println!("painted texels on the generated UVs: {painted}");
    assert!(painted > 100, "painted texels: {painted}");
}

#[test]
fn vertex_colors_survive_the_automatic_unwrap() {
    // A cube with a red top and a blue bottom, vertex colors in `v` lines and no `vt`.
    let mut s = String::new();
    for &(x, y, z) in &[(-1., -1., -1.), (1., -1., -1.), (1., 1., -1.), (-1., 1., -1.), (-1., -1., 1.), (1., -1., 1.), (1., 1., 1.), (-1., 1., 1.)] {
        let c = if y > 0.0 { "1 0 0" } else { "0 0 1" };
        s += &format!("v {x} {y} {z} {c}\n");
    }
    s += "f 1 2 3 4\nf 5 8 7 6\nf 1 5 6 2\nf 2 6 7 3\nf 3 7 8 4\nf 5 1 4 8\n";
    let dir = std::env::temp_dir().join(format!("texforge_autouv_colors_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("colored_no_vt.obj");
    std::fs::write(&path, s).unwrap();
    let m = Mesh::load(&path).unwrap();
    assert!(m.uvs_generated);
    assert_eq!(m.colors.len(), m.vertices.len(), "every split vertex keeps a color");
    for (v, c) in m.vertices.iter().zip(&m.colors) {
        let want = if v.pos[1] > 0.0 { [1.0, 0.0, 0.0] } else { [0.0, 0.0, 1.0] };
        assert_eq!(*c, want, "vertex at {:?}", v.pos);
        assert_eq!(v.color, want);
    }
    println!("{} vertices after unwrap, colors kept", m.vertices.len());
    let _ = std::fs::remove_dir_all(&dir);
}

/// Distinct face materials of a mesh.
fn materials(m: &Mesh) -> Vec<u32> {
    let mut v = m.face_material.clone();
    v.sort_unstable();
    v.dedup();
    v
}

#[test]
fn unwrapped_mesh_written_as_obj_loads_back_the_same() {
    let src = Mesh::load(Path::new("tests/fixtures/two_materials.obj")).unwrap();
    assert_eq!(materials(&src), vec![0, 1], "fixture has two materials");
    let mut un = unwrap(&src, &UnwrapOptions::default());
    un.set_colors(un.vertices.iter().map(|v| if v.pos[0] > 0.0 { [1.0, 0.5, 0.0] } else { [0.0, 0.5, 1.0] }).collect());
    let dir = std::env::temp_dir().join(format!("texforge_objexport_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("unwrapped.obj");
    texforge::obj_export::write_obj(&un, &path).unwrap();
    let back = Mesh::load(&path).unwrap();
    assert!(!back.uvs_generated);
    assert_eq!(back.indices.len(), un.indices.len());
    assert_eq!(materials(&back), vec![0, 1], "materials survive");
    // Faces are regrouped by material, so compare per face material: same set of UV triangles.
    let tri_uvs = |m: &Mesh| {
        let mut v: Vec<(u32, [i64; 6])> = (0..m.indices.len() / 3)
            .map(|t| {
                let k = |j: usize| m.vertices[m.indices[t * 3 + j] as usize].uv.map(|c| (c * 1e5).round() as i64);
                let (a, b, c) = (k(0), k(1), k(2));
                (m.face_material[t], [a[0], a[1], b[0], b[1], c[0], c[1]])
            })
            .collect();
        v.sort_unstable();
        v
    };
    assert_eq!(tri_uvs(&back), tri_uvs(&un), "UVs and materials per triangle survive");
    assert_eq!(back.colors.len(), back.vertices.len(), "colors survive");
    for (v, c) in back.vertices.iter().zip(&back.colors) {
        let want = if v.pos[0] > 0.0 { [1.0, 0.5, 0.0] } else { [0.0, 0.5, 1.0] };
        assert_eq!(*c, want);
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn project_save_keeps_the_obj_material_file() {
    let Ok((device, queue, _)) = texforge::headless_device() else {
        eprintln!("no GPU adapter, skipping");
        return;
    };
    let mesh = Mesh::load(Path::new("tests/fixtures/two_materials.obj")).unwrap();
    let engine = Engine::new(device, queue, mesh, 64);
    let doc = Document::default();
    let dir = std::env::temp_dir().join(format!("texforge_mtl_project_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let src = texforge::project::MeshSource::File(Path::new("tests/fixtures/two_materials.obj").to_path_buf());
    texforge::project::save_project(&dir, &engine, &doc, &src).unwrap();
    assert!(dir.join("two_materials.mtl").is_file(), "the .mtl is copied with the mesh");
    let loaded = texforge::project::load_project(&dir).unwrap();
    assert_eq!(materials(&loaded.mesh), vec![0, 1], "materials survive a save and load");
    println!("project mesh keeps {} materials", materials(&loaded.mesh).len());
    let _ = std::fs::remove_dir_all(&dir);
}

/// A spiral ramp (1.5 turns of a helicoid): every face points nearly straight up, so a single
/// planar projection would fold the second half-turn over the first. The unwrap must split it.
fn spiral_ramp() -> Mesh {
    let (nt, nr) = (180usize, 6usize);
    let mut vertices = Vec::new();
    let mut indices = Vec::new();
    for i in 0..=nt {
        let th = i as f32 / nt as f32 * 3.0 * std::f32::consts::PI;
        for j in 0..=nr {
            let r = 0.4 + 0.6 * j as f32 / nr as f32;
            vertices.push(Vertex { pos: [r * th.cos(), 0.05 * th, r * th.sin()], normal: [0.0, 1.0, 0.0], ..Default::default() });
        }
    }
    let w = (nr + 1) as u32;
    for i in 0..nt as u32 {
        for j in 0..nr as u32 {
            let a = i * w + j;
            indices.extend_from_slice(&[a, a + 1, a + w + 1, a, a + w + 1, a + w]);
        }
    }
    Mesh::new("spiral", vertices, indices)
}

#[test]
fn spiral_ramp_is_split_so_its_turns_do_not_overlap() {
    // Stretch: the ramp tilts at most ~7°, so charts stay nearly flat.
    check_unwrap("spiral", &spiral_ramp(), 0.001, 0.1, 1.5);
}

/// A dense sphere with bumps: many small charts, the worst case for merging tiny charts.
#[test]
fn bumpy_dense_sphere_unwraps_quickly_without_overlap() {
    let mut m = Mesh::sphere(300, 150);
    for v in &mut m.vertices {
        let p = glam::Vec3::from(v.pos);
        let d = 1.0 + 0.03 * (37.0 * p.x).sin() * (41.0 * p.y).sin() * (43.0 * p.z).sin();
        v.pos = (p * d).into();
        v.uv = [0.0, 0.0];
    }
    let t = std::time::Instant::now();
    let mut out = unwrap(&m, &UnwrapOptions::default());
    let secs = t.elapsed().as_secs_f32();
    out.finalize();
    println!("bumpy sphere: {} triangles in {secs:.3} s, {} islands", m.triangle_count(), out.uv_island_count());
    assert!(secs < 5.0, "unwrap took {secs:.2} s");
    let counts = coverage_counts(&out);
    let covered = counts.iter().filter(|&&c| c > 0).count();
    let overlapped = counts.iter().filter(|&&c| c > 1).count();
    println!("bumpy sphere: coverage {:.3}, overlap {:.5}", covered as f32 / (RES * RES) as f32, overlapped as f32 / covered as f32);
    assert!((overlapped as f32 / covered as f32) < 0.002);
}

#[test]
fn chart_counts_stay_low_on_smooth_meshes() {
    // Rounding in the overlap test must not split smooth surfaces: a dense sphere gets about as
    // many charts per unit area as a coarse one would at the same angle limit.
    let mut dense = Mesh::sphere(450, 225);
    for v in &mut dense.vertices {
        v.uv = [0.0, 0.0];
    }
    for (name, m, max) in [("cube", cube_no_uv(), 6), ("torus", torus_no_uv(), 13), ("sphere", sphere_no_uv(), 55), ("spiral", spiral_ramp(), 2), ("dense sphere", dense, 600)] {
        let mut out = unwrap(&m, &UnwrapOptions::default());
        out.finalize();
        let charts = out.uv_island_count();
        println!("{name}: {charts} charts for {} triangles", m.triangle_count());
        assert!(charts <= max, "{name}: {charts} charts");
    }
}
