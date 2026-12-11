//! Project files: a folder with `project.json`, the mesh and one PNG per layer texture.

use crate::camera::CameraBookmark;
use crate::document::{Document, GeometryMask, ImageId, Layer, LayerId};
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
    /// Geometry mask (absent in older files).
    #[serde(default)]
    geometry_mask: GeometryMask,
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

/// Writes a folder so that a crash or error never destroys the previous contents. `write`
/// fills a temporary sibling `<name>.tmp-<pid>`; on success the old folder is renamed to
/// `<name>.bak`, the new one renamed into place, and the backup removed. If the swap fails
/// the old folder is put back. A `.bak` left by a crash is restored on the next save. Files in
/// the old folder that a save doesn't write are moved into the new one.
pub fn write_atomically(dir: &Path, write: impl FnOnce(&Path) -> Result<()>) -> Result<()> {
    let name = dir.file_name().context("project path has no folder name")?.to_string_lossy().into_owned();
    let parent = dir.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new("."));
    std::fs::create_dir_all(parent)?;
    let tmp = parent.join(format!("{name}.tmp-{}", std::process::id()));
    let bak = parent.join(format!("{name}.bak"));
    if !dir.exists() && bak.exists() {
        std::fs::rename(&bak, dir).context("restoring the previous save after an interrupted save")?;
    }
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(&tmp)?;
    if let Err(e) = write(&tmp) {
        let _ = std::fs::remove_dir_all(&tmp);
        return Err(e);
    }
    let had_old = dir.exists();
    let _ = std::fs::remove_dir_all(&bak);
    if had_old {
        std::fs::rename(dir, &bak).context("moving the previous save aside")?;
    }
    if let Err(e) = std::fs::rename(&tmp, dir) {
        if had_old {
            let _ = std::fs::rename(&bak, dir);
        }
        let _ = std::fs::remove_dir_all(&tmp);
        return Err(e).context("putting the new save in place");
    }
    if had_old {
        // Entries the project doesn't own (the user's own files, if the folder held any) are
        // moved over from the old folder. The backup is only removed once all of them made it.
        let mut kept_all = true;
        for entry in std::fs::read_dir(&bak)?.flatten() {
            let file = entry.file_name();
            let name = file.to_string_lossy();
            if is_project_entry(&name) || dir.join(&file).exists() {
                continue;
            }
            if let Err(e) = std::fs::rename(entry.path(), dir.join(&file)) {
                log::warn!("could not carry {name} over to the new save: {e}");
                kept_all = false;
            }
        }
        if kept_all {
            let _ = std::fs::remove_dir_all(&bak);
        } else {
            log::warn!("the previous save stays in {}", bak.display());
        }
    }
    Ok(())
}

/// Files and folders a project save writes (or wrote in an older save). Anything else in a
/// project folder belongs to the user and survives a save.
/// Copies the `.mtl` files an OBJ names in `mtllib` lines next to it into `dir`, so its file
/// materials (and the Color ID map built from them) survive a save. Only plain file names
/// beside the OBJ are copied; a missing one is skipped (the mesh then loads as one material).
fn copy_obj_materials(obj: &Path, dir: &Path) {
    let (Ok(text), Some(src_dir)) = (std::fs::read_to_string(obj), obj.parent()) else { return };
    for line in text.lines() {
        let Some(rest) = line.trim_start().strip_prefix("mtllib") else { continue };
        for name in rest.split_whitespace() {
            let plain = Path::new(name).file_name().is_some_and(|f| f == std::ffi::OsStr::new(name));
            let src = src_dir.join(name);
            if plain && src.is_file() && src_dir != dir {
                if let Err(e) = std::fs::copy(&src, dir.join(name)) {
                    log::warn!("could not copy material file {}: {e}", src.display());
                }
            }
        }
    }
}

fn is_project_entry(name: &str) -> bool {
    matches!(name, "project.json" | "images" | "hp_bake.json" | "id_map.json" | "bake.json" | "recovery.json")
        || name.starts_with("layer_")
        || name.starts_with("bake_")
        || name.starts_with("mesh.")
}

