use texforge::camera::OrbitCamera;
use texforge::document::*;
use texforge::engine::{Dab, Engine, ViewSettings};
use texforge::mesh::Mesh;
use std::path::Path;
use texforge::export::{export_textures, ExportSettings};
use texforge::project::{load_project, save_project, MeshSource};

#[test]
fn loads_obj_with_uvs_and_normals() {
    let m = Mesh::load(Path::new("tests/fixtures/torus.obj")).unwrap();
    assert_eq!(m.triangle_count(), 48 * 24 * 2);
    // normalized to unit radius
    let r = m.vertices.iter().map(|v| glam::Vec3::from(v.pos).length()).fold(0.0f32, f32::max);
    assert!((r - 1.0).abs() < 1e-3);
    // V flipped to image convention: vertex at j=0 (v=0 in OBJ) -> 1.0
    assert!(m.vertices.iter().any(|v| (v.uv[1] - 1.0).abs() < 1e-6));
    // torus: convex everywhere in the mean, but the outer ring more than the inner (saddle) ring
    let max_c = m.vertices.iter().map(|v| v.curvature).fold(0.0f32, f32::max);
    let min_c = m.vertices.iter().map(|v| v.curvature).fold(1.0f32, f32::min);
    assert!(min_c > 0.5 && max_c > min_c + 0.1, "curvature range {min_c}..{max_c}");
}

#[test]
fn loads_gltf_with_node_transform_and_generates_normals() {
    let m = Mesh::load(Path::new("tests/fixtures/plane.gltf")).unwrap();
    assert_eq!(m.triangle_count(), 2);
    // 90° about X turns the XZ plane into the XY plane: normals point along ±Z
    for v in &m.vertices {
        assert!(v.pos[2].abs() < 1e-4, "pos {:?}", v.pos);
        assert!(v.normal[2].abs() > 0.99, "normal {:?}", v.normal);
    }
}

#[test]
fn paints_on_loaded_mesh() {
    let Ok((device, queue, _)) = texforge::headless_device() else {
        eprintln!("no GPU adapter, skipping");
        return;
    };
    let mesh = Mesh::load(Path::new("tests/fixtures/torus.obj")).unwrap();
    let mut engine = Engine::new(device, queue, mesh, 256);
    assert!(engine.uv_coverage() > 0.95);
    let mut doc = Document::default();
    let layer = doc.new_layer(LayerKind::Paint);
    engine.add_layer(&layer);
    let id = layer.id;
    doc.layers.push(layer);
    engine.composite(&doc);
    engine.render_viewport(&OrbitCamera::default(), 256, 256, &ViewSettings::default());
    let brush = Brush { radius: 60.0, hardness: 1.0, flow: 1.0, ..Brush::default() };
    assert!(engine.begin_stroke(id, PaintTarget::Content));
    engine.stroke_dabs(&[Dab { x: 128.0, y: 128.0, radius: 60.0, strength: 1.0, angle: 0.0 }], &brush, Tool::Paint);
    engine.end_stroke();
    let px = engine.read_layer(id).unwrap();
    let painted = px.a.chunks(4).filter(|c| c[3] > 250).count();
    assert!(painted > 100, "painted texels: {painted}");
    assert!(painted < 256 * 256 / 2, "brush should only hit what the camera sees: {painted}");
    assert!(engine.undo(&mut doc));
    assert_eq!(doc.selected, Some(id));
    let px = engine.read_layer(id).unwrap();
    assert_eq!(px.a.chunks(4).filter(|c| c[3] > 0).count(), 0);
}

