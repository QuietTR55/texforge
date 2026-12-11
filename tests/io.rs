//! Export templates, EXR / 16-bit export, padding, per-project export settings, FBX import
//! and the export CLI.

use std::path::{Path, PathBuf};
use texforge::camera::OrbitCamera;
use texforge::document::*;
use texforge::engine::{Dab, Engine, Padding, ViewSettings};
use texforge::export::*;
use texforge::export_template::*;
use texforge::export_template::ChannelSource;
use texforge::mesh::Mesh;
use texforge::project::{load_project, save_project_with_export, MeshSource};

fn scratch_dir(name: &str) -> PathBuf {
    let d = Path::new(env!("CARGO_TARGET_TMPDIR")).join("io").join(name);
    let _ = std::fs::remove_dir_all(&d);
    d
}

/// Engine on `mesh` with one paint layer and a big stroke in the middle of the screen.
/// None if there is no GPU.
fn painted(mesh: Mesh, res: u32) -> Option<(Engine, Document, LayerId)> {
    let Ok((device, queue, _)) = texforge::headless_device() else {
        eprintln!("no GPU adapter, skipping");
        return None;
    };
    let mut engine = Engine::new(device, queue, mesh, res);
    let mut doc = Document::default();
    let layer = doc.new_layer(LayerKind::Paint);
    let id = layer.id;
    engine.add_layer(&layer);
    doc.layers.push(layer);
    doc.selected = Some(id);
    engine.composite(&doc);
    engine.render_viewport(&OrbitCamera::default(), 256, 256, &ViewSettings::default());
    let mut brush = Brush { radius: 90.0, hardness: 1.0, flow: 1.0, ..Brush::default() };
    brush.material.enabled = [true, true, true, true];
    assert!(engine.begin_stroke(id, PaintTarget::Content));
    engine.stroke_dabs(&[Dab { x: 128.0, y: 128.0, radius: 90.0, strength: 1.0, angle: 0.0 }], &brush, Tool::Paint);
    engine.end_stroke();
    engine.composite(&doc);
    Some((engine, doc, id))
}

fn torus(res: u32) -> Option<(Engine, Document, LayerId)> {
    painted(Mesh::load(Path::new("tests/fixtures/torus.obj")).unwrap(), res)
}

// ------------------------------------------------------------------------------------------
// Built-in presets are templates now: same files as the old export code

