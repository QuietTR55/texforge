//! Sphere previews of materials for the material browser. A `ThumbRenderer` owns one small
//! offscreen `Engine` that shares the editor's device: it renders a UV sphere with a smart
//! material (or a plain fill) under the default environment and reads the pixels back. It is
//! a separate engine, so it never touches the painting engine's view, depth or history.

use crate::camera::OrbitCamera;
use crate::document::{Document, LayerKind, Material, MaterialPreset};
use crate::engine::{Engine, ViewSettings};
use crate::mesh::Mesh;
use crate::smart_material::{SmartMaterial, SMART_MATERIAL_VERSION};
use anyhow::Result;
use glam::Vec3;

/// Edge length of a thumbnail in pixels.
pub const THUMB_SIZE: u32 = 96;
/// Texture resolution the sphere is painted at.
const TEX_RES: u32 = 256;

pub struct ThumbRenderer {
    engine: Engine,
    cam: OrbitCamera,
    view: ViewSettings,
}

impl ThumbRenderer {
    pub fn new(device: crate::wgpu::Device, queue: crate::wgpu::Queue) -> ThumbRenderer {
        let mut mesh = Mesh::sphere(64, 32);
        mesh.finalize();
        let mut cam = OrbitCamera::default();
        cam.frame_sphere(Vec3::ZERO, 1.0, 1.0);
        ThumbRenderer { engine: Engine::new(device, queue, mesh, TEX_RES), cam, view: ViewSettings::default() }
    }

    /// Renders `sm` on the sphere as a `THUMB_SIZE` square with a transparent background.
    /// Each call starts from an empty engine, so results depend only on `sm`.
    pub fn render(&mut self, sm: &SmartMaterial) -> Result<image::RgbaImage> {
        self.engine.clear_all_layers();
        let mut doc = Document::default();
        if let Err(e) = sm.apply(&mut self.engine, &mut doc) {
            self.engine.clear_all_layers();
            return Err(e);
        }
        self.engine.composite(&doc);
        let img = self.engine.render_viewport_image_with(&self.cam, THUMB_SIZE, THUMB_SIZE, &self.view, true);
        self.engine.clear_all_layers();
        Ok(img)
    }
}

/// A smart material made of one plain fill layer.
pub fn fill_material(name: &str, color: [f32; 3], roughness: f32, metallic: f32) -> SmartMaterial {
    let mut doc = Document::default();
    let mut layer = doc.new_layer(LayerKind::Fill);
    layer.name = name.to_string();
    layer.fill = Material { color, roughness, metallic, height: 0.5, enabled: [true, true, true, false], ..Default::default() };
    SmartMaterial {
        version: SMART_MATERIAL_VERSION,
        name: name.to_string(),
        description: String::new(),
        swatch: color,
        layers: vec![layer],
        images: Vec::new(),
        pixels: Vec::new(),
    }
}

/// The material a browser preset adds as a fill layer.
pub fn preset_material(p: &MaterialPreset) -> SmartMaterial {
    fill_material(p.name, p.color, p.roughness, p.metallic)
}

/// Content key of a material: a 64-bit FNV-1a hash of its JSON. Equal materials give equal keys,
/// and any edit changes the key, which invalidates the cached thumbnail.
pub fn material_key(sm: &SmartMaterial) -> u64 {
    let json = serde_json::to_string(sm).unwrap_or_default();
    json.bytes().fold(0xcbf2_9ce4_8422_2325u64, |h, b| (h ^ b as u64).wrapping_mul(0x0100_0000_01b3))
}
