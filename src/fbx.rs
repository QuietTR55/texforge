//! FBX 7.x mesh import, binary and ASCII.
//!
//! Both formats are first turned into the same intermediate `Node` tree (`from_binary` for the
//! `fbxcel` reader, `fbx_ascii::parse` for text). The extraction below walks that tree and reads
//! every `Geometry` attached to a `Model`: polygons are triangulated as fans, normals and UVs are
//! read in the usual mapping modes, and the full FBX transform chain is applied per model:
//! `World = ParentWorld * T * Roff * Rp * Rpre * R * Rpost^-1 * Rp^-1 * Soff * Sp * S * Sp^-1`,
//! with the geometric transform (`GeometricTranslation/Rotation/Scaling`) applied to the
//! geometry only. Axis conversion follows `UpAxis`/`FrontAxis`/`CoordAxis` (with signs).
//! Everything is merged into one mesh like OBJ/glTF; `Mesh::load` normalizes scale and computes
//! tangents and curvature afterwards.

use crate::fbx_ascii;
use crate::mesh::{Mesh, Vertex};
use anyhow::{anyhow, bail, Context, Result};
use fbxcel::low::v7400::AttributeValue;
use fbxcel::tree::any::AnyTree;
use fbxcel::tree::v7400::NodeHandle;
use glam::{Mat3, Mat4, Vec3};
use std::collections::HashMap;
use std::path::Path;

const BINARY_MAGIC: &[u8] = b"Kaydara FBX Binary  \x00";

/// One FBX node, format independent. `props` are the comma-separated values after the `name:`.
#[derive(Debug, Clone, PartialEq)]
pub struct Node {
    pub name: String,
    pub props: Vec<Prop>,
    pub children: Vec<Node>,
}

/// One property value. Binary FBX and ASCII FBX map onto the same variants.
#[derive(Debug, Clone, PartialEq)]
pub enum Prop {
    Int(i64),
    Float(f64),
    Bool(bool),
    Str(String),
    ArrI(Vec<i64>),
    ArrF(Vec<f32>),
    /// Anything else (binary blobs, bool arrays). Kept so property positions stay stable.
    Other,
}

impl Node {
    pub fn child(&self, name: &str) -> Option<&Node> {
        self.children.iter().find(|c| c.name == name)
    }

    pub fn children_named<'a>(&'a self, name: &'a str) -> impl Iterator<Item = &'a Node> + 'a {
        self.children.iter().filter(move |c| c.name == name)
    }

    fn str_at(&self, i: usize) -> Option<&str> {
        match self.props.get(i)? {
            Prop::Str(s) => Some(s),
            _ => None,
        }
    }

    fn num_at(&self, i: usize) -> Option<f64> {
        match self.props.get(i)? {
            Prop::Int(x) => Some(*x as f64),
            Prop::Float(x) => Some(*x),
            _ => None,
        }
    }

    /// Three numbers starting at property `i` (the value columns of a `P:` property).
    fn vec3_at(&self, i: usize) -> Option<Vec3> {
        Some(Vec3::new(self.num_at(i)? as f32, self.num_at(i + 1)? as f32, self.num_at(i + 2)? as f32))
    }

    /// The first property as a float array; accepts either array kind.
    fn floats(&self) -> Vec<f32> {
        match self.props.first() {
            Some(Prop::ArrF(v)) => v.clone(),
            Some(Prop::ArrI(v)) => v.iter().map(|x| *x as f32).collect(),
            _ => Vec::new(),
        }
    }

    fn ints(&self) -> Vec<i32> {
        match self.props.first() {
            Some(Prop::ArrI(v)) => v.iter().map(|x| *x as i32).collect(),
            Some(Prop::ArrF(v)) => v.iter().map(|x| *x as i32).collect(),
            _ => Vec::new(),
        }
    }

    /// The `P:` entries of this node's `Properties70` block, keyed by property name.
    fn properties70(&self) -> HashMap<&str, &Node> {
        let mut out = HashMap::new();
        if let Some(props) = self.child("Properties70") {
            for p in props.children_named("P") {
                if let Some(name) = p.str_at(0) {
                    out.insert(name, p);
                }
            }
        }
        out
    }
}