fn u8c(v: f32) -> u8 {
    (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u8
}

/// The export code from before templates existed, kept here as the reference.
fn legacy_export(engine: &Engine, dir: &Path, name: &str, s: &ExportSettings) -> Vec<PathBuf> {
    use image::{DynamicImage, ImageBuffer, Luma, Rgb, RgbImage, Rgba, RgbaImage};
    std::fs::create_dir_all(dir).unwrap();
    let n = engine.res as usize;
    let nu = n as u32;
    let (m0, m1) = engine.read_material();
    let px = |buf: &[half::f16], i: usize, c: usize| buf[i * 4 + c].to_f32();
    let each = |f: &dyn Fn(usize, usize, usize) -> [f32; 4]| -> Vec<[f32; 4]> { (0..n * n).map(|i| f(i % n, i / n, i)).collect() };
    let rgb8 = |v: Vec<[f32; 4]>| -> DynamicImage {
        RgbImage::from_fn(nu, nu, |x, y| {
            let p = v[(y * nu + x) as usize];
            Rgb([u8c(p[0]), u8c(p[1]), u8c(p[2])])
        })
        .into()
    };
    let gray8 = |v: Vec<[f32; 4]>| -> DynamicImage {
        ImageBuffer::<Luma<u8>, Vec<u8>>::from_fn(nu, nu, |x, y| Luma([u8c(v[(y * nu + x) as usize][0])])).into()
    };
    let h = |x: i64, y: i64| -> f32 {
        let x = x.clamp(0, n as i64 - 1) as usize;
        let y = y.clamp(0, n as i64 - 1) as usize;
        px(&m1, y * n + x, 2)
    };
    let k = s.normal_strength * n as f32 / 20.0;
    let mut out = Vec::new();
    for &map in &s.maps {
        let img: DynamicImage = match map {
            MapKind::BaseColor => rgb8(each(&|_, _, i| [px(&m0, i, 0), px(&m0, i, 1), px(&m0, i, 2), 1.0])),
            MapKind::Roughness => gray8(each(&|_, _, i| [px(&m1, i, 0); 4])),
            MapKind::Metallic => gray8(each(&|_, _, i| [px(&m1, i, 1); 4])),
            MapKind::Orm => rgb8(each(&|_, _, i| [1.0, px(&m1, i, 0), px(&m1, i, 1), 1.0])),
            MapKind::MetallicSmoothness => RgbaImage::from_fn(nu, nu, |x, y| {
                let i = (y * nu + x) as usize;
                let m = u8c(px(&m1, i, 1));
                Rgba([m, m, m, u8c(1.0 - px(&m1, i, 0))])
            })
            .into(),
            MapKind::Height if s.format == FileFormat::Png => ImageBuffer::<Luma<u16>, Vec<u16>>::from_fn(nu, nu, |x, y| {
                Luma([(px(&m1, (y * nu + x) as usize, 2).clamp(0.0, 1.0) * 65535.0 + 0.5) as u16])
            })
            .into(),
            MapKind::Height => gray8(each(&|_, _, i| [px(&m1, i, 2); 4])),
            MapKind::Normal => rgb8(each(&|x, y, _| {
                let (xi, yi) = (x as i64, y as i64);
                let dhdu = (h(xi + 1, yi) - h(xi - 1, yi)) * 0.5;
                let dhdv = (h(xi, yi + 1) - h(xi, yi - 1)) * 0.5;
                let mut nv = glam::Vec3::new(-k * dhdu, k * dhdv, 1.0).normalize();
                if s.directx_normal {
                    nv.y = -nv.y;
                }
                [nv.x * 0.5 + 0.5, nv.y * 0.5 + 0.5, nv.z * 0.5 + 0.5, 1.0]
            })),
        };
        let img = match s.size {
            Some(size) if size != nu => img.resize_exact(size, size, image::imageops::FilterType::Lanczos3),
            _ => img,
        };
        let suffix = match map {
            MapKind::BaseColor => "BaseColor",
            MapKind::Roughness => "Roughness",
            MapKind::Metallic => "Metallic",
            MapKind::Orm => "ORM",
            MapKind::MetallicSmoothness => "MetallicSmoothness",
            MapKind::Height => "Height",
            MapKind::Normal if s.directx_normal => "Normal_DirectX",
            MapKind::Normal => "Normal_OpenGL",
        };
        let ext = if s.format == FileFormat::Png { "png" } else { "tga" };
        let p = dir.join(format!("{name}_{suffix}.{ext}"));
        img.save(&p).unwrap();
        out.push(p);
    }
    out
}

#[test]
fn builtin_presets_match_the_old_export_byte_for_byte() {
    let Some((engine, _, _)) = torus(128) else { return };
    let mut compared = 0;
    for preset in Preset::ALL {
        for format in [FileFormat::Png, FileFormat::Tga] {
            for size in [None, Some(48)] {
                let mut s = ExportSettings { normal_strength: 3.0, format, size, ..Default::default() };
                preset.apply(&mut s);
                let new = export_textures(&engine, &scratch_dir("new"), "t", &s).unwrap();
                let old = legacy_export(&engine, &scratch_dir("old"), "t", &s);
                assert_eq!(new.len(), old.len());
                for (a, b) in new.iter().zip(&old) {
                    assert_eq!(a.file_name(), b.file_name());
                    assert_eq!(std::fs::read(a).unwrap(), std::fs::read(b).unwrap(), "{preset:?} {format:?} {size:?} {a:?}");
                    compared += 1;
                }
                // The same through the preset's built-in template.
                let mut t = preset.template();
                t.name = "x".into();
                let via = export_template(&engine, &scratch_dir("via"), "t", &t, &s).unwrap();
                for (a, b) in via.iter().zip(&old) {
                    assert_eq!(std::fs::read(a).unwrap(), std::fs::read(b).unwrap(), "template {preset:?} {a:?}");
                }
            }
        }
    }
    assert!(compared > 40);
}

#[test]
fn builtin_templates_have_the_preset_names() {
    let names: Vec<String> = builtin_templates().into_iter().map(|t| t.name).collect();
    assert_eq!(names, ["All maps", "Unreal Engine", "Unity (URP / HDRP)", "Godot", "glTF / Blender"]);
    assert!(find_template("unreal", None).unwrap().directx_normal);
    assert!(!find_template("Godot", None).unwrap().directx_normal);
    assert!(find_template("nonsense", None).is_err());
}

// ------------------------------------------------------------------------------------------
// Custom templates

#[test]
fn custom_template_packs_the_requested_channels() {
    let Some((engine, _, _)) = torus(64) else { return };
    let mut t = ExportTemplate::new("custom");
    t.pattern = "$mesh-$project-$map-$size".into();
    t.files.push(OutputFile {
        map: "Packed".into(),
        layout: Layout::Rgba,
        r: ChannelSource::new(Channel::Roughness),
        g: ChannelSource::inverted(Channel::Metallic),
        b: ChannelSource::new(Channel::Zero),
        a: ChannelSource::new(Channel::Height),
        depth: BitDepth::Auto,
    });
    t.files.push(OutputFile::rgb("N", Channel::NormalZ, Channel::BaseR, Channel::One));
    let dir = scratch_dir("custom");
    let files = export_template(&engine, &dir, "proj", &t, &ExportSettings::default()).unwrap();
    assert_eq!(files[0].file_name().unwrap(), "torus-proj-Packed-64.png");
    assert_eq!(files[1].file_name().unwrap(), "torus-proj-N-64.png");

    let (m0, m1) = engine.read_material();
    let img = image::open(&files[0]).unwrap().to_rgba8();
    let n = engine.res as usize;
    let mut checked = 0;
    for i in (0..n * n).step_by(7) {
        let p = img.get_pixel((i % n) as u32, (i / n) as u32);
        let exp = [m1[i * 4].to_f32(), 1.0 - m1[i * 4 + 1].to_f32(), 0.0, m1[i * 4 + 2].to_f32()];
        for c in 0..4 {
            assert!((p[c] as f32 / 255.0 - exp[c]).abs() < 0.005, "pixel {i} channel {c}: {} vs {}", p[c], exp[c]);
        }
        checked += 1;
    }
    assert!(checked > 100);
    let img = image::open(&files[1]).unwrap().to_rgb8();
    for i in (0..n * n).step_by(11) {
        let p = img.get_pixel((i % n) as u32, (i / n) as u32);
        // Normal Z of a unit vector, remapped to [0, 1], is at least 0.5 + 0.5 * cos(angle).
        assert!(p[0] >= 127, "normal z {}", p[0]);
        assert!((p[1] as f32 / 255.0 - m0[i * 4].to_f32()).abs() < 0.005);
        assert_eq!(p[2], 255);
    }
}

#[test]
fn pattern_tokens_expand() {
    let vars = [("project", "p".to_string()), ("mesh", "m".to_string()), ("map", "Normal_$convention".to_string()), ("convention", "DirectX".to_string())];
    assert_eq!(expand_pattern("$project_$mesh_$map", &vars), "p_m_Normal_DirectX");
    assert_eq!(expand_pattern("a/$unknown$", &vars), "a_$unknown$");
    assert_eq!(expand_pattern("", &vars), "texture");
}

#[test]
fn user_templates_save_and_load_as_json() {
    let dir = scratch_dir("templates");
    let mut t = Preset::Unity.template();
    t.name = "My Unity".into();
    t.files[0].r = ChannelSource::inverted(Channel::BaseB);
    let p = save_template_to(&dir, &t).unwrap();
    assert_eq!(p.file_name().unwrap(), "My Unity.json");
    // A template written by hand with most fields left out still loads.
    std::fs::write(
        dir.join("min.json"),
        r#"{"name":"min","files":[{"map":"M","layout":"Gray","r":{"channel":"Height"},"g":{"channel":"Zero"},"b":{"channel":"Zero"},"a":{"channel":"One"}}]}"#,
    )
    .unwrap();
    std::fs::write(dir.join("broken.json"), "{").unwrap();
    let all = load_templates_from(&dir);
    assert_eq!(all.len(), 2, "broken files are skipped");
    assert_eq!(all.iter().find(|x| x.name == "My Unity"), Some(&t));
    let min = find_template("MIN", Some(&dir)).unwrap();
    assert_eq!(min.pattern, "$project_$map");
    assert_eq!(find_template("my unity", Some(&dir)).unwrap(), t);
    assert_eq!(load_template_file(&p).unwrap(), t);
}

// ------------------------------------------------------------------------------------------
// Bit depth and EXR

#[test]
fn exr_round_trip_half_and_float() {
    let Some((engine, _, _)) = torus(64) else { return };
    let (m0, m1) = engine.read_material();
    let dir = scratch_dir("exr");
    let mut s = ExportSettings { format: FileFormat::Exr, normal_strength: 2.0, ..Default::default() };
    s.maps = vec![MapKind::BaseColor, MapKind::Height, MapKind::MetallicSmoothness, MapKind::Normal];
    s.set_depth(MapKind::Height, BitDepth::Float);
    let files = export_textures(&engine, &dir, "e", &s).unwrap();
    assert!(files.iter().all(|f| f.extension().unwrap() == "exr"));
    let n = engine.res as usize;

    let base = image::open(dir.join("e_BaseColor.exr")).unwrap().to_rgba32f();
    let height = image::open(dir.join("e_Height.exr")).unwrap().to_rgba32f();
    let ms = image::open(dir.join("e_MetallicSmoothness.exr")).unwrap().to_rgba32f();
    for i in (0..n * n).step_by(5) {
        let (x, y) = ((i % n) as u32, (i / n) as u32);
        let b = base.get_pixel(x, y).0;
        for c in 0..3 {
            // Half float files store the material's half floats exactly.
            assert_eq!(b[c], m0[i * 4 + c].to_f32(), "base color {i}/{c}");
        }
        assert_eq!(height.get_pixel(x, y).0[0], m1[i * 4 + 2].to_f32(), "height {i}");
        let m = ms.get_pixel(x, y).0;
        assert_eq!(m[0], m1[i * 4 + 1].to_f32());
        assert!((m[3] - (1.0 - m1[i * 4].to_f32())).abs() < 1e-3, "smoothness {i}");
    }
    // Unclamped, not quantized to 8 bits.
    assert!(height.pixels().any(|p| ((p.0[0] * 255.0).fract() - 0.0).abs() > 0.01));
    // The normal map has a flat-ish Z everywhere in [0.5, 1].
    let nrm = image::open(dir.join("e_Normal_OpenGL.exr")).unwrap().to_rgba32f();
    assert!(nrm.pixels().all(|p| p.0[2] >= 0.5 - 1e-3 && p.0[2] <= 1.0 + 1e-3));
}

#[test]
fn sixteen_bit_png_for_height_normal_and_packed_maps() {
    use image::DynamicImage as D;
    let Some((engine, _, _)) = torus(64) else { return };
    let dir = scratch_dir("png16");
    let mut s = ExportSettings { normal_strength: 4.0, ..Default::default() };
    s.maps = vec![MapKind::BaseColor, MapKind::Orm, MapKind::Height, MapKind::Normal, MapKind::MetallicSmoothness];
    s.set_depth(MapKind::Normal, BitDepth::Sixteen);
    s.set_depth(MapKind::Orm, BitDepth::Sixteen);
    s.set_depth(MapKind::MetallicSmoothness, BitDepth::Sixteen);
    export_textures(&engine, &dir, "d", &s).unwrap();
    assert!(matches!(image::open(dir.join("d_BaseColor.png")).unwrap(), D::ImageRgb8(_)));
    assert!(matches!(image::open(dir.join("d_Height.png")).unwrap(), D::ImageLuma16(_)));
    let n16 = image::open(dir.join("d_Normal_OpenGL.png")).unwrap();
    assert!(matches!(n16, D::ImageRgb16(_)));
    assert!(matches!(image::open(dir.join("d_MetallicSmoothness.png")).unwrap(), D::ImageRgba16(_)));
    let orm = image::open(dir.join("d_ORM.png")).unwrap().to_rgb16();
    let (_, m1) = engine.read_material();
    for i in (0..64 * 64).step_by(13) {
        let p = orm.get_pixel((i % 64) as u32, (i / 64) as u32);
        assert_eq!(p[0], 65535);
        assert!((p[1] as f32 / 65535.0 - m1[i * 4].to_f32()).abs() < 2e-5);
    }
    // The 16-bit normal map really carries more than 8 bits.
    let n16 = n16.to_rgb16();
    assert!(n16.pixels().any(|p| p[0] % 257 != 0 || p[1] % 257 != 0));
    // TGA can only do 8 bits, whatever was asked.
    s.format = FileFormat::Tga;
    export_textures(&engine, &dir, "d", &s).unwrap();
    assert!(matches!(image::open(dir.join("d_Normal_OpenGL.tga")).unwrap(), D::ImageRgb8(_)));
    // A 16 bit file keeps its depth when resized.
    s.format = FileFormat::Png;
    s.size = Some(32);
    export_textures(&engine, &dir, "r", &s).unwrap();
    assert!(matches!(image::open(dir.join("r_Normal_OpenGL.png")).unwrap(), D::ImageRgb16(_)));
}

// ------------------------------------------------------------------------------------------
// Padding

#[test]
fn padding_width_is_respected() {
    let Some((engine, _, _)) = painted(Mesh::rounded_cube(64, 0.12), 64) else { return };
    let n = engine.res as usize;
    let cov = engine.coverage_mask();
    let covered = cov.iter().filter(|c| **c).count();
    assert!(covered > 100 && covered < n * n * 9 / 10, "test mesh must leave empty space: {covered}/{}", n * n);

    // Chebyshev distance to the nearest covered texel (what an 8-connected flood fill gives).
    let dist: Vec<u32> = (0..n * n)
        .map(|i| {
            let (x, y) = ((i % n) as i32, (i / n) as i32);
            (0..n * n)
                .filter(|&j| cov[j])
                .map(|j| ((j % n) as i32 - x).abs().max(((j / n) as i32 - y).abs()) as u32)
                .min()
                .unwrap()
        })
        .collect();
    let (e0, e1) = engine.read_material();
    assert_eq!(engine.read_material_padded(Padding::ENGINE), (e0.clone(), e1.clone()), "default = what the engine bakes");
    let nonzero = |m0: &[half::f16], m1: &[half::f16], i: usize| m0[i * 4..i * 4 + 4].iter().chain(&m1[i * 4..i * 4 + 4]).any(|v| v.to_f32() != 0.0);

    let mut filled_counts = Vec::new();
    for pad in [Padding::Pixels(0), Padding::Pixels(2), Padding::Pixels(5), Padding::Pixels(30), Padding::Infinite] {
        let (m0, m1) = engine.read_material_padded(pad);
        let reach = match pad {
            Padding::Pixels(p) => p,
            Padding::Infinite => u32::MAX,
        };
        let mut filled = 0;
        for i in 0..n * n {
            if cov[i] {
                assert_eq!(m0[i * 4..i * 4 + 4], e0[i * 4..i * 4 + 4], "covered texels are untouched");
            } else if dist[i] > reach {
                assert!(!nonzero(&m0, &m1, i), "{pad:?}: texel {i} at distance {} should stay empty", dist[i]);
            } else {
                // Copied from a covered texel at exactly that distance.
                let (x, y) = ((i % n) as i32, (i / n) as i32);
                let ok = (0..n * n).any(|j| {
                    cov[j]
                        && ((j % n) as i32 - x).abs().max(((j / n) as i32 - y).abs()) as u32 == dist[i]
                        && m0[i * 4..i * 4 + 4] == e0[j * 4..j * 4 + 4]
                        && m1[i * 4..i * 4 + 4] == e1[j * 4..j * 4 + 4]
                });
                assert!(ok, "{pad:?}: texel {i} is not a copy of its nearest island texel");
                filled += 1;
            }
        }
        filled_counts.push(filled);
    }
    assert_eq!(filled_counts[0], 0);
    assert!(filled_counts.windows(2).all(|w| w[0] <= w[1]) && filled_counts[1] > 0 && filled_counts[4] > filled_counts[3].min(filled_counts[2]));
    assert_eq!(filled_counts[4], n * n - covered, "infinite padding fills the whole empty space");

    // And through the export: with no padding, texels away from the islands are black.
    let dir = scratch_dir("padding");
    let mut s = ExportSettings { padding: Padding::Pixels(0), ..Default::default() };
    s.maps = vec![MapKind::BaseColor];
    export_textures(&engine, &dir, "p", &s).unwrap();
    let none = image::open(dir.join("p_BaseColor.png")).unwrap().to_rgb8();
    s.padding = Padding::Infinite;
    export_textures(&engine, &dir, "q", &s).unwrap();
    let inf = image::open(dir.join("q_BaseColor.png")).unwrap().to_rgb8();
    assert_ne!(none.as_raw(), inf.as_raw());
}

// ------------------------------------------------------------------------------------------
// Settings in the project file

#[test]
fn export_settings_round_trip_in_the_project() {
    let Some((engine, doc, _)) = torus(64) else { return };
    let mut s = ExportSettings { format: FileFormat::Exr, size: Some(512), padding: Padding::Infinite, normal_strength: 2.5, ..Default::default() };
    s.set_depth(MapKind::Height, BitDepth::Float);
    s.pattern = "$mesh_$map".into();
    let mut t = Preset::Gltf.template();
    t.name = "mine".into();
    t.files[0].a = ChannelSource::inverted(Channel::Metallic);
    s.template = Some(t);
    let dir = scratch_dir("proj_export").join("p.tfproj");
    save_project_with_export(&dir, &engine, &doc, &MeshSource::Builtin("cube".into()), Some(&s)).unwrap();
    let loaded = load_project(&dir).unwrap();
    assert_eq!(loaded.export, Some(s));

    // Projects written without settings (and older files without the key) load fine.
    texforge::project::save_project(&dir, &engine, &doc, &MeshSource::Builtin("cube".into())).unwrap();
    assert_eq!(load_project(&dir).unwrap().export, None);
    let mut json: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(dir.join("project.json")).unwrap()).unwrap();
    json.as_object_mut().unwrap().remove("export");
    std::fs::write(dir.join("project.json"), json.to_string()).unwrap();
    assert!(load_project(&dir).unwrap().export.is_none());

    // Missing fields in saved settings fall back to the defaults.
    let partial: ExportSettings = serde_json::from_str(r#"{"format":"Tga"}"#).unwrap();
    assert_eq!(partial.format, FileFormat::Tga);
    assert_eq!(partial.padding, Padding::Pixels(12));
    assert_eq!(partial.maps, ExportSettings::default().maps);
}

// ------------------------------------------------------------------------------------------
// FBX

mod fbx_builder {
    use fbxcel::low::v7400::AttributeValue;
    use fbxcel::low::FbxVersion;
    use fbxcel::tree::v7400::{NodeId, Tree};
    use fbxcel::writer::v7400::binary::{FbxFooter, Writer};

    pub struct Fbx {
        pub tree: Tree,
        objects: NodeId,
        connections: NodeId,
    }

    impl Fbx {
        pub fn new() -> Fbx {
            let mut tree = Tree::default();
            let root = tree.root().node_id();
            let objects = tree.append_new(root, "Objects");
            let connections = tree.append_new(root, "Connections");
            Fbx { tree, objects, connections }
        }

        fn node(&mut self, parent: NodeId, name: &str, attrs: Vec<AttributeValue>) -> NodeId {
            let n = self.tree.append_new(parent, name);
            for a in attrs {
                self.tree.append_attribute(n, a);
            }
            n
        }

        pub fn z_up(&mut self) {
            let root = self.tree.root().node_id();
            let g = self.node(root, "GlobalSettings", vec![]);
            let props = self.node(g, "Properties70", vec![]);
            let p = |s: &str| AttributeValue::String(s.into());
            self.node(props, "P", vec![p("UpAxis"), p("int"), p("Integer"), p(""), AttributeValue::I32(2)]);
        }

        /// A model with local transform; `parent` 0 = scene root.
        pub fn model(&mut self, id: i64, parent: i64, t: [f64; 3], r: [f64; 3], s: [f64; 3]) {
            let m = self.node(self.objects, "Model", vec![id.into(), AttributeValue::String("M\0\x01Model".into()), AttributeValue::String("Mesh".into())]);
            let props = self.node(m, "Properties70", vec![]);
            for (name, v) in [("Lcl Translation", t), ("Lcl Rotation", r), ("Lcl Scaling", s)] {
                let p = |s: &str| AttributeValue::String(s.into());
                self.node(props, "P", vec![p(name), p(name), p(""), p("A"), v[0].into(), v[1].into(), v[2].into()]);
            }
            self.connect(id, parent);
        }

        /// A quad in the XY plane, 2 wide and 1 tall, with normals +Z and UVs by polygon vertex.
        pub fn quad(&mut self, id: i64, model: i64, with_uvs: bool) {
            let g = self.node(self.objects, "Geometry", vec![id.into(), AttributeValue::String("Q\0\x01Geometry".into()), AttributeValue::String("Mesh".into())]);
            self.node(g, "Vertices", vec![AttributeValue::ArrF64(vec![0.0, 0.0, 0.0, 2.0, 0.0, 0.0, 2.0, 1.0, 0.0, 0.0, 1.0, 0.0])]);
            self.node(g, "PolygonVertexIndex", vec![AttributeValue::ArrI32(vec![0, 1, 2, !3])]);
            let ln = self.node(g, "LayerElementNormal", vec![0i32.into()]);
            self.node(ln, "MappingInformationType", vec![AttributeValue::String("ByPolygonVertex".into())]);
            self.node(ln, "ReferenceInformationType", vec![AttributeValue::String("Direct".into())]);
            self.node(ln, "Normals", vec![AttributeValue::ArrF64([0.0, 0.0, 1.0].repeat(4))]);
            if with_uvs {
                let lu = self.node(g, "LayerElementUV", vec![0i32.into()]);
                self.node(lu, "MappingInformationType", vec![AttributeValue::String("ByPolygonVertex".into())]);
                self.node(lu, "ReferenceInformationType", vec![AttributeValue::String("IndexToDirect".into())]);
                self.node(lu, "UV", vec![AttributeValue::ArrF64(vec![0.0, 0.0, 1.0, 0.0, 1.0, 1.0, 0.0, 1.0])]);
                self.node(lu, "UVIndex", vec![AttributeValue::ArrI32(vec![0, 1, 2, 3])]);
            }
            self.connect(id, model);
        }

        fn connect(&mut self, child: i64, parent: i64) {
            self.node(self.connections, "C", vec![AttributeValue::String("OO".into()), child.into(), parent.into()]);
        }

        pub fn write(&self, path: &std::path::Path) {
            let file = std::fs::File::create(path).unwrap();
            let mut w = Writer::new(file, FbxVersion::V7_4).unwrap();
            w.write_tree(&self.tree).unwrap();
            w.finalize_and_flush(&FbxFooter::default()).unwrap();
        }
    }
}

#[test]
fn fbx_loads_triangulated_polygons_uvs_and_node_transforms() {
    let dir = scratch_dir("fbx");
    std::fs::create_dir_all(&dir).unwrap();

    // A quad scaled 2x along its Y axis under a parent rotated 90 degrees about X.
    let mut f = fbx_builder::Fbx::new();
    f.model(10, 0, [0.0, 0.0, 0.0], [90.0, 0.0, 0.0], [1.0; 3]);
    f.model(11, 10, [5.0, 0.0, 0.0], [0.0; 3], [1.0, 2.0, 1.0]);
    f.quad(20, 11, true);
    let path = dir.join("quad.fbx");
    f.write(&path);

    let m = Mesh::load(&path).unwrap();
    assert_eq!(m.name, "quad");
    assert_eq!(m.triangle_count(), 2, "the quad is triangulated");
    assert_eq!(m.vertices.len(), 4);
    let r = m.vertices.iter().map(|v| glam::Vec3::from(v.pos).length()).fold(0.0f32, f32::max);
    assert!((r - 1.0).abs() < 1e-3, "normalized to unit radius");
    // Local quad is 2 x (1 * 2 scale) in XY; the parent turns Y into Z. So: X extent 2, Z extent 2, Y flat.
    let ext = |c: usize| {
        let (lo, hi) = m.vertices.iter().fold((f32::MAX, f32::MIN), |(l, h), v| (l.min(v.pos[c]), h.max(v.pos[c])));
        hi - lo
    };
    assert!(ext(1) < 1e-4, "flat in Y after the rotation, got {}", ext(1));
    assert!((ext(0) - ext(2)).abs() < 1e-3 && ext(0) > 1.0, "extents {} {}", ext(0), ext(2));
    // Normals follow the rotation: +Z -> -Y (rotating 90 degrees about X turns +Z into -Y).
    for v in &m.vertices {
        assert!(v.normal[1] < -0.99, "normal {:?}", v.normal);
    }
    // V is flipped to the image convention, like OBJ.
    let mut uvs: Vec<[f32; 2]> = m.vertices.iter().map(|v| v.uv).collect();
    uvs.sort_by(|a, b| a.partial_cmp(b).unwrap());
    assert_eq!(uvs, [[0.0, 0.0], [0.0, 1.0], [1.0, 0.0], [1.0, 1.0]]);

    // Z-up scenes are rotated to Y up: the quad's normal +Z ends up along +Y... (z -> y).
    let mut f = fbx_builder::Fbx::new();
    f.z_up();
    f.model(10, 0, [0.0; 3], [0.0; 3], [1.0; 3]);
    f.quad(20, 10, true);
    let path = dir.join("zup.fbx");
    f.write(&path);
    let m = Mesh::load(&path).unwrap();
    assert!(m.vertices.iter().all(|v| v.normal[1] > 0.99), "normal {:?}", m.vertices[0].normal);

    // No UVs -> the UVs are generated (autouv) and the mesh flags it.
    let mut f = fbx_builder::Fbx::new();
    f.model(10, 0, [0.0; 3], [0.0; 3], [1.0; 3]);
    f.quad(20, 10, false);
    let path = dir.join("nouv.fbx");
    f.write(&path);
    let m = Mesh::load(&path).expect("FBX without UVs should load with generated UVs");
    assert!(m.uvs_generated);
    assert!(m.vertices.iter().all(|v| v.uv.iter().all(|c| (0.0..=1.0).contains(c))));

    // Not an FBX at all.
    std::fs::write(dir.join("junk.fbx"), b"nope").unwrap();
    assert!(Mesh::load(&dir.join("junk.fbx")).is_err());
}

#[test]
fn fbx_mesh_can_be_painted_and_reloaded() {
    let dir = scratch_dir("fbx_paint");
    std::fs::create_dir_all(&dir).unwrap();
    let mut f = fbx_builder::Fbx::new();
    f.model(10, 0, [0.0; 3], [0.0; 3], [1.0; 3]);
    f.quad(20, 10, true);
    f.write(&dir.join("q.fbx"));
    let Ok((device, queue, _)) = texforge::headless_device() else {
        eprintln!("no GPU adapter, skipping");
        return;
    };
    let mesh = Mesh::load(&dir.join("q.fbx")).unwrap();
    let mut engine = Engine::new(device, queue, mesh, 64);
    assert!(engine.uv_coverage() > 0.95, "the quad fills the UV square");
    // Reload: swap in the file again; layers stay, the bake is redone.
    let rev = engine.revision;
    engine.set_mesh(Mesh::load(&dir.join("q.fbx")).unwrap());
    assert!(engine.revision > rev);
    assert!(engine.uv_coverage() > 0.95);
}

// ------------------------------------------------------------------------------------------
// CLI

#[test]
fn export_cli_exports_a_project_with_a_template() {
    use texforge::export_cli;
    let Some((engine, doc, _)) = torus(64) else { return };
    let proj = scratch_dir("cli").join("hero.tfproj");
    save_project_with_export(&proj, &engine, &doc, &MeshSource::Builtin("sphere".into()), None).unwrap();
    let out = proj.parent().unwrap().join("out");
    let user = proj.parent().unwrap().join("user_templates");
    let mut mine = ExportTemplate::new("Mine");
    mine.pattern = "$project.$map".into();
    mine.files.push(OutputFile::gray("rough", Channel::Roughness));
    save_template_to(&user, &mine).unwrap();
    let a = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();

    let files = export_cli::run(&a(&[proj.to_str().unwrap(), out.to_str().unwrap(), "--template", "unity", "--format", "tga", "--size", "32", "--padding", "infinite"]), Some(&user)).unwrap();
    let names: Vec<String> = files.iter().map(|p| p.file_name().unwrap().to_string_lossy().into_owned()).collect();
    assert_eq!(names, ["hero_BaseColor.tga", "hero_MetallicSmoothness.tga", "hero_Normal_OpenGL.tga", "hero_Height.tga"]);
    assert_eq!(image::open(&files[0]).unwrap().width(), 32);

    // A user template, 16 bit.
    let files = export_cli::run(&a(&[proj.to_str().unwrap(), out.to_str().unwrap(), "--template", "mine", "--depth", "16"]), Some(&user)).unwrap();
    assert_eq!(files[0].file_name().unwrap(), "hero.rough.png");
    assert!(matches!(image::open(&files[0]).unwrap(), image::DynamicImage::ImageLuma16(_)));

    // Without options: the defaults (all maps).
    let files = export_cli::run(&a(&[proj.to_str().unwrap(), out.to_str().unwrap()]), Some(&user)).unwrap();
    assert_eq!(files.len(), ExportSettings::default().maps.len());

    let list = export_cli::run(&a(&["--list-templates"]), Some(&user)).unwrap();
    assert!(list.iter().any(|p| p.to_string_lossy() == "Unreal Engine"));
    assert!(list.iter().any(|p| p.to_string_lossy() == "Mine (user)"));

    assert!(export_cli::run(&a(&[proj.to_str().unwrap(), out.to_str().unwrap(), "--template", "nope"]), Some(&user)).is_err());
    assert!(export_cli::parse_args(&["only-one"]).is_err());
    assert!(export_cli::parse_args(&["a", "b", "--format", "bmp"]).is_err());
    assert!(export_cli::parse_args(&["a", "b", "--size"]).is_err());
    assert_eq!(export_cli::parse_args(&["a", "b", "--padding", "8"]).unwrap().padding, Some(Padding::Pixels(8)));
}
