//! Color ID map on the GPU: the RGBA8 texture that the color selection generator and the
//! "Color ID" view read, its CPU copy (picking), and the source it comes from (`idmap.rs`).
//!
//! The map is rebuilt on `set_mesh` and `set_resolution` (a cheap CPU raster). An `Image`
//! source keeps the loaded picture and resamples it to the current resolution.

use super::{create_tex, Engine, Tex};
use crate::idmap::{self, IdSource};
use crate::wgpu;
use anyhow::{Context, Result};
use std::path::Path;

const FMT_ID: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;

pub struct IdState {
    pub source: IdSource,
    /// The loaded ID image (width, height, RGBA8), kept for `IdSource::Image`.
    pub(super) image: Option<(u32, u32, Vec<u8>)>,
    /// CPU copy of the map at the current resolution.
    cpu: Vec<[u8; 4]>,
    /// The GPU map, `res`×`res`. Alpha 0 = no id.
    pub tex: Tex,
}

impl IdState {
    pub(super) fn new(device: &wgpu::Device, res: u32) -> IdState {
        let tex = create_id_tex(device, res);
        IdState { source: IdSource::None, image: None, cpu: vec![[0; 4]; (res * res) as usize], tex }
    }
}

fn create_id_tex(device: &wgpu::Device, res: u32) -> Tex {
    create_tex(device, "color_id", res, res, FMT_ID, wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST)
}

impl Engine {
    pub fn id_source(&self) -> IdSource {
        self.ids.source
    }

    /// Picks the source of the color ids and rebuilds the map.
    pub fn set_id_source(&mut self, src: IdSource) {
        self.ids.source = src;
        self.ids_rebuild();
        self.revision += 1;
    }

    /// Loads an ID image (any format the `image` crate reads), uses it as the source and
    /// resamples it to the texture resolution.
    pub fn load_id_image(&mut self, path: &Path) -> Result<()> {
        let img = image::open(path).with_context(|| format!("reading {}", path.display()))?.to_rgba8();
        let (w, h) = img.dimensions();
        self.ids.image = Some((w, h, img.into_raw()));
        self.ids.source = IdSource::Image;
        self.ids_rebuild();
        self.revision += 1;
        Ok(())
    }

    /// Whether an `Image` source is loaded (there is something to save with the project).
    pub fn has_id_image(&self) -> bool {
        self.ids.image.is_some()
    }

    /// The color id under a UV point (v down, like the maps), or `None` for empty space.
    pub fn id_at_uv(&self, uv: [f32; 2]) -> Option<[u8; 3]> {
        let n = self.res;
        let x = (uv[0] * n as f32).floor().clamp(0.0, n as f32 - 1.0) as u32;
        let y = (uv[1] * n as f32).floor().clamp(0.0, n as f32 - 1.0) as u32;
        idmap::texel_id(&self.ids.cpu, n, x, y)
    }

    /// The CPU copy of the id map, `res`×`res` RGBA8 in row order (alpha 0 = no id).
    pub fn read_id_map(&self) -> Vec<[u8; 4]> {
        self.ids.cpu.clone()
    }

    /// The loaded ID image as stored (width, height, RGBA8), if any.
    pub fn id_image(&self) -> Option<(u32, u32, &[u8])> {
        self.ids.image.as_ref().map(|(w, h, px)| (*w, *h, px.as_slice()))
    }

    /// Recomputes the CPU and GPU id maps for the current mesh and resolution.
    pub(super) fn ids_rebuild(&mut self) {
        let n = self.res;
        let blank = || vec![[0u8; 4]; (n * n) as usize];
        let px = match self.ids.source {
            IdSource::Image | IdSource::HighPoly => match &self.ids.image {
                Some((w, h, raw)) => idmap::resample_nearest(raw, *w, *h, n),
                None => blank(),
            },
            src => idmap::generate(&self.mesh, src, n).unwrap_or_else(blank),
        };
        if self.ids.tex.width != n {
            self.ids.tex = create_id_tex(&self.device, n);
        }
        self.queue.write_texture(
            self.ids.tex.texture.as_image_copy(),
            bytemuck::cast_slice(&px),
            wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(n * 4), rows_per_image: None },
            wgpu::Extent3d { width: n, height: n, depth_or_array_layers: 1 },
        );
        self.ids.cpu = px;
        self.composite_dirty = true;
    }
}

// --------------------------------------------------------------------------------------------
// Project files

/// What a project stores about the ID map: the source and, for `Image`, the loaded picture.
#[derive(Clone, Debug, Default)]
pub struct IdData {
    pub source: IdSource,
    /// Width, height and RGBA8 pixels of the loaded ID image.
    pub image: Option<(u32, u32, Vec<u8>)>,
}

const ID_FILE: &str = "id_map.json";
const ID_IMAGE_FILE: &str = "bake_id.png";

/// Writes the ID source into a project folder, and the ID image when the source is `Image`.
pub fn save_id_map(dir: &Path, engine: &Engine) -> Result<()> {
    std::fs::write(dir.join(ID_FILE), serde_json::to_string_pretty(&engine.id_source())?)?;
    match engine.id_image() {
        Some((w, h, px)) if matches!(engine.id_source(), IdSource::Image | IdSource::HighPoly) => {
            image::RgbaImage::from_raw(w, h, px.to_vec()).context("ID image size")?.save(dir.join(ID_IMAGE_FILE))?
        }
        _ => {
            let _ = std::fs::remove_file(dir.join(ID_IMAGE_FILE));
        }
    }
    Ok(())
}

/// Reads the ID source and image of a project folder. Missing or unreadable parts give the
/// defaults (no id map).
pub fn load_id_map(dir: &Path) -> IdData {
    let source: IdSource = std::fs::read_to_string(dir.join(ID_FILE))
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default();
    let image = matches!(source, IdSource::Image | IdSource::HighPoly)
        .then(|| image::open(dir.join(ID_IMAGE_FILE)).ok())
        .flatten()
        .map(|img| {
            let img = img.to_rgba8();
            let (w, h) = img.dimensions();
            (w, h, img.into_raw())
        });
    IdData { source, image }
}

impl Engine {
    /// Restores the ID source and image read by [`load_id_map`]. Not an edit: the revision
    /// stays as it is.
    pub fn set_id_data(&mut self, data: &IdData) {
        self.ids.image = data.image.clone();
        self.ids.source = data.source;
        self.ids_rebuild();
    }
}
