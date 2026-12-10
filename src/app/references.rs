//! Reference images: a floating window of png/jpg files to keep in view while painting. Each
//! image has its own zoom and pan. They are only shown; nothing is written into the layers.
//! Paths are saved with the project. Files that have gone missing are skipped on load.

use super::*;
use eframe::egui::{Color32, Rect, Vec2};
use std::path::Path;

pub(super) struct RefImage {
    path: PathBuf,
    tex: egui::TextureHandle,
    /// 1 = fitted to the window; scroll to zoom, drag to pan.
    zoom: f32,
    pan: Vec2,
    opacity: f32,
}

#[derive(Default)]
pub(super) struct RefState {
    pub open: bool,
    pub images: Vec<RefImage>,
    selected: usize,
    /// Paths from an opened project, loaded on the next frame (needs the egui context).
    pending: Vec<PathBuf>,
}

fn load_reference(ctx: &egui::Context, path: &Path) -> anyhow::Result<RefImage> {
    let img = image::open(path)?.to_rgba8();
    let color = egui::ColorImage::from_rgba_unmultiplied([img.width() as usize, img.height() as usize], img.as_raw());
    let tex = ctx.load_texture(path.display().to_string(), color, egui::TextureOptions::LINEAR);
    Ok(RefImage { path: path.to_path_buf(), tex, zoom: 1.0, pan: Vec2::ZERO, opacity: 1.0 })
}

impl TexForgeApp {
    /// Reference image paths, for the project file.
    pub(super) fn reference_paths(&self) -> Vec<PathBuf> {
        self.refs.images.iter().map(|r| r.path.clone()).chain(self.refs.pending.iter().cloned()).collect()
    }

    /// Replaces the references with those of an opened project (loaded on the next frame).
    pub(super) fn set_pending_references(&mut self, paths: Vec<PathBuf>) {
        self.refs.images.clear();
        self.refs.selected = 0;
        self.refs.pending = paths;
    }

    pub(super) fn clear_references(&mut self) {
        self.refs.images.clear();
        self.refs.pending.clear();
        self.refs.selected = 0;
    }

    pub(super) fn reference_window(&mut self, ctx: &egui::Context) {
        if !self.refs.pending.is_empty() {
            for path in std::mem::take(&mut self.refs.pending) {
                match load_reference(ctx, &path) {
                    Ok(r) => self.refs.images.push(r),
                    Err(e) => log::warn!("reference image {} skipped: {e:#}", path.display()),
                }
            }
        }
        if !self.refs.open {
            return;
        }
        let mut open = true;
        let mut add = false;
        let mut remove = false;
        egui::Window::new("Reference")
            .open(&mut open)
            .default_size([360.0, 420.0])
            .order(egui::Order::Foreground)
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    if ui.button("Add image…").clicked() {
                        add = true;
                    }
                    if !self.refs.images.is_empty() && ui.button("Remove").clicked() {
                        remove = true;
                    }
                });
                if self.refs.images.is_empty() {
                    ui.label("No reference images. Add a png or jpg to keep it in view while you paint.");
                    return;
                }
                ui.horizontal_wrapped(|ui| {
                    for (i, r) in self.refs.images.iter().enumerate() {
                        let name = r.path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                        if ui.selectable_label(i == self.refs.selected, name).clicked() {
                            self.refs.selected = i;
                        }
                    }
                });
                let sel = self.refs.selected.min(self.refs.images.len() - 1);
                let r = &mut self.refs.images[sel];
                ui.horizontal(|ui| {
                    ui.label("Opacity");
                    ui.add(egui::Slider::new(&mut r.opacity, 0.0..=1.0));
                    if ui.button("Fit").clicked() {
                        r.zoom = 1.0;
                        r.pan = Vec2::ZERO;
                    }
                });
                let (rect, resp) = ui.allocate_exact_size(ui.available_size().max(Vec2::splat(64.0)), egui::Sense::click_and_drag());
                if resp.hovered() {
                    let scroll = ui.input(|i| i.smooth_scroll_delta.y);
                    if scroll != 0.0 {
                        r.zoom = (r.zoom * (scroll * 0.002).exp()).clamp(0.05, 40.0);
                    }
                }
                if resp.dragged() {
                    r.pan += resp.drag_delta();
                }
                let tex_size = r.tex.resolution_vec2();
                let (iw, ih) = (tex_size.x, tex_size.y);
                let fit = (rect.width() / iw.max(1.0)).min(rect.height() / ih.max(1.0));
                let size = Vec2::new(iw, ih) * fit * r.zoom;
                let image_rect = Rect::from_center_size(rect.center() + r.pan, size);
                let painter = ui.painter_at(rect);
                painter.rect_filled(rect, 0.0, Color32::from_gray(24));
                let uv = Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0));
                painter.image(r.tex.id(), image_rect, uv, Color32::WHITE.gamma_multiply(r.opacity));
            });
        if add {
            if let Some(path) = rfd::FileDialog::new().set_title("Add a reference image").add_filter("Images", &["png", "jpg", "jpeg"]).pick_file() {
                match load_reference(ctx, &path) {
                    Ok(r) => {
                        self.refs.images.push(r);
                        self.refs.selected = self.refs.images.len() - 1;
                        self.cams.meta_dirty = true;
                    }
                    Err(e) => self.status = format!("Couldn't open {}: {e:#}", path.display()),
                }
            }
        }
        if remove && !self.refs.images.is_empty() {
            let sel = self.refs.selected.min(self.refs.images.len() - 1);
            self.refs.images.remove(sel);
            self.refs.selected = self.refs.selected.saturating_sub(1);
            self.cams.meta_dirty = true;
        }
        self.refs.open = open;
    }
}
