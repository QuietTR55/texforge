//! BVH ray casting, mesh topology ids and the polygon fill tool.

use glam::Vec3;
use std::path::Path;
use std::time::Instant;
use texforge::camera::OrbitCamera;
use texforge::document::*;
use texforge::engine::{Engine, ViewSettings};
use texforge::mesh::{Mesh, Vertex};
use texforge::mesh_topology::FillMode;

struct Rand(u64);

impl Rand {
    fn next(&mut self) -> f32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 40) as f32 / (1u64 << 24) as f32
    }
    fn range(&mut self, a: f32, b: f32) -> f32 {
        a + (b - a) * self.next()
    }
    fn unit(&mut self) -> Vec3 {
        loop {
            let v = Vec3::new(self.range(-1.0, 1.0), self.range(-1.0, 1.0), self.range(-1.0, 1.0));
            if v.length_squared() > 1e-4 && v.length_squared() <= 1.0 {
                return v.normalize();
            }
        }
    }
}

fn assert_same_hit(m: &Mesh, o: Vec3, d: Vec3) -> bool {
    let a = m.raycast(o, d);
    let b = m.raycast_brute(o, d);
    match (a, b) {
        (None, None) => false,
        (Some(a), Some(b)) => {
            assert_eq!(a.triangle, b.triangle, "ray {o:?} -> {d:?}");
            assert_eq!(a.distance.to_bits(), b.distance.to_bits(), "ray {o:?} -> {d:?}");
            assert_eq!(a.pos, b.pos);
            assert_eq!(a.uv, b.uv);
            true
        }
        (a, b) => panic!("BVH {a:?} vs brute force {b:?} for ray {o:?} -> {d:?}"),
    }
}

#[test]
fn bvh_matches_brute_force_on_random_rays() {
    let meshes = [
        Mesh::load(Path::new("tests/fixtures/torus.obj")).unwrap(),
        Mesh::rounded_cube(6, 0.2),
        Mesh::sphere(48, 24),
    ];
    let mut rng = Rand(0x9E37_79B9_7F4A_7C15);
    for m in &meshes {
        let mut hits = 0;
        for _ in 0..3000 {
            // From outside towards a point inside, and from anywhere (some start inside).
            let o = rng.unit() * rng.range(1.5, 4.0);
            let target = rng.unit() * rng.range(0.0, 1.0);
            hits += assert_same_hit(m, o, (target - o).normalize()) as u32;
            let o = rng.unit() * rng.range(0.0, 1.2);
            hits += assert_same_hit(m, o, rng.unit()) as u32;
        }
        assert!(hits > 1500, "{}: only {hits} rays hit", m.name);
    }
}

#[test]
fn bvh_matches_brute_force_on_axis_aligned_rays_through_edges() {
    // Rays along an axis through grid points hit shared edges and vertices (ties between
    // triangles) and have zero direction components.
    let m = Mesh::rounded_cube(4, 0.2);
    let mut hits = 0;
    for i in -8..=8 {
        for j in -8..=8 {
            let (a, b) = (i as f32 / 8.0, j as f32 / 8.0);
            for (o, d) in [
                (Vec3::new(a, b, 5.0), Vec3::NEG_Z),
                (Vec3::new(a, 5.0, b), Vec3::NEG_Y),
                (Vec3::new(5.0, a, b), Vec3::NEG_X),
                (Vec3::new(a, b, -5.0), Vec3::Z),
            ] {
                hits += assert_same_hit(&m, o, d) as u32;
            }
        }
    }
    assert!(hits > 100);
    // An empty mesh and a miss.
    let empty = Mesh::new("empty", Vec::new(), Vec::new());
    assert!(empty.raycast(Vec3::ZERO, Vec3::X).is_none());
}

