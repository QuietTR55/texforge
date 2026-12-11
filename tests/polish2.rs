//! Polish pass 2: glTF alpha mode and emissive from the painted opacity / emissive, planar
//! rotation and spherical stretch of fill projections, the opt-in opacity in the base color
//! alpha, and the emissive intensity in EXR and 8-bit exports.

use half::f16;
use std::path::{Path, PathBuf};
use texforge::document::*;
use texforge::engine::{Engine, LayerPixels};
use texforge::export::{export_textures, ExportSettings, FileFormat, Preset};
use texforge::export_template::{Channel, Layout};
use texforge::gltf_export::{alpha_mode_of, glb_bytes, pbr_images, AlphaMode, GltfOptions};
use texforge::mesh::{Mesh, Vertex};
use serde_json::Value;

const RES: u32 = 128;
const TORUS: &str = "tests/fixtures/torus.obj";

fn engine_for(mesh: Mesh) -> Option<Engine> {
    let Ok((device, queue, _)) = texforge::headless_device() else {
        eprintln!("no GPU adapter, skipping");
        return None;
    };
    Some(Engine::new(device, queue, mesh, RES))
}

fn torus_engine() -> Option<Engine> {
    engine_for(Mesh::load(Path::new(TORUS)).unwrap())
}

fn scratch(name: &str) -> PathBuf {
    let d = Path::new(env!("CARGO_TARGET_TMPDIR")).join(name);
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// Paints one paint layer over the whole texture: color, roughness/metallic, emissive rgb
/// (8-bit) and the opacity per texel (`o`, 8-bit). Coverage is full. The first call makes the
/// layer; later calls overwrite its pixels.
fn paint_layer(engine: &mut Engine, doc: &mut Document, o: impl Fn(usize) -> u8, e: [u8; 3]) {
    let n = (RES * RES) as usize;
    let a: Vec<u8> = (0..n).flat_map(|_| [200u8, 40, 30, 255]).collect();
    let b: Vec<u8> = (0..n).flat_map(|_| [128u8, 0, 255, 255]).collect();
    let h: Vec<u8> = bytemuck::cast_slice(&vec![f16::from_f32(0.5); n * 2]).to_vec();
    let em: Vec<u8> = (0..n).flat_map(|_| [e[0], e[1], e[2], 255]).collect();
    let op: Vec<u8> = (0..n).flat_map(|i| [o(i), 255]).collect();
    if doc.layers.is_empty() {
        let layer = doc.new_layer(LayerKind::Paint);
        engine.add_layer(&layer);
        doc.selected = Some(layer.id);
        doc.layers.push(layer);
    }
    let id = doc.layers[0].id;
    engine.write_layer(id, &LayerPixels { size: RES, a, b, h, mask: vec![255; n], e: em, o: op, ..Default::default() });
    engine.composite(doc);
}

/// Parsed GLB: (JSON, BIN chunk).
fn parse_glb(bytes: &[u8]) -> (Value, Vec<u8>) {
    assert_eq!(&bytes[0..4], b"glTF", "magic");
    let jlen = u32::from_le_bytes(bytes[12..16].try_into().unwrap()) as usize;
    let json: Value = serde_json::from_slice(&bytes[20..20 + jlen]).expect("JSON chunk parses");
    let bstart = 20 + jlen;
    let blen = u32::from_le_bytes(bytes[bstart..bstart + 4].try_into().unwrap()) as usize;
    (json, bytes[bstart + 8..bstart + 8 + blen].to_vec())
}

/// Decoded PNG of glTF image `i`, embedded in the BIN chunk.
fn gltf_image(json: &Value, bin: &[u8], i: usize) -> image::RgbaImage {
    let v = &json["bufferViews"][json["images"][i]["bufferView"].as_u64().unwrap() as usize];
    let off = v["byteOffset"].as_u64().unwrap_or(0) as usize;
    let len = v["byteLength"].as_u64().unwrap() as usize;
    image::load_from_memory(&bin[off..off + len]).unwrap().to_rgba8()
}

#[test]
fn alpha_mode_thresholds() {
    // Pure: no GPU needed.
    assert_eq!(alpha_mode_of(&[1.0, 0.999, 1.0]), AlphaMode::Opaque);
    assert_eq!(alpha_mode_of(&[0.0, 1.0, 0.995, 0.004]), AlphaMode::Mask, "hard cutout (0 or 1, with 0.004 and 0.995 inside the limits)");
    assert_eq!(alpha_mode_of(&[0.0, 0.5]), AlphaMode::Blend);
    assert_eq!(alpha_mode_of(&[0.98, 1.0]), AlphaMode::Blend, "0.98 is neither opaque nor a cutout");
    println!("alpha mode thresholds ok");
}

#[test]
fn glb_alpha_is_the_painted_opacity_as_mask_or_blend() {
    let Some(mut engine) = torus_engine() else { return };
    let mut doc = Document::default();

    // A checkerboard of fully opaque and fully transparent texels: a cutout, so MASK.
    paint_layer(&mut engine, &mut doc, |i| if (i % RES as usize + i / RES as usize).is_multiple_of(2) { 255 } else { 0 }, [0, 0, 0]);
    let images = pbr_images(&engine, &ExportSettings::default()).unwrap();
    assert_eq!(images.alpha_mode, AlphaMode::Mask);
    let (json, bin) = parse_glb(&glb_bytes(&engine.mesh, &GltfOptions::default(), &images).unwrap());
    assert_eq!(json["materials"][0]["alphaMode"], "MASK");
    assert_eq!(json["materials"][0]["alphaCutoff"], 0.5);
    let base = gltf_image(&json, &bin, 0);
    let has = |v: u8| base.pixels().any(|p| p[3] == v);
    assert!(has(0) && has(255), "the base color alpha carries both the transparent and the opaque texels");
    assert!(base.pixels().all(|p| p[3] == 0 || p[3] == 255), "a cutout has no partial alpha");

    // Half opacity everywhere: BLEND, with the partial alpha written.
    paint_layer(&mut engine, &mut doc, |_| 128, [0, 0, 0]);
    let images = pbr_images(&engine, &ExportSettings::default()).unwrap();
    assert_eq!(images.alpha_mode, AlphaMode::Blend);
    let (json, bin) = parse_glb(&glb_bytes(&engine.mesh, &GltfOptions::default(), &images).unwrap());
    assert_eq!(json["materials"][0]["alphaMode"], "BLEND");
    assert!(json["materials"][0].get("alphaCutoff").is_none(), "no cutoff for BLEND");
    let base = gltf_image(&json, &bin, 0);
    let a = base.get_pixel(RES / 2, RES / 2)[3];
    assert!((a as i32 - 128).abs() <= 2, "center alpha is the painted 0.5: {a}");
    println!("glb alpha ok: MASK for a cutout (alpha 0 and 255 present), BLEND at 0.5 (alpha {a})");
}

#[test]
fn emissive_is_written_when_painted_and_the_intensity_uses_the_strength_extension() {
    let Some(mut engine) = torus_engine() else { return };
    let mut doc = Document::default();
    paint_layer(&mut engine, &mut doc, |_| 255, [255, 128, 0]);

    let images = pbr_images(&engine, &ExportSettings::default()).unwrap();
    assert!(images.emissive.is_some(), "painted emissive gives an emissive image");
    let (json, bin) = parse_glb(&glb_bytes(&engine.mesh, &GltfOptions::default(), &images).unwrap());
    let mat = &json["materials"][0];
    assert_eq!(mat["emissiveTexture"]["index"], 3);
    assert_eq!(mat["emissiveFactor"], serde_json::json!([1.0, 1.0, 1.0]));
    assert!(mat.get("extensions").is_none(), "no strength extension at intensity 1");
    assert!(json.get("extensionsUsed").is_none());
    let em = gltf_image(&json, &bin, 3);
    let c = em.get_pixel(RES / 2, RES / 2).0;
    assert!(c[0] >= 253 && (c[1] as i32 - 128).abs() <= 2 && c[2] <= 2, "emissive texel is the painted glow: {c:?}");

    // Intensity 2.5: the factor stays 1 and the strength extension carries the multiplier.
    let s = ExportSettings { emissive_intensity: 2.5, ..Default::default() };
    let images = pbr_images(&engine, &s).unwrap();
    let (json, _) = parse_glb(&glb_bytes(&engine.mesh, &GltfOptions::default(), &images).unwrap());
    let mat = &json["materials"][0];
    assert_eq!(mat["extensions"]["KHR_materials_emissive_strength"]["emissiveStrength"], 2.5);
    assert_eq!(json["extensionsUsed"][0], "KHR_materials_emissive_strength");
    println!("emissive ok: texture 3 holds the painted glow ({c:?}); strength 2.5 in the extension");
}

/// A flat quad in the z = 0 plane over [-1, 1]², UV = (x, y) remapped to [0, 1]².
fn flat_quad() -> Mesh {
    let corners = [(-1.0f32, -1.0f32), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)];
    let vertices = corners
        .iter()
        .map(|&(x, y)| Vertex {
            pos: [x, y, 0.0],
            normal: [0.0, 0.0, 1.0],
            uv: [(x + 1.0) * 0.5, (y + 1.0) * 0.5],
            tangent: [1.0, 0.0, 0.0, 1.0],
            color: [0.0; 3],
            curvature: 0.5,
        })
        .collect();
    Mesh::new("quad", vertices, vec![0, 1, 2, 0, 2, 3])
}

