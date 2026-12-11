//! Headless smoke test / demo: builds a small material, paints strokes through the
//! projection painter, renders the viewport and exports everything to `./out`.
//!
//!     cargo run --release --bin texforge-headless [out_dir]

use anyhow::{ensure, Result};
use std::path::{Path, PathBuf};
use std::time::Instant;
use texforge::camera::OrbitCamera;
use texforge::document::*;
use texforge::engine::bake::BakeSettings;
use texforge::engine::{Dab, Engine, UvView, UvViewOptions, ViewSettings};
use texforge::export::{export_template, export_textures, ExportSettings, FileFormat, Preset};
use texforge::mesh::Mesh;
use texforge::mesh_topology::FillMode;
use texforge::project::{load_project, save_project, MeshSource};
use texforge::smart_material::builtin;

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

fn step(n: u32, title: &str) {
    println!("step {n}: {title}");
}

/// Adds a layer to the engine and the document (the engine first: it reads the clone).
fn push_layer(engine: &mut Engine, doc: &mut Document, layer: Layer) -> LayerId {
    let id = layer.id;
    engine.add_layer(&layer);
    doc.layers.push(layer);
    id
}

/// A torus: concave, so the AO bake has real occlusion to show (a cube is all open sky).
fn torus(segs: u32, tube: u32) -> Mesh {
    let (big, small) = (0.45f32, 0.35f32);
    let mut vertices = Vec::new();
    for i in 0..=segs {
        let u = i as f32 / segs as f32 * std::f32::consts::TAU;
        for j in 0..=tube {
            let v = j as f32 / tube as f32 * std::f32::consts::TAU;
            let c = big + small * v.cos();
            let pos = [c * u.cos(), small * v.sin(), c * u.sin()];
            let normal = [v.cos() * u.cos(), v.sin(), v.cos() * u.sin()];
            vertices.push(texforge::mesh::Vertex { pos, normal, uv: [i as f32 / segs as f32, j as f32 / tube as f32], ..Default::default() });
        }
    }
    let row = tube + 1;
    let mut indices = Vec::new();
    for i in 0..segs {
        for j in 0..tube {
            let a = i * row + j;
            let b = a + row;
            indices.extend_from_slice(&[a, b, a + 1, a + 1, b, b + 1]);
        }
    }
    let mut m = Mesh::new("Torus", vertices, indices);
    m.finalize();
    m
}

fn new_engine(subdiv: u32, res: u32) -> Result<Engine> {
    let (device, queue, _) = texforge::headless_device()?;
    Ok(Engine::new(device, queue, Mesh::rounded_cube(subdiv, 0.12), res))
}

/// Largest difference between two read-backs of the composited material.
fn material_diff(a: &(Vec<half::f16>, Vec<half::f16>), b: &(Vec<half::f16>, Vec<half::f16>)) -> f32 {
    a.0.iter().zip(&b.0).chain(a.1.iter().zip(&b.1)).map(|(x, y)| (x.to_f32() - y.to_f32()).abs()).fold(0.0, f32::max)
}

/// Spread of the red channel of the composited color: 0 for a flat result.
fn red_spread(engine: &Engine) -> f32 {
    let (c, _) = engine.read_material();
    let (lo, hi) = c.chunks(4).fold((f32::MAX, f32::MIN), |(lo, hi), p| {
        let r = p[0].to_f32();
        (lo.min(r), hi.max(r))
    });
    hi - lo
}

fn checker_png() -> Result<Vec<u8>> {
    let img = image::RgbaImage::from_fn(64, 64, |x, y| {
        if (x / 8 + y / 8) % 2 == 0 {
            image::Rgba([230, 60, 40, 255])
        } else {
            image::Rgba([30, 40, 200, 255])
        }
    });
    let mut bytes = Vec::new();
    img.write_to(&mut std::io::Cursor::new(&mut bytes), image::ImageFormat::Png)?;
    Ok(bytes)
}

