//! Decal tool: an image placed over the 3D view (center, size, angle in viewport pixels),
//! projected once with `Engine::project_decal` on Enter or "Apply decal". The image's
//! rgb is the color on the Content target; its alpha is the coverage (and the only input on a
//! mask target). Which channels get paint comes from the brush material's enabled channels.

use super::*;
use texforge::engine::screenproj::{place_decal, DecalChannels, DecalHeight, ScreenMask};

/// The overlay opacity (the image is drawn at this alpha over the viewport).
const OVERLAY_ALPHA: u8 = 153;

pub struct DecalImage {
    name: String,
    w: u32,
    h: u32,
    rgba: Vec<u8>,
    tex: egui::TextureHandle,
}

#[derive(Clone, Copy, PartialEq)]
enum DecalDrag {
    Move,
    Scale,
    Rotate,
}

/// Where the decal's height comes from, as the panel offers it.
#[derive(Clone, Copy, Default, PartialEq)]
enum HeightMode {
    #[default]
    Off,
    Brush,
    Luminance,
}

#[derive(Default)]
pub struct DecalUi {
    image: Option<DecalImage>,
    color: bool,
    roughness: bool,
    metallic: bool,
    height_mode: HeightMode,
    height_amount: f32,
    height_invert: bool,
    emissive: bool,
    emissive_intensity: f32,
    /// Mirror the image horizontally / vertically before placing it.
    flip: [bool; 2],
    /// Center, size (viewport pixels) and angle (radians, clockwise on screen).
    center: [f32; 2],
    size: [f32; 2],
    angle: f32,
    /// Set once the image has been placed in the viewport (centered, fitted).
    placed: bool,
    /// Viewport size in pixels at the last frame.
    view: [f32; 2],
    drag: Option<DecalDrag>,
}

impl DecalUi {
    /// Channel defaults for a newly loaded image (color, roughness and metallic on).
    fn set_defaults(&mut self) {
        self.color = true;
        self.roughness = true;
        self.metallic = true;
        self.height_amount = 1.0;
        self.emissive_intensity = 1.0;
    }

    /// The channel options the panel shows, as the engine takes them.
    fn channels(&self) -> DecalChannels {
        let height = match self.height_mode {
            HeightMode::Off => DecalHeight::Off,
            HeightMode::Brush => DecalHeight::Brush,
            HeightMode::Luminance => DecalHeight::Luminance { amount: self.height_amount, invert: self.height_invert },
        };
        DecalChannels {
            color: self.color,
            roughness: self.roughness,
            metallic: self.metallic,
            height,
            emissive: self.emissive.then_some(self.emissive_intensity),
        }
    }
}

/// The RGBA image mirrored horizontally and/or vertically, or None when neither flip is set.
fn flip_rgba(rgba: &[u8], w: u32, h: u32, flip: [bool; 2]) -> Option<Vec<u8>> {
    if !flip[0] && !flip[1] {
        return None;
    }
    let (w, h) = (w as usize, h as usize);
    let mut out = vec![0u8; rgba.len()];
    for y in 0..h {
        let sy = if flip[1] { h - 1 - y } else { y };
        for x in 0..w {
            let sx = if flip[0] { w - 1 - x } else { x };
            out[(y * w + x) * 4..(y * w + x) * 4 + 4].copy_from_slice(&rgba[(sy * w + sx) * 4..(sy * w + sx) * 4 + 4]);
        }
    }
    Some(out)
}