#[test]
fn deleting_a_layer_can_be_undone_and_redone() {
    let Ok((device, queue, _)) = texforge::headless_device() else {
        eprintln!("no GPU adapter, skipping");
        return;
    };
    let mesh = Mesh::load(Path::new("tests/fixtures/torus.obj")).unwrap();
    let mut engine = Engine::new(device, queue, mesh, 256);
    let mut doc = Document::default();
    let layer = doc.new_layer(LayerKind::Paint);
    let id = layer.id;
    engine.add_layer(&layer);
    doc.layers.push(layer);
    doc.selected = Some(id);
    engine.composite(&doc);
    engine.render_viewport(&OrbitCamera::default(), 256, 256, &ViewSettings::default());
    let brush = Brush { radius: 60.0, hardness: 1.0, flow: 1.0, ..Brush::default() };
    assert!(engine.begin_stroke(id, PaintTarget::Content));
    engine.stroke_dabs(&[Dab { x: 128.0, y: 128.0, radius: 60.0, strength: 1.0, angle: 0.0 }], &brush, Tool::Paint);
    engine.end_stroke();
    let painted = |engine: &Engine| engine.read_layer(id).map(|px| px.a.chunks(4).filter(|c| c[3] > 250).count());
    let before_delete = painted(&engine).unwrap();
    assert!(before_delete > 100);

    // Delete the way the editor does: change the document, then record the change.
    let (before, sel) = (doc.layers.clone(), doc.selected);
    doc.layers.clear();
    doc.selected = None;
    engine.record_layers(&doc, before, sel);
    assert!(painted(&engine).is_none(), "deleted layer should leave the live stack");

    assert!(engine.undo(&mut doc));
    assert_eq!(doc.layers.len(), 1);
    assert_eq!(doc.selected, Some(id));
    assert_eq!(painted(&engine), Some(before_delete), "pixels should come back with the layer");

    // The stroke under the delete is still undoable once the layer is back.
    assert!(engine.undo(&mut doc));
    assert_eq!(painted(&engine), Some(0));
    assert!(engine.redo(&mut doc));
    assert!(engine.redo(&mut doc));
    assert!(doc.layers.is_empty());
    assert!(painted(&engine).is_none());
}

/// Engine on the torus with one paint layer, a viewport render to paint through, and a
/// single stroke painted in the middle of the screen. None if there is no GPU.
fn painted_torus(res: u32) -> Option<(Engine, Document, LayerId)> {
    let Ok((device, queue, _)) = texforge::headless_device() else {
        eprintln!("no GPU adapter, skipping");
        return None;
    };
    let mesh = Mesh::load(Path::new("tests/fixtures/torus.obj")).unwrap();
    let mut engine = Engine::new(device, queue, mesh, res);
    let mut doc = Document::default();
    let layer = doc.new_layer(LayerKind::Paint);
    let id = layer.id;
    engine.add_layer(&layer);
    doc.layers.push(layer);
    doc.selected = Some(id);
    engine.composite(&doc);
    engine.render_viewport(&OrbitCamera::default(), 256, 256, &ViewSettings::default());
    let mut brush = Brush { radius: 60.0, hardness: 1.0, flow: 1.0, ..Brush::default() };
    brush.material.enabled = [true, true, true, true];
    assert!(engine.begin_stroke(id, PaintTarget::Content));
    engine.stroke_dabs(&[Dab { x: 128.0, y: 128.0, radius: 60.0, strength: 1.0, angle: 0.0 }], &brush, Tool::Paint);
    engine.end_stroke();
    Some((engine, doc, id))
}

fn opaque_texels(engine: &Engine, id: LayerId) -> usize {
    engine.read_layer(id).unwrap().a.chunks(4).filter(|c| c[3] > 250).count()
}

fn scratch_dir(name: &str) -> std::path::PathBuf {
    let d = Path::new(env!("CARGO_TARGET_TMPDIR")).join(name);
    let _ = std::fs::remove_dir_all(&d);
    d
}

#[test]
fn project_round_trip_keeps_layers_and_pixels() {
    let Some((engine, mut doc, id)) = painted_torus(128) else { return };
    let mut fill = doc.new_layer(LayerKind::Fill);
    fill.generator.mode = MaskGenerator::Edges;
    fill.blend = BlendMode::Multiply;
    fill.opacity = 0.4;
    let mut engine = engine;
    engine.add_layer(&fill);
    doc.layers.push(fill);
    engine.mask_op(id, Some(0.25));

    let dir = scratch_dir("round_trip.tfproj");
    let src = MeshSource::File(Path::new("tests/fixtures/torus.obj").canonicalize().unwrap());
    save_project(&dir, &engine, &doc, &src).unwrap();
    assert!(dir.join("mesh.obj").exists(), "single-file meshes are copied into the project");

    let p = load_project(&dir).unwrap();
    assert_eq!(p.resolution, 128);
    assert_eq!(p.doc.layers, doc.layers);
    assert_eq!(p.doc.next_id, doc.next_id);
    let before = engine.read_layer(id).unwrap();
    let after = &p.pixels[&id];
    assert_eq!(before.a, after.a);
    assert_eq!(before.b, after.b);
    assert_eq!(before.mask, after.mask);
    // Height goes through 16-bit PNG: equal to within f16 precision.
    let hb: &[half::f16] = bytemuck::cast_slice(&before.h);
    let ha: &[half::f16] = bytemuck::cast_slice(&after.h);
    let worst = hb.iter().zip(ha).map(|(a, b)| (a.to_f32() - b.to_f32()).abs()).fold(0.0, f32::max);
    assert!(worst < 1e-3, "height drifted by {worst}");
}

