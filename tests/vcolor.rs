//! Vertex colors: loading from OBJ, glTF and FBX, the vertex-color ID source, the Vertex color
//! view mode and the object-space mesh maps. All of this is CPU code, so no GPU is needed.

use std::path::{Path, PathBuf};
use texforge::document::ViewMode;
use texforge::idmap::{self, IdSource};
use texforge::mesh::{Mesh, Vertex};
use texforge::mesh_maps::{attribute_maps, write_attribute_maps};

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures").join(name)
}

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("texforge-vcolor-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn near(a: [f32; 3], b: [f32; 3], eps: f32) -> bool {
    (0..3).all(|k| (a[k] - b[k]).abs() <= eps)
}

/// A GLB with one quad (positions in the unit square, UV = xy) and a float VEC4 COLOR_0.
fn write_glb(path: &Path, colors: [[f32; 4]; 4]) {
    let mut bin = Vec::new();
    for p in [[0.0f32, 0.0, 0.0], [1.0, 0.0, 0.0], [1.0, 1.0, 0.0], [0.0, 1.0, 0.0]] {
        for c in p {
            bin.extend_from_slice(&c.to_le_bytes());
        }
    }
    for p in [[0.0f32, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]] {
        for c in p {
            bin.extend_from_slice(&c.to_le_bytes());
        }
    }
    for c in colors {
        for v in c {
            bin.extend_from_slice(&v.to_le_bytes());
        }
    }
    for i in [0u16, 1, 2, 0, 2, 3] {
        bin.extend_from_slice(&i.to_le_bytes());
    }
    assert_eq!(bin.len(), 156);
    let json = r#"{"asset":{"version":"2.0"},"scene":0,"scenes":[{"nodes":[0]}],"nodes":[{"mesh":0}],
"meshes":[{"primitives":[{"attributes":{"POSITION":0,"TEXCOORD_0":1,"COLOR_0":2},"indices":3}]}],
"accessors":[
{"bufferView":0,"componentType":5126,"count":4,"type":"VEC3","min":[0,0,0],"max":[1,1,0]},
{"bufferView":1,"componentType":5126,"count":4,"type":"VEC2"},
{"bufferView":2,"componentType":5126,"count":4,"type":"VEC4"},
{"bufferView":3,"componentType":5123,"count":6,"type":"SCALAR"}],
"bufferViews":[{"buffer":0,"byteOffset":0,"byteLength":48},{"buffer":0,"byteOffset":48,"byteLength":32},
{"buffer":0,"byteOffset":80,"byteLength":64},{"buffer":0,"byteOffset":144,"byteLength":12}],
"buffers":[{"byteLength":156}]}"#;
    let mut json = json.as_bytes().to_vec();
    while !json.len().is_multiple_of(4) {
        json.push(b' ');
    }
    let total = 12 + 8 + json.len() + 8 + bin.len();
    let mut out = Vec::new();
    out.extend_from_slice(&0x4654_6C67u32.to_le_bytes());
    out.extend_from_slice(&2u32.to_le_bytes());
    out.extend_from_slice(&(total as u32).to_le_bytes());
    out.extend_from_slice(&(json.len() as u32).to_le_bytes());
    out.extend_from_slice(&0x4E4F_534Au32.to_le_bytes());
    out.extend_from_slice(&json);
    out.extend_from_slice(&(bin.len() as u32).to_le_bytes());
    out.extend_from_slice(&0x004E_4942u32.to_le_bytes());
    out.extend_from_slice(&bin);
    std::fs::write(path, out).unwrap();
}

/// Plain grid-free test mesh: one triangle per color, each in its own UV cell, so the ID raster
/// keeps every face apart.
fn colored_triangles(colors: &[[f32; 3]]) -> Mesh {
    let mut vertices = Vec::new();
    let mut indices = Vec::new();
    for (k, _) in colors.iter().enumerate() {
        let x0 = (k % 4) as f32 * 0.25 + 0.02;
        let y0 = (k / 4) as f32 * 0.25 + 0.02;
        let base = vertices.len() as u32;
        for uv in [[x0, y0], [x0 + 0.2, y0], [x0, y0 + 0.2]] {
            vertices.push(Vertex { pos: [uv[0], uv[1], 0.0], normal: [0.0, 0.0, 1.0], uv, ..Default::default() });
        }
        indices.extend_from_slice(&[base, base + 1, base + 2]);
    }
    let mut m = Mesh::new("tris", vertices, indices);
    let per_vertex: Vec<[f32; 3]> = colors.iter().flat_map(|c| [*c; 3]).collect();
    m.set_colors(per_vertex);
    m
}

