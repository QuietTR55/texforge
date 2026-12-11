//! Polygon fill tool: click a face, part or UV island to fill it with the brush material,
//! or drag a rectangle to fill every face in it. The faces a click would fill are tinted in
//! the viewport. While it's on, Paint fills and Erase clears (white / black on a mask).

use super::*;
use texforge::mesh_topology::FillMode;

pub struct FillUi {
    pub active: bool,
    pub mode: FillMode,
    /// A rectangle selects only faces the camera can see, not ones hidden behind others.
    pub visible_only: bool,
    /// Where the left button went down (points), until it is released.
    press: Option<Pos2>,
    /// The rectangle being dragged (points), for drawing.
    drag: Option<egui::Rect>,
    /// What the viewport highlight currently shows, so it is only re-uploaded on change.
    shown: Option<[i64; 6]>,
}

impl Default for FillUi {
    fn default() -> Self {
        FillUi { active: false, mode: FillMode::Polygon, visible_only: true, press: None, drag: None, shown: None }
    }
}

/// A press that moves less than this (points) is a click, not a rectangle.
const DRAG_THRESHOLD: f32 = 4.0;

impl TexForgeApp {
    pub(super) fn fill_panel(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.toggle_value(&mut self.fill.active, "Polygon fill (G)").on_hover_text(
                "Click to fill a triangle, part, UV island or the whole mesh with the brush material. \
                 Drag a rectangle to fill every face in it. Paint fills, Erase clears. B returns to the brush.",
            );
            if self.fill.active {
                egui::ComboBox::from_id_salt("fill_mode").selected_text(self.fill.mode.label()).show_ui(ui, |ui| {
                    for m in FillMode::ALL {
                        ui.selectable_value(&mut self.fill.mode, m, m.label());
                    }
                });
            }
        });
        if self.fill.active {
            ui.checkbox(&mut self.fill.visible_only, "Rectangle skips hidden faces");
        }
    }

    /// Per-frame input for the fill tool, called from `viewport` before painting is handled.
    /// Returns true while the tool owns the left mouse button (so the brush stays idle).
    pub(super) fn fill_input(
        &mut self,
        ctx: &egui::Context,
        resp: &egui::Response,
        rect: egui::Rect,
        hover_pos: Option<Pos2>,
        size: (u32, u32),
    ) -> bool {
        if !ctx.egui_wants_keyboard_input() && self.prefs_ui.capture.is_none() {
            ctx.input(|i| {
                if self.keymap.matches(Action::FillMode, i) {
                    self.fill.active = !self.fill.active;
                }
                if self.keymap.matches(Action::ToolPaint, i) {
                    self.fill.active = false;
                }
            });
        }
        if !self.fill.active || self.picking {
            self.fill_reset();
            return false;
        }
        let (alt, pointer) = ctx.input(|i| (i.modifiers.alt, i.pointer.clone()));
        let ppp = ctx.pixels_per_point();
        let to_px = |p: Pos2| [(p.x - rect.min.x) * ppp, (p.y - rect.min.y) * ppp];
        if pointer.primary_pressed() && resp.hovered() && !alt {
            self.fill.press = hover_pos;
        }
        if alt || self.painting {
            self.fill.press = None;
        }
        if hover_pos.is_some() {
            ctx.set_cursor_icon(egui::CursorIcon::Crosshair);
        }

        let Some(start) = self.fill.press else {
            self.fill.drag = None;
            let face = hover_pos.and_then(|p| self.pick_face(to_px(p), size));
            self.show_face_highlight(face);
            return true;
        };
        let now = pointer.latest_pos().unwrap_or(start);
        let dragging = (now - start).length() > DRAG_THRESHOLD;
        let faces = if dragging {
            let r = egui::Rect::from_two_pos(start, now).intersect(rect);
            self.fill.drag = Some(r);
            let (a, b) = (to_px(r.min), to_px(r.max));
            let key = [9, a[0] as i64, a[1] as i64, b[0] as i64, b[1] as i64, self.engine.revision as i64];
            let faces = self.rect_faces(a, b, size);
            if self.fill.shown != Some(key) {
                self.engine.set_highlight(Some(&faces));
                self.fill.shown = Some(key);
            }
            faces
        } else {
            self.fill.drag = None;
            let face = self.pick_face(to_px(start), size);
            self.show_face_highlight(face);
            face.map(|f| self.engine.mesh.fill_faces(self.fill.mode, f)).unwrap_or_default()
        };
        if !pointer.primary_down() {
            self.fill.press = None;
            self.fill.drag = None;
            if !faces.is_empty() {
                self.fill_apply(&faces);
            }
        }
        true
    }

    fn fill_reset(&mut self) {
        self.fill.press = None;
        self.fill.drag = None;
        if self.fill.shown.take().is_some() {
            self.engine.set_highlight(None);
        }
    }

    /// Mesh face under a viewport pixel.
    fn pick_face(&self, px: [f32; 2], size: (u32, u32)) -> Option<usize> {
        let (origin, dir) = self.cam.ray(px[0], px[1], size.0 as f32, size.1 as f32);
        self.engine.mesh.raycast(origin, dir).map(|h| h.triangle)
    }

    fn rect_faces(&self, min: [f32; 2], max: [f32; 2], size: (u32, u32)) -> Vec<u32> {
        let (w, h) = (size.0 as f32, size.1 as f32);
        self.engine.mesh.faces_in_screen_rect(self.cam.view_proj(w / h), self.cam.eye(), [w, h], min, max, self.fill.visible_only)
    }

    /// Tints the faces a click on `face` would fill (nothing for None).
    fn show_face_highlight(&mut self, face: Option<usize>) {
        let Some(face) = face else {
            if self.fill.shown.take().is_some() {
                self.engine.set_highlight(None);
            }
            return;
        };
        let mesh = &self.engine.mesh;
        let id = match self.fill.mode {
            FillMode::Triangle => face as i64,
            FillMode::Polygon => mesh.element_of(face).map_or(-1, i64::from),
            FillMode::UvIsland => mesh.uv_island_of(face).map_or(-1, i64::from),
            FillMode::WholeMesh => 0,
        };
        let mode = FillMode::ALL.iter().position(|m| *m == self.fill.mode).unwrap_or(0) as i64;
        let key = [mode, id, 0, 0, 0, self.engine.revision as i64];
        if self.fill.shown != Some(key) {
            let faces = self.engine.mesh.fill_faces(self.fill.mode, face);
            self.engine.set_highlight(Some(&faces));
            self.fill.shown = Some(key);
        }
    }

    fn fill_apply(&mut self, faces: &[u32]) {
        let Some(id) = self.doc.selected else {
            self.status = "Select or add a layer first".into();
            return;
        };
        let is_fill = self.doc.layer(id).is_some_and(Layer::is_mask_only);
        let target = if is_fill { PaintTarget::Mask } else { self.target };
        self.commit_layer_edit();
        let erase = self.tool == Tool::Erase;
        if self.engine.fill_faces(id, target, faces, &self.brush, erase) {
            self.status = format!("{} {} faces", if erase { "Cleared" } else { "Filled" }, faces.len());
            self.note_painted_color();
        }
    }

    /// Draws the highlight over the viewport texture. Call right after `render_viewport`.
    pub(super) fn fill_draw_highlight(&mut self) {
        if self.fill.active && self.engine.has_highlight() {
            let color = if self.tool == Tool::Erase { [0.85, 0.05, 0.05, 0.45] } else { [0.9, 0.45, 0.05, 0.45] };
            self.engine.draw_highlight(color);
        }
    }

    /// The selection rectangle, on top of the viewport image.
    pub(super) fn fill_overlay(&self, painter: &egui::Painter) {
        if let Some(r) = self.fill.drag {
            painter.rect_filled(r, 0.0, Color32::from_white_alpha(18));
            painter.rect_stroke(r, 0.0, Stroke::new(1.0, Color32::WHITE), egui::StrokeKind::Inside);
        }
    }
}
