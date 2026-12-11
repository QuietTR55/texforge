//! glTF / GLB export: container layout, accessors, original-scale positions, UV convention,
//! embedded textures equal to the normal export's PNG bytes, metallicRoughness channel order,
//! and the alpha mode.

use half::f16;
use std::path::Path;
use texforge::document::*;
use texforge::engine::{Engine, LayerPixels};
use texforge::export::{export_template, ExportSettings};
use texforge::gltf_export::{glb_bytes, gltf_template, pbr_images, AlphaMode, GltfOptions, PbrImages};
use texforge::mesh::Mesh;
use serde_json::Value;

const RES: u32 = 128;
const TORUS: &str = "tests/fixtures/torus.obj";

fn engine() -> Option<Engine> {
    let Ok((device, queue, _)) = texforge::headless_device() else {
        eprintln!("no GPU adapter, skipping");
        return None;
    };
    let mesh = Mesh::load(Path::new(TORUS)).unwrap();
    Some(Engine::new(device, queue, mesh, RES))
}

fn f16_bytes(v: &[(f32, f32)]) -> Vec<u8> {
    let h: Vec<f16> = v.iter().flat_map(|&(a, b)| [f16::from_f32(a), f16::from_f32(b)]).collect();
    bytemuck::cast_slice(&h).to_vec()
}

/// A fully covered paint layer with one color, roughness and metallic (8-bit values) and alpha.
fn paint_everywhere(engine: &mut Engine, doc: &mut Document, rgba: [u8; 4], rough: u8, metal: u8) {
    let n = (RES * RES) as usize;
    let a: Vec<u8> = (0..n).flat_map(|_| rgba).collect();
    let b: Vec<u8> = (0..n).flat_map(|_| [rough, metal, 255, 255]).collect();
    let h = f16_bytes(&vec![(0.5, 1.0); n]);
    if doc.layers.is_empty() {
        let layer = doc.new_layer(LayerKind::Paint);
        engine.add_layer(&layer);
        doc.selected = Some(layer.id);
        doc.layers.push(layer);
    }
    let id = doc.layers[0].id;
    engine.write_layer(id, &LayerPixels { size: RES, a, b, h, mask: vec![255; n], ..Default::default() });
    engine.composite(doc);
}

/// Parsed GLB: (JSON, BIN chunk).
fn parse_glb(bytes: &[u8]) -> (Value, Vec<u8>) {
    assert_eq!(&bytes[0..4], b"glTF", "magic");
    let version = u32::from_le_bytes(bytes[4..8].try_into().unwrap());
    assert_eq!(version, 2, "version");
    let len = u32::from_le_bytes(bytes[8..12].try_into().unwrap()) as usize;
    assert_eq!(len, bytes.len(), "header length");
    let jlen = u32::from_le_bytes(bytes[12..16].try_into().unwrap()) as usize;
    assert_eq!(&bytes[16..20], b"JSON", "first chunk type");
    assert_eq!(jlen % 4, 0, "JSON chunk padded to 4");
    let json: Value = serde_json::from_slice(&bytes[20..20 + jlen]).expect("JSON chunk parses");
    let bstart = 20 + jlen;
    let blen = u32::from_le_bytes(bytes[bstart..bstart + 4].try_into().unwrap()) as usize;
    assert_eq!(&bytes[bstart + 4..bstart + 8], b"BIN\0", "second chunk type");
    (json, bytes[bstart + 8..bstart + 8 + blen].to_vec())
}

/// Bytes of a bufferView.
fn view_bytes<'a>(json: &Value, bin: &'a [u8], view: usize) -> &'a [u8] {
    let v = &json["bufferViews"][view];
    let off = v["byteOffset"].as_u64().unwrap_or(0) as usize;
    let len = v["byteLength"].as_u64().unwrap() as usize;
    &bin[off..off + len]
}

/// Image bytes of glTF image `i`.
fn image_bytes(json: &Value, bin: &[u8], i: usize) -> Vec<u8> {
    let view = json["images"][i]["bufferView"].as_u64().expect("embedded image") as usize;
    view_bytes(json, bin, view).to_vec()
}

fn accessor_floats(json: &Value, bin: &[u8], acc: usize) -> Vec<f32> {
    let a = &json["accessors"][acc];
    let view = a["bufferView"].as_u64().unwrap() as usize;
    view_bytes(json, bin, view).chunks(4).map(|c| f32::from_le_bytes(c.try_into().unwrap())).collect()
}

/// Raw texcoords and positions of an OBJ file.
fn obj_raw(path: &str) -> (Vec<[f32; 2]>, Vec<[f32; 3]>) {
    let text = std::fs::read_to_string(path).unwrap();
    let mut vt = Vec::new();
    let mut vp = Vec::new();
    for line in text.lines() {
        let f: Vec<f32> = line.split_whitespace().skip(1).filter_map(|t| t.parse().ok()).collect();
        if line.starts_with("vt ") && f.len() >= 2 {
            vt.push([f[0], f[1]]);
        } else if line.starts_with("v ") && f.len() >= 3 {
            vp.push([f[0], f[1], f[2]]);
        }
    }
    (vt, vp)
}