/// Loads an FBX file (binary or ASCII). The returned mesh is not finalized yet.
pub fn load_fbx(path: &Path) -> Result<Mesh> {
    let bytes = std::fs::read(path).with_context(|| format!("opening {}", path.display()))?;
    let root = if bytes.starts_with(BINARY_MAGIC) {
        from_binary(&bytes).map_err(|e| anyhow!("reading {} as binary FBX: {e:#}", path.display()))?
    } else {
        let text = std::str::from_utf8(&bytes)
            .map_err(|e| anyhow!("{} is neither binary FBX nor ASCII FBX (not text at byte {})", path.display(), e.valid_up_to()))?;
        let text = text.strip_prefix('\u{feff}').unwrap_or(text);
        let root = fbx_ascii::parse(text).map_err(|e| anyhow!("reading {}: {e:#}", path.display()))?;
        check_ascii_version(&root)?;
        root
    };
    mesh_from_tree(&root)
}

/// Parses binary FBX into the shared tree.
fn from_binary(bytes: &[u8]) -> Result<Node> {
    let tree = match AnyTree::from_seekable_reader(std::io::Cursor::new(bytes)).map_err(|e| anyhow!("{e}"))? {
        AnyTree::V7400(_, tree, _) => tree,
        _ => bail!("unsupported FBX version (only 7.x files are supported)"),
    };
    let root = tree.root();
    Ok(Node { name: String::new(), props: Vec::new(), children: root.children().map(convert_binary).collect() })
}

fn convert_binary(n: NodeHandle) -> Node {
    let props = n
        .attributes()
        .iter()
        .map(|a| match a {
            AttributeValue::Bool(b) => Prop::Bool(*b),
            AttributeValue::I16(x) => Prop::Int(*x as i64),
            AttributeValue::I32(x) => Prop::Int(*x as i64),
            AttributeValue::I64(x) => Prop::Int(*x),
            AttributeValue::F32(x) => Prop::Float(*x as f64),
            AttributeValue::F64(x) => Prop::Float(*x),
            AttributeValue::String(s) => Prop::Str(s.clone()),
            AttributeValue::ArrI32(v) => Prop::ArrI(v.iter().map(|x| *x as i64).collect()),
            AttributeValue::ArrI64(v) => Prop::ArrI(v.clone()),
            AttributeValue::ArrF32(v) => Prop::ArrF(v.clone()),
            AttributeValue::ArrF64(v) => Prop::ArrF(v.iter().map(|x| *x as f32).collect()),
            _ => Prop::Other,
        })
        .collect();
    Node { name: n.name().to_string(), props, children: n.children().map(convert_binary).collect() }
}

/// ASCII FBX 6 uses a different layout (`Properties60`, inline lists) that this loader does not read.
fn check_ascii_version(root: &Node) -> Result<()> {
    let version = root
        .child("FBXHeaderExtension")
        .and_then(|h| h.child("FBXVersion"))
        .and_then(|v| v.num_at(0));
    match version {
        Some(v) if v < 7000.0 => bail!("FBX 6 ASCII is not supported, re-export as FBX 7 (FBXVersion {v})"),
        _ => Ok(()),
    }
}

