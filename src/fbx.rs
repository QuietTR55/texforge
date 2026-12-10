//! Binary FBX (7.x) mesh import through the pure-Rust `fbxcel` tree parser.
//!
//! Reads every `Geometry` that is attached to a `Model`, triangulates its polygons (fans),
//! reads normals and UVs (all mapping modes the exporters use) and applies the node
//! transforms (`Lcl Translation/Rotation/Scaling`, pre/post rotation, rotation order) up the
//! parent chain. ASCII FBX is not supported. Everything is merged into one mesh like OBJ/glTF;
//! `Mesh::load` normalizes scale and computes tangents and curvature afterwards.

use crate::mesh::{Mesh, Vertex};
use anyhow::{anyhow, bail, Context, Result};
use fbxcel::low::v7400::AttributeValue;
use fbxcel::tree::any::AnyTree;
use fbxcel::tree::v7400::{NodeHandle, Tree};
use glam::{Mat3, Mat4, Vec3};
use std::collections::HashMap;
use std::io::BufReader;
use std::path::Path;

/// Loads the geometry of a binary FBX file. The returned mesh is not finalized yet.
pub fn load_fbx(path: &Path) -> Result<Mesh> {
    let file = std::fs::File::open(path).with_context(|| format!("opening {}", path.display()))?;
    let tree = match AnyTree::from_seekable_reader(BufReader::new(file))
        .map_err(|e| anyhow!("reading {} as binary FBX: {e}", path.display()))?
    {
        AnyTree::V7400(_, tree, _) => tree,
        _ => bail!("unsupported FBX version (only 7.x binary files are supported)"),
    };
    mesh_from_tree(&tree)
}

/// Builds a mesh from a parsed FBX tree (split out so tests can build trees in memory).
pub fn mesh_from_tree(tree: &Tree) -> Result<Mesh> {
    let root = tree.root();
    let objects = root.first_child_by_name("Objects").context("FBX has no Objects section")?;

    let mut models: HashMap<i64, Model> = HashMap::new();
    let mut geometries: HashMap<i64, NodeHandle> = HashMap::new();
    for n in objects.children() {
        let Some(id) = n.attributes().first().and_then(|a| a.get_i64()) else { continue };
        match n.name() {
            "Model" => {
                models.insert(id, Model::read(n));
            }
            "Geometry" if n.attributes().get(2).and_then(|a| a.get_string()) == Some("Mesh") => {
                geometries.insert(id, n);
            }
            _ => {}
        }
    }
    // Connections: "OO", child, parent.
    let mut geo_model: HashMap<i64, Vec<i64>> = HashMap::new();
    if let Some(conns) = root.first_child_by_name("Connections") {
        for c in conns.children_by_name("C") {
            let a = c.attributes();
            if a.first().and_then(|v| v.get_string()) != Some("OO") {
                continue;
            }
            let (Some(child), Some(parent)) = (a.get(1).and_then(|v| v.get_i64()), a.get(2).and_then(|v| v.get_i64())) else {
                continue;
            };
            if geometries.contains_key(&child) && models.contains_key(&parent) {
                geo_model.entry(child).or_default().push(parent);
            } else if let (true, true) = (models.contains_key(&child), models.contains_key(&parent)) {
                if let Some(m) = models.get_mut(&child) {
                    m.parent = Some(parent);
                }
            }
        }
    }
    let up = up_axis_fix(root);

    let mut vertices: Vec<Vertex> = Vec::new();
    let mut indices: Vec<u32> = Vec::new();
    let mut missing_normals = false;
    let mut missing_uvs = false;
    // Deterministic order: by geometry id.
    let mut ids: Vec<i64> = geometries.keys().copied().collect();
    ids.sort_unstable();
    for gid in ids {
        let geo = read_geometry(geometries[&gid])?;
        // A geometry instanced by several models is emitted once per model.
        let owners = geo_model.get(&gid).cloned().unwrap_or_default();
        if owners.is_empty() {
            // Not attached to any model: skip, such geometry is usually unused leftovers.
            continue;
        }
        for owner in owners {
            let world = up * world_matrix(&models, owner);
            let nmat = Mat3::from_mat4(world).inverse().transpose();
            let mut cache: HashMap<(u32, i64, i64), u32> = HashMap::new();
            if geo.normals.is_none() {
                missing_normals = true;
            }
            if geo.uvs.is_none() {
                missing_uvs = true;
            }
            let flip = world.determinant() < 0.0;
            for tri in &geo.triangles {
                let mut ids = [0u32; 3];
                for (k, corner) in tri.iter().enumerate() {
                    let key = (geo.cp[corner.pv], geo.normal_key(corner), geo.uv_key(corner));
                    ids[k] = *cache.entry(key).or_insert_with(|| {
                        let p = Vec3::from(geo.positions[geo.cp[corner.pv] as usize]);
                        let n = geo.normal(corner).map(Vec3::from).unwrap_or(Vec3::Y);
                        let uv = geo.uv(corner).unwrap_or([0.0, 0.0]);
                        vertices.push(Vertex {
                            pos: world.transform_point3(p).into(),
                            normal: (nmat * n).normalize_or(Vec3::Y).into(),
                            // FBX has V pointing up; textures here are stored top-down.
                            uv: [uv[0], 1.0 - uv[1]],
                            ..Default::default()
                        });
                        vertices.len() as u32 - 1
                    });
                }
                if flip {
                    ids.swap(1, 2);
                }
                indices.extend_from_slice(&ids);
            }
        }
    }
    if vertices.is_empty() {
        bail!("FBX contains no mesh geometry");
    }
    if missing_uvs {
        bail!("the FBX mesh has no UVs. Unwrap the mesh before painting.");
    }
    let mut m = Mesh { name: String::new(), vertices, indices };
    if missing_normals {
        m.compute_smooth_normals();
    }
    Ok(m)
}