/// A size×size image with red = x / size and green = y / size.
fn gradient_png(dir: &Path, size: u32) -> PathBuf {
    let k = 256 / size;
    let img = image::RgbaImage::from_fn(size, size, |x, y| image::Rgba([(x * k) as u8, (y * k) as u8, 0, 255]));
    let p = dir.join("grad.png");
    img.save(&p).unwrap();
    p
}

/// One fill layer with the image as its color, configured by `f` and composited. The layer is
/// made on the first call; later calls change its sources in place (the same layer id).
fn fill_with(engine: &mut Engine, doc: &mut Document, img: ImageId, f: impl FnOnce(&mut FillSources)) {
    if doc.layers.is_empty() {
        let fill = doc.new_layer(LayerKind::Fill);
        engine.add_layer(&fill);
        doc.layers.push(fill);
    }
    let fill = &mut doc.layers[0];
    fill.sources.channels[0].kind = SourceKind::Image;
    fill.sources.channels[0].image = Some(img);
    f(&mut fill.sources);
    engine.composite(doc);
}

#[test]
fn planar_rotation_turns_the_image_by_ninety_degrees() {
    let Some(mut engine) = engine_for(flat_quad()) else { return };
    let dir = scratch("polish2_planar");
    let img = engine.import_image_file(&gradient_png(&dir, 64)).unwrap();
    let mut doc = Document::default();

    // Planar along Z: the image's u runs along the quad's x, v along y. Rotation 0 is the
    // identity: red = x, green = y.
    let planar = |s: &mut FillSources, deg: f32| {
        s.projection = Projection::Planar;
        s.axis = ProjAxis::Z;
        s.triplanar_scale = 0.5;
        s.offset = [0.5, 0.5];
        s.rotation = deg;
    };
    fill_with(&mut engine, &mut doc, img, |s| planar(s, 0.0));
    let mut err0 = 0.0f32;
    for i in 0..16 {
        for j in 0..16 {
            let uv = [0.1 + 0.8 * i as f32 / 15.0, 0.1 + 0.8 * j as f32 / 15.0];
            let (c, _, _, _) = engine.sample_material(uv);
            err0 = err0.max((c[0] - uv[0]).abs()).max((c[1] - uv[1]).abs());
        }
    }
    assert!(err0 < 0.04, "rotation 0 maps red = x, green = y (error {err0})");

    // Rotation 90 about the image middle: red = 1 - y, green = x.
    fill_with(&mut engine, &mut doc, img, |s| planar(s, 90.0));
    let mut err90 = 0.0f32;
    for i in 0..16 {
        for j in 0..16 {
            let uv = [0.1 + 0.8 * i as f32 / 15.0, 0.1 + 0.8 * j as f32 / 15.0];
            let (c, _, _, _) = engine.sample_material(uv);
            err90 = err90.max((c[0] - (1.0 - uv[1])).abs()).max((c[1] - uv[0]).abs());
        }
    }
    assert!(err90 < 0.04, "rotation 90 maps red = 1 - y, green = x (error {err90})");
    println!("planar rotation ok: 0 deg error {err0:.4}, 90 deg error {err90:.4}");
}