/// Builds a mesh from a parsed FBX tree (split out so tests can build trees in memory).
pub fn mesh_from_tree(root: &Node) -> Result<Mesh> {
    let objects = root.child("Objects").context("FBX has no Objects section")?;

    let mut models: HashMap<i64, Model> = HashMap::new();
    let mut geometries: HashMap<i64, &Node> = HashMap::new();
    for n in &objects.children {
        let Some(id) = n.num_at(0).map(|x| x as i64) else { continue };
        match n.name.as_str() {
            "Model" => {
                models.insert(id, Model::read(n));
            }
            "Geometry" if n.str_at(2) == Some("Mesh") => {
                geometries.insert(id, n);
            }
            _ => {}
        }
    }
    // Connections: "OO", child, parent.
    let mut geo_model: HashMap<i64, Vec<i64>> = HashMap::new();
    if let Some(conns) = root.child("Connections") {
        for c in conns.children_named("C") {
            if c.str_at(0) != Some("OO") {
                continue;
            }
            let (Some(child), Some(parent)) = (c.num_at(1), c.num_at(2)) else { continue };
            let (child, parent) = (child as i64, parent as i64);
            if geometries.contains_key(&child) && models.contains_key(&parent) {
                geo_model.entry(child).or_default().push(parent);
            } else if let (true, true) = (models.contains_key(&child), models.contains_key(&parent)) {
                if let Some(m) = models.get_mut(&child) {
                    m.parent = Some(parent);
                }
            }
        }
    }
    let up = axis_fix(root);

    let mut vertices: Vec<Vertex> = Vec::new();
    let mut indices: Vec<u32> = Vec::new();
    let mut missing_normals = false;
    let mut missing_uvs = false;
    // Vertex colors (sRGB as stored in the file), one per vertex; `None` for vertices of
    // geometry without a color layer.
    let mut colors: Vec<Option<[f32; 3]>> = Vec::new();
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
            // Geometric transform first (geometry only), then the model's world transform.
            let world = up * world_matrix(&models, owner) * models[&owner].geo;
            let nmat = Mat3::from_mat4(world).inverse().transpose();
            let mut cache: HashMap<(u32, i64, i64, i64), u32> = HashMap::new();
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
                    let key = (geo.cp[corner.pv], geo.normal_key(corner), geo.uv_key(corner), geo.color_key(corner));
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
                        colors.push(geo.color(corner));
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
    let any_colors = colors.iter().any(Option::is_some);
    let mut m = Mesh::new(String::new(), vertices, indices);
    if missing_normals {
        m.compute_smooth_normals();
    }
    if any_colors {
        m.set_colors(colors.into_iter().map(|c| c.unwrap_or([1.0; 3])).collect());
    }
    // Without UVs the mesh is unwrapped (after the colors, which the unwrap carries along).
    if missing_uvs {
        m = crate::autouv::unwrap(&m, &crate::autouv::UnwrapOptions::default());
        m.uvs_generated = true;
    }
    Ok(m)
}

// ------------------------------------------------------------------------------------------
// Scene graph

struct Model {
    /// `T * Roff * Rp * Rpre * R * Rpost^-1 * Rp^-1 * Soff * Sp * S * Sp^-1`.
    local: Mat4,
    /// `GeometricTranslation * GeometricRotation * GeometricScaling`, geometry only.
    geo: Mat4,
    parent: Option<i64>,
}

impl Model {
    fn read(n: &Node) -> Model {
        let props = n.properties70();
        let mut order = 0;
        if let Some(p) = props.get("RotationOrder") {
            order = p.num_at(4).unwrap_or(0.0) as i32;
        }
        let vec = |name: &str, default: Vec3| props.get(name).and_then(|p| p.vec3_at(4)).unwrap_or(default);
        let t = vec("Lcl Translation", Vec3::ZERO);
        let r = vec("Lcl Rotation", Vec3::ZERO);
        let s = vec("Lcl Scaling", Vec3::ONE);
        let pre = vec("PreRotation", Vec3::ZERO);
        let post = vec("PostRotation", Vec3::ZERO);
        let roff = vec("RotationOffset", Vec3::ZERO);
        let rp = vec("RotationPivot", Vec3::ZERO);
        let soff = vec("ScalingOffset", Vec3::ZERO);
        let sp = vec("ScalingPivot", Vec3::ZERO);
        let gt = vec("GeometricTranslation", Vec3::ZERO);
        let gr = vec("GeometricRotation", Vec3::ZERO);
        let gs = vec("GeometricScaling", Vec3::ONE);

        let tr = Mat4::from_translation;
        let local = tr(t)
            * tr(roff)
            * tr(rp)
            * euler(pre, 0)
            * euler(r, order)
            * euler(post, 0).inverse()
            * tr(-rp)
            * tr(soff)
            * tr(sp)
            * Mat4::from_scale(s)
            * tr(-sp);
        let geo = tr(gt) * euler(gr, 0) * Mat4::from_scale(gs);
        Model { local, geo, parent: None }
    }
}

/// Euler angles in degrees. `order` is the FBX `RotationOrder` enum (0 = XYZ, ...).
/// FBX rotation order `XYZ` applies X first.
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

