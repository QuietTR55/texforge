//! Project files: a folder with `project.json`, the mesh and one PNG per layer texture.

use crate::camera::CameraBookmark;
use crate::document::{Document, ImageId, Layer, LayerId};
use crate::engine::{Engine, LayerPixels};
use crate::export::ExportSettings;
use crate::mesh::Mesh;
use anyhow::{bail, Context, Result};
use half::f16;
use image::{GrayImage, ImageBuffer, LumaA, RgbaImage};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub enum MeshSource {
    Builtin(String),
    File(PathBuf),
}

impl MeshSource {
    pub fn load(&self) -> Result<Mesh> {
        match self {
            MeshSource::Builtin(name) => builtin_mesh(name),
            MeshSource::File(p) => Mesh::load(p),
        }
    }
}

pub fn builtin_mesh(name: &str) -> Result<Mesh> {
    match name {
        "cube" => Ok(Mesh::rounded_cube(64, 0.12)),
        "sphere" => Ok(Mesh::sphere(96, 48)),
        _ => bail!("unknown built-in mesh '{name}'"),
    }
}

/// Version written into `project.json`. Bump it when the format changes, and teach
/// `load_project` to upgrade older files.
pub const PROJECT_VERSION: u32 = 1;

#[derive(Serialize, Deserialize)]
struct ProjectFile {
    version: u32,
    resolution: u32,
    mesh: MeshSource,
    layers: Vec<Layer>,
    next_id: LayerId,
    /// Images used by fill layers, copied into the project folder. Older files have none.
    #[serde(default)]
    images: Vec<ProjectImage>,
    /// Export settings of this project (absent in older files).
    #[serde(default)]
    export: Option<ExportSettings>,
    /// Saved camera views (absent in older files).
    #[serde(default)]
    cameras: Vec<CameraBookmark>,
    /// Reference images shown in the Reference window. Missing files are skipped on load.
    #[serde(default)]
    references: Vec<PathBuf>,
}

#[derive(Serialize, Deserialize)]
struct ProjectImage {
    id: ImageId,
    name: String,
    /// Path relative to the project folder.
    file: String,
}

/// An image file read from a project, to register with `LoadedProject::install_images`.
pub struct LoadedImage {
    pub id: ImageId,
    pub name: String,
    pub bytes: Vec<u8>,
}

pub struct LoadedProject {
    pub mesh: Mesh,
    pub mesh_source: MeshSource,
    pub resolution: u32,
    pub doc: Document,
    pub pixels: HashMap<LayerId, LayerPixels>,
    pub images: Vec<LoadedImage>,
    /// Export settings saved with the project, if any.
    pub export: Option<ExportSettings>,
    /// Camera bookmarks saved with the project.
    pub cameras: Vec<CameraBookmark>,
    /// Reference image paths saved with the project (not checked for existence).
    pub references: Vec<PathBuf>,
    /// Baked mesh maps (AO, thickness); empty for projects saved without them.
    pub bakes: crate::engine::bake::BakedData,
    /// Color ID map source and image; empty for projects saved without them.
    pub id: crate::engine::idmask::IdData,
    /// High-poly baked normal (see `hpbake`).
    pub hp_bake: Option<crate::hpbake::BakedFile>,
}

impl LoadedProject {
    /// Registers the project's images with the engine. Call after `Engine::clear_all_layers`
    /// and before the first composite. Images that fail to decode are skipped (their fills
    /// fall back to the constant material) and reported in the returned list.
    pub fn install_images(&self, engine: &mut Engine) -> Vec<String> {
        let mut errors = Vec::new();
        for img in &self.images {
            if let Err(e) = engine.register_image(img.id, &img.name, img.bytes.clone()) {
                errors.push(format!("{e:#}"));
            }
        }
        errors
    }
}

pub fn save_project(dir: &Path, engine: &Engine, doc: &Document, mesh: &MeshSource) -> Result<()> {
    save_project_with_export(dir, engine, doc, mesh, None)
}

/// Like `save_project`, also storing the export settings in `project.json`.
pub fn save_project_with_export(
    dir: &Path,
    engine: &Engine,
    doc: &Document,
    mesh: &MeshSource,
    export: Option<&ExportSettings>,
) -> Result<()> {
    save_project_full(dir, engine, doc, mesh, export, &[], &[])
}