#[test]
fn obj_vertex_colors_load() {
    let m = Mesh::load(&fixture("colored.obj")).unwrap();
    assert!(m.has_colors(), "OBJ with v x y z r g b must load colors");
    assert_eq!(m.colors.len(), m.vertices.len());
    for (v, c) in m.vertices.iter().zip(&m.colors) {
        assert_eq!(v.color, *c, "Vertex::color must mirror Mesh::colors");
        assert!(near(*c, [1.0, 0.0, 0.0], 1e-6) || near(*c, [0.0, 0.0, 1.0], 1e-6), "unexpected color {c:?}");
    }
    let red = m.colors.iter().filter(|c| near(**c, [1.0, 0.0, 0.0], 1e-6)).count();
    assert_eq!(red, 2, "two red vertices in the fixture");
}

#[test]
fn meshes_without_colors_have_none() {
    let obj = Mesh::load(&fixture("cube.obj")).unwrap();
    assert!(!obj.has_colors());
    let fbx = Mesh::load(&fixture("cube_ascii.fbx")).unwrap();
    assert!(!fbx.has_colors());
    let sphere = Mesh::sphere(12, 6);
    assert!(!sphere.has_colors());
    assert!(idmap::vertex_color_ids(&sphere).is_none());
    assert!(attribute_maps(&sphere, 8).color.is_none());
}

#[test]
fn set_colors_with_wrong_length_clears() {
    let mut m = Mesh::sphere(8, 4);
    m.set_colors(vec![[1.0, 0.0, 0.0]; 3]);
    assert!(!m.has_colors(), "a length mismatch must not keep stale colors");
}

#[test]
fn gltf_color0_loads_and_converts_linear_to_srgb() {
    let dir = scratch("glb");
    let path = dir.join("quad.glb");
    write_glb(&path, [[0.5, 0.5, 0.5, 1.0], [1.0, 0.0, 0.0, 1.0], [0.0, 0.0, 0.0, 1.0], [0.0, 1.0, 0.0, 1.0]]);
    let m = Mesh::load(&path).unwrap();
    assert!(m.has_colors(), "COLOR_0 must load");
    assert_eq!(m.colors.len(), 4);
    // Linear 0.5 is about 0.7354 in sRGB; pure primaries stay put.
    let grey = m.colors.iter().find(|c| (c[0] - c[1]).abs() < 1e-6 && c[0] > 0.5 && c[0] < 0.8).copied();
    let grey = grey.expect("a grey vertex");
    assert!((grey[0] - 0.7354).abs() < 1e-3, "linear 0.5 must become sRGB ~0.735, got {grey:?}");
    assert!(m.colors.iter().any(|c| near(*c, [1.0, 0.0, 0.0], 1e-6)));
    assert!(m.colors.iter().any(|c| near(*c, [0.0, 1.0, 0.0], 1e-6)));
}

#[test]
fn fbx_ascii_layer_element_color_loads() {
    let m = Mesh::load(&fixture("colored_ascii.fbx")).unwrap();
    assert!(m.has_colors(), "LayerElementColor must load");
    assert_eq!(m.colors.len(), m.vertices.len());
    for v in &m.vertices {
        let expect = if v.pos[2] < 0.0 { [1.0, 0.0, 0.0] } else { [0.0, 0.0, 1.0] };
        assert!(near(v.color, expect, 1e-6), "vertex at z={} has color {:?}", v.pos[2], v.color);
    }
}

#[test]
fn vertex_color_ids_follow_distinct_face_colors() {
    let red = [1.0, 0.0, 0.0];
    let blue = [0.0, 0.0, 1.0];
    let green = [0.0, 1.0, 0.0];
    let m = colored_triangles(&[red, blue, red, green, blue]);
    let ids = idmap::face_ids(&m, IdSource::VertexColors).expect("ids from colors");
    assert_eq!(ids, vec![0, 1, 0, 2, 1]);
    let px = idmap::generate(&m, IdSource::VertexColors, 64).unwrap();
    let mut colors: Vec<[u8; 3]> = px.iter().filter(|c| c[3] != 0).map(|c| [c[0], c[1], c[2]]).collect();
    colors.sort_unstable();
    colors.dedup();
    assert_eq!(colors.len(), 3, "three distinct face colors give three ids in the map");
    assert!(IdSource::ALL.contains(&IdSource::VertexColors));
    assert!(idmap::face_ids(&Mesh::sphere(8, 4), IdSource::VertexColors).is_none());
}