#[test]
fn export_writes_every_map_and_flips_directx_green() {
    let Some((mut engine, doc, _)) = painted_torus(128) else { return };
    engine.composite(&doc);
    let dir = scratch_dir("export");
    let gl = export_textures(&engine, &dir, "t", &ExportSettings { normal_strength: 4.0, directx_normal: false, ..Default::default() }).unwrap();
    let dx = export_textures(&engine, &dir, "t", &ExportSettings { normal_strength: 4.0, directx_normal: true, ..Default::default() }).unwrap();
    let names: Vec<String> = gl.iter().map(|p| p.file_name().unwrap().to_string_lossy().into_owned()).collect();
    for n in ["t_BaseColor.png", "t_Roughness.png", "t_Metallic.png", "t_ORM.png", "t_Height.png", "t_Normal_OpenGL.png"] {
        assert!(names.iter().any(|x| x == n), "missing {n} in {names:?}");
    }
    let h = image::open(dir.join("t_Height.png")).unwrap();
    assert!(matches!(h, image::DynamicImage::ImageLuma16(_)), "height must be 16-bit");
    let g = image::open(dir.join("t_Normal_OpenGL.png")).unwrap().to_rgb8();
    let d = image::open(dx.last().unwrap()).unwrap().to_rgb8();
    let mut differing = 0;
    for (a, b) in g.pixels().zip(d.pixels()) {
        assert_eq!(a[0], b[0]);
        assert_eq!(a[2], b[2]);
        assert!((a[1] as i32 + b[1] as i32 - 255).abs() <= 1, "green should be mirrored: {} vs {}", a[1], b[1]);
        differing += (a[1] != b[1]) as usize;
    }
    assert!(differing > 0, "painted height should produce a non-flat normal map");
}

#[test]
fn resolution_change_resamples_layers_and_keeps_undo() {
    let Some((mut engine, mut doc, id)) = painted_torus(128) else { return };
    let painted = opaque_texels(&engine, id);
    let rev = engine.revision;
    engine.set_resolution(256);
    assert!(engine.revision > rev);
    let px = engine.read_layer(id).unwrap();
    assert_eq!(px.size, 256);
    let upscaled = opaque_texels(&engine, id);
    // 4x the texels, give or take the resampled edge.
    assert!(upscaled > painted * 3 && upscaled < painted * 5, "{painted} -> {upscaled}");
    assert!(engine.undo(&mut doc), "the stroke should still be undoable");
    assert_eq!(opaque_texels(&engine, id), 0);
    assert!(engine.redo(&mut doc));
    assert_eq!(opaque_texels(&engine, id), upscaled);
}

#[test]
fn mask_operations_are_undoable() {
    let Some((mut engine, mut doc, id)) = painted_torus(64) else { return };
    let mask = |e: &Engine| e.read_layer(id).unwrap().mask;
    assert!(mask(&engine).iter().all(|&v| v == 255));
    engine.mask_op(id, Some(0.0));
    assert!(mask(&engine).iter().all(|&v| v == 0));
    engine.mask_op(id, None);
    assert!(mask(&engine).iter().all(|&v| v == 255));
    assert!(engine.undo(&mut doc));
    assert!(mask(&engine).iter().all(|&v| v == 0));
    assert!(engine.undo(&mut doc));
    assert!(mask(&engine).iter().all(|&v| v == 255));
}

/// Base color of the composited material at a covered texel near the middle of UV space.
fn composite_color(engine: &mut Engine, doc: &Document) -> [f32; 3] {
    engine.composite(doc);
    let (m0, _) = engine.read_material();
    let n = engine.res as usize;
    let i = (n / 2) * n + n / 4;
    [m0[i * 4].to_f32(), m0[i * 4 + 1].to_f32(), m0[i * 4 + 2].to_f32()]
}