// ------------------------------------------------------------------------------------------
// Scene graph

struct Model {
    local: Mat4,
    parent: Option<i64>,
}

impl Model {
    fn read(n: NodeHandle) -> Model {
        let (mut t, mut r, mut s) = (Vec3::ZERO, Vec3::ZERO, Vec3::ONE);
        let (mut pre, mut post) = (Vec3::ZERO, Vec3::ZERO);
        let mut order = 0;
        if let Some(props) = n.first_child_by_name("Properties70") {
            for p in props.children_by_name("P") {
                let a = p.attributes();
                let Some(name) = a.first().and_then(|v| v.get_string()) else { continue };
                let vec3 = || -> Option<Vec3> {
                    Some(Vec3::new(num(a.get(4)?)? as f32, num(a.get(5)?)? as f32, num(a.get(6)?)? as f32))
                };
                match name {
                    "Lcl Translation" => t = vec3().unwrap_or(t),
                    "Lcl Rotation" => r = vec3().unwrap_or(r),
                    "Lcl Scaling" => s = vec3().unwrap_or(s),
                    "PreRotation" => pre = vec3().unwrap_or(pre),
                    "PostRotation" => post = vec3().unwrap_or(post),
                    "RotationOrder" => order = a.get(4).and_then(num).unwrap_or(0.0) as i32,
                    _ => {}
                }
            }
        }
        // Lcl = T * Rpre * R * Rpost^-1 * S (rotation/scaling pivots and offsets are ignored).
        let local = Mat4::from_translation(t)
            * euler(pre, 0)
            * euler(r, order)
            * euler(post, 0).inverse()
            * Mat4::from_scale(s);
        Model { local, parent: None }
    }
}

fn num(v: &AttributeValue) -> Option<f64> {
    match v {
        AttributeValue::F64(x) => Some(*x),
        AttributeValue::F32(x) => Some(*x as f64),
        AttributeValue::I32(x) => Some(*x as f64),
        AttributeValue::I64(x) => Some(*x as f64),
        AttributeValue::I16(x) => Some(*x as f64),
        _ => None,
    }
}

