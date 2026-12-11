//! Polygon fill tool: click a face, part or UV island to fill it with the brush material,
//! or drag a rectangle (or draw a lasso, or click out a polygon lasso) to fill every face in
//! it. The faces a click would fill are tinted in the viewport. While it's on, Paint fills
//! and Erase clears (white / black on a mask).

use super::*;
use texforge::mesh_topology::FillMode;

/// How a drag in the viewport picks faces.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FillShape {
    /// Drag a rectangle; every face whose center is inside it.
    Rect,
    /// Hold the mouse and draw a closed outline freehand.
    Lasso,
    /// Click the corners of an outline; a double click or Enter closes it, Escape cancels.
    PolygonLasso,
}

impl FillShape {
    pub const ALL: [FillShape; 3] = [FillShape::Rect, FillShape::Lasso, FillShape::PolygonLasso];

    pub fn label(self) -> &'static str {
        match self {
            FillShape::Rect => "Rectangle",
            FillShape::Lasso => "Lasso",
            FillShape::PolygonLasso => "Polygon lasso",
        }
    }
}

pub struct FillUi {
    pub active: bool,
    pub mode: FillMode,
    pub shape: FillShape,
    /// Skip faces hidden behind other geometry in a drag (rectangle or lasso).
    pub visible_only: bool,
    /// Where the left button went down (points), until it is released.
    press: Option<Pos2>,
    /// The rectangle being dragged (points), for drawing.
    drag: Option<egui::Rect>,
    /// What the viewport highlight currently shows, so it is only re-uploaded on change.
    shown: Option<[i64; 6]>,
    /// The outline being drawn with the lasso or polygon lasso (points).
    outline: Vec<Pos2>,
    /// True while the freehand lasso button is held.
    lasso_drawing: bool,
    /// Lasso in the 3D view projects the outline pixel for pixel (`engine::screenproj`).
    pub pixel_accurate: bool,
}

impl Default for FillUi {
    fn default() -> Self {
        FillUi {
            active: false,
            mode: FillMode::Polygon,
            shape: FillShape::Rect,
            visible_only: true,
            press: None,
            drag: None,
            shown: None,
            outline: Vec::new(),
            lasso_drawing: false,
            pixel_accurate: false,
        }
    }
}

/// A press that moves less than this (points) is a click, not a rectangle.
const DRAG_THRESHOLD: f32 = 4.0;