impl TexForgeApp {
    pub(super) fn decal_panel(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            if ui.button("Load image…").clicked() {
                let ctx = ui.ctx().clone();
                self.decal_load(&ctx);
            }
            if ui.add_enabled(self.decal.image.is_some(), egui::Button::new("Remove")).clicked() {
                self.decal.image = None;
                self.decal.drag = None;
            }
        });
        let Some(name) = self.decal.image.as_ref().map(|d| d.name.clone()) else {
            ui.label(RichText::new("A PNG or JPG; its alpha is the coverage.").weak());
            return;
        };
        ui.label(name);
        ui.label(RichText::new("Drag to move · Shift+drag or wheel to scale · Ctrl+drag to rotate · Enter applies").weak());
        ui.horizontal(|ui| {
            ui.label("Width");
            ui.add(egui::DragValue::new(&mut self.decal.size[0]).range(1.0..=8192.0).speed(1.0));
            ui.label("Height");
            ui.add(egui::DragValue::new(&mut self.decal.size[1]).range(1.0..=8192.0).speed(1.0));
        });
        ui.horizontal(|ui| {
            ui.label("Angle");
            let mut deg = self.decal.angle.to_degrees();
            if ui.add(egui::DragValue::new(&mut deg).range(-360.0..=360.0).speed(0.5).suffix("°")).changed() {
                self.decal.angle = deg.to_radians();
            }
        });
        ui.horizontal(|ui| {
            if ui.button("Fit to view").clicked() {
                self.decal.placed = false;
            }
            if ui.button("Flip H").clicked() {
                self.decal.flip[0] = !self.decal.flip[0];
            }
            if ui.button("Flip V").clicked() {
                self.decal.flip[1] = !self.decal.flip[1];
            }
        });
        ui.separator();
        ui.label("Channels");
        let d = &mut self.decal;
        ui.checkbox(&mut d.color, "Color (from the image)");
        ui.horizontal(|ui| {
            ui.checkbox(&mut d.roughness, "Roughness");
            ui.checkbox(&mut d.metallic, "Metallic");
        });
        ui.horizontal(|ui| {
            ui.label("Height");
            let text = match d.height_mode {
                HeightMode::Off => "Off",
                HeightMode::Brush => "From brush",
                HeightMode::Luminance => "From image luminance",
            };
            egui::ComboBox::from_id_salt("decal_height").selected_text(text).show_ui(ui, |ui| {
                ui.selectable_value(&mut d.height_mode, HeightMode::Off, "Off");
                ui.selectable_value(&mut d.height_mode, HeightMode::Brush, "From brush");
                ui.selectable_value(&mut d.height_mode, HeightMode::Luminance, "From image luminance");
            });
        });
        if d.height_mode == HeightMode::Luminance {
            ui.add(egui::Slider::new(&mut d.height_amount, 0.0..=1.0).text("Amount"));
            ui.checkbox(&mut d.height_invert, "Invert");
        }
        ui.horizontal(|ui| {
            ui.checkbox(&mut d.emissive, "Emissive (image color ×)");
            ui.add_enabled(d.emissive, egui::DragValue::new(&mut d.emissive_intensity).range(0.0..=100.0).speed(0.05));
        });
        ui.separator();
        let on_mask = self.target == PaintTarget::Mask || self.doc.selected_layer().is_some_and(Layer::is_mask_only);
        let note = if on_mask { "Mask target: the alpha paints as coverage." } else { "Content target: the image's colors are painted." };
        ui.label(RichText::new(note).weak());
        if ui.button("Apply decal").clicked() {
            self.decal_apply();
        }
    }

    fn decal_load(&mut self, ctx: &egui::Context) {
        let Some(path) = rfd::FileDialog::new().add_filter("Image", &["png", "jpg", "jpeg", "tga"]).pick_file() else { return };
        match image::open(&path) {
            Ok(img) => {
                let rgba = img.to_rgba8();
                let (w, h) = rgba.dimensions();
                let tex = ctx.load_texture(
                    "decal",
                    egui::ColorImage::from_rgba_unmultiplied([w as usize, h as usize], rgba.as_raw()),
                    egui::TextureOptions::LINEAR,
                );
                let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "decal".into());
                self.decal.image = Some(DecalImage { name, w, h, rgba: rgba.into_raw(), tex });
                self.decal.set_defaults();
                self.decal.placed = false;
                self.decal.drag = None;
            }
            Err(e) => self.status = format!("Could not load decal: {e:#}"),
        }
    }

    /// Moves, scales or rotates the decal with the pointer, and applies it on Enter. Returns
    /// true while the decal owns the left button (so the brush stays idle).
    #[allow(clippy::too_many_arguments)]
    pub(super) fn decal_input(
        &mut self,
        ctx: &egui::Context,
        resp: &egui::Response,
        hover_pos: Option<Pos2>,
        size: (u32, u32),
        ppp: f32,
    ) -> bool {
        if self.tool != Tool::Decal || self.painting || self.picking {
            self.decal.drag = None;
            return false;
        }
        let Some((img_w, img_h)) = self.decal.image.as_ref().map(|d| (d.w, d.h)) else {
            self.decal.drag = None;
            return false;
        };
        self.decal.view = [size.0 as f32, size.1 as f32];
        if !self.decal.placed {
            let (w, h) = (size.0 as f32, size.1 as f32);
            let fit = (w.min(h) * 0.5) / img_w.max(img_h) as f32;
            self.decal.center = [w / 2.0, h / 2.0];
            // The image keeps its aspect: the longer side is half the view's shorter side.
            self.decal.size = [img_w as f32 * fit, img_h as f32 * fit];
            self.decal.angle = 0.0;
            self.decal.placed = true;
        }
        let (shift, ctrl, alt, scroll, enter) = ctx.input(|i| (i.modifiers.shift, i.modifiers.ctrl, i.modifiers.alt, i.smooth_scroll_delta.y, i.key_pressed(egui::Key::Enter)));
        if enter && !ctx.egui_wants_keyboard_input() {
            self.decal_apply();
        }
        if alt {
            self.decal.drag = None;
            return false;
        }
        let pointer = ctx.input(|i| i.pointer.clone());
        if hover_pos.is_some() {
            if scroll != 0.0 {
                let f = (1.0 + scroll * 0.002).clamp(0.5, 2.0);
                self.decal.size = [(self.decal.size[0] * f).max(1.0), (self.decal.size[1] * f).max(1.0)];
            }
            ctx.set_cursor_icon(egui::CursorIcon::Crosshair);
        }
        if resp.hovered() && pointer.primary_pressed() {
            self.decal.drag = Some(if shift {
                DecalDrag::Scale
            } else if ctrl {
                DecalDrag::Rotate
            } else {
                DecalDrag::Move
            });
        }
        let Some(mode) = self.decal.drag else { return false };
        if !pointer.primary_down() {
            self.decal.drag = None;
            return false;
        }
        let d = pointer.delta();
        let (dx, dy) = (d.x * ppp, d.y * ppp);
        match mode {
            DecalDrag::Move => {
                self.decal.center[0] += dx;
                self.decal.center[1] += dy;
            }
            DecalDrag::Scale => {
                let f = (1.0 + (dx + dy) * 0.005).clamp(0.5, 2.0);
                self.decal.size = [(self.decal.size[0] * f).max(1.0), (self.decal.size[1] * f).max(1.0)];
            }
            DecalDrag::Rotate => self.decal.angle += dx * 0.01,
        }
        true
    }

    /// Projects the decal once onto the selected layer as one undo step.
    pub(super) fn decal_apply(&mut self) {
        let Some(img) = self.decal.image.as_ref() else {
            self.status = "Load a decal image first".into();
            return;
        };
        let (w, h) = (self.decal.view[0] as u32, self.decal.view[1] as u32);
        if w == 0 || h == 0 {
            self.status = "Decal: the 3D view is not rendered yet".into();
            return;
        }
        let flipped = flip_rgba(&img.rgba, img.w, img.h, self.decal.flip);
        let rgba: &[u8] = flipped.as_deref().unwrap_or(&img.rgba);
        let Some(placed) = place_decal(w, h, rgba, img.w, img.h, self.decal.center, self.decal.size, self.decal.angle) else {
            self.status = "Decal: nothing to place".into();
            return;
        };
        let Some(id) = self.doc.selected else {
            self.status = "Select or add a layer first".into();
            return;
        };
        let is_fill = self.doc.layer(id).is_some_and(Layer::is_mask_only);
        let mask_target = is_fill || self.target == PaintTarget::Mask;
        let (target, mask) = if mask_target {
            let cov: Vec<u8> = placed.rgba.iter().skip(3).step_by(4).copied().collect();
            (PaintTarget::Mask, ScreenMask::from_coverage(w, h, &cov).expect("coverage size"))
        } else {
            (PaintTarget::Content, placed)
        };
        self.commit_layer_edit();
        let channels = self.decal.channels();
        if self.engine.project_decal(id, target, &mask, &self.brush, &channels, "Decal") {
            self.status = "Applied decal".into();
            self.note_painted_color();
        } else {
            self.status = "Decal not applied: the layer is locked or the 3D view is not rendered".into();
        }
    }

    /// Draws the decal over the viewport at its placement, semi-transparent.
    pub(super) fn decal_overlay(&self, painter: &egui::Painter, rect: egui::Rect, ppp: f32) {
        if self.tool != Tool::Decal {
            return;
        }
        let Some(img) = self.decal.image.as_ref() else { return };
        let c = Vec2::new(self.decal.center[0] / ppp, self.decal.center[1] / ppp) + rect.min.to_vec2();
        let (hw, hh) = (self.decal.size[0] / ppp * 0.5, self.decal.size[1] / ppp * 0.5);
        let (s, co) = self.decal.angle.sin_cos();
        let at = |lx: f32, ly: f32| Pos2::new(c.x + co * lx - s * ly, c.y + s * lx + co * ly);
        let corners = [at(-hw, -hh), at(hw, -hh), at(hw, hh), at(-hw, hh)];
        let (fu, fv) = (self.decal.flip[0], self.decal.flip[1]);
        let uv = |u: f32, v: f32| Pos2::new(if fu { 1.0 - u } else { u }, if fv { 1.0 - v } else { v });
        let uvs = [uv(0.0, 0.0), uv(1.0, 0.0), uv(1.0, 1.0), uv(0.0, 1.0)];
        let tint = Color32::from_white_alpha(OVERLAY_ALPHA);
        let mut mesh = egui::Mesh::with_texture(img.tex.id());
        for k in 0..4 {
            mesh.vertices.push(egui::epaint::Vertex { pos: corners[k], uv: uvs[k], color: tint });
        }
        mesh.add_triangle(0, 1, 2);
        mesh.add_triangle(0, 2, 3);
        painter.add(egui::Shape::mesh(mesh));
        let mut outline = corners.to_vec();
        outline.push(corners[0]);
        painter.add(egui::Shape::line(outline, Stroke::new(1.0, Color32::from_white_alpha(220))));
    }
}
