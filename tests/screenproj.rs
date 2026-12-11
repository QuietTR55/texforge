//! Screen-space projection: screen masks, pixel-accurate lasso fills and decals.

use texforge::camera::OrbitCamera;
use texforge::document::*;
use texforge::engine::geomask::geo_unit;
use texforge::engine::screenproj::{place_decal, rasterize_outline, ScreenMask};
use texforge::engine::{Engine, ViewSettings};
use texforge::mesh::{Mesh, Vertex};

const VIEW: u32 = 256;
const RES: u32 = 256;

/// Quad in the z = `z` plane spanning `x0..x1`, `y0..y1`, with UVs `u0..u1`, `v0..v1`.
fn quad(v: &mut Vec<Vertex>, i: &mut Vec<u32>, (x0, x1, y0, y1, z): (f32, f32, f32, f32, f32), (u0, u1, v0, v1): (f32, f32, f32, f32)) {
    let base = v.len() as u32;
    let pos = [[x0, y0, z], [x1, y0, z], [x1, y1, z], [x0, y1, z]];
    let uv = [[u0, v0], [u1, v0], [u1, v1], [u0, v1]];
    for k in 0..4 {
        v.push(Vertex { pos: pos[k], normal: [0.0, 0.0, 1.0], uv: uv[k], ..Default::default() });
    }
    i.extend_from_slice(&[base, base + 1, base + 2, base, base + 2, base + 3]);
}

/// One quad seen from +Z that covers the whole view (UV full square), faces 0-1.
fn big_quad() -> Mesh {
    let (mut v, mut i) = (Vec::new(), Vec::new());
    quad(&mut v, &mut i, (-1.0, 1.0, -1.0, 1.0, 0.0), (0.0, 1.0, 0.0, 1.0));
    let mut m = Mesh::new("big quad", v, i);
    m.finalize();
    m
}

/// Quad A (faces 0-1) at x -20..0 with UVs in u 0..0.5, quad B (faces 2-3) at x 0..20 with UVs
/// in u 0.6..1.0; both at z = 0, so B and A are side by side on screen.
fn two_quads() -> Mesh {
    let (mut v, mut i) = (Vec::new(), Vec::new());
    quad(&mut v, &mut i, (-20.0, 0.0, -20.0, 20.0, 0.0), (0.0, 0.5, 0.0, 1.0));
    quad(&mut v, &mut i, (0.0, 20.0, -20.0, 20.0, 0.0), (0.6, 1.0, 0.0, 1.0));
    let mut m = Mesh::new("two quads", v, i);
    m.finalize();
    m
}

/// A flat quad at z = 0 (UVs in u 0..0.5) and an occluder at z = 1 (UVs in u 0.6..1.0) that
/// covers the whole view from the camera. Faces 0-1 are the quad, 2-3 the occluder.
fn occluded() -> Mesh {
    let (mut v, mut i) = (Vec::new(), Vec::new());
    quad(&mut v, &mut i, (-1.0, 1.0, -1.0, 1.0, 0.0), (0.0, 0.5, 0.0, 1.0));
    quad(&mut v, &mut i, (-1.0, 1.0, -1.0, 1.0, 1.0), (0.6, 1.0, 0.0, 1.0));
    let mut m = Mesh::new("occluded", v, i);
    m.finalize();
    m
}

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
    engine.composite(&doc);
    engine.render_viewport(&front(), VIEW, VIEW, &ViewSettings::default());
    Some((engine, doc, id))
}

/// Looks at the mesh from +Z. `Mesh::finalize` normalizes the mesh to unit radius, so the
/// close distance makes the quads cover the whole view.
fn front() -> OrbitCamera {
    OrbitCamera { yaw: 0.0, pitch: 0.0, distance: 1.5, ..OrbitCamera::default() }
}

fn red() -> Brush {
    Brush { opacity: 1.0, material: Material { color: [1.0, 0.0, 0.0], enabled: [true, true, false, false], ..Brush::default().material }, ..Brush::default() }
}

/// Alpha of every texel of the layer's color channel, row-major.
fn alphas(engine: &Engine, id: LayerId) -> Vec<u8> {
    engine.read_layer(id).unwrap().a.chunks(4).map(|c| c[3]).collect()
}

fn painted(engine: &Engine, id: LayerId) -> Vec<bool> {
    alphas(engine, id).into_iter().map(|a| a > 250).collect()
}

