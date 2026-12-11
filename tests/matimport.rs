//! Texture set import: file name matching, grouping, the channel plan, and the GPU result of
//! a packed map (channel select in the fill resolve pass).
use std::path::{Path, PathBuf};
use texforge::camera::OrbitCamera;
use texforge::document::*;
use texforge::engine::{Engine, ViewSettings};
use texforge::mesh::Mesh;
use texforge::texset_import::{classify, group_sets, plan, Role};

fn role_of(name: &str) -> Option<(String, Role)> {
    classify(name)
}

#[test]
fn matches_realistic_file_names() {
    let cases: &[(&str, &str, Role)] = &[
        // Substance
        ("rust_BaseColor.png", "rust", Role::Color),
        ("rust_basecolor.png", "rust", Role::Color),
        ("rust_Roughness.png", "rust", Role::Roughness),
        ("rust_Metallic.png", "rust", Role::Metallic),
        ("rust_Normal.png", "rust", Role::Normal),
        ("rust_Height.png", "rust", Role::Height),
        ("rust_AmbientOcclusion.png", "rust", Role::Ao),
        ("rust_Emissive.png", "rust", Role::Emissive),
        ("rust_Opacity.png", "rust", Role::Opacity),
        // Quixel / Megascans
        ("Bark_Albedo.jpg", "Bark", Role::Color),
        ("Bark_Roughness.jpg", "Bark", Role::Roughness),
        ("Bark_Normal.jpg", "Bark", Role::Normal),
        ("Bark_Displacement.jpg", "Bark", Role::Height),
        ("Bark_AO.jpg", "Bark", Role::Ao),
        ("Bark_Specular.jpg", "Bark", Role::Specular),
        // Poly Haven
        ("rock_diff_2k.jpg", "rock", Role::Color),
        ("rock_rough_2k.jpg", "rock", Role::Roughness),
        ("rock_nor_gl_2k.exr", "rock", Role::Normal),
        ("rock_disp_2k.png", "rock", Role::Height),
        ("rock_arm_2k.jpg", "rock", Role::Orm),
        // CC0 Textures
        ("Tiles074_Color.jpg", "Tiles074", Role::Color),
        ("Tiles074_Roughness.jpg", "Tiles074", Role::Roughness),
        ("Tiles074_NormalGL.jpg", "Tiles074", Role::Normal),
        ("Tiles074_NormalDX.jpg", "Tiles074", Role::Normal),
        ("Tiles074_Gloss.png", "Tiles074", Role::Gloss),
        // Packed
        ("wood_ORM.png", "wood", Role::Orm),
        ("wood_MRA.png", "wood", Role::Mra),
        // Longer set names and case
        ("old_rust_BaseColor.png", "old_rust", Role::Color),
        ("ROCK_DIFF.PNG", "ROCK", Role::Color),
        ("rust_normal_gl.png", "rust", Role::Normal),
    ];
    for (file, set, role) in cases {
        assert_eq!(role_of(file), Some((set.to_string(), *role)), "{file}");
    }
}

#[test]
fn ignores_names_that_are_not_maps() {
    for file in ["rust_mesh.obj", "rust.png", "readme.txt", "BaseColor_notes.txt", "rust_1001.png"] {
        assert_eq!(role_of(file), None, "{file}");
    }
    // A bare map name has an empty set name.
    assert_eq!(role_of("BaseColor.png"), Some((String::new(), Role::Color)));
}

#[test]
fn groups_two_sets_in_one_folder() {
    let files: Vec<PathBuf> = ["rust_BaseColor.png", "rust_Roughness.png", "rust_Normal.png", "Bark_Albedo.jpg", "Bark_AO.jpg", "Bark_rough.jpg", "notes.txt", "rust_rough.png"]
        .iter()
        .map(PathBuf::from)
        .collect();
    let sets = group_sets(&files);
    assert_eq!(sets.len(), 2, "two sets: {sets:?}");
    assert_eq!(sets[0].name, "Bark");
    assert_eq!(sets[0].maps.len(), 3);
    assert_eq!(sets[1].name, "rust");
    assert_eq!(sets[1].maps.get(&Role::Roughness), Some(&PathBuf::from("rust_Roughness.png")));
    // A second roughness map is kept aside, not used.
    assert_eq!(sets[1].extra, vec![PathBuf::from("rust_rough.png")]);
    assert_eq!(plan(&sets[1]).roughness.unwrap().path, PathBuf::from("rust_Roughness.png"));
    assert!(plan(&sets[1]).notes.iter().any(|n| n.contains("extra")));
}