/// Euler angles in degrees. FBX rotation order `XYZ` applies X first.
fn euler(deg: Vec3, order: i32) -> Mat4 {
    let r = deg * (std::f32::consts::PI / 180.0);
    let axis = |a: usize| match a {
        0 => Mat4::from_rotation_x(r.x),
        1 => Mat4::from_rotation_y(r.y),
        _ => Mat4::from_rotation_z(r.z),
    };
    let seq: [usize; 3] = match order {
        1 => [0, 2, 1],
        2 => [1, 2, 0],
        3 => [1, 0, 2],
        4 => [2, 0, 1],
        5 => [2, 1, 0],
        _ => [0, 1, 2],
    };
    seq.iter().fold(Mat4::IDENTITY, |m, &a| axis(a) * m)
}

fn world_matrix(models: &HashMap<i64, Model>, id: i64) -> Mat4 {
    let mut m = Mat4::IDENTITY;
    let mut cur = Some(id);
    // The step cap guards against cyclic parent links in broken files.
    for _ in 0..256 {
        let Some(model) = cur.and_then(|c| models.get(&c)) else { break };
        m = model.local * m;
        cur = model.parent;
    }
    m
}

/// FBX files with Z up (Blender's raw export, 3ds Max) are rotated to Y up.
fn up_axis_fix(root: NodeHandle) -> Mat4 {
    let mut up = 1.0;
    let mut sign = 1.0;
    if let Some(props) = root.first_child_by_name("GlobalSettings").and_then(|g| g.first_child_by_name("Properties70")) {
        for p in props.children_by_name("P") {
            let a = p.attributes();
            match a.first().and_then(|v| v.get_string()) {
                Some("UpAxis") => up = a.get(4).and_then(num).unwrap_or(1.0),
                Some("UpAxisSign") => sign = a.get(4).and_then(num).unwrap_or(1.0),
                _ => {}
            }
        }
    }
    let s = if sign < 0.0 { -1.0 } else { 1.0 };
    match up as i32 {
        // Z up: (x, y, z) -> (x, z, -y)
        2 => Mat4::from_cols(
            glam::Vec4::new(1.0, 0.0, 0.0, 0.0),
            glam::Vec4::new(0.0, 0.0, -s, 0.0),
            glam::Vec4::new(0.0, s, 0.0, 0.0),
            glam::Vec4::W,
        ),
        _ => Mat4::IDENTITY,
    }
}

// ------------------------------------------------------------------------------------------
// Geometry

#[derive(Clone, Copy)]
struct Corner {
    /// Index into the polygon-vertex list.
    pv: usize,
    /// Polygon index.
    poly: usize,
}

#[derive(Clone, Copy, PartialEq)]
enum Mapping {
    ByPolygonVertex,
    ByVertex,
    ByPolygon,
    AllSame,
}

struct Layer {
    mapping: Mapping,
    /// Element data, `width` floats per entry.
    data: Vec<f32>,
    width: usize,
    /// `IndexToDirect` indices; empty when direct.
    index: Vec<i32>,
}

impl Layer {
    fn slot(&self, g: &Geo, c: &Corner) -> Option<usize> {
        let i = match self.mapping {
            Mapping::ByPolygonVertex => c.pv,
            Mapping::ByVertex => g.cp[c.pv] as usize,
            Mapping::ByPolygon => c.poly,
            Mapping::AllSame => 0,
        };
        let i = if self.index.is_empty() { i } else { *self.index.get(i)? as usize };
        (i * self.width + self.width <= self.data.len()).then_some(i)
    }
}

struct Geo {
    positions: Vec<[f32; 3]>,
    /// Control point of each polygon vertex.
    cp: Vec<u32>,
    triangles: Vec<[Corner; 3]>,
    normals: Option<Layer>,
    uvs: Option<Layer>,
}