#[test]
fn bvh_is_much_faster_than_a_linear_scan() {
    let m = Mesh::sphere(256, 128); // ~65k triangles
    let mut rng = Rand(42);
    let rays: Vec<(Vec3, Vec3)> = (0..600)
        .map(|_| {
            let o = rng.unit() * 3.0;
            (o, (rng.unit() * 0.8 - o).normalize())
        })
        .collect();
    let t = Instant::now();
    let fast: Vec<_> = rays.iter().map(|(o, d)| m.raycast(*o, *d).map(|h| h.triangle)).collect();
    let bvh = t.elapsed();
    let t = Instant::now();
    let slow: Vec<_> = rays.iter().map(|(o, d)| m.raycast_brute(*o, *d).map(|h| h.triangle)).collect();
    let brute = t.elapsed();
    println!("{} triangles, {} rays: BVH {bvh:?}, brute force {brute:?}", m.triangle_count(), rays.len());
    assert_eq!(fast, slow);
    assert!(bvh * 5 < brute, "BVH {bvh:?} vs brute force {brute:?}");
}

/// Four-vertex quad (two triangles) with the given positions and UV rectangle.
fn quad(vertices: &mut Vec<Vertex>, indices: &mut Vec<u32>, pos: [[f32; 3]; 4], normal: [f32; 3], uv_min: [f32; 2], uv_max: [f32; 2]) {
    let base = vertices.len() as u32;
    let uvs = [[uv_min[0], uv_min[1]], [uv_max[0], uv_min[1]], [uv_max[0], uv_max[1]], [uv_min[0], uv_max[1]]];
    for k in 0..4 {
        vertices.push(Vertex { pos: pos[k], normal, uv: uvs[k], ..Default::default() });
    }
    indices.extend_from_slice(&[base, base + 1, base + 2, base, base + 2, base + 3]);
}

/// Faces 0-1: quad A, alone, UV rectangle top-left quarter.
/// Faces 2-3: quad B, UV bottom-right quarter.
/// Faces 4-5: quad C, UV top-right quarter; shares an edge in 3D with B (same positions,
/// different UVs), so B and C are one element but two UV islands.
fn three_quads() -> Mesh {
    let (mut v, mut i) = (Vec::new(), Vec::new());
    quad(&mut v, &mut i, [[-2.0, 0.0, 0.0], [-1.0, 0.0, 0.0], [-1.0, 1.0, 0.0], [-2.0, 1.0, 0.0]], [0.0, 0.0, 1.0], [0.0, 0.0], [0.5, 0.5]);
    quad(&mut v, &mut i, [[1.0, 0.0, 0.0], [2.0, 0.0, 0.0], [2.0, 1.0, 0.0], [1.0, 1.0, 0.0]], [0.0, 0.0, 1.0], [0.5, 0.5], [1.0, 1.0]);
    quad(&mut v, &mut i, [[1.0, 0.0, 0.0], [2.0, 0.0, 0.0], [2.0, 0.0, 1.0], [1.0, 0.0, 1.0]], [0.0, -1.0, 0.0], [0.5, 0.0], [1.0, 0.5]);
    let mut m = Mesh::new("three quads", v, i);
    m.finalize();
    m
}

#[test]
fn element_and_uv_island_ids_follow_the_topology() {
    let m = three_quads();
    assert_eq!(m.triangle_count(), 6);
    assert_eq!(m.element_ids(), &[0, 0, 1, 1, 1, 1]);
    assert_eq!(m.uv_island_ids(), &[0, 0, 1, 1, 2, 2]);
    assert_eq!((m.element_count(), m.uv_island_count()), (2, 3));
    assert_eq!((m.element_of(3), m.uv_island_of(4), m.element_of(99)), (Some(1), Some(2), None));

    assert_eq!(m.fill_faces(FillMode::Triangle, 3), vec![3]);
    assert_eq!(m.fill_faces(FillMode::Polygon, 2), vec![2, 3, 4, 5]);
    assert_eq!(m.fill_faces(FillMode::UvIsland, 2), vec![2, 3]);
    assert_eq!(m.fill_faces(FillMode::UvIsland, 5), vec![4, 5]);
    assert_eq!(m.fill_faces(FillMode::WholeMesh, 0), vec![0, 1, 2, 3, 4, 5]);
    assert!(m.fill_faces(FillMode::Polygon, 6).is_empty());

    // UV seams don't split an element: a sphere is one part and one island; the cube has
    // six islands but is one part.
    let s = Mesh::sphere(16, 8);
    assert_eq!((s.element_count(), s.uv_island_count()), (1, 1));
    let c = Mesh::rounded_cube(3, 0.2);
    assert_eq!((c.element_count(), c.uv_island_count()), (1, 6));
    assert_eq!(c.element_ids().len(), c.triangle_count());
}

