//! Object-space fill projections (planar, spherical, cylindrical), the shared projection
//! transform, and compatibility of older project files.
//!
//! The expected image coordinates are computed from the mesh's own surface: for a UV
//! position, the object-space point is found by barycentric interpolation over the triangle
//! that covers it. The image is a gradient (red = u, green = v), so the composite's red and
//! green channels read back the image coordinate the projection chose.

use std::path::{Path, PathBuf};
use texforge::document::*;
use texforge::engine::Engine;
use texforge::mesh::{Mesh, Vertex};

const RES: u32 = 64;

fn new_engine(mesh: Mesh) -> Option<Engine> {
    let Ok((device, queue, _)) = texforge::headless_device() else {
        eprintln!("no GPU adapter, skipping");
        return None;
    };
    Some(Engine::new(device, queue, mesh, RES))
}

fn scratch(name: &str) -> PathBuf {
    let d = Path::new(env!("CARGO_TARGET_TMPDIR")).join(name);
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// A size×size image with red = x / size and green = y / size (so red and green read back
/// the image coordinate).
fn gradient_png(dir: &Path, size: u32) -> PathBuf {
    let k = 256 / size;
    let img = image::RgbaImage::from_fn(size, size, |x, y| image::Rgba([(x * k) as u8, (y * k) as u8, 0, 255]));
    let p = dir.join("grad.png");
    img.save(&p).unwrap();
    p
}

/// A quad in the z = 0 plane over [-1, 1]², with its UV layout scrambled: u follows y and v
/// follows x, so a UV projection would not look like a planar one.
fn scrambled_quad() -> Mesh {
    let corners = [(-1.0f32, -1.0f32), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)];
    let vertices = corners
        .iter()
        .map(|&(x, y)| Vertex {
            pos: [x, y, 0.0],
            normal: [0.0, 0.0, 1.0],
            uv: [(y + 1.0) * 0.5, (x + 1.0) * 0.5],
            tangent: [1.0, 0.0, 0.0, 1.0],
            color: [0.0; 3],
            curvature: 0.5,
        })
        .collect();
    Mesh::new("quad", vertices, vec![0, 1, 2, 0, 2, 3])
}

/// Object-space point of a UV position, interpolated over the triangle that covers it.
fn surface_pos(mesh: &Mesh, uv: [f32; 2]) -> Option<[f32; 3]> {
    let p = (uv[0], uv[1]);
    for t in mesh.indices.chunks(3) {
        let (a, b, c) = (mesh.vertices[t[0] as usize], mesh.vertices[t[1] as usize], mesh.vertices[t[2] as usize]);
        let (ua, ub, uc) = ((a.uv[0], a.uv[1]), (b.uv[0], b.uv[1]), (c.uv[0], c.uv[1]));
        let den = (ub.0 - ua.0) * (uc.1 - ua.1) - (uc.0 - ua.0) * (ub.1 - ua.1);
        if den.abs() < 1e-9 {
            continue;
        }
        let wb = ((p.0 - ua.0) * (uc.1 - ua.1) - (uc.0 - ua.0) * (p.1 - ua.1)) / den;
        let wc = ((ub.0 - ua.0) * (p.1 - ua.1) - (p.0 - ua.0) * (ub.1 - ua.1)) / den;
        let wa = 1.0 - wb - wc;
        if wa >= -1e-5 && wb >= -1e-5 && wc >= -1e-5 {
            let mut out = [0.0; 3];
            for k in 0..3 {
                out[k] = wa * a.pos[k] + wb * b.pos[k] + wc * c.pos[k];
            }
            return Some(out);
        }
    }
    None
}

/// Samples a grid of UVs (away from the borders, where the image repeats), compares the
/// composite's red and green with `expect` (modulo 1, since the image repeats), and returns
/// how many samples were compared. `expect` returns None to skip a sample (seams, poles).
fn check_grid(engine: &Engine, mesh: &Mesh, tol: f32, expect: impl Fn([f32; 3]) -> Option<[f32; 2]>) -> usize {
    let mut n = 0;
    for i in 0..24 {
        for j in 0..24 {
            let uv = [0.1 + 0.8 * (i as f32 + 0.5) / 24.0, 0.1 + 0.8 * (j as f32 + 0.5) / 24.0];
            let Some(p) = surface_pos(mesh, uv) else { continue };
            let Some(want) = expect(p) else { continue };
            let (c, _, _, _) = engine.sample_material(uv);
            let wrap = |d: f32| d - d.round();
            let err = wrap(c[0] - want[0]).abs().max(wrap(c[1] - want[1]).abs());
            assert!(err < tol, "uv {uv:?} pos {p:?}: got ({:.3}, {:.3}), want ({:.3}, {:.3})", c[0], c[1], want[0], want[1]);
            n += 1;
        }
    }
    n
}

