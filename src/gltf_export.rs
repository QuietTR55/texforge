//! glTF 2.0 export of the textured mesh: one `.glb` (default) or a `.gltf` with its `.bin` and
//! PNG files. The JSON is written by hand (buffers, accessors, one mesh, one PBR material).
//! The textures come from the built-in glTF export template, packed in memory.

use crate::engine::Engine;
use crate::export::{template_png_bytes, ExportSettings, ExportTemplate, Preset};
use crate::export_template::{BitDepth, Channel, ChannelSource, Layout, OutputFile};
use crate::mesh::Mesh;
use anyhow::{bail, Context, Result};
use half::f16;
use image::{ImageBuffer, Rgb};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GltfOptions {
    /// Undo the mesh normalization: positions in the units of the source file (default).
    pub original_scale: bool,
}

impl Default for GltfOptions {
    fn default() -> Self {
        GltfOptions { original_scale: true }
    }
}

/// The glTF `alphaMode` of a material.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AlphaMode {
    Opaque,
    /// Hard cutout: every texel is fully transparent or fully opaque; cutoff 0.5.
    Mask,
    Blend,
}

impl AlphaMode {
    pub fn label(self) -> &'static str {
        match self {
            AlphaMode::Opaque => "OPAQUE",
            AlphaMode::Mask => "MASK",
            AlphaMode::Blend => "BLEND",
        }
    }
}

/// The alpha mode for the opacities of the covered texels: OPAQUE when all are at least 0.999;
/// MASK when all are at most 0.01 or at least 0.99 (a cutout); else BLEND.
pub fn alpha_mode_of(opacity: &[f32]) -> AlphaMode {
    if opacity.iter().all(|&o| o >= 0.999) {
        AlphaMode::Opaque
    } else if opacity.iter().all(|&o| o <= 0.01 || o >= 0.99) {
        AlphaMode::Mask
    } else {
        AlphaMode::Blend
    }
}

/// The glTF textures: all PNG bytes, already packed by the export template.
pub struct PbrImages {
    /// RGBA: base color + alpha (the composited opacity).
    pub base_color: Vec<u8>,
    /// RGB: R = occlusion (baked AO, white when unbaked), G = roughness, B = metallic.
    pub orm: Vec<u8>,
    /// Tangent-space normal, OpenGL convention.
    pub normal: Vec<u8>,
    /// Emissive rgb, only when the project has emissive anywhere.
    pub emissive: Option<Vec<u8>>,
    /// From the opacity of the covered texels (see `alpha_mode_of`).
    pub alpha_mode: AlphaMode,
    /// Emissive multiplier, written as KHR_materials_emissive_strength when it isn't 1.
    pub emissive_strength: f32,
}

/// The built-in glTF template with the base color file carrying alpha (the other files are
/// the `Preset::Gltf` ones: base color, ORM, normal).
pub fn gltf_template() -> ExportTemplate {
    let mut t = Preset::Gltf.template();
    t.files[0] = OutputFile {
        map: "BaseColor".into(),
        layout: Layout::Rgba,
        r: ChannelSource::new(Channel::BaseR),
        g: ChannelSource::new(Channel::BaseG),
        b: ChannelSource::new(Channel::BaseB),
        a: ChannelSource::new(Channel::Opacity),
        depth: BitDepth::Auto,
    };
    t
}