#[test]
fn screen_rectangle_selects_visible_faces() {
    let m = Mesh::rounded_cube(6, 0.2);
    let cam = OrbitCamera { yaw: 0.0, pitch: 0.0, ..OrbitCamera::default() };
    let (vp, eye) = (cam.view_proj(1.0), cam.eye());
    let all = m.faces_in_screen_rect(vp, eye, [256.0, 256.0], [0.0, 0.0], [256.0, 256.0], false);
    assert_eq!(all.len(), m.triangle_count());
    let seen = m.faces_in_screen_rect(vp, eye, [256.0, 256.0], [0.0, 0.0], [256.0, 256.0], true);
    assert!(!seen.is_empty() && seen.len() < m.triangle_count() / 2, "{} of {}", seen.len(), m.triangle_count());
    for &f in &seen {
        let z: f32 = (0..3).map(|k| m.vertices[m.indices[f as usize * 3 + k] as usize].pos[2]).sum::<f32>() / 3.0;
        assert!(z > 0.0, "face {f} at z {z} faces away from the camera");
    }
    let corner = m.faces_in_screen_rect(vp, eye, [256.0, 256.0], [0.0, 0.0], [4.0, 4.0], false);
    assert!(corner.is_empty());
}

// ---- GPU ------------------------------------------------------------------------------

const RES: u32 = 128;

fn setup(mesh: Mesh) -> Option<(Engine, Document, LayerId)> {
    let Ok((device, queue, _)) = texforge::headless_device() else {
        eprintln!("no GPU adapter, skipping");
        return None;
    };
    let mut engine = Engine::new(device, queue, mesh, RES);
    let mut doc = Document::default();
    let layer = doc.new_layer(LayerKind::Paint);
    let id = layer.id;
    engine.add_layer(&layer);
    doc.layers.push(layer);
    doc.selected = Some(id);
    Some((engine, doc, id))
}

/// Which texels of the layer's color are opaque, as a set of (x, y).
fn painted(engine: &Engine, id: LayerId) -> Vec<bool> {
    engine.read_layer(id).unwrap().a.chunks(4).map(|c| c[3] > 250).collect()
}

fn count(v: &[bool]) -> usize {
    v.iter().filter(|b| **b).count()
}

/// Texels (x, y) of the three quads' UV rectangles: A top-left, B bottom-right, C top-right.
fn in_a(x: u32, y: u32) -> bool {
    x < RES / 2 && y < RES / 2
}
fn in_b(x: u32, y: u32) -> bool {
    x >= RES / 2 && y >= RES / 2
}
fn in_c(x: u32, y: u32) -> bool {
    x >= RES / 2 && y < RES / 2
}

fn assert_region(got: &[bool], want: impl Fn(u32, u32) -> bool, what: &str) {
    let mut wrong = 0;
    for y in 0..RES {
        for x in 0..RES {
            if got[(y * RES + x) as usize] != want(x, y) {
                wrong += 1;
            }
        }
    }
    assert_eq!(wrong, 0, "{what}: {wrong} texels differ from the expected region");
}

fn red_brush() -> Brush {
    Brush { opacity: 1.0, material: Material { color: [1.0, 0.0, 0.0], enabled: [true, true, false, false], ..Brush::default().material }, ..Brush::default() }
}

