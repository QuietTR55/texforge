//! Wireframe overlay with hidden parts: the edges of hidden faces are not drawn.

use texforge::document::*;
use texforge::engine::Engine;
use texforge::mesh::{Mesh, Vertex};

/// Two separate quads (two elements), as in tests/geomask.rs.
fn two_parts() -> Mesh {
    let quad = |x0: f32, x1: f32, u0: f32, u1: f32, vertices: &mut Vec<Vertex>, indices: &mut Vec<u32>| {
        let base = vertices.len() as u32;
        for (p, uv) in [([x0, -1.0], [u0, 0.0]), ([x1, -1.0], [u1, 0.0]), ([x1, 1.0], [u1, 1.0]), ([x0, 1.0], [u0, 1.0])] {
            vertices.push(Vertex { pos: [p[0], p[1], 0.0], normal: [0.0, 0.0, 1.0], uv, ..Default::default() });
        }
        indices.extend_from_slice(&[base, base + 1, base + 2, base, base + 2, base + 3]);
    };
    let (mut v, mut i) = (Vec::new(), Vec::new());
    quad(-1.0, -0.1, 0.0, 0.5, &mut v, &mut i);
    quad(0.1, 1.0, 0.5, 1.0, &mut v, &mut i);
    let mut m = Mesh::new("two_parts", v, i);
    m.finalize();
    m
}

#[test]
fn hiding_a_part_removes_its_wireframe_edges() {
    let Ok((device, queue, _)) = texforge::headless_device() else {
        eprintln!("no GPU adapter, skipping");
        return;
    };
    let mut engine = Engine::new(device, queue, two_parts(), 256);
    let all = engine.wireframe_edge_count();
    // Each quad is two triangles sharing a diagonal: 5 unique edges, 2 indices each.
    assert_eq!(all, 20, "two quads, 10 edges");
    let gm = GeometryMask { enabled: false, mode: GeomMode::Parts, selected: vec![], hidden: vec![0] };
    engine.set_geometry_mask(&gm);
    let one = engine.wireframe_edge_count();
    println!("wireframe indices: all parts {all}, one part hidden {one}");
    assert_eq!(one, 10, "only the visible quad's 5 edges remain");
    engine.set_geometry_mask(&GeometryMask::default());
    assert_eq!(engine.wireframe_edge_count(), all, "unhiding restores every edge");
}