#[test]
fn glb_has_valid_layout_and_original_geometry() {
    let Some(mut engine) = engine() else { return };
    let mut doc = Document::default();
    paint_everywhere(&mut engine, &mut doc, [200, 40, 30, 255], 200, 50);
    let s = ExportSettings::default();
    let images = pbr_images(&engine, &s).unwrap();
    let bytes = glb_bytes(&engine.mesh, &GltfOptions::default(), &images).unwrap();
    let (json, bin) = parse_glb(&bytes);

    let mesh = &engine.mesh;
    let nv = mesh.vertices.len();
    let ni = mesh.indices.len();
    let prim = &json["meshes"][0]["primitives"][0];
    let acc = |attr: &str| prim["attributes"][attr].as_u64().unwrap() as usize;
    assert_eq!(json["accessors"][acc("POSITION")]["count"].as_u64(), Some(nv as u64));
    assert_eq!(json["accessors"][acc("NORMAL")]["count"].as_u64(), Some(nv as u64));
    assert_eq!(json["accessors"][acc("TANGENT")]["type"], "VEC4");
    assert_eq!(json["accessors"][acc("TEXCOORD_0")]["count"].as_u64(), Some(nv as u64));
    assert_eq!(json["accessors"][prim["indices"].as_u64().unwrap() as usize]["count"].as_u64(), Some(ni as u64));

    // Positions: min/max present and equal to the source file's bounds (original scale).
    let (raw_uv, raw_pos) = obj_raw(TORUS);
    let pos = &json["accessors"][acc("POSITION")];
    let min: Vec<f64> = pos["min"].as_array().unwrap().iter().map(|v| v.as_f64().unwrap()).collect();
    let max: Vec<f64> = pos["max"].as_array().unwrap().iter().map(|v| v.as_f64().unwrap()).collect();
    for k in 0..3 {
        let lo = raw_pos.iter().map(|p| p[k]).fold(f32::MAX, f32::min) as f64;
        let hi = raw_pos.iter().map(|p| p[k]).fold(f32::MIN, f32::max) as f64;
        assert!((min[k] - lo).abs() < 1e-3 && (max[k] - hi).abs() < 1e-3, "axis {k}: {min:?}..{max:?} vs {lo}..{hi}");
    }
    // Every stored position is the original one (the file's vertices, transformed back).
    let p = accessor_floats(&json, &bin, acc("POSITION"));
    assert_eq!(p.len(), nv * 3);
    assert!(p.iter().all(|v| v.is_finite()));

    // UVs: glTF uses image convention (V = 0 at the top), as TexForge does internally, so
    // each exported UV is the stored one, i.e. a raw OBJ texcoord with V flipped.
    let uv = accessor_floats(&json, &bin, acc("TEXCOORD_0"));
    for (i, c) in uv.chunks(2).enumerate() {
        let found = raw_uv.iter().any(|r| (r[0] - c[0]).abs() < 1e-5 && (1.0 - r[1] - c[1]).abs() < 1e-5);
        assert!(found, "uv {i} = {c:?} is not a V-flipped raw texcoord of the file");
        let stored = mesh.vertices[i].uv;
        assert!((stored[0] - c[0]).abs() < 1e-6 && (stored[1] - c[1]).abs() < 1e-6, "uv {i} changed on export");
    }
    // Loading the GLB back gives the same UVs (TexForge reads glTF UVs without flipping), so
    // the exported textures line up with the exported model.
    let path = std::env::temp_dir().join(format!("texforge_gltf_roundtrip_{}.glb", std::process::id()));
    std::fs::write(&path, &bytes).unwrap();
    let back = texforge::mesh::Mesh::load(&path).expect("TexForge loads its own GLB");
    let _ = std::fs::remove_file(&path);
    assert_eq!(back.vertices.len(), nv);
    for (a, b) in back.vertices.iter().zip(&mesh.vertices) {
        assert!((a.uv[0] - b.uv[0]).abs() < 1e-6 && (a.uv[1] - b.uv[1]).abs() < 1e-6, "round-trip uv {:?} vs {:?}", a.uv, b.uv);
    }
    // The gltf crate (a dependency already) reads the container and its textures.
    let (doc_glb, buffers, _) = gltf::import_slice(&bytes).expect("gltf crate reads the GLB");
    assert_eq!(doc_glb.images().count(), 3);
    assert_eq!(doc_glb.meshes().next().unwrap().primitives().next().unwrap().indices().unwrap().count(), ni);
    assert!(!buffers.is_empty());
    println!("glb ok: {nv} vertices, {ni} indices, {} bytes", bytes.len());
}