#[test]
fn spherical_stretch_changes_the_mapping() {
    let Some(mut engine) = torus_engine() else { return };
    let dir = scratch("polish2_spherical");
    let img = engine.import_image_file(&gradient_png(&dir, 64)).unwrap();
    let mut doc = Document::default();
    let spherical = |s: &mut FillSources, stretch: [f32; 3]| {
        s.projection = Projection::Spherical;
        s.axis = ProjAxis::Y;
        s.stretch = stretch;
    };
    let sample = |engine: &Engine| -> Vec<[f32; 3]> {
        let mut out = Vec::new();
        for i in 0..24 {
            for j in 0..24 {
                let uv = [0.1 + 0.8 * (i as f32 + 0.5) / 24.0, 0.1 + 0.8 * (j as f32 + 0.5) / 24.0];
                out.push(engine.sample_material(uv).0);
            }
        }
        out
    };
    fill_with(&mut engine, &mut doc, img, |s| spherical(s, [1.0; 3]));
    let plain = sample(&engine);
    fill_with(&mut engine, &mut doc, img, |s| spherical(s, [1.0, 1.0, 2.0]));
    let stretched = sample(&engine);
    let differ = plain.iter().zip(&stretched).filter(|(a, b)| (a[0] - b[0]).abs() > 0.05 || (a[1] - b[1]).abs() > 0.05).count();
    assert!(differ > plain.len() / 10, "a z stretch of 2 moves most longitudes: {differ} of {} differ", plain.len());
    // A unit stretch is the default mapping again.
    fill_with(&mut engine, &mut doc, img, |s| spherical(s, [1.0; 3]));
    assert_eq!(sample(&engine), plain, "unit stretch reproduces the default");
    println!("spherical stretch ok: {differ} of {} samples move with a z stretch of 2", plain.len());
}