impl Geo {
    fn normal(&self, c: &Corner) -> Option<[f32; 3]> {
        let l = self.normals.as_ref()?;
        let i = l.slot(self, c)? * 3;
        Some([l.data[i], l.data[i + 1], l.data[i + 2]])
    }
    fn uv(&self, c: &Corner) -> Option<[f32; 2]> {
        let l = self.uvs.as_ref()?;
        let i = l.slot(self, c)? * 2;
        Some([l.data[i], l.data[i + 1]])
    }
    fn normal_key(&self, c: &Corner) -> i64 {
        self.normals.as_ref().and_then(|l| l.slot(self, c)).map(|i| i as i64).unwrap_or(-1)
    }
    fn uv_key(&self, c: &Corner) -> i64 {
        self.uvs.as_ref().and_then(|l| l.slot(self, c)).map(|i| i as i64).unwrap_or(-1)
    }
}

fn floats(n: NodeHandle) -> Vec<f32> {
    match n.attributes().first() {
        Some(AttributeValue::ArrF64(v)) => v.iter().map(|x| *x as f32).collect(),
        Some(AttributeValue::ArrF32(v)) => v.clone(),
        _ => Vec::new(),
    }
}

fn ints(n: NodeHandle) -> Vec<i32> {
    match n.attributes().first() {
        Some(AttributeValue::ArrI32(v)) => v.clone(),
        Some(AttributeValue::ArrI64(v)) => v.iter().map(|x| *x as i32).collect(),
        _ => Vec::new(),
    }
}

fn read_layer(n: NodeHandle, data_name: &str, index_name: &str, width: usize) -> Option<Layer> {
    let mapping = match n.first_child_by_name("MappingInformationType")?.attributes().first()?.get_string()? {
        "ByPolygonVertex" => Mapping::ByPolygonVertex,
        "ByVertice" | "ByVertex" | "ByControlPoint" => Mapping::ByVertex,
        "ByPolygon" => Mapping::ByPolygon,
        "AllSame" => Mapping::AllSame,
        _ => return None,
    };
    let data = floats(n.first_child_by_name(data_name)?);
    let indexed = n
        .first_child_by_name("ReferenceInformationType")
        .and_then(|r| r.attributes().first().and_then(|a| a.get_string()))
        == Some("IndexToDirect");
    let index = if indexed { n.first_child_by_name(index_name).map(ints).unwrap_or_default() } else { Vec::new() };
    Some(Layer { mapping, data, width, index })
}

fn read_geometry(n: NodeHandle) -> Result<Geo> {
    let verts = floats(n.first_child_by_name("Vertices").context("geometry without Vertices")?);
    let positions: Vec<[f32; 3]> = verts.as_chunks::<3>().0.to_vec();
    let raw = ints(n.first_child_by_name("PolygonVertexIndex").context("geometry without PolygonVertexIndex")?);
    let mut cp = Vec::with_capacity(raw.len());
    let mut triangles = Vec::new();
    let mut start = 0usize;
    let mut poly = 0usize;
    for (i, &v) in raw.iter().enumerate() {
        // A negative index (bitwise NOT of the real one) ends a polygon.
        let end = v < 0;
        let idx = if end { !v } else { v } as u32;
        if idx as usize >= positions.len() {
            bail!("FBX polygon refers to missing vertex {idx}");
        }
        cp.push(idx);
        if end {
            // Fan triangulation, indices are polygon-vertex slots.
            for k in 1..i - start {
                triangles.push([
                    Corner { pv: start, poly },
                    Corner { pv: start + k, poly },
                    Corner { pv: start + k + 1, poly },
                ]);
            }
            start = i + 1;
            poly += 1;
        }
    }
    let normals = n
        .first_child_by_name("LayerElementNormal")
        .and_then(|l| read_layer(l, "Normals", "NormalsIndex", 3));
    let uvs = n.first_child_by_name("LayerElementUV").and_then(|l| read_layer(l, "UV", "UVIndex", 2));
    Ok(Geo { positions, cp, triangles, normals, uvs })
}