#[test]
fn fill_layers_blend_with_the_layers_below() {
    let Ok((device, queue, _)) = texforge::headless_device() else {
        eprintln!("no GPU adapter, skipping");
        return;
    };
    let mesh = Mesh::load(Path::new("tests/fixtures/torus.obj")).unwrap();
    let mut engine = Engine::new(device, queue, mesh, 64);
    let mut doc = Document::default();
    let mut base = doc.new_layer(LayerKind::Fill);
    base.fill.color = [0.5, 0.4, 0.2];
    let mut top = doc.new_layer(LayerKind::Fill);
    top.fill.color = [0.5, 0.5, 1.0];
    for l in [&base, &top] {
        engine.add_layer(l);
    }
    doc.layers = vec![base, top];
    let close = |a: [f32; 3], b: [f32; 3]| a.iter().zip(b).all(|(x, y)| (x - y).abs() < 0.01);

    let c = composite_color(&mut engine, &doc);
    assert!(close(c, [0.5, 0.5, 1.0]), "normal: {c:?}");
    doc.layers[1].blend = BlendMode::Multiply;
    let c = composite_color(&mut engine, &doc);
    assert!(close(c, [0.25, 0.2, 0.2]), "multiply: {c:?}");
    doc.layers[1].blend = BlendMode::Screen;
    let c = composite_color(&mut engine, &doc);
    assert!(close(c, [0.75, 0.7, 1.0]), "screen: {c:?}");
    doc.layers[1].blend = BlendMode::Add;
    let c = composite_color(&mut engine, &doc);
    assert!(close(c, [1.0, 0.9, 1.0]), "add: {c:?}");
    doc.layers[1].blend = BlendMode::Normal;
    doc.layers[1].opacity = 0.5;
    let c = composite_color(&mut engine, &doc);
    assert!(close(c, [0.5, 0.45, 0.6]), "half opacity: {c:?}");
    doc.layers[1].visible = false;
    let c = composite_color(&mut engine, &doc);
    assert!(close(c, [0.5, 0.4, 0.2]), "hidden: {c:?}");
}

#[test]
fn every_edit_bumps_the_revision() {
    let Some((mut engine, mut doc, id)) = painted_torus(64) else { return };
    let r0 = engine.revision;
    assert!(r0 > 0, "the stroke counts as an edit");
    engine.mask_op(id, Some(0.5));
    let r1 = engine.revision;
    assert!(r1 > r0);
    assert!(engine.undo(&mut doc));
    assert!(engine.revision > r1);
}

#[test]
fn symmetry_paints_the_mirrored_side() {
    let Ok((device, queue, _)) = texforge::headless_device() else {
        eprintln!("no GPU adapter, skipping");
        return;
    };
    let mesh = Mesh::load(Path::new("tests/fixtures/torus.obj")).unwrap();
    let mut engine = Engine::new(device, queue, mesh, 256);
    let mut doc = Document::default();
    let layer = doc.new_layer(LayerKind::Paint);
    let id = layer.id;
    engine.add_layer(&layer);
    doc.layers.push(layer);
    // Look straight down -Z so the X mirror plane is the screen's vertical center line.
    let cam = OrbitCamera { yaw: 0.0, pitch: 0.6, ..OrbitCamera::default() };
    engine.render_viewport(&cam, 256, 256, &ViewSettings::default());
    let mut count = |sym: [bool; 3]| {
        let brush = Brush { radius: 20.0, hardness: 1.0, flow: 1.0, symmetry: sym, ..Brush::default() };
        assert!(engine.begin_stroke(id, PaintTarget::Content));
        engine.stroke_dabs(&[Dab { x: 70.0, y: 150.0, radius: 20.0, strength: 1.0, angle: 0.0 }], &brush, Tool::Paint);
        engine.end_stroke();
        let n = opaque_texels(&engine, id);
        assert!(engine.undo(&mut doc));
        n
    };
    let single = count([false; 3]);
    let mirrored = count([true, false, false]);
    assert!(single > 50, "{single}");
    assert!(mirrored > single * 18 / 10 && mirrored <= single * 22 / 10, "{single} -> {mirrored}");
}