/// Packs the glTF textures of the composited engine. Composite first.
pub fn pbr_images(engine: &Engine, s: &ExportSettings) -> Result<PbrImages> {
    let mut s = s.clone();
    s.size = None; // glTF always uses the texture resolution
    let t = gltf_template();
    let mut pngs = template_png_bytes(engine, &t, &s)?.into_iter();
    let mut next = || pngs.next().context("glTF template produced too few files");
    let base_color = next()?;
    let orm = next()?;
    let normal = next()?;
    // Only texels inside the UV islands decide the alpha mode: the gaps between islands are
    // always empty (padding copies the nearest island texel, so they are not judged).
    let ext = engine.read_material_ext_padded(s.padding);
    let covered = engine.coverage_mask();
    let opacity: Vec<f32> = covered.iter().zip(ext.chunks(4)).filter(|(cov, _)| **cov).map(|(_, e)| e[3].to_f32()).collect();
    let alpha_mode = alpha_mode_of(&opacity);
    let emissive = encode_emissive(&ext, engine.res)?;
    Ok(PbrImages { base_color, orm, normal, emissive, alpha_mode, emissive_strength: s.emissive_intensity.clamp(0.0, 16.0) })
}

/// 8-bit RGB PNG of the emissive rgb, or None when it is black everywhere.
fn encode_emissive(ext: &[f16], res: u32) -> Result<Option<Vec<u8>>> {
    let texel = |i: usize| [ext[i * 4].to_f32(), ext[i * 4 + 1].to_f32(), ext[i * 4 + 2].to_f32()];
    let n = (res * res) as usize;
    if n == 0 || ext.len() < n * 4 || (0..n).all(|i| texel(i).iter().all(|&v| v <= 0.0)) {
        return Ok(None);
    }
    let to8 = |v: f32| (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
    let img = ImageBuffer::<Rgb<u8>, _>::from_fn(res, res, |x, y| {
        let c = texel((y * res + x) as usize);
        Rgb([to8(c[0]), to8(c[1]), to8(c[2])])
    });
    let mut bytes = Vec::new();
    image::DynamicImage::ImageRgb8(img).write_to(&mut std::io::Cursor::new(&mut bytes), image::ImageFormat::Png)?;
    Ok(Some(bytes))
}

/// Buffer under construction: 4-byte aligned views.
struct Bin {
    data: Vec<u8>,
    views: Vec<Value>,
}

impl Bin {
    fn push(&mut self, bytes: &[u8], target: Option<u32>) -> usize {
        while !self.data.len().is_multiple_of(4) {
            self.data.push(0);
        }
        let mut v = json!({ "buffer": 0, "byteOffset": self.data.len(), "byteLength": bytes.len() });
        if let Some(t) = target {
            v["target"] = json!(t);
        }
        self.data.extend_from_slice(bytes);
        self.views.push(v);
        self.views.len() - 1
    }
}

fn f32_bytes(v: impl Iterator<Item = f32>) -> Vec<u8> {
    v.flat_map(|f| f.to_le_bytes()).collect()
}

/// The glTF JSON, the binary buffer, and (for `.gltf` output) the image files `(name, bytes)`
/// that the JSON refers to by URI. With `embed` the images are buffer views in `bin`.
struct Document {
    json: Value,
    bin: Vec<u8>,
    files: Vec<(String, Vec<u8>)>,
}

fn document(mesh: &Mesh, opts: &GltfOptions, images: &PbrImages, embed: bool, stem: &str) -> Result<Document> {
    if mesh.vertices.is_empty() || mesh.indices.len() < 3 {
        bail!("the mesh has no triangles to export");
    }
    let nv = mesh.vertices.len();
    if let Some(bad) = mesh.indices.iter().find(|&&i| i as usize >= nv) {
        bail!("mesh index {bad} out of range ({nv} vertices)");
    }
    // Stored = (original - center) / scale.
    let (center, scale) = if opts.original_scale { (mesh.normalization.0.to_array(), mesh.normalization.1) } else { ([0.0; 3], 1.0) };
    let pos: Vec<[f32; 3]> = mesh
        .vertices
        .iter()
        .map(|v| [v.pos[0] * scale + center[0], v.pos[1] * scale + center[1], v.pos[2] * scale + center[2]])
        .collect();
    let mut min = [f32::MAX; 3];
    let mut max = [f32::MIN; 3];
    for p in &pos {
        for k in 0..3 {
            min[k] = min[k].min(p[k]);
            max[k] = max[k].max(p[k]);
        }
    }

    let mut bin = Bin { data: Vec::new(), views: Vec::new() };
    let v_pos = bin.push(&f32_bytes(pos.iter().flatten().copied()), Some(34962));
    let v_nrm = bin.push(&f32_bytes(mesh.vertices.iter().flat_map(|v| v.normal)), Some(34962));
    // glTF's bitangent is cross(N, T) * w pointing up the image (towards V = 0, the green
    // axis of an OpenGL normal map); TexForge's points down the image (+V, see
    // `Vertex::tangent`), so the handedness flips.
    let v_tan = bin.push(&f32_bytes(mesh.vertices.iter().flat_map(|v| [v.tangent[0], v.tangent[1], v.tangent[2], -v.tangent[3]])), Some(34962));
    // TexForge stores UVs in image convention (V = 0 at the top row), which is glTF's
    // convention too: OBJ and FBX V is flipped on load, glTF V is read as is. So UVs are
    // written unchanged.
    let v_uv = bin.push(&f32_bytes(mesh.vertices.iter().flat_map(|v| v.uv)), Some(34962));
    let idx: Vec<u8> = mesh.indices.iter().flat_map(|i| i.to_le_bytes()).collect();
    let v_idx = bin.push(&idx, Some(34963));

    let accessor = |view: usize, ctype: u32, count: usize, ty: &str| json!({ "bufferView": view, "componentType": ctype, "count": count, "type": ty });
    let accessors = vec![
        {
            let mut a = accessor(v_pos, 5126, nv, "VEC3");
            a["min"] = json!(min);
            a["max"] = json!(max);
            a
        },
        accessor(v_nrm, 5126, nv, "VEC3"),
        accessor(v_tan, 5126, nv, "VEC4"),
        accessor(v_uv, 5126, nv, "VEC2"),
        accessor(v_idx, 5125, mesh.indices.len(), "SCALAR"),
    ];

    let mut files = Vec::new();
    let mut image_json = Vec::new();
    let named = [("basecolor", &images.base_color), ("orm", &images.orm), ("normal", &images.normal)];
    let mut pngs: Vec<(&str, &Vec<u8>)> = named.to_vec();
    if let Some(e) = &images.emissive {
        pngs.push(("emissive", e));
    }
    for (kind, bytes) in &pngs {
        if embed {
            let view = bin.push(bytes, None);
            image_json.push(json!({ "bufferView": view, "mimeType": "image/png" }));
        } else {
            let name = format!("{stem}_{kind}.png");
            image_json.push(json!({ "uri": name }));
            files.push((name, (*bytes).clone()));
        }
    }

    let mut textures = vec![json!({ "source": 0 }), json!({ "source": 1 }), json!({ "source": 2 })];
    let mut extensions_used = Vec::new();
    let mut material = json!({
        "name": mesh.name,
        "pbrMetallicRoughness": {
            "baseColorTexture": { "index": 0 },
            "metallicRoughnessTexture": { "index": 1 },
            "metallicFactor": 1.0,
            "roughnessFactor": 1.0
        },
        "normalTexture": { "index": 2 },
        "occlusionTexture": { "index": 1 },
        "alphaMode": images.alpha_mode.label(),
        "doubleSided": false
    });
    if images.alpha_mode == AlphaMode::Mask {
        material["alphaCutoff"] = json!(0.5);
    }
    if images.emissive.is_some() {
        textures.push(json!({ "source": 3 }));
        material["emissiveTexture"] = json!({ "index": 3 });
        material["emissiveFactor"] = json!([1.0, 1.0, 1.0]);
        if (images.emissive_strength - 1.0).abs() > 1e-6 {
            material["extensions"] = json!({ "KHR_materials_emissive_strength": { "emissiveStrength": images.emissive_strength } });
            extensions_used.push("KHR_materials_emissive_strength");
        }
    }

    let mut buffer = json!({ "byteLength": bin.data.len() });
    if !embed {
        buffer["uri"] = json!(format!("{stem}.bin"));
    }
    let mut json = json!({
        "asset": { "version": "2.0", "generator": "TexForge" },
        "scene": 0,
        "scenes": [{ "nodes": [0] }],
        "nodes": [{ "mesh": 0, "name": mesh.name }],
        "meshes": [{
            "name": mesh.name,
            "primitives": [{
                "attributes": { "POSITION": 0, "NORMAL": 1, "TANGENT": 2, "TEXCOORD_0": 3 },
                "indices": 4,
                "material": 0,
                "mode": 4
            }]
        }],
        "materials": [material],
        "textures": textures,
        "images": image_json,
        "samplers": [{}],
        "accessors": accessors,
        "bufferViews": bin.views,
        "buffers": [buffer]
    });
    if !extensions_used.is_empty() {
        json["extensionsUsed"] = json!(extensions_used);
    }
    Ok(Document { json, bin: bin.data, files })
}

/// The `.glb` container: header, JSON chunk (space padded), BIN chunk (zero padded).
pub fn glb_bytes(mesh: &Mesh, opts: &GltfOptions, images: &PbrImages) -> Result<Vec<u8>> {
    let doc = document(mesh, opts, images, true, "model")?;
    let mut j = serde_json::to_vec(&doc.json)?;
    while !j.len().is_multiple_of(4) {
        j.push(b' ');
    }
    let mut b = doc.bin;
    while !b.len().is_multiple_of(4) {
        b.push(0);
    }
    let total = 12 + 8 + j.len() + 8 + b.len();
    let total = u32::try_from(total).context("model too large for a GLB file")?;
    let mut out = Vec::with_capacity(total as usize);
    out.extend_from_slice(b"glTF");
    out.extend_from_slice(&2u32.to_le_bytes());
    out.extend_from_slice(&total.to_le_bytes());
    out.extend_from_slice(&(j.len() as u32).to_le_bytes());
    out.extend_from_slice(b"JSON");
    out.extend_from_slice(&j);
    out.extend_from_slice(&(b.len() as u32).to_le_bytes());
    out.extend_from_slice(b"BIN\0");
    out.extend_from_slice(&b);
    Ok(out)
}

/// Writes the model to `path`: `.gltf` writes the JSON with a `.bin` and PNG files next to it;
/// any other extension writes a single `.glb`. Returns the files written. Composite first.
pub fn export_model(engine: &Engine, opts: &GltfOptions, s: &ExportSettings, path: &Path) -> Result<Vec<PathBuf>> {
    let images = pbr_images(engine, s)?;
    let dir = path.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new("."));
    let is_gltf = path.extension().is_some_and(|e| e.eq_ignore_ascii_case("gltf"));
    if !is_gltf {
        let bytes = glb_bytes(&engine.mesh, opts, &images)?;
        std::fs::write(path, bytes).with_context(|| format!("writing {}", path.display()))?;
        return Ok(vec![path.to_path_buf()]);
    }
    let stem: String = path
        .file_stem()
        .map(|s| s.to_string_lossy().chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' { c } else { '_' }).collect())
        .unwrap_or_else(|| "model".into());
    let doc = document(&engine.mesh, opts, &images, false, &stem)?;
    let mut written = Vec::new();
    let json_path = dir.join(format!("{stem}.gltf"));
    let bin_path = dir.join(format!("{stem}.bin"));
    std::fs::write(&json_path, serde_json::to_vec_pretty(&doc.json)?).with_context(|| format!("writing {}", json_path.display()))?;
    std::fs::write(&bin_path, &doc.bin).with_context(|| format!("writing {}", bin_path.display()))?;
    written.push(json_path);
    written.push(bin_path);
    for (name, bytes) in doc.files {
        let p = dir.join(&name);
        std::fs::write(&p, bytes).with_context(|| format!("writing {}", p.display()))?;
        written.push(p);
    }
    Ok(written)
}
