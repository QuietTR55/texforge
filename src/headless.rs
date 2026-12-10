//! Headless smoke test / demo: builds a small material, paints strokes through the
//! projection painter, renders the viewport and exports everything to `./out`.
//!
//!     cargo run --release --bin texforge-headless [out_dir]

use anyhow::Result;
use std::path::PathBuf;
use std::time::Instant;
use texforge::camera::OrbitCamera;
use texforge::document::*;
use texforge::engine::{Dab, Engine, ViewSettings};
use texforge::export::{export_textures, ExportSettings};
use texforge::mesh::Mesh;
use texforge::project::{load_project, save_project, MeshSource};

const W: u32 = 960;
const H: u32 = 720;

fn save_viewport(engine: &Engine, path: &PathBuf) -> Result<()> {
    let (w, h, px) = engine.read_viewport().expect("viewport");
    image::RgbaImage::from_raw(w, h, px).unwrap().save(path)?;
    println!("  wrote {}", path.display());
    Ok(())
}

/// Dabs along a line with the same spacing logic the UI uses.
fn line(a: (f32, f32), b: (f32, f32), brush: &Brush) -> Vec<Dab> {
    let len = ((b.0 - a.0).powi(2) + (b.1 - a.1).powi(2)).sqrt();
    let step = (brush.radius * brush.spacing).max(1.0);
    let n = (len / step).ceil() as usize + 1;
    (0..n)
        .map(|i| {
            let t = i as f32 / (n - 1).max(1) as f32;
            Dab { x: a.0 + (b.0 - a.0) * t, y: a.1 + (b.1 - a.1) * t, radius: brush.radius, strength: brush.flow, angle: 0.0 }
        })
        .collect()
}

fn paint(engine: &mut Engine, layer: LayerId, target: PaintTarget, dabs: &[Dab], brush: &Brush, tool: Tool) {
    assert!(engine.begin_stroke(layer, target));
    // Feed in small batches like mouse events would.
    for chunk in dabs.chunks(6) {
        engine.stroke_dabs(chunk, brush, tool);
    }
    engine.end_stroke();
}

