//! Color ID maps (`idmap.rs`, `engine/idmask.rs`) and the color selection generator.

use std::path::{Path, PathBuf};
use texforge::document::*;
use texforge::engine::Engine;
use texforge::idmap::{self, id_color, texel_id, IdSource};
use texforge::mesh::{Mesh, Vertex};
use texforge::project::{load_project, save_project, MeshSource};

const RES: u32 = 128;

fn quad(vertices: &mut Vec<Vertex>, indices: &mut Vec<u32>, pos: [[f32; 3]; 4], normal: [f32; 3], uv_min: [f32; 2], uv_max: [f32; 2]) {
    let base = vertices.len() as u32;
    let uvs = [[uv_min[0], uv_min[1]], [uv_max[0], uv_min[1]], [uv_max[0], uv_max[1]], [uv_min[0], uv_max[1]]];
    for k in 0..4 {
        vertices.push(Vertex { pos: pos[k], normal, uv: uvs[k], ..Default::default() });
    }
    indices.extend_from_slice(&[base, base + 1, base + 2, base, base + 2, base + 3]);
}

/// Part A: UV [0, 0.25]² (texels 0..32). Part B: UV [0.5, 0.75]² (texels 64..96). Disconnected.
fn two_parts() -> Mesh {
    let (mut v, mut i) = (Vec::new(), Vec::new());
    quad(&mut v, &mut i, [[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [1.0, 1.0, 0.0], [0.0, 1.0, 0.0]], [0.0, 0.0, 1.0], [0.0, 0.0], [0.25, 0.25]);
    quad(&mut v, &mut i, [[2.0, 0.0, 0.0], [3.0, 0.0, 0.0], [3.0, 1.0, 0.0], [2.0, 1.0, 0.0]], [0.0, 0.0, 1.0], [0.5, 0.5], [0.75, 0.75]);
    let mut m = Mesh::new("two parts", v, i);
    m.finalize();
    m
}

fn scratch_dir(name: &str) -> PathBuf {
    let d = Path::new(env!("CARGO_TARGET_TMPDIR")).join("idmask").join(name);
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

#[test]
fn mesh_parts_give_each_part_its_own_color_and_dilate_into_the_gaps() {
    let px = idmap::generate(&two_parts(), IdSource::MeshParts, RES).unwrap();
    let a = texel_id(&px, RES, 10, 10).expect("part A is covered");
    let b = texel_id(&px, RES, 80, 80).expect("part B is covered");
    assert_eq!(a, id_color(0));
    assert_eq!(b, id_color(1));
    assert_ne!(a, b);
    // Six texels past A's right edge (texels 0..=31) get A's color; the seventh does not.
    assert_eq!(texel_id(&px, RES, 37, 10), Some(a));
    assert_eq!(texel_id(&px, RES, 38, 10), None);
    // Empty space far from both parts stays empty.
    assert_eq!(texel_id(&px, RES, 127, 0), None);
}

#[test]
fn id_colors_are_distinct_for_neighbouring_ids() {
    let colors: Vec<[u8; 3]> = (0..16).map(id_color).collect();
    for i in 0..colors.len() {
        for j in i + 1..colors.len() {
            assert_ne!(colors[i], colors[j], "ids {i} and {j} share a color");
        }
    }
}

#[test]
fn materials_source_reads_obj_usemtl_groups() {
    let m = Mesh::load(Path::new("tests/fixtures/two_materials.obj")).unwrap();
    assert_eq!(m.face_material.len(), m.triangle_count());
    assert_eq!(m.face_material[0], m.face_material[1]);
    assert_eq!(m.face_material[2], m.face_material[3]);
    assert_ne!(m.face_material[0], m.face_material[2]);
    let px = idmap::generate(&m, IdSource::Materials, RES).unwrap();
    // The loader flips V, so the first material's quad is at the bottom-left of the texture
    // and the second at the top-right.
    let first = texel_id(&px, RES, 16, 112).expect("first material covered");
    let second = texel_id(&px, RES, 112, 16).expect("second material covered");
    assert_ne!(first, second);
}

#[test]
fn obj_without_usemtl_has_one_material() {
    let m = Mesh::load(Path::new("tests/fixtures/torus.obj")).unwrap();
    assert!(m.face_material.iter().all(|&f| f == 0) || m.face_material.is_empty());
}

fn setup(mesh: Mesh, src: IdSource) -> Option<(Engine, Document, LayerId)> {
    let Ok((device, queue, _)) = texforge::headless_device() else {
        eprintln!("no GPU adapter, skipping");
        return None;
    };
    let mut engine = Engine::new(device, queue, mesh, RES);
    engine.set_id_source(src);
    let mut doc = Document::default();
    let mut layer = doc.new_layer(LayerKind::Fill);
    layer.fill.color = [1.0, 0.0, 0.0];
    layer.generator.mode = MaskGenerator::ColorSelect;
    let id = layer.id;
    engine.add_layer(&layer);
    doc.layers.push(layer);
    doc.selected = Some(id);
    Some((engine, doc, id))
}

fn set_selection(doc: &mut Document, id: LayerId, colors: &[[u8; 3]], tolerance: f32) {
    let l = doc.layers.iter_mut().find(|l| l.id == id).unwrap();
    l.color_select.colors = colors.iter().map(|c| c.map(|v| v as f32 / 255.0)).collect();
    l.color_select.tolerance = tolerance;
}

/// Whether the composited material at texel (x, y) shows the red fill layer. The layer
/// below it is an opaque mid-gray, so an unselected texel reads gray, not transparent.
fn is_red(engine: &Engine, x: u32, y: u32) -> bool {
    let (mat0, _) = engine.read_material();
    let k = ((y * RES + x) * 4) as usize;
    mat0[k].to_f32() > 0.9 && mat0[k + 1].to_f32() < 0.1
}

#[test]
fn color_select_fills_only_the_selected_part() {
    let Some((mut engine, mut doc, id)) = setup(two_parts(), IdSource::MeshParts) else { return };
    set_selection(&mut doc, id, &[id_color(0)], 0.1);
    engine.composite(&doc);
    // Part A (texel 10,10) is red; part B (80,80) keeps the gray layer below.
    assert!(is_red(&engine, 10, 10), "part A should be red");
    assert!(!is_red(&engine, 80, 80), "part B must not be selected");
}

#[test]
fn zero_tolerance_selects_nothing_for_a_different_color() {
    let Some((mut engine, mut doc, id)) = setup(two_parts(), IdSource::MeshParts) else { return };
    set_selection(&mut doc, id, &[id_color(1)], 0.0);
    engine.composite(&doc);
    assert!(!is_red(&engine, 10, 10), "part A must not be selected by part B's color");
    set_selection(&mut doc, id, &[id_color(0)], 0.0);
    engine.composite(&doc);
    assert!(is_red(&engine, 10, 10), "exact color must select at zero tolerance");
}

#[test]
fn id_at_uv_returns_the_color_under_the_point() {
    let Some((mut engine, _, _)) = setup(two_parts(), IdSource::MeshParts) else { return };
    assert_eq!(engine.id_at_uv([0.1, 0.1]), Some(id_color(0)));
    assert_eq!(engine.id_at_uv([0.6, 0.6]), Some(id_color(1)));
    assert_eq!(engine.id_at_uv([0.9, 0.1]), None);
    assert_eq!(engine.read_id_map().len(), (RES * RES) as usize);
    engine.set_id_source(IdSource::None);
    assert_eq!(engine.id_at_uv([0.1, 0.1]), None);
}

#[test]
fn id_source_and_color_select_survive_a_project_round_trip() {
    let Some((mut engine, mut doc, id)) = setup(two_parts(), IdSource::Image) else { return };
    // A 128x128 ID image: left half red, right half blue.
    let dir = scratch_dir("roundtrip");
    let png = dir.join("ids.png");
    let mut img = image::RgbaImage::new(RES, RES);
    for (x, _, p) in img.enumerate_pixels_mut() {
        *p = if x < RES / 2 { image::Rgba([255, 0, 0, 255]) } else { image::Rgba([0, 0, 255, 255]) };
    }
    img.save(&png).unwrap();
    engine.load_id_image(&png).unwrap();
    set_selection(&mut doc, id, &[[255, 0, 0]], 0.05);
    let proj = dir.join("p.tfproj");
    std::fs::create_dir_all(&proj).unwrap();
    save_project(&proj, &engine, &doc, &MeshSource::Builtin("cube".into())).unwrap();

    let loaded = load_project(&proj).unwrap();
    assert_eq!(loaded.id.source, IdSource::Image);
    assert!(loaded.id.image.is_some());
    let layer = loaded.doc.layers.iter().find(|l| l.id == id).unwrap();
    assert_eq!(layer.color_select.colors, vec![[1.0, 0.0, 0.0]]);
    assert!((layer.color_select.tolerance - 0.05).abs() < 1e-6);

    let Ok((device, queue, _)) = texforge::headless_device() else { return };
    let mut fresh = Engine::new(device, queue, loaded.mesh.clone(), RES);
    fresh.set_id_data(&loaded.id);
    assert_eq!(fresh.id_source(), IdSource::Image);
    assert_eq!(fresh.id_at_uv([0.25, 0.5]), Some([255, 0, 0]));
    assert_eq!(fresh.id_at_uv([0.75, 0.5]), Some([0, 0, 255]));
}

#[test]
fn layer_json_without_color_select_still_loads() {
    let mut doc = Document::default();
    let layer = doc.new_layer(LayerKind::Fill);
    let mut v = serde_json::to_value(&layer).unwrap();
    v.as_object_mut().unwrap().remove("color_select");
    let old: Layer = serde_json::from_value(v).unwrap();
    assert_eq!(old.color_select, ColorSelectParams::default());
}