/// One fill layer over the mesh with the image as its color, configured by `f`.
fn fill_with(engine: &mut Engine, img: texforge::document::ImageId, f: impl FnOnce(&mut FillSources)) {
    let mut doc = Document::default();
    let mut fill = doc.new_layer(LayerKind::Fill);
    fill.sources.channels[0].kind = SourceKind::Image;
    fill.sources.channels[0].image = Some(img);
    f(&mut fill.sources);
    engine.add_layer(&fill);
    doc.layers.push(fill);
    engine.composite(&doc);
}

#[test]
fn planar_projection_ignores_the_uv_layout_and_honors_transform() {
    let mesh = scrambled_quad();
    let Some(mut engine) = new_engine(mesh.clone()) else { return };
    let img = engine.import_image_file(&gradient_png(&scratch("fillproj_planar"), 64)).unwrap();

    // Planar along Z: red follows x, green follows y, whatever the UVs say.
    fill_with(&mut engine, img, |s| {
        s.projection = Projection::Planar;
        s.axis = ProjAxis::Z;
        s.triplanar_scale = 0.5;
        s.offset = [0.5, 0.5];
    });
    let n = check_grid(&engine, &mesh, 0.04, |p| Some([0.5 * p[0] + 0.5, 0.5 * p[1] + 0.5]));
    assert!(n > 200, "only {n} planar samples compared");

    // The same texel positions reached through a different UV layout of the quad give the
    // same colors: samples at equal x (different u) agree.
    let mut engine2_mesh = mesh.clone();
    for v in engine2_mesh.vertices.iter_mut() {
        v.uv = [v.uv[1], v.uv[0]];
    }
    let Some(mut engine2) = new_engine(engine2_mesh) else { return };
    let img2 = engine2.import_image_file(&gradient_png(&scratch("fillproj_planar2"), 64)).unwrap();
    fill_with(&mut engine2, img2, |s| {
        s.projection = Projection::Planar;
        s.axis = ProjAxis::Z;
        s.triplanar_scale = 0.5;
        s.offset = [0.5, 0.5];
    });
    let a = engine.sample_material([0.2, 0.7]).0;
    let b = engine2.sample_material([0.7, 0.2]).0;
    assert!((a[0] - b[0]).abs() < 0.04 && (a[1] - b[1]).abs() < 0.04, "same position, different UV: {a:?} vs {b:?}");

    // Center moves the projection; a 90° turn about Z swaps the in-plane axes and flips x.
    fill_with(&mut engine, img, |s| {
        s.projection = Projection::Planar;
        s.axis = ProjAxis::Z;
        s.triplanar_scale = 0.5;
        s.offset = [0.5, 0.5];
        s.center = [0.2, 0.0, 0.0];
    });
    let n = check_grid(&engine, &mesh, 0.04, |p| Some([0.5 * (p[0] - 0.2) + 0.5, 0.5 * p[1] + 0.5]));
    assert!(n > 200, "only {n} centered samples compared");
    fill_with(&mut engine, img, |s| {
        s.projection = Projection::Planar;
        s.axis = ProjAxis::Z;
        s.triplanar_scale = 0.5;
        s.offset = [0.5, 0.5];
        s.rotation3 = [0.0, 0.0, 90.0];
    });
    // Rz(90°) maps (x, y) to (-y, x).
    let n = check_grid(&engine, &mesh, 0.04, |p| Some([0.5 * -p[1] + 0.5, 0.5 * p[0] + 0.5]));
    assert!(n > 200, "only {n} rotated samples compared");
}