#[test]
fn opacity_in_base_alpha_is_opt_in() {
    let Some(mut engine) = torus_engine() else { return };
    let mut doc = Document::default();
    paint_layer(&mut engine, &mut doc, |_| 128, [0, 0, 0]);
    let dir = scratch("polish2_alpha_opt");

    // Off (the default): the Unity base color stays RGB and no file reads the opacity.
    let mut off = ExportSettings::default();
    Preset::Unity.apply(&mut off);
    assert!(!off.opacity_in_base_alpha);
    let t = off.active_template();
    assert!(t.files.iter().all(|f| f.sources().iter().all(|c| c.channel != Channel::Opacity)));
    let base = t.files.iter().find(|f| f.r.channel == Channel::BaseR).expect("a base color file");
    assert_eq!(base.layout, Layout::Rgb, "base color is RGB by default");
    let files = export_textures(&engine, &dir.join("off"), "p", &off).unwrap();
    let base_png = image::open(files.iter().find(|p| p.ends_with("p_BaseColor.png")).unwrap()).unwrap();
    assert!(!base_png.color().has_alpha(), "no alpha in the default base color file");

    // On: the base color file is RGBA and its alpha is the opacity.
    let mut on = off.clone();
    on.opacity_in_base_alpha = true;
    let t = on.active_template();
    let base = t.files.iter().find(|f| f.r.channel == Channel::BaseR).unwrap();
    assert_eq!(base.layout, Layout::Rgba);
    assert_eq!(base.a.channel, Channel::Opacity);
    let files = export_textures(&engine, &dir.join("on"), "p", &on).unwrap();
    let base_png = image::open(files.iter().find(|p| p.ends_with("p_BaseColor.png")).unwrap()).unwrap().to_rgba8();
    let a = base_png.get_pixel(RES / 2, RES / 2)[3];
    assert!((a as i32 - 128).abs() <= 2, "base color alpha is the opacity 0.5: {a}");
    println!("opacity in base alpha ok: off = RGB, on = RGBA with alpha {a}");
}

#[test]
fn emissive_intensity_scales_exr_and_clamps_8_bit() {
    let Some(mut engine) = torus_engine() else { return };
    let mut doc = Document::default();
    // 64/255 of emission: x4 is just above 1 (an HDR value the EXR keeps).
    paint_layer(&mut engine, &mut doc, |_| 255, [64, 64, 64]);
    let dir = scratch("polish2_emissive");

    let exr = ExportSettings { format: FileFormat::Exr, emissive_intensity: 4.0, ..Default::default() };
    let files = export_textures(&engine, &dir.join("exr4"), "e", &exr).unwrap();
    let em = files.iter().find(|p| p.ends_with("e_Emissive.exr")).expect("an Emissive EXR");
    let v = image::open(em).unwrap().to_rgba32f().get_pixel(RES / 2, RES / 2).0[0];
    let want = 64.0 / 255.0 * 4.0;
    assert!((v - want).abs() < 0.01, "EXR keeps the scaled value above 1: {v} vs {want}");

    let exr1 = ExportSettings { format: FileFormat::Exr, ..Default::default() };
    let files = export_textures(&engine, &dir.join("exr1"), "e", &exr1).unwrap();
    let em = files.iter().find(|p| p.ends_with("e_Emissive.exr")).unwrap();
    let v1 = image::open(em).unwrap().to_rgba32f().get_pixel(RES / 2, RES / 2).0[0];
    assert!((v1 - 64.0 / 255.0).abs() < 0.01, "intensity 1 is the painted value: {v1}");

    // 8-bit PNG clamps the scaled value to 1.
    let png = ExportSettings { emissive_intensity: 4.0, ..Default::default() };
    let files = export_textures(&engine, &dir.join("png4"), "e", &png).unwrap();
    let em = files.iter().find(|p| p.ends_with("e_Emissive.png")).unwrap();
    let c = image::open(em).unwrap().to_rgb8().get_pixel(RES / 2, RES / 2).0;
    assert_eq!(c, [255, 255, 255], "PNG clamps 4 x 0.25 to 1");
    println!("emissive intensity ok: EXR {v:.3} (painted x4), PNG clamps to {c:?}");
}
