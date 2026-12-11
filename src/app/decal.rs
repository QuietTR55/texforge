//! Decal tool: an image placed over the 3D view (center, size, angle in viewport pixels),
//! projected once with `Engine::project_screen_named` on Enter or "Apply decal". The image's
//! rgb is the color on the Content target; its alpha is the coverage (and the only input on a
//! mask target). Which channels get paint comes from the brush material's enabled channels.

use super::*;
use texforge::engine::screenproj::{place_decal, ScreenMask};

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

#[derive(Default)]
pub struct DecalUi {
    image: Option<DecalImage>,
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
        let Some(placed) = place_decal(w, h, &img.rgba, img.w, img.h, self.decal.center, self.decal.size, self.decal.angle) else {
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
        if self.engine.project_screen_named(id, target, &mask, &self.brush, false, "Decal") {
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
        let uvs = [Pos2::new(0.0, 0.0), Pos2::new(1.0, 0.0), Pos2::new(1.0, 1.0), Pos2::new(0.0, 1.0)];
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
        painter.add(egui::Shape::line(outline, Stroke::new(1.0, Color32::WHITE)));
    }
}
