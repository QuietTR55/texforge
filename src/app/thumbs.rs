//! Thumbnail cache for the material browser. Each material is rendered once (a few renders per
//! frame, so the UI never waits for all of them). Textures are kept in memory and PNGs in the
//! storage directory's `thumbs/` folder, so restarts don't render again.

use super::*;
use std::collections::{HashMap, HashSet};
use texforge::smart_material::SmartMaterial;
use texforge::thumbs::{material_key, ThumbRenderer};

/// Renders allowed per frame.
const RENDERS_PER_FRAME: u32 = 3;

#[derive(Default)]
pub struct ThumbCache {
    renderer: Option<ThumbRenderer>,
    /// Stable material id (e.g. `file:<path>`) -> content key; `None` if it can't be loaded.
    keys: HashMap<String, Option<u64>>,
    /// Content keys whose render failed; they are not retried.
    failed: HashSet<u64>,
    textures: HashMap<u64, egui::TextureHandle>,
    budget: u32,
}

fn thumb_path(key: u64) -> Option<std::path::PathBuf> {
    eframe::storage_dir("TexForge").map(|d| d.join("thumbs").join(format!("{key:016x}.png")))
}

impl ThumbCache {
    /// Resets the per-frame render budget. Call once every frame.
    pub fn begin_frame(&mut self) {
        self.budget = RENDERS_PER_FRAME;
    }

    /// Forgets the id -> key memo (the files behind the ids may have changed).
    pub fn forget_keys(&mut self) {
        self.keys.clear();
    }

    /// Thumbnail of a material with a stable id. `make` loads the material; it runs only while
    /// the id's key is unknown, or when the thumbnail has to be rendered.
    pub fn by_id(
        &mut self,
        ctx: &egui::Context,
        rs: &eframe::egui_wgpu::RenderState,
        id: &str,
        make: impl Fn() -> Option<SmartMaterial>,
    ) -> Option<egui::TextureId> {
        let key = match self.keys.get(id) {
            Some(k) => *k,
            None => {
                let k = make().as_ref().map(material_key);
                self.keys.insert(id.to_string(), k);
                k
            }
        };
        self.by_key(ctx, rs, key?, &make)
    }

    /// Thumbnail for a known content key. `make` is called only when the image must be rendered.
    /// Returns `None` while the render budget for this frame is spent (the frame is repainted).
    pub fn by_key(
        &mut self,
        ctx: &egui::Context,
        rs: &eframe::egui_wgpu::RenderState,
        key: u64,
        make: &dyn Fn() -> Option<SmartMaterial>,
    ) -> Option<egui::TextureId> {
        if let Some(t) = self.textures.get(&key) {
            return Some(t.id());
        }
        let path = thumb_path(key);
        let img = match path.as_ref().filter(|p| p.is_file()).and_then(|p| image::open(p).ok()) {
            Some(i) => i.to_rgba8(),
            None => {
                if self.failed.contains(&key) {
                    return None;
                }
                if self.budget == 0 {
                    ctx.request_repaint();
                    return None;
                }
                self.budget -= 1;
                let Some(sm) = make() else {
                    self.failed.insert(key);
                    return None;
                };
                let renderer = self.renderer.get_or_insert_with(|| ThumbRenderer::new(rs.device.clone(), rs.queue.clone()));
                let Ok(img) = renderer.render(&sm) else {
                    self.failed.insert(key);
                    return None;
                };
                if let Some(p) = &path {
                    if let Some(dir) = p.parent() {
                        let _ = std::fs::create_dir_all(dir);
                    }
                    let _ = img.save(p);
                }
                ctx.request_repaint();
                img
            }
        };
        let color = egui::ColorImage::from_rgba_unmultiplied([img.width() as usize, img.height() as usize], img.as_raw());
        let tex = ctx.load_texture(format!("thumb-{key:016x}"), color, egui::TextureOptions::LINEAR);
        let id = tex.id();
        self.textures.insert(key, tex);
        Some(id)
    }
}