/// Maps the file's coordinate frame (`CoordAxis`, `UpAxis`, `FrontAxis` with their signs) onto
/// Y up. The file's three axes form the basis B = [right, up, front]; the matrix is B^T, which
/// takes right to +X, up to +Y and front to +Z. A left-handed basis gives a mirror, which the
/// winding flip in `mesh_from_tree` handles. Missing or duplicate axes fall back to Y up / Z front.
fn axis_fix(root: &Node) -> Mat4 {
    let props = root
        .child("GlobalSettings")
        .map(|g| g.properties70())
        .unwrap_or_default();
    let get = |name: &str, default: f64| props.get(name).and_then(|p| p.num_at(4)).unwrap_or(default);
    let (up_i, up_s) = (get("UpAxis", 1.0) as i64, get("UpAxisSign", 1.0));
    let (fr_i, fr_s) = (get("FrontAxis", 2.0) as i64, get("FrontAxisSign", 1.0));
    let (co_i, co_s) = (get("CoordAxis", 0.0) as i64, get("CoordAxisSign", 1.0));
    if (up_i, fr_i, co_i) == (1, 2, 0) && up_s > 0.0 && fr_s > 0.0 && co_s > 0.0 {
        return Mat4::IDENTITY;
    }
    let axis = |i: i64, s: f64| {
        let unit = match i {
            0 => Vec3::X,
            1 => Vec3::Y,
            _ => Vec3::Z,
        };
        if s < 0.0 { -unit } else { unit }
    };
    let right = axis(co_i, co_s);
    let up = axis(up_i, up_s);
    let distinct = co_i != up_i && fr_i != up_i && co_i != fr_i;
    let front = if distinct { axis(fr_i, fr_s) } else { right.cross(up) };
    let front = if front.length_squared() > 0.0 { front.normalize() } else { Vec3::Z };
    let b = Mat3::from_cols(right, up, front);
    Mat4::from_mat3(b.transpose())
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
    colors: Option<Layer>,
}

impl Geo {
    fn color(&self, c: &Corner) -> Option<[f32; 3]> {
        let l = self.colors.as_ref()?;
        let i = l.slot(self, c)? * l.width;
        Some([l.data[i], l.data[i + 1], l.data[i + 2]])
    }
    fn color_key(&self, c: &Corner) -> i64 {
        self.colors.as_ref().and_then(|l| l.slot(self, c)).map(|i| i as i64).unwrap_or(-1)
    }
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

fn read_layer(n: &Node, data_name: &str, index_name: &str, width: usize) -> Option<Layer> {
    let mapping = match n.child("MappingInformationType")?.str_at(0)? {
        "ByPolygonVertex" => Mapping::ByPolygonVertex,
        "ByVertice" | "ByVertex" | "ByControlPoint" => Mapping::ByVertex,
        "ByPolygon" => Mapping::ByPolygon,
        "AllSame" => Mapping::AllSame,
        _ => return None,
    };
    let data = n.child(data_name)?.floats();
    let indexed = n.child("ReferenceInformationType").and_then(|r| r.str_at(0)) == Some("IndexToDirect");
    let index = if indexed { n.child(index_name).map(|i| i.ints()).unwrap_or_default() } else { Vec::new() };
    Some(Layer { mapping, data, width, index })
}

fn read_geometry(n: &Node) -> Result<Geo> {
    let verts = n.child("Vertices").context("geometry without Vertices")?.floats();
    let positions: Vec<[f32; 3]> = verts.as_chunks::<3>().0.to_vec();
    let raw = n.child("PolygonVertexIndex").context("geometry without PolygonVertexIndex")?.ints();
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
    let normals = n.child("LayerElementNormal").and_then(|l| read_layer(l, "Normals", "NormalsIndex", 3));
    let uvs = n.child("LayerElementUV").and_then(|l| read_layer(l, "UV", "UVIndex", 2));
    // LayerElementColor stores RGBA; alpha is dropped.
    let colors = n.child("LayerElementColor").and_then(|l| read_layer(l, "Colors", "ColorIndex", 4));
    Ok(Geo { positions, cp, triangles, normals, uvs, colors })
}