fn main() -> Result<()> {
    env_logger::init();
    let out = PathBuf::from(std::env::args().nth(1).unwrap_or_else(|| "out".into()));
    std::fs::create_dir_all(&out)?;
    let (device, queue, name) = texforge::headless_device()?;
    println!("GPU: {name}");

    let t = Instant::now();
    let mesh = Mesh::rounded_cube(64, 0.12);
    println!("mesh: {} tris", mesh.triangle_count());
    let mut engine = Engine::new(device, queue, mesh, 1024);
    println!("engine init + bake: {:?}, UV coverage {:.1}%", t.elapsed(), engine.uv_coverage() * 100.0);

    let mut doc = Document::default();
    let mut cam = OrbitCamera::default();
    let view = ViewSettings::default();

    // 1. Red paint base
    let mut base = doc.new_layer(LayerKind::Fill);
    base.name = "Red paint".into();
    base.fill = Material { color: [0.55, 0.07, 0.05], roughness: 0.42, metallic: 0.0, height: 0.5, enabled: [true, true, true, false] };
    engine.add_layer(&base);
    doc.layers.push(base);

    // 2. Edge wear: bare steel on convex edges
    let mut wear = doc.new_layer(LayerKind::Fill);
    wear.name = "Edge wear".into();
    wear.fill = Material { color: [0.62, 0.62, 0.63], roughness: 0.3, metallic: 1.0, height: 0.5, enabled: [true, true, true, false] };
    wear.generator = GeneratorParams { mode: MaskGenerator::Edges, level: 0.55, contrast: 0.75, noise_scale: 9.0, noise_amount: 0.6, invert: false };
    engine.add_layer(&wear);
    doc.layers.push(wear);

    // 3. Dust on top
    let mut dust = doc.new_layer(LayerKind::Fill);
    dust.name = "Dust".into();
    dust.fill = Material { color: [0.55, 0.5, 0.42], roughness: 0.95, metallic: 0.0, height: 0.5, enabled: [true, true, true, false] };
    dust.generator = GeneratorParams { mode: MaskGenerator::Top, level: 0.35, contrast: 0.5, noise_scale: 5.0, noise_amount: 0.8, invert: false };
    dust.opacity = 0.7;
    engine.add_layer(&dust);
    doc.layers.push(dust);

    // 4. Hand-painted layer
    let paint_layer = doc.new_layer(LayerKind::Paint);
    let pid = paint_layer.id;
    engine.add_layer(&paint_layer);
    doc.layers.push(paint_layer);

    engine.composite(&doc);
    engine.render_viewport(&cam, W, H, &view);
    save_viewport(&engine, &out.join("01_fills.png"))?;

    // Gold stroke with raised height, painted across two visible faces.
    let brush = Brush {
        radius: 28.0,
        hardness: 0.6,
        material: Material { color: [1.0, 0.77, 0.34], roughness: 0.22, metallic: 1.0, height: 0.75, enabled: [true, true, true, true] },
        ..Brush::default()
    };
    let t = Instant::now();
    let dabs = line((300.0, 300.0), (680.0, 420.0), &brush);
    paint(&mut engine, pid, PaintTarget::Content, &dabs, &brush, Tool::Paint);
    // A second soft, dark stroke that only affects color + roughness.
    let mut soft = brush;
    soft.radius = 60.0;
    soft.hardness = 0.0;
    soft.flow = 0.35;
    soft.opacity = 0.8;
    soft.material = Material { color: [0.05, 0.04, 0.03], roughness: 0.9, metallic: 0.0, height: 0.5, enabled: [true, true, false, false] };
    let dabs2 = line((420.0, 520.0), (560.0, 230.0), &soft);
    paint(&mut engine, pid, PaintTarget::Content, &dabs2, &soft, Tool::Paint);
    // Engraved groove: lowered height only.
    let mut groove = brush;
    groove.radius = 10.0;
    groove.hardness = 0.8;
    groove.material = Material { height: 0.3, enabled: [false, false, false, true], ..brush.material };
    let dabs3 = line((330.0, 480.0), (470.0, 560.0), &groove);
    paint(&mut engine, pid, PaintTarget::Content, &dabs3, &groove, Tool::Paint);
    engine.composite(&doc);
    println!("3 strokes ({} dabs) + composite: {:?}", dabs.len() + dabs2.len() + dabs3.len(), t.elapsed());

    engine.render_viewport(&cam, W, H, &view);
    save_viewport(&engine, &out.join("02_painted.png"))?;

    // Erase part of the gold stroke.
    let eraser = Brush { radius: 35.0, hardness: 0.3, ..brush };
    paint(&mut engine, pid, PaintTarget::Content, &line((600.0, 380.0), (690.0, 430.0), &eraser), &eraser, Tool::Erase);

    // Paint the edge-wear mask out of one region.
    let wear_id = doc.layers[1].id;
    let mask_brush = Brush { radius: 90.0, hardness: 0.2, flow: 1.0, ..Brush::default() };
    paint(&mut engine, wear_id, PaintTarget::Mask, &line((250.0, 200.0), (330.0, 200.0), &mask_brush), &mask_brush, Tool::Erase);
    engine.composite(&doc);

    // Rotate the camera to confirm painting stuck to the surface (projection, not decal).
    cam.yaw += 0.9;
    cam.pitch = 0.2;
    engine.render_viewport(&cam, W, H, &view);
    save_viewport(&engine, &out.join("03_rotated.png"))?;

    for (i, mode) in [ViewMode::Roughness, ViewMode::Metallic, ViewMode::Normal, ViewMode::Curvature].iter().enumerate() {
        engine.render_viewport(&cam, W, H, &ViewSettings { mode: *mode, ..view });
        save_viewport(&engine, &out.join(format!("04_{}_{:?}.png", i, mode)))?;
    }

    // Undo the mask erase and the eraser stroke.
    let (u, _) = engine.undo_len();
    assert_eq!(u, 5);
    engine.undo(&mut doc);
    engine.undo(&mut doc);
    engine.composite(&doc);
    engine.render_viewport(&cam, W, H, &view);
    save_viewport(&engine, &out.join("05_undo2.png"))?;
    engine.redo(&mut doc);
    engine.redo(&mut doc);
    engine.composite(&doc);

    let t = Instant::now();
    let files = export_textures(&engine, &out.join("textures"), "cube", &ExportSettings::default())?;
    println!("export ({} files): {:?}", files.len(), t.elapsed());

    // Project round-trip.
    let proj = out.join("demo.tfproj");
    save_project(&proj, &engine, &doc, &MeshSource::Builtin("cube".into()))?;
    let loaded = load_project(&proj)?;
    let (device2, queue2, _) = texforge::headless_device()?;
    let mut engine2 = Engine::new(device2, queue2, loaded.mesh, loaded.resolution);
    for l in &loaded.doc.layers {
        engine2.add_layer(l);
        engine2.write_layer(l.id, &loaded.pixels[&l.id]);
    }
    engine2.composite(&loaded.doc);
    let (a0, a1) = engine.read_material();
    let (b0, b1) = engine2.read_material();
    let diff = a0.iter().zip(&b0).chain(a1.iter().zip(&b1)).map(|(x, y)| (x.to_f32() - y.to_f32()).abs()).fold(0.0, f32::max);
    println!("project round-trip max diff: {diff:.4}");
    assert!(diff < 0.02, "project round-trip mismatch");

    // Resolution change keeps the painting.
    let t = Instant::now();
    engine.set_resolution(2048);
    engine.composite(&doc);
    engine.render_viewport(&cam, W, H, &view);
    println!("upres to 2048: {:?}", t.elapsed());
    save_viewport(&engine, &out.join("06_2048.png"))?;

    // Painting on a sphere (single UV island with a seam) to check seam handling.
    let (device3, queue3, _) = texforge::headless_device()?;
    let mut e3 = Engine::new(device3, queue3, Mesh::sphere(96, 48), 1024);
    let mut d3 = Document::default();
    let l = d3.new_layer(LayerKind::Paint);
    let lid = l.id;
    e3.add_layer(&l);
    d3.layers.push(l);
    // Look at the UV seam (-X side).
    let cam3 = OrbitCamera { yaw: -std::f32::consts::PI * 0.5, pitch: 0.0, ..OrbitCamera::default() };
    e3.composite(&d3);
    e3.render_viewport(&cam3, W, H, &view);
    let b = Brush { radius: 50.0, hardness: 0.7, material: Material { color: [0.1, 0.4, 0.9], ..brush.material }, ..brush };
    paint(&mut e3, lid, PaintTarget::Content, &line((250.0, 360.0), (710.0, 360.0), &b), &b, Tool::Paint);
    paint(&mut e3, lid, PaintTarget::Content, &line((480.0, 120.0), (480.0, 600.0), &b), &b, Tool::Paint);
    e3.composite(&d3);
    e3.render_viewport(&cam3, W, H, &view);
    save_viewport(&e3, &out.join("07_sphere_seam.png"))?;

    // Brush alphas, rotation following the stroke, and X symmetry on the sphere's front.
    let cam4 = OrbitCamera { yaw: 0.0, pitch: 0.25, ..OrbitCamera::default() };
    let l = d3.new_layer(LayerKind::Paint);
    let lid4 = l.id;
    e3.add_layer(&l);
    d3.layers.push(l);
    e3.render_viewport(&cam4, W, H, &view);
    let mut rng = texforge::alpha::Rng(7);
    let mut stamped = |alpha: &str, from: (f32, f32), to: (f32, f32), color: [f32; 3], jitter: bool| {
        e3.set_brush_alpha(texforge::alpha::BrushAlpha::builtin(alpha).as_ref());
        let b = Brush {
            radius: 34.0,
            spacing: if jitter { 0.9 } else { 0.35 },
            symmetry: [true, false, false],
            material: Material { color, ..brush.material },
            ..brush
        };
        let dir = (to.1 - from.1).atan2(to.0 - from.0);
        let dabs: Vec<Dab> = line(from, to, &b)
            .into_iter()
            .map(|d| {
                if jitter {
                    let r = d.radius * (1.0 - 0.5 * rng.unit());
                    Dab { radius: r, angle: rng.signed() * std::f32::consts::PI, x: d.x + rng.signed() * 20.0, y: d.y + rng.signed() * 20.0, ..d }
                } else {
                    Dab { angle: dir, ..d }
                }
            })
            .collect();
        paint(&mut e3, lid4, PaintTarget::Content, &dabs, &b, Tool::Paint);
    };
    stamped("Square", (520.0, 200.0), (640.0, 300.0), [0.9, 0.85, 0.2], false);
    stamped("Spatter", (520.0, 380.0), (660.0, 420.0), [0.85, 0.1, 0.1], true);
    stamped("Scratches", (540.0, 500.0), (640.0, 520.0), [0.05, 0.05, 0.05], true);
    e3.set_brush_alpha(None);
    e3.composite(&d3);
    e3.render_viewport(&cam4, W, H, &view);
    save_viewport(&e3, &out.join("08_alphas_symmetry.png"))?;
    e3.render_viewport(&cam4, W, H, &ViewSettings { wireframe: true, ..view });
    save_viewport(&e3, &out.join("09_wireframe.png"))?;

    println!("done");
    Ok(())
}