#[test]
fn each_fill_mode_paints_exactly_its_faces() {
    let Some((mut engine, _doc, id)) = setup(three_quads()) else { return };
    let brush = red_brush();
    let fill = |engine: &mut Engine, mode: FillMode, face: usize| {
        let faces = engine.mesh.fill_faces(mode, face);
        assert!(engine.fill_faces(id, PaintTarget::Content, &faces, &brush, false));
        let got = painted(engine, id);
        // Undo so each mode starts from a clean layer.
        let mut scratch = Document::default();
        assert!(engine.undo(&mut scratch));
        assert_eq!(count(&painted(engine, id)), 0);
        got
    };
    assert_region(&fill(&mut engine, FillMode::Polygon, 2), |x, y| in_b(x, y) || in_c(x, y), "polygon");
    assert_region(&fill(&mut engine, FillMode::Polygon, 0), in_a, "polygon A");
    assert_region(&fill(&mut engine, FillMode::UvIsland, 3), in_b, "uv island B");
    assert_region(&fill(&mut engine, FillMode::UvIsland, 4), in_c, "uv island C");
    assert_region(&fill(&mut engine, FillMode::WholeMesh, 0), |x, y| in_a(x, y) || in_b(x, y) || in_c(x, y), "whole mesh");

    // One triangle is half a quad (give or take the diagonal's texels), inside the quad.
    let tri = fill(&mut engine, FillMode::Triangle, 0);
    let n = count(&tri);
    let half = (RES as usize / 2) * (RES as usize / 2) / 2;
    assert!(n.abs_diff(half) <= RES as usize / 2, "{n} texels vs {half}");
    assert!((0..RES).all(|y| (0..RES).all(|x| !tri[(y * RES + x) as usize] || in_a(x, y))));
    // Both triangles of a quad leave no gap along the diagonal.
    let both = engine.mesh.fill_faces(FillMode::Polygon, 1);
    assert_eq!(both, vec![0, 1]);
    assert_region(&fill(&mut engine, FillMode::Polygon, 1), in_a, "both triangles");

    // The brush material is what gets written: red, roughness on, height off.
    let faces = engine.mesh.fill_faces(FillMode::UvIsland, 0);
    assert!(engine.fill_faces(id, PaintTarget::Content, &faces, &brush, false));
    let px = engine.read_layer(id).unwrap();
    let i = (10 * RES + 10) as usize * 4;
    assert_eq!(&px.a[i..i + 4], &[255, 0, 0, 255]);
    assert_eq!(px.b[i + 2], 255, "roughness alpha");
    assert_eq!(px.b[i + 3], 0, "metallic channel was off");
}

#[test]
fn fill_is_one_undoable_step() {
    let Some((mut engine, mut doc, id)) = setup(three_quads()) else { return };
    let brush = red_brush();
    let rev = engine.revision;
    let faces = engine.mesh.fill_faces(FillMode::UvIsland, 0);
    assert!(engine.fill_faces(id, PaintTarget::Content, &faces, &brush, false));
    assert!(engine.revision > rev, "a fill counts as unsaved work");
    assert_eq!(engine.undo_len(), (1, 0));
    let after = painted(&engine, id);
    assert_eq!(count(&after), (RES as usize / 2).pow(2));

    assert!(engine.undo(&mut doc));
    assert_eq!(count(&painted(&engine, id)), 0);
    assert_eq!(doc.selected, Some(id));
    assert!(engine.redo(&mut doc));
    assert_eq!(painted(&engine, id), after);

    // A second fill on top is a second step; a stroke-sized no-op does nothing.
    let faces = engine.mesh.fill_faces(FillMode::UvIsland, 2);
    assert!(engine.fill_faces(id, PaintTarget::Content, &faces, &brush, false));
    assert_eq!(engine.undo_len(), (2, 0));
    assert!(!engine.fill_faces(id, PaintTarget::Content, &[], &brush, false));
    assert!(!engine.fill_faces(9999, PaintTarget::Content, &faces, &brush, false));
    assert_eq!(engine.undo_len(), (2, 0));

    // Erase takes the color back out.
    let faces = engine.mesh.fill_faces(FillMode::UvIsland, 0);
    assert!(engine.fill_faces(id, PaintTarget::Content, &faces, &brush, true));
    assert_region(&painted(&engine, id), in_b, "erased A");

    // Opacity scales the fill.
    let half = Brush { opacity: 0.5, ..brush };
    assert!(engine.fill_faces(id, PaintTarget::Content, &faces, &half, false));
    let a = engine.read_layer(id).unwrap().a[(10 * RES + 10) as usize * 4 + 3];
    assert!((120..=135).contains(&a), "alpha {a}");
}