/// Like `save_project`, also storing the export settings in `project.json`. The folder is
/// replaced atomically (see `write_atomically`).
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
/// The folder is replaced atomically (see `write_atomically`).
pub fn save_project_full(
    dir: &Path,
    engine: &Engine,
    doc: &Document,
    mesh: &MeshSource,
    export: Option<&ExportSettings>,
    cameras: &[CameraBookmark],
    references: &[PathBuf],
) -> Result<()> {
    write_atomically(dir, |tmp| write_project_files(tmp, dir, engine, doc, mesh, export, cameras, references))
}

#[allow(clippy::too_many_arguments)]
fn write_project_files(
    dir: &Path,
    target: &Path,
    engine: &Engine,
    doc: &Document,
    mesh: &MeshSource,
    export: Option<&ExportSettings>,
    cameras: &[CameraBookmark],
    references: &[PathBuf],
) -> Result<()> {
    std::fs::create_dir_all(dir)?;
    // Keep single-file meshes inside the project so it can be moved around. A mesh that lives
    // in the project being replaced is copied too, since that folder is moved aside.
    let mesh = match mesh {
        MeshSource::File(p) => {
            let ext = p.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
            if p.parent() == Some(target) {
                let name = p.file_name().context("mesh file name")?;
                std::fs::copy(p, dir.join(name)).with_context(|| format!("copying mesh {}", p.display()))?;
                MeshSource::File(PathBuf::from(name))
            } else if ext == "obj" || ext == "glb" || ext == "fbx" {
                let dst = dir.join(format!("mesh.{ext}"));
                std::fs::copy(p, &dst).with_context(|| format!("copying mesh {}", p.display()))?;
                if ext == "obj" {
                    copy_obj_materials(p, dir);
                }
                MeshSource::File(PathBuf::from(format!("mesh.{ext}")))
            } else {
                MeshSource::File(std::fs::canonicalize(p).unwrap_or_else(|_| p.clone()))
            }
        }
        b => b.clone(),
    };
    let n = engine.res;
    // The readback goes through the engine, one layer at a time. The PNG encoding of a few
    // layers at once runs in parallel, so only that many readbacks are in memory. A layer the
    // engine doesn't hold is saved blank, so every layer in project.json has its PNGs (the
    // folder is replaced whole, so there is no older file to fall back on).
    let blank = || LayerPixels {
        size: n,
        a: vec![0; (n * n * 4) as usize],
        b: vec![0; (n * n * 4) as usize],
        h: vec![0; (n * n * 4) as usize],
        mask: vec![0; (n * n) as usize],
        ..Default::default()
    };
    for group in doc.layers.chunks(layer_threads()) {
        let batch: Vec<(&Layer, LayerPixels)> = group.iter().map(|l| (l, engine.read_layer(l.id).unwrap_or_else(blank))).collect();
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
        geometry_mask: doc.geometry_mask.clone(),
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
        // Emissive and opacity are optional: layers from before them have no pixels here.
        if !px.e.is_empty() {
            RgbaImage::from_raw(n, n, px.e).context("layer e")?.save(base.with_extension("e.png"))?;
        }
        if !px.o.is_empty() {
            ImageBuffer::<LumaA<u8>, Vec<u8>>::from_raw(n, n, px.o).context("layer o")?.save(base.with_extension("o.png"))?;
        }
        // Normal (rg encoded xy, coverage in a): optional, like E and O.
        if !px.n.is_empty() {
            RgbaImage::from_raw(n, n, px.n).context("layer n")?.save(base.with_extension("n.png"))?;
        }
    }
    GrayImage::from_raw(n, n, px.mask).context("mask")?.save(base.with_extension("mask.png"))?;
    Ok(())
}