/// Steps 10 and up: the features added after the first demo. Each one writes its own PNGs
/// into `out` and checks that its result is not empty or unchanged.
fn extra_features(out: &Path) -> Result<()> {
    let cam = OrbitCamera::default();
    let view = ViewSettings::default();
    let gold = Material { color: [1.0, 0.77, 0.34], roughness: 0.22, metallic: 1.0, height: 0.75, enabled: [true; 4], ..Default::default() };
    let brush = Brush { radius: 28.0, hardness: 0.6, material: gold, ..Brush::default() };
    let quick = || BakeSettings { samples: 128, depth_size: 512, ..BakeSettings::default() };

    // 10. AO bake, then a fill driven by the baked AO (AoDirt).
    step(10, "AO bake and an AO dirt fill");
    let t = Instant::now();
    let (device, queue, _) = texforge::headless_device()?;
    let mut e = Engine::new(device, queue, torus(96, 32), 512);
    e.bake_blocking(quick());
    ensure!(e.bake_status().ao, "AO bake did not finish");
    let ao = e.read_bake_images().ao;
    let dark = ao.iter().filter(|&&a| a < 0.9).count();
    ensure!(dark > ao.len() / 200, "AO bake is flat: {dark} texels darker than 0.9");
    let n = 512u32;
    image::GrayImage::from_fn(n, n, |x, y| image::Luma([(ao[(y * n + x) as usize].clamp(0.0, 1.0) * 255.0) as u8]))
        .save(out.join("10_ao.png"))?;
    let mut doc = Document::default();
    let mut dirt = doc.new_layer(LayerKind::Fill);
    dirt.name = "AO dirt".into();
    dirt.fill = Material { color: [0.2, 0.17, 0.13], roughness: 0.9, metallic: 0.0, height: 0.5, enabled: [true, true, true, false], ..Default::default() };
    dirt.generator = GeneratorParams { mode: MaskGenerator::AoDirt, level: 0.7, contrast: 0.9, noise_scale: 6.0, noise_amount: 0.0, invert: false };
    push_layer(&mut e, &mut doc, dirt);
    e.composite(&doc);
    ensure!(red_spread(&e) > 0.05, "AO dirt fill is flat");
    e.render_viewport(&cam, W, H, &view);
    save_viewport(&e, &out.join("10_ao_dirt.png"))?;
    println!("  AO bake + dirt: {:?}", t.elapsed());

    // 11. A folder holding a noise fill and a blur filter. The blur must change the result.
    step(11, "folder with a noise fill and a blur filter");
    let mut e = new_engine(64, 512)?;
    let mut doc = Document::default();
    let folder = doc.new_layer(LayerKind::Folder);
    let fid = push_layer(&mut e, &mut doc, folder);
    let mut noise = doc.new_layer(LayerKind::Fill);
    noise.name = "Noise".into();
    noise.parent = Some(fid);
    noise.fill = Material { color: [0.8, 0.3, 0.1], roughness: 0.4, metallic: 0.0, height: 0.5, enabled: [true, true, true, false], ..Default::default() };
    noise.generator = GeneratorParams { mode: MaskGenerator::Noise, level: 0.5, contrast: 0.8, noise_scale: 14.0, noise_amount: 1.0, invert: false };
    push_layer(&mut e, &mut doc, noise);
    e.composite(&doc);
    let before = e.read_material();
    let mut blur = doc.new_layer(LayerKind::Filter);
    blur.name = "Blur".into();
    blur.parent = Some(fid);
    blur.filter = FilterSettings { kind: FilterKind::Blur, radius: 40.0, strength: 1.0, ..Default::default() };
    push_layer(&mut e, &mut doc, blur);
    e.composite(&doc);
    let diff = material_diff(&before, &e.read_material());
    ensure!(diff > 0.02, "blur filter in a folder changed nothing (diff {diff})");
    e.render_viewport(&cam, W, H, &view);
    save_viewport(&e, &out.join("11_folder_blur.png"))?;

    // 12. Polygon fill of one mesh part (fill_faces, the bucket tool's path).
    step(12, "polygon fill of a mesh part");
    let mut e = new_engine(64, 512)?;
    let mut doc = Document::default();
    let layer = doc.new_layer(LayerKind::Paint);
    let pid = push_layer(&mut e, &mut doc, layer);
    let faces = e.mesh.fill_faces(FillMode::Polygon, 0);
    ensure!(!faces.is_empty(), "no faces for the polygon fill");
    ensure!(e.fill_faces(pid, PaintTarget::Content, &faces, &brush, false), "polygon fill was refused");
    e.composite(&doc);
    let px = e.read_layer(pid).expect("paint layer");
    let filled = px.a.chunks(4).filter(|c| c[3] > 250).count();
    ensure!(filled > 1000, "polygon fill painted only {filled} texels");
    println!("  {} faces, {filled} texels filled", faces.len());
    e.render_viewport(&cam, W, H, &view);
    save_viewport(&e, &out.join("12_polygon_fill.png"))?;

    // 13. A stroke drawn in the 2D UV view, then the UV view itself.
    step(13, "2D UV-view stroke");
    let mut e = new_engine(64, 512)?;
    let mut doc = Document::default();
    let layer = doc.new_layer(LayerKind::Paint);
    let pid = push_layer(&mut e, &mut doc, layer);
    let uv = UvView::fit(512, 512);
    let uv_brush = Brush { radius: 24.0, ..brush };
    ensure!(e.begin_stroke_uv(pid, PaintTarget::Content, &uv), "2D stroke did not start");
    let (a, b) = (uv.uv_to_px([0.2, 0.25]), uv.uv_to_px([0.8, 0.75]));
    let dabs = line((a[0], a[1]), (b[0], b[1]), &uv_brush);
    for chunk in dabs.chunks(6) {
        e.stroke_dabs(chunk, &uv_brush, Tool::Paint);
    }
    e.end_stroke();
    let px = e.read_layer(pid).expect("paint layer");
    let painted = px.a.chunks(4).filter(|c| c[3] > 250).count();
    ensure!(painted > 500, "2D stroke painted only {painted} texels");
    e.composite(&doc);
    e.render_uv_view(&uv, &UvViewOptions::default());
    let (uw, uh, upx) = e.read_uv_view().expect("UV view");
    image::RgbaImage::from_raw(uw, uh, upx).expect("UV view size").save(out.join("13_uv_view.png"))?;
    println!("  {painted} texels painted in UV space");

    // 14. Image fill: a checker registered from memory and used as the color source.
    step(14, "image fill from a generated checker");
    let mut e = new_engine(64, 512)?;
    let mut doc = Document::default();
    let img = e.import_image_bytes("checker.png", checker_png()?)?;
    let mut fill = doc.new_layer(LayerKind::Fill);
    fill.name = "Checker".into();
    fill.sources.channels[0].kind = SourceKind::Image;
    fill.sources.channels[0].image = Some(img);
    push_layer(&mut e, &mut doc, fill);
    e.composite(&doc);
    let spread = red_spread(&e);
    ensure!(spread > 0.5, "image fill does not show the checker (red spread {spread})");
    e.render_viewport(&cam, W, H, &view);
    save_viewport(&e, &out.join("14_image_fill.png"))?;

    // 15. A built-in smart material on a paint layer, then 16. template exports from the result.
    step(15, "built-in smart material");
    let mut e = new_engine(64, 512)?;
    let mut doc = Document::default();
    let base = doc.new_layer(LayerKind::Paint);
    let base_id = push_layer(&mut e, &mut doc, base);
    doc.selected = Some(base_id);
    e.composite(&doc);
    let before = e.read_material();
    let materials = builtin();
    let sm = materials.iter().find(|m| m.name.to_lowercase().contains("gold")).unwrap_or(&materials[0]);
    let ids = sm.apply(&mut e, &mut doc)?;
    ensure!(!ids.is_empty(), "smart material '{}' added no layers", sm.name);
    e.composite(&doc);
    let diff = material_diff(&before, &e.read_material());
    ensure!(diff > 0.02, "smart material '{}' changed nothing", sm.name);
    println!("  '{}': {} layers, diff {diff:.3}", sm.name, ids.len());
    e.render_viewport(&cam, W, H, &view);
    save_viewport(&e, &out.join("15_smart_material.png"))?;

    step(16, "Unreal template export to PNG and EXR");
    let template = Preset::Unreal.template();
    let mut s = ExportSettings::default();
    let t = Instant::now();
    let png = export_template(&e, &out.join("unreal_png"), "cube", &template, &s)?;
    ensure!(png.len() == template.files.len(), "PNG export wrote {} of {} files", png.len(), template.files.len());
    for f in &png {
        ensure!(std::fs::metadata(f)?.len() > 0, "empty file {}", f.display());
    }
    s.format = FileFormat::Exr;
    let exr = export_template(&e, &out.join("unreal_exr"), "cube", &template, &s)?;
    ensure!(!exr.is_empty(), "EXR export wrote nothing");
    for f in &exr {
        ensure!(std::fs::metadata(f)?.len() > 0, "empty EXR {}", f.display());
    }
    println!("  {} PNG + {} EXR files: {:?}", png.len(), exr.len(), t.elapsed());

    // 17. Project round trip with an image fill, an AO dirt fill and baked maps.
    step(17, "project round trip with image fill and bakes");
    let (device, queue, _) = texforge::headless_device()?;
    let mut e = Engine::new(device, queue, Mesh::rounded_cube(64, 0.12), 256);
    e.bake_blocking(quick());
    let mut doc = Document::default();
    let img = e.import_image_bytes("checker.png", checker_png()?)?;
    let mut fill = doc.new_layer(LayerKind::Fill);
    fill.sources.channels[0].kind = SourceKind::Image;
    fill.sources.channels[0].image = Some(img);
    push_layer(&mut e, &mut doc, fill);
    let mut dirt = doc.new_layer(LayerKind::Fill);
    dirt.fill = Material { color: [0.1, 0.1, 0.1], enabled: [true, false, false, false], ..Material::default() };
    dirt.opacity = 0.6;
    dirt.generator = GeneratorParams { mode: MaskGenerator::AoDirt, level: 0.6, contrast: 0.8, noise_scale: 6.0, noise_amount: 0.0, invert: false };
    push_layer(&mut e, &mut doc, dirt);
    e.composite(&doc);
    let before = e.read_material();
    let proj = out.join("features.tfproj");
    save_project(&proj, &e, &doc, &MeshSource::Builtin("cube".into()))?;
    let loaded = load_project(&proj)?;
    ensure!(!loaded.bakes.is_empty(), "bakes were not saved");
    let (device2, queue2, _) = texforge::headless_device()?;
    let mut e2 = Engine::new(device2, queue2, loaded.mesh.clone(), loaded.resolution);
    let errors = loaded.install_images(&mut e2);
    ensure!(errors.is_empty(), "images did not load: {errors:?}");
    for l in &loaded.doc.layers {
        e2.add_layer(l);
        e2.write_layer(l.id, &loaded.pixels[&l.id]);
    }
    e2.set_baked(&loaded.bakes);
    ensure!(e2.bake_status().ao, "AO bake was not restored");
    e2.composite(&loaded.doc);
    let diff = material_diff(&before, &e2.read_material());
    println!("  round-trip max diff with images and bakes: {diff:.4}");
    ensure!(diff < 0.02, "feature project round trip mismatch ({diff})");

    // 18. Emissive and opacity: paint emissive light, export the Emissive file (and no Opacity
    // file, since nothing is cut out).
    step(18, "emissive export");
    let mut e = new_engine(64, 256)?;
    let mut doc = Document::default();
    let base = doc.new_layer(LayerKind::Paint);
    let base_id = push_layer(&mut e, &mut doc, base);
    doc.selected = Some(base_id);
    e.composite(&doc);
    let mut glow = Brush { radius: 60.0, hardness: 1.0, flow: 1.0, ..Brush::default() };
    glow.material.emissive = [1.0, 0.6, 0.1];
    glow.material.enabled_ext = [true, false];
    let uv_view = UvView { offset: [0.0, 0.0], scale: 256.0, width: 256, height: 256 };
    ensure!(e.begin_stroke_uv(base_id, PaintTarget::Content, &uv_view), "emissive stroke did not start");
    e.stroke_dabs(&[Dab { x: 128.0, y: 128.0, radius: 60.0, strength: 1.0, angle: 0.0 }], &glow, Tool::Paint);
    e.end_stroke();
    e.composite(&doc);
    let files = export_textures(&e, &out.join("emissive"), "cube", &ExportSettings::default())?;
    let emissive = files.iter().find(|p| p.to_string_lossy().ends_with("_Emissive.png"));
    ensure!(emissive.is_some(), "no Emissive file among {files:?}");
    ensure!(!files.iter().any(|p| p.to_string_lossy().ends_with("_Opacity.png")), "Opacity file written with nothing cut out");
    let px = image::open(emissive.unwrap())?.to_rgb8().get_pixel(128, 128).0;
    println!("  emissive center texel {px:?}");
    ensure!(px[0] > 240 && px[1] > 130 && px[2] < 60, "emissive center is not the painted glow: {px:?}");
    Ok(())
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
    base.fill = Material { color: [0.55, 0.07, 0.05], roughness: 0.42, metallic: 0.0, height: 0.5, enabled: [true, true, true, false], ..Default::default() };
    engine.add_layer(&base);
    doc.layers.push(base);

    // 2. Edge wear: bare steel on convex edges
    let mut wear = doc.new_layer(LayerKind::Fill);
    wear.name = "Edge wear".into();
    wear.fill = Material { color: [0.62, 0.62, 0.63], roughness: 0.3, metallic: 1.0, height: 0.5, enabled: [true, true, true, false], ..Default::default() };
    wear.generator = GeneratorParams { mode: MaskGenerator::Edges, level: 0.55, contrast: 0.75, noise_scale: 9.0, noise_amount: 0.6, invert: false };
    engine.add_layer(&wear);
    doc.layers.push(wear);

    // 3. Dust on top
    let mut dust = doc.new_layer(LayerKind::Fill);
    dust.name = "Dust".into();
    dust.fill = Material { color: [0.55, 0.5, 0.42], roughness: 0.95, metallic: 0.0, height: 0.5, enabled: [true, true, true, false], ..Default::default() };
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
        material: Material { color: [1.0, 0.77, 0.34], roughness: 0.22, metallic: 1.0, height: 0.75, enabled: [true, true, true, true], ..Default::default() },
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
    soft.material = Material { color: [0.05, 0.04, 0.03], roughness: 0.9, metallic: 0.0, height: 0.5, enabled: [true, true, false, false], ..Default::default() };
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
    let mut engine2 = Engine::new(device2, queue2, loaded.mesh.clone(), loaded.resolution);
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

    extra_features(&out)?;
    println!("done");
    Ok(())
}