/// Like `save_project_with_export`, also storing camera bookmarks and reference image paths.
pub fn save_project_full(
    dir: &Path,
    engine: &Engine,
    doc: &Document,
    mesh: &MeshSource,
    export: Option<&ExportSettings>,
    cameras: &[CameraBookmark],
    references: &[PathBuf],
) -> Result<()> {
    std::fs::create_dir_all(dir)?;
    // Keep single-file meshes inside the project so it can be moved around.
    let mesh = match mesh {
        MeshSource::File(p) => {
            let ext = p.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
            if (ext == "obj" || ext == "glb" || ext == "fbx") && p.parent() != Some(dir) {
                let dst = dir.join(format!("mesh.{ext}"));
                std::fs::copy(p, &dst).with_context(|| format!("copying mesh {}", p.display()))?;
                MeshSource::File(PathBuf::from(format!("mesh.{ext}")))
            } else if p.parent() == Some(dir) {
                MeshSource::File(PathBuf::from(p.file_name().unwrap()))
            } else {
                MeshSource::File(std::fs::canonicalize(p).unwrap_or_else(|_| p.clone()))
            }
        }
        b => b.clone(),
    };
    let n = engine.res;
    // The readback goes through the engine, one layer at a time. The PNG encoding of a few
    // layers at once runs in parallel, so only that many readbacks are in memory.
    for group in doc.layers.chunks(layer_threads()) {
        let batch: Vec<(&Layer, LayerPixels)> = group.iter().filter_map(|l| engine.read_layer(l.id).map(|px| (l, px))).collect();
        std::thread::scope(|s| {
            let handles: Vec<_> = batch.into_iter().map(|(layer, px)| s.spawn(move || write_layer_pngs(dir, n, layer, px))).collect();
            handles.into_iter().map(|h| h.join().expect("png encoder panicked")).collect::<Result<Vec<()>>>()
        })?;
    }
    // Images used by fill layers are copied in, so the project is self-contained.
    let mut used: Vec<ImageId> = doc.layers.iter().flat_map(|l| l.sources.image_ids()).collect();
    used.sort_unstable();
    used.dedup();
    let mut images = Vec::new();
    for id in used {
        let Some(img) = engine.image(id) else { continue };
        let ext = Path::new(&img.name)
            .extension()
            .and_then(|e| e.to_str())
            .map(|e| e.to_ascii_lowercase())
            .filter(|e| matches!(e.as_str(), "png" | "jpg" | "jpeg" | "tga"))
            .unwrap_or_else(|| "png".into());
        let file = format!("images/image_{id}.{ext}");
        std::fs::create_dir_all(dir.join("images"))?;
        std::fs::write(dir.join(&file), &img.bytes).with_context(|| format!("writing {file}"))?;
        images.push(ProjectImage { id, name: img.name.clone(), file });
    }
    let pf = ProjectFile {
        version: PROJECT_VERSION,
        resolution: n,
        mesh,
        layers: doc.layers.clone(),
        next_id: doc.next_id,
        images,
        export: export.cloned(),
        cameras: cameras.to_vec(),
        references: references.to_vec(),
    };
    std::fs::write(dir.join("project.json"), serde_json::to_string_pretty(&pf)?)?;
    crate::engine::bake::save_bakes(dir, engine)?;
    crate::engine::idmask::save_id_map(dir, engine)?;
    crate::hpbake::save_baked(dir, n, engine.read_baked_normal().as_deref(), &engine.hp.settings)?;
    Ok(())
}

/// How many layers are encoded or decoded at once.
fn layer_threads() -> usize {
    std::thread::available_parallelism().map_or(1, |t| t.get()).clamp(1, 8)
}

/// Writes one layer's PNGs (color, roughness/metallic, height, mask).
fn write_layer_pngs(dir: &Path, n: u32, layer: &Layer, px: LayerPixels) -> Result<()> {
    let base = dir.join(format!("layer_{}", layer.id));
    if !layer.is_mask_only() {
        RgbaImage::from_raw(n, n, px.a).context("layer a")?.save(base.with_extension("a.png"))?;
        RgbaImage::from_raw(n, n, px.b).context("layer b")?.save(base.with_extension("b.png"))?;
        let hf: &[f16] = bytemuck::cast_slice(&px.h);
        let h16: Vec<u16> = hf.iter().map(|v| (v.to_f32().clamp(0.0, 1.0) * 65535.0 + 0.5) as u16).collect();
        ImageBuffer::<LumaA<u16>, Vec<u16>>::from_raw(n, n, h16)
            .context("layer h")?
            .save(base.with_extension("h.png"))?;
    }
    GrayImage::from_raw(n, n, px.mask).context("mask")?.save(base.with_extension("mask.png"))?;
    Ok(())
}

/// Reads one layer's PNGs back (the inverse of `write_layer_pngs`).
fn read_layer_pngs(dir: &Path, n: u32, layer: &Layer) -> Result<(LayerId, LayerPixels)> {
    let base = dir.join(format!("layer_{}", layer.id));
    let mask = image::open(base.with_extension("mask.png"))?.to_luma8();
    let mut px = LayerPixels { size: n, a: Vec::new(), b: Vec::new(), h: Vec::new(), mask: mask.into_raw() };
    if !layer.is_mask_only() {
        px.a = image::open(base.with_extension("a.png"))?.to_rgba8().into_raw();
        px.b = image::open(base.with_extension("b.png"))?.to_rgba8().into_raw();
        let h = image::open(base.with_extension("h.png"))?.to_luma_alpha16().into_raw();
        let hf: Vec<f16> = h.iter().map(|v| f16::from_f32(*v as f32 / 65535.0)).collect();
        px.h = bytemuck::cast_slice(&hf).to_vec();
    }
    Ok((layer.id, px))
}

