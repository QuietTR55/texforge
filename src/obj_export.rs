//! Writes a `Mesh` as OBJ (plus a small `.mtl` when it has several materials), so a mesh the
//! editor changed (automatic unwrap) can become the project's mesh file. Positions are written
//! in the original scale (`normalization`), V is flipped back to OBJ's convention, vertex
//! colors go into `v x y z r g b` lines, and each file material gets a `usemtl` group so
//! `Mesh::load` gives the same `face_material` back.

use crate::mesh::Mesh;
use anyhow::{Context, Result};
use std::fmt::Write as _;
use std::path::Path;

pub fn write_obj(mesh: &Mesh, path: &Path) -> Result<()> {
    let (center, scale) = mesh.normalization;
    let colors = mesh.colors.len() == mesh.vertices.len() && !mesh.colors.is_empty();
    let tris = mesh.indices.len() / 3;
    let material = |t: usize| mesh.face_material.get(t).copied().unwrap_or(0);
    let max_mat = (0..tris).map(material).max().unwrap_or(0);
    let mut s = String::with_capacity(mesh.vertices.len() * 100 + tris * 40);
    let _ = writeln!(s, "# TexForge mesh");
    if max_mat > 0 {
        let mtl = path.with_extension("mtl");
        let mut m = String::new();
        for i in 0..=max_mat {
            let _ = writeln!(m, "newmtl m{i}\nKd 0.8 0.8 0.8\n");
        }
        std::fs::write(&mtl, m).with_context(|| format!("writing {}", mtl.display()))?;
        let _ = writeln!(s, "mtllib {}", mtl.file_name().context("mtl name")?.to_string_lossy());
    }
    for (i, v) in mesh.vertices.iter().enumerate() {
        let p = [v.pos[0] * scale + center.x, v.pos[1] * scale + center.y, v.pos[2] * scale + center.z];
        if colors {
            let c = mesh.colors[i];
            let _ = writeln!(s, "v {} {} {} {} {} {}", p[0], p[1], p[2], c[0], c[1], c[2]);
        } else {
            let _ = writeln!(s, "v {} {} {}", p[0], p[1], p[2]);
        }
    }
    for v in &mesh.vertices {
        let _ = writeln!(s, "vt {} {}", v.uv[0], 1.0 - v.uv[1]);
    }
    for v in &mesh.vertices {
        let _ = writeln!(s, "vn {} {} {}", v.normal[0], v.normal[1], v.normal[2]);
    }
    for mat in 0..=max_mat {
        let faces: Vec<usize> = (0..tris).filter(|&t| material(t) == mat).collect();
        if faces.is_empty() {
            continue;
        }
        if max_mat > 0 {
            let _ = writeln!(s, "usemtl m{mat}");
        }
        for t in faces {
            let i = &mesh.indices[t * 3..t * 3 + 3];
            let (a, b, c) = (i[0] + 1, i[1] + 1, i[2] + 1);
            let _ = writeln!(s, "f {a}/{a}/{a} {b}/{b}/{b} {c}/{c}/{c}");
        }
    }
    std::fs::write(path, s).with_context(|| format!("writing {}", path.display()))?;
    Ok(())
}