#[test]
fn near_equal_vertex_colors_share_one_id() {
    let m = colored_triangles(&[[0.5, 0.0, 0.0], [0.505, 0.0, 0.0], [0.9, 0.9, 0.9]]);
    let ids = idmap::face_ids(&m, IdSource::VertexColors).unwrap();
    assert_eq!(ids[0], ids[1], "colors within 1/64 must quantize to one id");
    assert_ne!(ids[0], ids[2]);
}

#[test]
fn view_mode_indices_are_stable() {
    let old = [
        (ViewMode::Material, 0),
        (ViewMode::BaseColor, 1),
        (ViewMode::Roughness, 2),
        (ViewMode::Metallic, 3),
        (ViewMode::Height, 4),
        (ViewMode::Normal, 5),
        (ViewMode::Curvature, 6),
        (ViewMode::UvCoverage, 7),
        (ViewMode::Id, 8),
        (ViewMode::Emissive, 9),
        (ViewMode::Opacity, 10),
        (ViewMode::TexelDensity, 11),
        (ViewMode::VertexColor, 12),
    ];
    for (mode, index) in old {
        assert_eq!(mode.index(), index, "{}", mode.label());
    }
    assert_eq!(ViewMode::ALL.len(), 13);
}

#[test]
fn attribute_maps_hold_normal_position_and_color_at_known_texels() {
    // Unit square in the XY plane, UV = xy, every vertex red.
    let verts: Vec<Vertex> = [[0.0f32, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]]
        .iter()
        .map(|&p| Vertex { pos: [p[0], p[1], 0.0], normal: [0.0, 0.0, 1.0], uv: p, ..Default::default() })
        .collect();
    let mut m = Mesh::new("square", verts, vec![0, 1, 2, 0, 2, 3]);
    m.set_colors(vec![[1.0, 0.0, 0.0]; 4]);
    let maps = attribute_maps(&m, 4);
    let at = |v: &Vec<Option<[f32; 3]>>, x: usize, y: usize| v[y * 4 + x].expect("covered texel");
    // Texel (0, 0) is sampled at uv 0.125.
    assert!(near(at(&maps.position, 0, 0), [0.125, 0.125, 0.0], 1e-5));
    assert!(near(at(&maps.position, 3, 3), [0.875, 0.875, 0.0], 1e-5));
    assert!(near(at(&maps.normal, 1, 2), [0.0, 0.0, 1.0], 1e-5));
    assert!(near(at(maps.color.as_ref().unwrap(), 2, 1), [1.0, 0.0, 0.0], 1e-5));

    let dir = scratch("maps");
    let files = write_attribute_maps(&m, 4, &dir).unwrap();
    assert_eq!(files.len(), 3, "normal, position and vertex color");
    let normal = image::open(dir.join("square_object_normal.png")).unwrap().to_rgb16();
    assert_eq!(normal.dimensions(), (4, 4));
    // n * 0.5 + 0.5 for n = (0, 0, 1): (0.5, 0.5, 1.0) in 16 bits.
    let p = normal.get_pixel(0, 0).0;
    assert!((p[0] as i32 - 32768).abs() <= 1 && (p[1] as i32 - 32768).abs() <= 1 && p[2] == 65535, "{p:?}");
    let pos = image::open(dir.join("square_object_position.png")).unwrap().to_rgb16();
    let q = pos.get_pixel(0, 0).0;
    assert!((q[0] as f32 - 0.125 * 65535.0).abs() <= 1.0, "{q:?}");
    let col = image::open(dir.join("square_vertex_color.png")).unwrap().to_rgb16();
    assert_eq!(col.get_pixel(2, 1).0, [65535, 0, 0]);
}

#[test]
fn attribute_maps_leave_uncovered_texels_empty() {
    let verts: Vec<Vertex> = [[0.0f32, 0.0], [0.5, 0.0], [0.0, 0.5]]
        .iter()
        .map(|&p| Vertex { pos: [p[0], p[1], 0.0], normal: [0.0, 0.0, 1.0], uv: p, ..Default::default() })
        .collect();
    let m = Mesh::new("tri", verts, vec![0, 1, 2]);
    let maps = attribute_maps(&m, 8);
    assert!(maps.normal[7 * 8 + 7].is_none(), "far corner is outside the triangle");
    assert!(maps.normal[0].is_some());
}