#[test]
fn fill_works_on_a_layer_mask() {
    let Some((mut engine, mut doc, id)) = setup(three_quads()) else { return };
    let brush = red_brush();
    let faces = engine.mesh.fill_faces(FillMode::UvIsland, 0);
    let mask = |engine: &Engine| engine.read_layer(id).unwrap().mask;
    assert!(mask(&engine).iter().all(|m| *m == 255), "masks start white");

    // Erase hides: black over the island.
    assert!(engine.fill_faces(id, PaintTarget::Mask, &faces, &brush, true));
    let m = mask(&engine);
    for y in 0..RES {
        for x in 0..RES {
            let want = if in_a(x, y) { 0 } else { 255 };
            assert_eq!(m[(y * RES + x) as usize], want, "mask at {x},{y}");
        }
    }
    assert_eq!(count(&painted(&engine, id)), 0, "the content is untouched");

    // Paint reveals again; undo goes back to black, then white.
    assert!(engine.fill_faces(id, PaintTarget::Mask, &faces, &brush, false));
    assert!(mask(&engine).iter().all(|m| *m == 255));
    assert!(engine.undo(&mut doc));
    assert_eq!(mask(&engine).iter().filter(|m| **m == 0).count(), (RES as usize / 2).pow(2));
    assert!(engine.undo(&mut doc));
    assert!(mask(&engine).iter().all(|m| *m == 255));
    assert!(engine.redo(&mut doc));
    assert_eq!(mask(&engine).iter().filter(|m| **m == 0).count(), (RES as usize / 2).pow(2));
}

#[test]
fn fill_shows_up_in_the_composite_with_padding() {
    let Some((mut engine, mut doc, id)) = setup(Mesh::rounded_cube(4, 0.2)) else { return };
    let faces = engine.mesh.fill_faces(FillMode::UvIsland, 0);
    let before = faces.len();
    assert!(before > 0 && before < engine.mesh.triangle_count());
    assert!(engine.fill_faces(id, PaintTarget::Content, &faces, &red_brush(), false));
    engine.composite(&doc);
    let (mat0, _) = engine.read_material();
    // The island is red in the composite; elsewhere the layers below (none) leave it empty.
    let red = mat0.chunks(4).filter(|c| c[0].to_f32() > 0.5 && c[3].to_f32() > 0.5).count();
    assert!(red > 100, "{red} red texels");
    doc.selected = Some(id);
}

#[test]
fn highlight_tints_the_viewport() {
    let Some((mut engine, doc, _id)) = setup(Mesh::rounded_cube(4, 0.2)) else { return };
    engine.composite(&doc);
    let cam = OrbitCamera { yaw: 0.0, pitch: 0.0, ..OrbitCamera::default() };
    let render = |engine: &mut Engine, highlight: bool| {
        engine.render_viewport(&cam, 128, 128, &ViewSettings::default());
        if highlight {
            engine.draw_highlight([1.0, 0.0, 0.0, 0.6]);
        }
        engine.read_viewport().unwrap().2
    };
    let plain = render(&mut engine, false);
    // No highlight set: drawing is a no-op.
    assert_eq!(render(&mut engine, true), plain);
    // The island of the face nearest the camera (+Z).
    let z = |f: usize| (0..3).map(|k| engine.mesh.vertices[engine.mesh.indices[f * 3 + k] as usize].pos[2]).sum::<f32>();
    let nearest = (0..engine.mesh.triangle_count()).max_by(|a, b| z(*a).total_cmp(&z(*b))).unwrap();
    let front = engine.mesh.fill_faces(FillMode::UvIsland, nearest);
    engine.set_highlight(Some(&front));
    assert!(engine.has_highlight());
    let lit = render(&mut engine, true);
    let changed = plain.chunks(4).zip(lit.chunks(4)).filter(|(a, b)| a != b).count();
    assert!(changed > 100, "{changed} pixels changed");
    engine.set_highlight(None);
    assert!(!engine.has_highlight());
    assert_eq!(render(&mut engine, true), plain);
}