/// Outline points closer than this (points) to the previous one are dropped.
const OUTLINE_STEP: f32 = 2.0;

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
            ui.horizontal(|ui| {
                ui.label("Shape");
                egui::ComboBox::from_id_salt("fill_shape").selected_text(self.fill.shape.label()).show_ui(ui, |ui| {
                    for s in FillShape::ALL {
                        if ui.selectable_value(&mut self.fill.shape, s, s.label()).changed() {
                            self.fill.outline.clear();
                            self.fill.lasso_drawing = false;
                        }
                    }
                });
            });
            if self.fill.shape != FillShape::Rect {
                let two_d = self.uv.layout_is_two_d();
                ui.add_enabled(!two_d, egui::Checkbox::new(&mut self.fill.pixel_accurate, "Pixel accurate"))
                    .on_hover_text("Paint exactly the outline's pixels on the model, not whole faces")
                    .on_disabled_hover_text("The 2D view keeps the face-based lasso; pixel accurate works in the 3D view");
            }
            ui.checkbox(&mut self.fill.visible_only, "Skip hidden faces");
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
        if self.fill.shape != FillShape::Rect {
            return self.lasso_input(ctx, resp, rect, hover_pos, size);
        }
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

    /// Lasso and polygon-lasso input in the 3D view. Returns true while the tool owns the left button.
    fn lasso_input(
        &mut self,
        ctx: &egui::Context,
        resp: &egui::Response,
        rect: egui::Rect,
        hover_pos: Option<Pos2>,
        size: (u32, u32),
    ) -> bool {
        let alt = ctx.input(|i| i.modifiers.alt);
        if alt || self.painting {
            self.fill_reset();
            return false;
        }
        if let Some(outline) = self.outline_input(ctx, resp, hover_pos) {
            self.lasso_close(outline, rect, size, ctx.pixels_per_point());
        }
        self.fill.press = None;
        self.fill.drag = None;
        // The outline draws over the viewport; faces are picked once it closes.
        self.fill.shown = None;
        self.engine.set_highlight(None);
        true
    }

    /// Lasso and polygon-lasso input in the UV view: the outline is in UV space and the faces
    /// whose UV centroid lies inside it are filled. Returns true while the tool owns the button.
    pub(super) fn uv_lasso_input(
        &mut self,
        ctx: &egui::Context,
        resp: &egui::Response,
        rect: egui::Rect,
        hover_pos: Option<Pos2>,
        space: bool,
    ) -> bool {
        if !self.fill.active || self.fill.shape == FillShape::Rect {
            return false;
        }
        let alt = ctx.input(|i| i.modifiers.alt);
        if alt || space || self.painting {
            self.fill.outline.clear();
            self.fill.lasso_drawing = false;
            return false;
        }
        if let Some(outline) = self.outline_input(ctx, resp, hover_pos) {
            let ppp = ctx.pixels_per_point();
            let poly: Vec<[f32; 2]> = outline
                .iter()
                .map(|p| self.uv.view.px_to_uv([(p.x - rect.min.x) * ppp, (p.y - rect.min.y) * ppp]))
                .collect();
            let hit = self.engine.mesh.faces_in_uv_polygon(&poly);
            let faces = self.lasso_units(&hit);
            if faces.is_empty() {
                self.status = "Lasso selected no faces".into();
            } else {
                self.fill_apply(&faces);
            }
        }
        true
    }

    /// Collects a lasso outline from the pointer (points). Returns the closed outline on the
    /// frame it closes, and nothing otherwise.
    fn outline_input(&mut self, ctx: &egui::Context, resp: &egui::Response, hover_pos: Option<Pos2>) -> Option<Vec<Pos2>> {
        let (pointer, enter, escape) = ctx.input(|i| (i.pointer.clone(), i.key_pressed(egui::Key::Enter), i.key_pressed(egui::Key::Escape)));
        if hover_pos.is_some() {
            ctx.set_cursor_icon(egui::CursorIcon::Crosshair);
        }
        let on_outline = |outline: &mut Vec<Pos2>, p: Pos2| {
            if outline.last().is_none_or(|l| (*l - p).length() > OUTLINE_STEP) {
                outline.push(p);
            }
        };
        match self.fill.shape {
            FillShape::Lasso => {
                if pointer.primary_pressed() && resp.hovered() {
                    if let Some(p) = hover_pos {
                        self.fill.outline.clear();
                        on_outline(&mut self.fill.outline, p);
                        self.fill.lasso_drawing = true;
                    }
                }
                if self.fill.lasso_drawing {
                    if let Some(p) = pointer.latest_pos() {
                        on_outline(&mut self.fill.outline, p);
                    }
                    if !pointer.primary_down() {
                        self.fill.lasso_drawing = false;
                        let outline = std::mem::take(&mut self.fill.outline);
                        return (outline.len() >= 3).then_some(outline);
                    }
                }
                None
            }
            FillShape::PolygonLasso => {
                if escape {
                    self.fill.outline.clear();
                }
                if pointer.primary_clicked() && resp.hovered() {
                    if let Some(p) = hover_pos {
                        on_outline(&mut self.fill.outline, p);
                    }
                }
                // A double click arrives as a second click on the same spot (already
                // deduplicated), so it only needs to close the outline here.
                if (resp.double_clicked() || enter) && self.fill.outline.len() >= 3 {
                    return Some(std::mem::take(&mut self.fill.outline));
                }
                None
            }
            FillShape::Rect => None,
        }
    }

    /// Selects the faces inside a closed outline (points) and fills them.
    fn lasso_close(&mut self, outline: Vec<Pos2>, rect: egui::Rect, size: (u32, u32), ppp: f32) {
        let poly: Vec<[f32; 2]> = outline.iter().map(|p| [(p.x - rect.min.x) * ppp, (p.y - rect.min.y) * ppp]).collect();
        if self.fill.pixel_accurate {
            let coverage = texforge::engine::screenproj::rasterize_outline(size.0, size.1, &poly);
            if let Some(mask) = texforge::engine::screenproj::ScreenMask::from_coverage(size.0, size.1, &coverage) {
                self.fill_project(&mask);
            }
            return;
        }
        let (w, h) = (size.0 as f32, size.1 as f32);
        let hit = self.engine.mesh.faces_in_screen_polygon(self.cam.view_proj(w / h), self.cam.eye(), [w, h], &poly, self.fill.visible_only);
        let faces = self.lasso_units(&hit);
        if faces.is_empty() {
            self.status = "Lasso selected no faces".into();
        } else {
            self.fill_apply(&faces);
        }
    }

    /// Expands the lasso-selected faces to whole units under the fill mode (triangle: as is).
    fn lasso_units(&self, hit: &[u32]) -> Vec<u32> {
        let mesh = &self.engine.mesh;
        let n = mesh.triangle_count() as u32;
        let ids = match self.fill.mode {
            FillMode::Triangle => return hit.to_vec(),
            FillMode::WholeMesh => return if hit.is_empty() { Vec::new() } else { (0..n).collect() },
            FillMode::Polygon => mesh.element_ids(),
            FillMode::UvIsland => mesh.uv_island_ids(),
        };
        let marked: std::collections::HashSet<u32> = hit.iter().filter_map(|&f| ids.get(f as usize).copied()).collect();
        (0..n).filter(|&f| ids.get(f as usize).is_some_and(|id| marked.contains(id))).collect()
    }

    fn fill_reset(&mut self) {
        self.fill.press = None;
        self.fill.drag = None;
        self.fill.outline.clear();
        self.fill.lasso_drawing = false;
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

    /// Projects a screen mask (pixel-accurate lasso) with the brush onto the selected layer.
    fn fill_project(&mut self, mask: &texforge::engine::screenproj::ScreenMask) {
        let Some(id) = self.doc.selected else {
            self.status = "Select or add a layer first".into();
            return;
        };
        let is_fill = self.doc.layer(id).is_some_and(Layer::is_mask_only);
        let target = if is_fill { PaintTarget::Mask } else { self.target };
        self.commit_layer_edit();
        let erase = self.tool == Tool::Erase;
        if self.engine.project_screen_mask(id, target, mask, &self.brush, erase) {
            self.status = format!("{} pixels", if erase { "Cleared" } else { "Filled" });
            self.note_painted_color();
        } else {
            self.status = "Lasso not applied: the layer is locked or the 3D view is not rendered".into();
        }
    }

    pub(super) fn fill_apply(&mut self, faces: &[u32]) {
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

    /// The selection rectangle or lasso outline, on top of the viewport image.
    pub(super) fn fill_overlay(&self, painter: &egui::Painter) {
        if let Some(r) = self.fill.drag {
            painter.rect_filled(r, 0.0, Color32::from_white_alpha(18));
            painter.rect_stroke(r, 0.0, Stroke::new(1.0, Color32::WHITE), egui::StrokeKind::Inside);
        }
        let pts = &self.fill.outline;
        if pts.len() >= 2 {
            let mut closed = pts.clone();
            closed.push(pts[0]);
            painter.add(egui::Shape::line(closed, Stroke::new(1.5, Color32::WHITE)));
        }
    }
}