#[test]
fn plan_reads_packed_channels_and_gloss() {
    let set = |files: &[&str]| group_sets(&files.iter().map(PathBuf::from).collect::<Vec<_>>()).remove(0);
    // ORM: roughness = G (2), metallic = B (3); occlusion is noted, not applied.
    let p = plan(&set(&["wood_BaseColor.png", "wood_ORM.png"]));
    assert_eq!(p.roughness.as_ref().map(|m| (m.channel, m.invert)), Some((2, false)));
    assert_eq!(p.metallic.as_ref().map(|m| m.channel), Some(3));
    assert!(p.notes.iter().any(|n| n.contains("ambient occlusion")));
    // MRA: metallic = R (1), roughness = G (2).
    let p = plan(&set(&["wood_MRA.png"]));
    assert_eq!(p.roughness.as_ref().map(|m| m.channel), Some(2));
    assert_eq!(p.metallic.as_ref().map(|m| m.channel), Some(1));
    // Gloss becomes an inverted roughness.
    let p = plan(&set(&["tile_Gloss.png"]));
    assert_eq!(p.roughness.as_ref().map(|m| (m.channel, m.invert)), Some((0, true)));
    // A standalone roughness map wins over packed roughness; the normal map is used (OpenGL).
    let p = plan(&set(&["wood_Roughness.png", "wood_ORM.png", "wood_Normal.png"]));
    assert_eq!(p.roughness.as_ref().map(|m| (m.channel, m.path.file_name().unwrap().to_owned())), Some((0, "wood_Roughness.png".into())));
    assert_eq!(p.normal.as_ref().map(|m| m.invert), Some(false), "an OpenGL normal map is used as is");
    // DirectX normal maps are flagged so their green is flipped.
    for dx in ["brick_NormalDX.png", "brick_nor_dx_2k.png", "brick_normal-dx.png"] {
        let p = plan(&set(&[dx]));
        assert_eq!(p.normal.as_ref().map(|m| m.invert), Some(true), "{dx} is a DirectX normal map");
    }
    for gl in ["brick_NormalGL.png", "brick_nor_gl_2k.png", "brick_nrm.png"] {
        let p = plan(&set(&[gl]));
        assert_eq!(p.normal.as_ref().map(|m| m.invert), Some(false), "{gl} is an OpenGL normal map");
    }
    assert_eq!(p.metallic.as_ref().map(|m| m.channel), Some(3), "metallic still from the packed map");
}

/// Engine on the torus with a composite done, so `sample_material` reads a real result.
fn setup() -> Option<(Engine, Document)> {
    let Ok((device, queue, _)) = texforge::headless_device() else {
        eprintln!("no GPU adapter, skipping");
        return None;
    };
    let mesh = Mesh::load(Path::new("tests/fixtures/torus.obj")).unwrap();
    let mut engine = Engine::new(device, queue, mesh, 256);
    let doc = Document::default();
    engine.composite(&doc);
    engine.render_viewport(&OrbitCamera::default(), 256, 256, &ViewSettings::default());
    Some((engine, doc))
}

#[test]
fn imported_set_drives_fill_channels_from_files() {
    let Some((mut engine, mut doc)) = setup() else { return };
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("matimport").join("wood");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    // Flat red base color, and an ORM whose R, G, B are distinct: R = occlusion (unused),
    // G = roughness 0.4, B = metallic 0.8. Luminance would give neither value.
    let save = |name: &str, px: [u8; 4]| {
        image::RgbaImage::from_pixel(8, 8, image::Rgba(px)).save(dir.join(name)).unwrap();
    };
    save("wood_BaseColor.png", [255, 0, 0, 255]);
    save("wood_ORM.png", [255, 102, 204, 255]);
    let files: Vec<PathBuf> = std::fs::read_dir(&dir).unwrap().map(|e| e.unwrap().path()).collect();
    let sets = group_sets(&files);
    assert_eq!(sets.len(), 1, "one set in the folder");
    let p = plan(&sets[0]);

    let mut layer = doc.new_layer(LayerKind::Fill);
    layer.name = sets[0].name.clone();
    engine.bind_texture_set(&mut layer, &p).expect("images load");
    assert!(layer.sources.is_textured());
    assert_eq!(layer.sources.image_ids().len(), 2, "the base color and the ORM are two images");
    let fid = layer.id;
    engine.add_layer(&layer);
    doc.layers.push(layer);
    doc.selected = Some(fid);
    engine.composite(&doc);

    let (color, rough, metal, _height) = engine.sample_material([0.5, 0.5]);
    assert!(color[0] > 0.95 && color[1] < 0.05 && color[2] < 0.05, "base color is red: {color:?}");
    assert!((rough - 102.0 / 255.0).abs() < 0.03, "roughness is the G channel of the ORM: {rough}");
    assert!((metal - 204.0 / 255.0).abs() < 0.03, "metallic is the B channel of the ORM: {metal}");
    println!("matimport: color {color:?} roughness {rough:.3} metallic {metal:.3}");
}