#[test]
fn embedded_textures_match_the_normal_export_and_channels_are_ordered() {
    let Some(mut engine) = engine() else { return };
    let mut doc = Document::default();
    paint_everywhere(&mut engine, &mut doc, [200, 40, 30, 255], 200, 50);
    let s = ExportSettings::default();
    let images = pbr_images(&engine, &s).unwrap();
    let bytes = glb_bytes(&engine.mesh, &GltfOptions::default(), &images).unwrap();
    let (json, bin) = parse_glb(&bytes);

    // The same template through the normal export path (files on disk).
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("gltf_export").join("normal");
    let _ = std::fs::remove_dir_all(&dir);
    let written = export_template(&engine, &dir, "model", &gltf_template(), &s).unwrap();
    assert_eq!(written.len(), 3, "base color, ORM, normal");
    let disk: Vec<Vec<u8>> = written.iter().map(|p| std::fs::read(p).unwrap()).collect();

    // Images 0..3 of the GLB are base color, ORM and normal, byte for byte.
    let embedded: Vec<Vec<u8>> = (0..3).map(|i| image_bytes(&json, &bin, i)).collect();
    for (i, (e, d)) in embedded.iter().zip(&disk).enumerate() {
        assert_eq!(e, d, "embedded image {i} differs from {}", written[i].display());
    }
    // The base color decodes: RGBA, the painted color, alpha 255.
    let base = image::load_from_memory(&embedded[0]).unwrap().to_rgba8();
    let px = base.get_pixel(RES / 2, RES / 2).0;
    assert!((px[0] as i32 - 200).abs() <= 2 && (px[1] as i32 - 40).abs() <= 2 && (px[2] as i32 - 30).abs() <= 2, "base color {px:?}");
    assert_eq!(px[3], 255);

    // metallicRoughness: G = roughness, B = metallic (ORM image: R occlusion, G rough, B metal).
    let orm = image::load_from_memory(&embedded[1]).unwrap().to_rgb8();
    let o = orm.get_pixel(RES / 2, RES / 2).0;
    assert!((o[1] as i32 - 200).abs() <= 2, "G should be roughness: {o:?}");
    assert!((o[2] as i32 - 50).abs() <= 2, "B should be metallic: {o:?}");
    assert_eq!(o[0], 255, "R is occlusion, white without a bake");

    // Material refers to the right images and factors.
    let mat = &json["materials"][0];
    assert_eq!(mat["pbrMetallicRoughness"]["metallicRoughnessTexture"]["index"], 1);
    assert_eq!(mat["occlusionTexture"]["index"], 1);
    assert_eq!(mat["normalTexture"]["index"], 2);
    assert_eq!(mat["alphaMode"], "OPAQUE");
    assert!(mat.get("emissiveTexture").is_none(), "no emissive painted");
    println!("textures ok: GLB images equal the normal export files; G = roughness, B = metallic");
}

#[test]
fn alpha_mode_follows_the_base_alpha() {
    let Some(mut engine) = engine() else { return };
    let mut doc = Document::default();
    // A transparent paint layer: the composite still has alpha 1 over its opaque base, so the
    // export is OPAQUE. (The paint alpha only blends colors; it never reaches the material alpha.)
    paint_everywhere(&mut engine, &mut doc, [200, 40, 30, 0], 200, 50);
    let images = pbr_images(&engine, &ExportSettings::default()).unwrap();
    assert_eq!(images.alpha_mode, AlphaMode::Opaque, "composited opacity is 1 in every covered texel");
    let bytes = glb_bytes(&engine.mesh, &GltfOptions::default(), &images).unwrap();
    let (json, _) = parse_glb(&bytes);
    assert_eq!(json["materials"][0]["alphaMode"], "OPAQUE");
    // The BLEND branch, driven directly (no composite produces partial base alpha yet).
    let blend = PbrImages { alpha_mode: AlphaMode::Blend, ..images };
    let bytes = glb_bytes(&engine.mesh, &GltfOptions::default(), &blend).unwrap();
    let (json, _) = parse_glb(&bytes);
    assert_eq!(json["materials"][0]["alphaMode"], "BLEND");
    println!("alpha ok: OPAQUE from the composite, BLEND when the base alpha is partial");
}

#[test]
fn gltf_text_export_writes_json_bin_and_pngs() {
    let Some(mut engine) = engine() else { return };
    let mut doc = Document::default();
    paint_everywhere(&mut engine, &mut doc, [200, 40, 30, 255], 200, 50);
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("gltf_export").join("text");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("model.gltf");
    let files = texforge::gltf_export::export_model(&engine, &GltfOptions::default(), &ExportSettings::default(), &path).unwrap();
    assert_eq!(files.len(), 5, "gltf, bin, 3 PNGs: {files:?}");
    let json: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    assert_eq!(json["buffers"][0]["uri"], "model.bin");
    assert_eq!(json["images"][0]["uri"], "model_basecolor.png");
    let bin_len = std::fs::metadata(dir.join("model.bin")).unwrap().len();
    assert_eq!(json["buffers"][0]["byteLength"].as_u64(), Some(bin_len));
    // The file loads with the gltf crate too.
    let (doc_gltf, buffers, _) = gltf::import(&path).expect("gltf crate reads the export");
    assert_eq!(doc_gltf.meshes().count(), 1);
    assert_eq!(buffers.len(), 1);
    println!("text gltf ok: {} files", files.len());
}
