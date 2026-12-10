//! ASCII FBX import, FBX transform chain (pivots, offsets, geometric transform), axis conversion
//! and parser robustness. Fixtures live in tests/fixtures/.

use std::path::{Path, PathBuf};
use texforge::fbx::load_fbx;
use texforge::mesh::Mesh;

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures").join(name)
}

fn scratch(name: &str, text: &[u8]) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("fbx_ascii");
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join(name);
    std::fs::write(&path, text).unwrap();
    path
}

/// Each triangle as its three rounded corner positions, sorted, so two meshes can be compared
/// regardless of vertex order.
fn triangle_set(m: &Mesh) -> Vec<[[i64; 3]; 3]> {
    let key = |p: [f32; 3]| p.map(|c| (c * 1000.0).round() as i64);
    let mut out: Vec<[[i64; 3]; 3]> = m
        .indices
        .as_chunks::<3>()
        .0
        .iter()
        .map(|t| {
            let mut c = t.map(|i| key(m.vertices[i as usize].pos));
            c.sort();
            c
        })
        .collect();
    out.sort();
    out
}

#[test]
fn ascii_cube_matches_the_obj_twin() {
    let fbx = Mesh::load(&fixture("cube_ascii.fbx")).unwrap();
    let obj = Mesh::load(&fixture("cube.obj")).unwrap();
    assert_eq!(fbx.triangle_count(), 12, "six quads, fan-triangulated");
    assert_eq!(obj.triangle_count(), 12);
    assert_eq!(triangle_set(&fbx), triangle_set(&obj), "same shape after normalization");

    for v in &fbx.vertices {
        assert!((0.0..=1.0).contains(&v.uv[0]) && (0.0..=1.0).contains(&v.uv[1]), "uv {:?}", v.uv);
        let n = glam::Vec3::from(v.normal).length();
        assert!((n - 1.0).abs() < 1e-4, "normal length {n}");
    }
    // Per-face normals survive: every normal is axis aligned, one of the six cube faces.
    for v in &fbx.vertices {
        let n = glam::Vec3::from(v.normal);
        assert!(n.abs().max_element() > 0.999, "normal {n:?} is not a face normal");
    }
}

#[test]
fn pivots_geometric_offsets_and_pre_rotation_apply_in_fbx_order() {
    // Expected positions worked out by hand (see the fixture header).
    let m = load_fbx(&fixture("pivot_ascii.fbx")).unwrap();
    let expected = [[1.0, -2.0, -1.0], [1.0, -2.0, 0.0], [0.0, -2.0, 0.0], [0.0, -2.0, -1.0]];
    assert_eq!(m.vertices.len(), 4);
    for (v, e) in m.vertices.iter().zip(expected) {
        for c in 0..3 {
            assert!((v.pos[c] - e[c]).abs() < 1e-4, "vertex {:?} expected {e:?}", v.pos);
        }
    }
}

#[test]
fn z_up_ascii_scene_is_converted_to_y_up() {
    let text = r#"GlobalSettings:  {
    Properties70:  {
        P: "UpAxis", "int", "Integer", "",2
    }
}
Objects:  {
    Geometry: 1, "Geometry::Q", "Mesh" {
        Vertices: *12 {
            a: 0,0,0, 1,0,0, 1,0,1, 0,0,1
        }
        PolygonVertexIndex: *4 {
            a: 0,1,2,-4
        }
        LayerElementUV: 0 {
            MappingInformationType: "ByVertice"
            ReferenceInformationType: "Direct"
            UV: *8 {
                a: 0,0,1,0,1,1,0,1
            }
        }
    }
    Model: 2, "Model::Q", "Mesh" {
        Properties70:  {
        }
    }
}
Connections:  {
    C: "OO",1,2
    C: "OO",2,0
}
"#;
    let path = scratch("zup_quad.fbx", text.as_bytes());
    let m = load_fbx(&path).unwrap();
    // Z up becomes Y up: (x, y, z) -> (x, z, -y).
    let p = |i: usize| m.vertices[i].pos;
    assert_eq!(p(0), [0.0, 0.0, 0.0]);
    assert_eq!(p(2), [1.0, 1.0, 0.0]);
    assert_eq!(p(3), [0.0, 1.0, 0.0]);
}

#[test]
fn fbx6_ascii_is_rejected_with_a_clear_message() {
    let text = "FBXHeaderExtension:  {\n    FBXVersion: 6100\n}\nObjects:  {\n}\n";
    let path = scratch("fbx6.fbx", text.as_bytes());
    let err = load_fbx(&path).err().expect("FBX 6 must fail").to_string();
    assert!(err.contains("FBX 6 ASCII is not supported"), "{err}");
}

#[test]
fn truncated_ascii_fbx_reports_the_line() {
    let full = std::fs::read_to_string(fixture("cube_ascii.fbx")).unwrap();
    let cut = &full[..full.len() * 2 / 3];
    let path = scratch("truncated.fbx", cut.as_bytes());
    let err = load_fbx(&path).err().expect("truncated file must fail").to_string();
    assert!(err.contains("line"), "{err}");
    assert!(err.contains("ASCII"), "{err}");
}

#[test]
fn malformed_inputs_return_errors_and_never_panic() {
    let cases: Vec<Vec<u8>> = vec![
        Vec::new(),
        b"Objects:  {".to_vec(),
        b"Objects:  {\n}\n}\n".to_vec(),
        b"Objects: *3 { a: 1,2 }".to_vec(),
        b"Objects: \"unterminated".to_vec(),
        b"Objects: 1 2 3".to_vec(),
        vec![0xff, 0xfe, 0x00, 0x12],
        b"nope".to_vec(),
        "Objects: {\n".repeat(5000).into_bytes(),
    ];
    // Pseudo-random bytes from an FBX-flavoured alphabet, fixed seed so failures reproduce.
    let alphabet = b"abcOb: {}*,\"-.0123456789\n;TFY";
    let mut seed = 0x2545_f491_4f6c_dd1du64;
    for _ in 0..200 {
        let mut s = Vec::new();
        for _ in 0..300 {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            s.push(alphabet[(seed % alphabet.len() as u64) as usize]);
        }
        let mut case = b"Objects: {".to_vec();
        case.extend(s);
        // Garbage is expected to fail; the only requirement is that it never panics.
        let path = scratch("fuzz.fbx", &case);
        assert!(load_fbx(&path).is_err());
    }
    for (i, bytes) in cases.iter().enumerate() {
        let path = scratch(&format!("bad{i}.fbx"), bytes);
        assert!(load_fbx(&path).is_err(), "case {i} should be an error");
    }
}