fn full_mask() -> ScreenMask {
    ScreenMask::from_coverage(VIEW, VIEW, &vec![255u8; (VIEW * VIEW) as usize]).unwrap()
}

fn square_mask(x0: u32, x1: u32, y0: u32, y1: u32) -> ScreenMask {
    let mut c = vec![0u8; (VIEW * VIEW) as usize];
    for y in y0..y1 {
        for x in x0..x1 {
            c[(y * VIEW + x) as usize] = 255;
        }
    }
    ScreenMask::from_coverage(VIEW, VIEW, &c).unwrap()
}

#[test]
fn screen_mask_paints_only_inside_the_image() {
    let Some((mut engine, mut doc, id)) = setup(big_quad()) else { return };
    let brush = red();
    assert!(engine.project_screen_mask(id, PaintTarget::Content, &full_mask(), &brush, false));
    let all = painted(&engine, id);
    let full_count = all.iter().filter(|&&p| p).count();
    assert!(full_count > 0, "the full-screen mask paints (ran on the GPU)");
    assert!(engine.undo(&mut doc));

    // A square in the middle of the view: a subset of the full paint, and smaller.
    assert!(engine.project_screen_mask(id, PaintTarget::Content, &square_mask(96, 160, 96, 160), &brush, false));
    let inner = painted(&engine, id);
    let inner_count = inner.iter().filter(|&&p| p).count();
    assert!(inner_count > 0 && inner_count < full_count / 3, "square {inner_count} vs full {full_count}");
    assert!(inner.iter().zip(&all).all(|(&s, &f)| !s || f), "every square texel is also in the full-screen paint");
    // Nothing painted outside the square: the centre's texel columns hold all of it.
    let rows: Vec<usize> = (0..RES as usize).filter(|&r| (0..RES as usize).any(|c| inner[r * RES as usize + c])).collect();
    assert!(rows.iter().all(|&r| r > 0 && r < RES as usize - 1), "the paint stays off the image border rows");
    println!("screen mask: full {full_count} texels, square {inner_count} texels");
}

#[test]
fn screen_projection_skips_occluded_texels_and_is_one_undo_step() {
    let Some((mut engine, mut doc, id)) = setup(occluded()) else { return };
    let brush = red();
    let rev = engine.revision;
    assert!(engine.project_screen_mask(id, PaintTarget::Content, &full_mask(), &brush, false));
    assert!(engine.revision > rev);
    assert_eq!(engine.undo_len(), (1, 0), "the projection is one undo step");
    let p = painted(&engine, id);
    let res = RES as usize;
    let front_hit = (0..res).flat_map(|y| (0..res).map(move |x| (x, y))).filter(|&(x, y)| x < res / 2 && p[y * res + x]).count();
    assert_eq!(front_hit, 0, "the front quad (UV columns below one half) is hidden behind the occluder");
    let occluder_hit = (0..res).flat_map(|y| (0..res).map(move |x| (x, y))).filter(|&(x, y)| x > res * 6 / 10 && p[y * res + x]).count();
    assert!(occluder_hit > 100, "the occluder itself is painted: {occluder_hit} texels");
    assert!(engine.undo(&mut doc));
    assert!(painted(&engine, id).iter().all(|&v| !v), "undo removes the projection");
    assert!(engine.redo(&mut doc));
    assert!(painted(&engine, id).iter().any(|&v| v), "redo brings it back");
}

#[test]
fn screen_projection_refuses_locked_layers() {
    let Some((mut engine, mut doc, id)) = setup(big_quad()) else { return };
    doc.layers[0].locked = true;
    engine.sync_locks(&doc);
    assert!(!engine.project_screen_mask(id, PaintTarget::Content, &full_mask(), &red(), false));
    assert!(painted(&engine, id).iter().all(|&v| !v));
    assert_eq!(engine.undo_len(), (0, 0));
}