#[test]
fn raycast_finds_the_nearest_surface_and_its_uv() {
    let m = Mesh::load(Path::new("tests/fixtures/plane.gltf")).unwrap();
    let hit = m.raycast(glam::Vec3::new(0.1, 0.2, 5.0), glam::Vec3::NEG_Z).expect("plane is in XY");
    assert!((hit.distance - 5.0).abs() < 1e-4);
    assert!(hit.uv.iter().all(|c| (0.0..=1.0).contains(c)));
    assert!(m.raycast(glam::Vec3::new(0.1, 0.2, 5.0), glam::Vec3::Z).is_none(), "pointing away");
    assert!(m.raycast(glam::Vec3::new(3.0, 0.0, 5.0), glam::Vec3::NEG_Z).is_none(), "beside the plane");

    // A ray through the middle of the viewport hits the torus' near side, not the far one.
    let torus = Mesh::load(Path::new("tests/fixtures/torus.obj")).unwrap();
    let cam = OrbitCamera { yaw: 0.0, pitch: 0.0, ..OrbitCamera::default() };
    let (o, d) = cam.ray(200.0, 128.0, 256.0, 256.0);
    let hit = torus.raycast(o, d).unwrap();
    assert!(hit.pos[2] > 0.0, "near side faces the camera: {:?}", hit.pos);
}

#[test]
fn sample_material_reads_the_composite() {
    let Ok((device, queue, _)) = texforge::headless_device() else {
        eprintln!("no GPU adapter, skipping");
        return;
    };
    let mesh = Mesh::load(Path::new("tests/fixtures/torus.obj")).unwrap();
    let mut engine = Engine::new(device, queue, mesh, 64);
    let mut doc = Document::default();
    let mut fill = doc.new_layer(LayerKind::Fill);
    fill.fill = Material { color: [0.2, 0.6, 0.9], roughness: 0.3, metallic: 1.0, height: 0.5, enabled: [true; 4], ..Default::default() };
    engine.add_layer(&fill);
    doc.layers.push(fill);
    engine.composite(&doc);
    let (c, r, m, _) = engine.sample_material([0.3, 0.5]);
    let near = |a: f32, b: f32| (a - b).abs() < 0.01;
    assert!(near(c[0], 0.2) && near(c[1], 0.6) && near(c[2], 0.9), "{c:?}");
    assert!(near(r, 0.3) && near(m, 1.0), "{r} {m}");
}

#[test]
fn brush_alpha_shapes_and_rotates_the_dab() {
    use texforge::alpha::BrushAlpha;
    let Ok((device, queue, _)) = texforge::headless_device() else {
        eprintln!("no GPU adapter, skipping");
        return;
    };
    let mesh = Mesh::load(Path::new("tests/fixtures/torus.obj")).unwrap();
    let mut engine = Engine::new(device, queue, mesh, 256);
    let mut doc = Document::default();
    let layer = doc.new_layer(LayerKind::Paint);
    let id = layer.id;
    engine.add_layer(&layer);
    doc.layers.push(layer);
    let cam = OrbitCamera { yaw: 0.0, pitch: 0.6, ..OrbitCamera::default() };
    engine.render_viewport(&cam, 256, 256, &ViewSettings::default());
    let mut stamp = |engine: &mut Engine, angle: f32| -> Vec<usize> {
        let brush = Brush { radius: 25.0, hardness: 1.0, flow: 1.0, ..Brush::default() };
        assert!(engine.begin_stroke(id, PaintTarget::Content));
        engine.stroke_dabs(&[Dab { x: 70.0, y: 150.0, radius: 25.0, strength: 1.0, angle }], &brush, Tool::Paint);
        engine.end_stroke();
        let px = engine.read_layer(id).unwrap().a;
        assert!(engine.undo(&mut doc));
        px.chunks(4).enumerate().filter(|(_, c)| c[3] > 200).map(|(i, _)| i).collect()
    };
    let round = stamp(&mut engine, 0.0);
    engine.set_brush_alpha(BrushAlpha::builtin("Square").as_ref());
    let square = stamp(&mut engine, 0.0);
    let turned = stamp(&mut engine, std::f32::consts::FRAC_PI_4);
    engine.set_brush_alpha(BrushAlpha::builtin("Spatter").as_ref());
    let spatter = stamp(&mut engine, 0.0);
    engine.set_brush_alpha(None);
    let round_again = stamp(&mut engine, 0.0);

    assert!(round.len() > 100);
    assert_ne!(round, square);
    assert_ne!(square, turned, "rotation should move the corners");
    let ratio = turned.len() as f32 / square.len() as f32;
    assert!((0.85..1.15).contains(&ratio), "rotating keeps the area: {ratio}");
    assert!(spatter.len() < square.len() / 2, "spatter is mostly empty: {} vs {}", spatter.len(), square.len());
    assert_eq!(round, round_again, "clearing the alpha restores the round brush");
}