/// Reads one layer's PNGs back (the inverse of `write_layer_pngs`).
fn read_layer_pngs(dir: &Path, n: u32, layer: &Layer) -> Result<(LayerId, LayerPixels)> {
    let base = dir.join(format!("layer_{}", layer.id));
    let mask = open_sized(&base.with_extension("mask.png"), n, layer.id)?.to_luma8();
    let mut px = LayerPixels { size: n, a: Vec::new(), b: Vec::new(), h: Vec::new(), mask: mask.into_raw(), ..Default::default() };
    if !layer.is_mask_only() {
        px.a = open_sized(&base.with_extension("a.png"), n, layer.id)?.to_rgba8().into_raw();
        px.b = open_sized(&base.with_extension("b.png"), n, layer.id)?.to_rgba8().into_raw();
        let h = open_sized(&base.with_extension("h.png"), n, layer.id)?.to_luma_alpha16().into_raw();
        let hf: Vec<f16> = h.iter().map(|v| f16::from_f32(*v as f32 / 65535.0)).collect();
        px.h = bytemuck::cast_slice(&hf).to_vec();
        // Missing files mean the project predates the channel: the layer keeps empty E/O.
        if base.with_extension("e.png").exists() {
            px.e = open_sized(&base.with_extension("e.png"), n, layer.id)?.to_rgba8().into_raw();
        }
        if base.with_extension("o.png").exists() {
            px.o = open_sized(&base.with_extension("o.png"), n, layer.id)?.to_luma_alpha8().into_raw();
        }
        // Older projects have no normal either: the layer keeps it empty.
        if base.with_extension("n.png").exists() {
            px.n = open_sized(&base.with_extension("n.png"), n, layer.id)?.to_rgba8().into_raw();
        }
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
    let mut pf: ProjectFile = serde_json::from_str(&text).context("reading project.json")?;
    crate::robust::check_resolution(pf.resolution).context("project.json")?;
    sanitize_layers(&mut pf.layers)?;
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
        geometry_mask: pf.geometry_mask,
    };
    Ok(LoadedProject { mesh, mesh_source, resolution: n, doc, pixels, images, export: pf.export, cameras: pf.cameras, references: pf.references, bakes: crate::engine::bake::load_bakes(dir), id: crate::engine::idmask::load_id_map(dir), hp_bake: crate::hpbake::load_baked(dir)? })
}

/// Opens one layer PNG and checks that it is `n`×`n`.
fn open_sized(path: &Path, n: u32, layer: LayerId) -> Result<image::DynamicImage> {
    let img = image::open(path).with_context(|| format!("layer {layer}: reading {}", path.display()))?;
    if img.width() != n || img.height() != n {
        bail!("layer {layer}: {} is {}×{}, the project is {n}×{n}", path.display(), img.width(), img.height());
    }
    Ok(img)
}

/// Rejects duplicate layer ids. Folder membership that can't be honoured (missing or
/// non-folder parent, self-parent, a parent cycle) is dropped with a warning, so the
/// document never holds a cycle.
fn sanitize_layers(layers: &mut [Layer]) -> Result<()> {
    let mut seen = std::collections::HashSet::new();
    for l in layers.iter() {
        if !seen.insert(l.id) {
            bail!("project.json lists layer id {} twice", l.id);
        }
    }
    // Folders nest, but a parent must be another existing folder, and parent chains must
    // not loop: the first layer found on a cycle loses its parent.
    let folders: std::collections::HashSet<LayerId> =
        layers.iter().filter(|l| l.kind == crate::document::LayerKind::Folder).map(|l| l.id).collect();
    for l in layers.iter_mut() {
        let Some(p) = l.parent else { continue };
        if p == l.id || !folders.contains(&p) {
            log::warn!("layer {}: dropping invalid folder membership", l.id);
            l.parent = None;
        }
    }
    for i in 0..layers.len() {
        let parent_of = |id: LayerId, ls: &[Layer]| ls.iter().find(|l| l.id == id).and_then(|l| l.parent);
        let start = layers[i].id;
        let mut cur = layers[i].parent;
        let mut steps = 0;
        while let Some(p) = cur {
            if p == start {
                log::warn!("layer {start}: folder membership forms a cycle; un-nesting it");
                layers[i].parent = None;
                break;
            }
            steps += 1;
            if steps > layers.len() {
                break;
            }
            cur = parent_of(p, layers);
        }
    }
    Ok(())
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
    let bytes = std::fs::read(path).with_context(|| format!("reading {}", path.display()))?;
    crate::robust::check_image_bytes(&bytes).with_context(|| format!("importing {}", path.display()))?;
    let img = image::load_from_memory(&bytes).with_context(|| format!("decoding {}", path.display()))?;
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
    Ok(LayerPixels { size: res, a, b, h: bytemuck::cast_slice(&h).to_vec(), mask: vec![255; n], ..Default::default() })
}