#[test]
fn pixel_accurate_triangle_paints_its_area_fraction() {
    let Some((mut engine, mut doc, id)) = setup(big_quad()) else { return };
    let brush = red();
    assert!(engine.project_screen_mask(id, PaintTarget::Content, &full_mask(), &brush, false));
    let full = painted(&engine, id).iter().filter(|&&p| p).count() as f64;
    assert!(engine.undo(&mut doc));

    let tri: [[f32; 2]; 3] = [[20.0, 20.0], [230.0, 40.0], [100.0, 220.0]];
    let area = 0.5 * ((tri[1][0] - tri[0][0]) * (tri[2][1] - tri[0][1]) - (tri[2][0] - tri[0][0]) * (tri[1][1] - tri[0][1])).abs() as f64;
    let coverage = rasterize_outline(VIEW, VIEW, &tri);
    let lit = coverage.iter().filter(|&&c| c > 0).count() as f64;
    assert!((lit - area).abs() < area * 0.02 + 64.0, "rasterized {lit} px vs triangle area {area}");

    let mask = ScreenMask::from_coverage(VIEW, VIEW, &coverage).unwrap();
    assert!(engine.project_screen_mask(id, PaintTarget::Content, &mask, &brush, false));
    let got = painted(&engine, id).iter().filter(|&&p| p).count() as f64;
    let ratio = got / full;
    let expect = area / (VIEW * VIEW) as f64;
    println!("triangle: painted {:.4} of the full view, area fraction {:.4}", ratio, expect);
    assert!((ratio - expect).abs() < 0.03, "painted fraction {ratio:.4} vs area fraction {expect:.4}");
}

#[test]
fn decal_writes_its_colors_in_the_right_halves() {
    let Some((mut engine, doc, id)) = setup(big_quad()) else { return };
    // Left half red, right half blue, opaque.
    let (w, h) = (64u32, 64u32);
    let mut img = vec![0u8; (w * h * 4) as usize];
    for y in 0..h {
        for x in 0..w {
            let k = ((y * w + x) * 4) as usize;
            let red_side = x < w / 2;
            img[k..k + 4].copy_from_slice(if red_side { &[255, 0, 0, 255] } else { &[0, 0, 255, 255] });
        }
    }
    let decal = place_decal(VIEW, VIEW, &img, w, h, [128.0, 128.0], [200.0, 200.0], 0.0).unwrap();
    assert!(decal.has_color);
    assert!(engine.project_screen_mask(id, PaintTarget::Content, &decal, &red(), false));
    let px = engine.read_layer(id).unwrap().a;
    let res = RES as usize;
    let (mut red_cols, mut blue_cols) = (Vec::new(), Vec::new());
    for (t, c) in px.chunks(4).enumerate() {
        if c[3] < 250 {
            continue;
        }
        let x = t % res;
        if c[0] > 200 && c[2] < 60 {
            red_cols.push(x);
        } else if c[2] > 200 && c[0] < 60 {
            blue_cols.push(x);
        }
    }
    assert!(red_cols.len() > 100 && blue_cols.len() > 100, "both colors were painted: {} red, {} blue", red_cols.len(), blue_cols.len());
    let mean = |v: &[usize]| v.iter().sum::<usize>() as f64 / v.len() as f64;
    assert!(mean(&red_cols) + 2.0 < mean(&blue_cols), "red sits left of blue: {} vs {}", mean(&red_cols), mean(&blue_cols));

    if let Ok(dir) = std::env::var("TEXFORGE_RENDER_DIR") {
        std::fs::create_dir_all(&dir).unwrap();
        engine.composite(&doc);
        engine.render_viewport(&front(), VIEW, VIEW, &ViewSettings::default());
        let (vw, vh, vp) = engine.read_viewport().unwrap();
        image::save_buffer(std::path::Path::new(&dir).join("decal.png"), &vp, vw, vh, image::ColorType::Rgba8).unwrap();
    }
}

#[test]
fn geometry_mask_still_restricts_projection() {
    let mesh = two_quads();
    let island_a = geo_unit(&mesh, GeomMode::Islands, 0).unwrap();
    let Some((mut engine, _doc, id)) = setup(mesh) else { return };
    let gm = GeometryMask { enabled: true, mode: GeomMode::Islands, selected: vec![island_a], hidden: vec![] };
    engine.set_geometry_mask(&gm);
    assert!(engine.project_screen_mask(id, PaintTarget::Content, &full_mask(), &red(), false));
    let p = painted(&engine, id);
    let res = RES as usize;
    let count = p.iter().filter(|&&v| v).count();
    assert!(count > 0, "the selected island is painted");
    assert!((0..res).flat_map(|y| (0..res).map(move |x| (x, y))).filter(|&(x, _)| x > res * 6 / 10).all(|(x, y)| !p[y * res + x]), "the other island is not painted");
}