#[test]
fn builtin_alphas_have_full_mip_chains() {
    use texforge::alpha::{BrushAlpha, BUILTIN};
    for name in BUILTIN {
        let a = BrushAlpha::builtin(name).unwrap();
        assert_eq!(a.pixels.len(), (a.size * a.size) as usize);
        assert!(a.pixels.iter().any(|&v| v > 200), "{name} has paint");
        let mips = a.mips();
        assert_eq!(mips.last().unwrap().0, 1);
        assert_eq!(mips.len() as u32, a.size.ilog2() + 1);
    }
}

#[test]
fn export_presets_pack_maps_for_each_engine() {
    use texforge::export::{FileFormat, Preset};
    let Some((mut engine, doc, _)) = painted_torus(64) else { return };
    engine.composite(&doc);
    let dir = scratch_dir("export_presets");
    let mut s = ExportSettings::default();
    Preset::Unity.apply(&mut s);
    s.size = Some(32);
    let files = export_textures(&engine, &dir, "u", &s).unwrap();
    assert_eq!(files.len(), 4);
    let ms = image::open(dir.join("u_MetallicSmoothness.png")).unwrap();
    assert_eq!((ms.width(), ms.height()), (32, 32), "resized");
    assert!(ms.color().has_alpha(), "smoothness lives in alpha");
    let (_, m1) = engine.read_material();
    // Check the packing on a 1:1 export, texel for texel against the material.
    s.size = None;
    s.format = FileFormat::Tga;
    let files = export_textures(&engine, &dir, "t", &s).unwrap();
    assert!(files.iter().all(|p| p.extension().unwrap() == "tga"));
    let ms = image::open(dir.join("t_MetallicSmoothness.tga")).unwrap().to_rgba8();
    let i = 32 * 64 + 16;
    let (rough, metal) = (m1[i * 4].to_f32(), m1[i * 4 + 1].to_f32());
    let p = ms.get_pixel(16, 32);
    assert!((p[0] as f32 / 255.0 - metal).abs() < 0.01, "metal {} vs {metal}", p[0]);
    assert!((p[3] as f32 / 255.0 - (1.0 - rough)).abs() < 0.01, "smoothness {} vs {}", p[3], 1.0 - rough);
    let h = image::open(dir.join("t_Height.tga")).unwrap();
    assert!(matches!(h, image::DynamicImage::ImageLuma8(_)), "TGA height is 8-bit");

    Preset::Unreal.apply(&mut s);
    assert!(s.directx_normal);
}

#[test]
fn undo_history_stays_within_its_memory_budget() {
    let Some((mut engine, mut doc, id)) = painted_torus(128) else { return };
    // A mask snapshot at 128² is 16 KiB; allow room for three of them.
    engine.undo_budget = 3 * 128 * 128;
    for v in [0.1, 0.2, 0.3, 0.4, 0.5, 0.6] {
        engine.mask_op(id, Some(v));
    }
    assert!(engine.history_bytes() <= engine.undo_budget);
    assert_eq!(engine.undo_len().0, 3);
    let mut undone = 0;
    while engine.undo(&mut doc) {
        undone += 1;
    }
    assert_eq!(undone, 3);
    let m = engine.read_layer(id).unwrap().mask[0];
    assert!((m as f32 / 255.0 - 0.3).abs() < 0.01, "oldest kept step restores 0.3, got {m}");

    // A step bigger than the whole budget is still kept, so the last action can be undone.
    engine.undo_budget = 1;
    engine.mask_op(id, Some(1.0));
    assert_eq!(engine.undo_len(), (1, 0));
}

#[test]
fn projects_from_newer_versions_are_refused_clearly() {
    let dir = scratch_dir("future.tfproj");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("project.json"), r#"{"version": 999, "something_new": true}"#).unwrap();
    let err = load_project(&dir).err().expect("should refuse").to_string();
    assert!(err.contains("newer TexForge"), "{err}");
}

