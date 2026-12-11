//! Speed of the automatic unwrap on a dense mesh.

use std::time::Instant;
use texforge::autouv::{unwrap, UnwrapOptions};
use texforge::mesh::Mesh;

#[test]
fn unwrap_of_200k_triangles_is_fast() {
    // 450 × 225 UV sphere: 2 × 450 × 223 + 2 × 450 ≈ 200k triangles.
    let mut m = Mesh::sphere(450, 225);
    for v in &mut m.vertices {
        v.uv = [0.0, 0.0];
    }
    let tris = m.triangle_count();
    let t = Instant::now();
    let out = unwrap(&m, &UnwrapOptions::default());
    let secs = t.elapsed().as_secs_f32();
    println!("unwrap of {tris} triangles took {secs:.3} s, {} vertices", out.vertices.len());
    assert_eq!(out.triangle_count(), tris);
    assert!(secs < 5.0, "unwrap took {secs:.2} s");
}