pub fn load_project(dir: &Path) -> Result<LoadedProject> {
    let text = std::fs::read_to_string(dir.join("project.json")).context("project.json not found in folder")?;
    // Check the version before the rest, so a newer project gets a clear message rather than
    // a parse error about some field.
    #[derive(Deserialize)]
    struct Version {
        version: u32,
    }
    let v: Version = serde_json::from_str(&text).context("project.json has no version")?;
    if v.version > PROJECT_VERSION {
        bail!(
            "this project was saved by a newer TexForge (format {}, this build reads up to {PROJECT_VERSION})",
            v.version
        );
    }
    let pf: ProjectFile = serde_json::from_str(&text).context("reading project.json")?;
    let mesh_source = match pf.mesh {
        MeshSource::File(p) if p.is_relative() => MeshSource::File(dir.join(p)),
        m => m,
    };
    let mesh = mesh_source.load()?;
    let n = pf.resolution;
    // Decoding runs a few layers at once.
    let mut pixels = HashMap::new();
    for group in pf.layers.chunks(layer_threads()) {
        let decoded = std::thread::scope(|s| {
            let handles: Vec<_> = group.iter().map(|layer| s.spawn(move || read_layer_pngs(dir, n, layer))).collect();
            handles.into_iter().map(|h| h.join().expect("png decoder panicked")).collect::<Result<Vec<_>>>()
        })?;
        pixels.extend(decoded);
    }
    let mut images = Vec::new();
    for img in &pf.images {
        let rel = Path::new(&img.file);
        if !rel.is_relative() || rel.components().any(|c| matches!(c, std::path::Component::ParentDir)) {
            log::warn!("ignoring project image with unsafe path {}", img.file);
            continue;
        }
        match std::fs::read(dir.join(&img.file)) {
            Ok(bytes) => images.push(LoadedImage { id: img.id, name: img.name.clone(), bytes }),
            Err(e) => log::warn!("project image {} is missing: {e}", img.file),
        }
    }
    let doc = Document {
        selected: pf.layers.last().map(|l| l.id),
        layers: pf.layers,
        next_id: pf.next_id,
    };
    Ok(LoadedProject { mesh, mesh_source, resolution: n, doc, pixels, images, export: pf.export, cameras: pf.cameras, references: pf.references, bakes: crate::engine::bake::load_bakes(dir), id: crate::engine::idmask::load_id_map(dir), hp_bake: crate::hpbake::load_baked(dir)? })
}

/// Which channel an imported image fills.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ImportChannel {
    BaseColor,
    Roughness,
    Metallic,
    Height,
}

impl ImportChannel {
    pub const ALL: [ImportChannel; 4] =
        [ImportChannel::BaseColor, ImportChannel::Roughness, ImportChannel::Metallic, ImportChannel::Height];
    pub fn label(self) -> &'static str {
        match self {
            ImportChannel::BaseColor => "Base color",
            ImportChannel::Roughness => "Roughness",
            ImportChannel::Metallic => "Metallic",
            ImportChannel::Height => "Height",
        }
    }
}

/// Turns an existing texture map into paint-layer pixels at `res`×`res`: the chosen channel
/// is fully opaque, every other channel is left empty (transparent). Grayscale maps use
/// luminance; base color keeps the image's alpha.
pub fn import_map(path: &Path, channel: ImportChannel, res: u32) -> Result<LayerPixels> {
    let img = image::open(path).with_context(|| format!("reading {}", path.display()))?;
    let img = if img.width() != res || img.height() != res {
        img.resize_exact(res, res, image::imageops::FilterType::Lanczos3)
    } else {
        img
    };
    let n = (res * res) as usize;
    let mut a = vec![0u8; n * 4];
    let mut b = vec![0u8; n * 4];
    let mut h = vec![f16::ZERO; n * 2];
    match channel {
        ImportChannel::BaseColor => a = img.to_rgba8().into_raw(),
        ImportChannel::Roughness | ImportChannel::Metallic => {
            let (v, a_) = if channel == ImportChannel::Roughness { (0, 2) } else { (1, 3) };
            for (i, l) in img.to_luma8().into_raw().into_iter().enumerate() {
                b[i * 4 + v] = l;
                b[i * 4 + a_] = 255;
            }
        }
        ImportChannel::Height => {
            for (i, l) in img.to_luma16().into_raw().into_iter().enumerate() {
                h[i * 2] = f16::from_f32(l as f32 / 65535.0);
                h[i * 2 + 1] = f16::ONE;
            }
        }
    }
    Ok(LayerPixels { size: res, a, b, h: bytemuck::cast_slice(&h).to_vec(), mask: vec![255; n] })
}