#[test]
fn imported_maps_fill_one_channel() {
    use texforge::project::{import_map, ImportChannel};
    let dir = scratch_dir("import");
    std::fs::create_dir_all(&dir).unwrap();
    let src = dir.join("rough.png");
    image::GrayImage::from_fn(16, 16, |x, _| image::Luma([(x * 16) as u8])).save(&src).unwrap();
    let px = import_map(&src, ImportChannel::Roughness, 32).unwrap();
    assert_eq!(px.size, 32);
    assert_eq!(px.b.len(), 32 * 32 * 4);
    assert!(px.a.chunks(4).all(|c| c[3] == 0), "color stays transparent");
    assert!(px.b.chunks(4).all(|c| c[2] == 255 && c[3] == 0), "roughness opaque, metallic empty");
    assert!(px.b[0] < 20 && px.b[31 * 4] > 220, "gradient survives the resize");

    let Some((mut engine, _, _)) = painted_torus(32) else { return };
    let mut doc = Document::default();
    let l = doc.new_layer(LayerKind::Paint);
    engine.add_layer(&l);
    engine.write_layer(l.id, &px);
    assert_eq!(engine.read_layer(l.id).unwrap().b, px.b);
}

#[test]
fn adjustment_layers_change_the_layers_below() {
    let Ok((device, queue, _)) = texforge::headless_device() else {
        eprintln!("no GPU adapter, skipping");
        return;
    };
    let mesh = Mesh::load(Path::new("tests/fixtures/torus.obj")).unwrap();
    let mut engine = Engine::new(device, queue, mesh, 64);
    let mut doc = Document::default();
    let mut base = doc.new_layer(LayerKind::Fill);
    base.fill = Material { color: [0.8, 0.2, 0.2], roughness: 0.4, metallic: 0.0, height: 0.5, enabled: [true; 4], ..Default::default() };
    let adj = doc.new_layer(LayerKind::Adjustment);
    engine.add_layer(&base);
    engine.add_layer(&adj);
    let adj_id = adj.id;
    doc.layers = vec![base, adj];
    let close = |a: [f32; 3], b: [f32; 3]| a.iter().zip(b).all(|(x, y)| (x - y).abs() < 0.02);

    let c = composite_color(&mut engine, &doc);
    assert!(close(c, [0.8, 0.2, 0.2]), "neutral adjustment changes nothing: {c:?}");
    doc.layers[1].adjust.saturation = 0.0;
    let c = composite_color(&mut engine, &doc);
    assert!(close(c, [0.8, 0.8, 0.8]), "desaturated: {c:?}");
    doc.layers[1].adjust = Adjustments { hue: 1.0 / 3.0, ..Default::default() };
    let c = composite_color(&mut engine, &doc);
    assert!(close(c, [0.2, 0.8, 0.2]), "red turned green: {c:?}");
    doc.layers[1].adjust = Adjustments { brightness: 0.5, roughness: 0.3, metallic: 0.5, ..Default::default() };
    let c = composite_color(&mut engine, &doc);
    assert!(close(c, [0.4, 0.1, 0.1]), "darker: {c:?}");
    let (_, r, m, _) = engine.sample_material([0.25, 0.5]);
    assert!((r - 0.7).abs() < 0.02 && (m - 0.5).abs() < 0.02, "roughness {r}, metallic {m}");

    // The mask limits the adjustment.
    engine.mask_op(adj_id, Some(0.0));
    let c = composite_color(&mut engine, &doc);
    assert!(close(c, [0.8, 0.2, 0.2]), "masked out: {c:?}");
}

#[test]
fn layers_saved_before_adjustments_existed_still_load() {
    let json = r#"{"id":3,"name":"Old","kind":"Fill","visible":true,"opacity":1.0,"blend":"Normal","height_add":false,
        "fill":{"color":[0.5,0.5,0.5],"roughness":0.5,"metallic":0.0,"height":0.5,"enabled":[true,true,true,false]},
        "generator":{"mode":"None","level":0.5,"contrast":0.6,"noise_scale":6.0,"noise_amount":0.3,"invert":false}}"#;
    let l: Layer = serde_json::from_str(json).unwrap();
    assert_eq!(l.adjust, Adjustments::default());
}