#[test]
fn spherical_and_cylindrical_map_to_longitude_and_height() {
    let mesh = Mesh::sphere(48, 24);
    let Some(mut engine) = new_engine(mesh.clone()) else { return };
    let img = engine.import_image_file(&gradient_png(&scratch("fillproj_sphere"), 64)).unwrap();

    // Spherical around Y: red = longitude (atan2 of x over z), green = latitude from the pole.
    fill_with(&mut engine, img, |s| {
        s.projection = Projection::Spherical;
        s.axis = ProjAxis::Y;
    });
    let lon_lat = |p: [f32; 3]| {
        let r = (p[0] * p[0] + p[1] * p[1] + p[2] * p[2]).sqrt().max(1e-5);
        let lon = p[0].atan2(p[2]) / (2.0 * std::f32::consts::PI) + 0.5;
        let lat = (p[1] / r).clamp(-1.0, 1.0).acos() / std::f32::consts::PI;
        (lon, lat)
    };
    let n = check_grid(&engine, &mesh, 0.05, |p| {
        let (lon, lat) = lon_lat(p);
        // Skip the longitude seam and the pole rows, where the mapping is singular.
        if !(0.03..=0.97).contains(&lon) || !(0.05..=0.95).contains(&lat) {
            return None;
        }
        Some([lon, lat])
    });
    assert!(n > 100, "only {n} spherical samples compared");

    // Cylindrical around Y: red = longitude, green = 0.5 * y + 0.5 (repeat scale 0.5, offset 0.5).
    fill_with(&mut engine, img, |s| {
        s.projection = Projection::Cylindrical;
        s.axis = ProjAxis::Y;
        s.triplanar_scale = 0.5;
        s.offset = [0.0, 0.5];
    });
    let n = check_grid(&engine, &mesh, 0.05, |p| {
        let (lon, _) = lon_lat(p);
        if !(0.03..=0.97).contains(&lon) {
            return None;
        }
        Some([lon, 0.5 * p[1] + 0.5])
    });
    assert!(n > 100, "only {n} cylindrical samples compared");
}

#[test]
fn older_projects_load_and_render_unchanged_for_uv_and_triplanar() {
    let mesh = Mesh::sphere(32, 16);
    let Some(mut engine) = new_engine(mesh) else { return };
    let img = engine.import_image_file(&gradient_png(&scratch("fillproj_compat"), 64)).unwrap();

    // Sources as an older build wrote them: none of the new fields.
    let defaults = FillSources::default();
    let mut json = serde_json::to_value(defaults).unwrap();
    let obj = json.as_object_mut().unwrap();
    for key in ["axis", "center", "rotation3", "stretch"] {
        assert!(obj.remove(key).is_some(), "{key} is serialized");
    }
    let old: FillSources = serde_json::from_value(json).unwrap();
    assert_eq!(old, defaults, "missing fields take their defaults");

    let render = |engine: &mut Engine, s: FillSources| -> Vec<f32> {
        let mut doc = Document::default();
        let mut fill = doc.new_layer(LayerKind::Fill);
        fill.sources = s;
        fill.sources.channels[0].kind = SourceKind::Image;
        fill.sources.channels[0].image = Some(img);
        engine.add_layer(&fill);
        doc.layers.push(fill);
        engine.composite(&doc);
        let (a, _) = engine.read_material();
        a.iter().map(|v| v.to_f32()).collect()
    };
    for projection in [Projection::Uv, Projection::Triplanar] {
        let mut s = defaults;
        s.projection = projection;
        let mut old_s = old;
        old_s.projection = projection;
        let from_new = render(&mut engine, s);
        let from_old = render(&mut engine, old_s);
        assert_eq!(from_new, from_old, "{projection:?}: old and new sources render differently");
        // Explicit identity values must match the defaults too.
        let mut explicit = s;
        explicit.axis = ProjAxis::Z;
        explicit.center = [0.0; 3];
        explicit.rotation3 = [0.0; 3];
        explicit.stretch = [1.0; 3];
        assert_eq!(render(&mut engine, explicit), from_new, "{projection:?}: identity transform changed the output");
        let spread = {
            let mean = from_new.iter().sum::<f32>() / from_new.len() as f32;
            (from_new.iter().map(|v| (v - mean).powi(2)).sum::<f32>() / from_new.len() as f32).sqrt()
        };
        assert!(spread > 0.05, "{projection:?} output is flat (std dev {spread})");
    }
    println!("compat check ran on the GPU: UV and triplanar identical for old and new sources");
}
