//! Path tool: points placed on the model (3D) or in the UV view (2D) define a smooth curve,
//! which is painted with the current brush as one stroke. The curve math is in
//! `texforge::path_curve`; this module handles the clicks, the overlay and the stroke.

use super::*;
use texforge::path_curve;
use texforge::symmetry_overlay;

/// Screen distance (points) within which a click grabs an existing point.
const GRAB_PT: f32 = 8.0;
/// Curve samples per segment before projection.
const PER_SEG: usize = 24;

/// A control point on the model: where the surface was hit, in object space. Object space
/// keeps the path on the surface when the camera moves.
#[derive(Clone, Copy, Debug)]
pub struct PathPoint3 {
    pub pos: [f32; 3],
}

#[derive(Default)]
pub struct PathUi {
    pts3: Vec<PathPoint3>,
    pts_uv: Vec<[f32; 2]>,
    pub closed: bool,
    /// Fraction of the path length over which the size ramps down at each end (0 = off).
    pub taper: f32,
    /// Points were last added in the 2D view: Enter, Esc and Backspace act on the UV path.
    uv_last: bool,
    /// Paint request from a button or Enter: `Some(true)` for the UV path. Taken by the view
    /// that paints it, on its next frame.
    paint_req: Option<bool>,
    /// The point being dragged: (in the UV view, index).
    drag: Option<(bool, usize)>,
}

/// Index of the point nearest to `h` within `radius` (pixels), skipping invisible points.
fn nearest(screen: &[Option<[f32; 2]>], h: [f32; 2], radius: f32) -> Option<usize> {
    screen
        .iter()
        .enumerate()
        .filter_map(|(i, p)| {
            let p = (*p)?;
            let d = ((p[0] - h[0]).powi(2) + (p[1] - h[1]).powi(2)).sqrt();
            (d <= radius).then_some((i, d))
        })
        .min_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(i, _)| i)
}

fn draw_path(painter: &egui::Painter, runs: &[Vec<egui::Pos2>], dots: &[Option<egui::Pos2>]) {
    let col = Color32::from_rgb(255, 160, 255);
    for run in runs.iter().filter(|r| r.len() > 1) {
        painter.add(egui::Shape::line(run.clone(), Stroke::new(1.5, col)));
    }
    for p in dots.iter().flatten() {
        painter.circle_stroke(*p, 4.0, Stroke::new(1.5, col));
    }
}

impl TexForgeApp {
    // ------------------------------------------------------------------------------------
    // Hotkeys and buttons

    /// Enter paints the path last edited, Esc clears it, Backspace removes its last point.
    pub(super) fn path_hotkeys(&mut self, ctx: &egui::Context) {
        if self.tool != Tool::Path || ctx.egui_wants_keyboard_input() || self.prefs_ui.capture.is_some() {
            return;
        }
        let (enter, esc, back) =
            ctx.input(|i| (i.key_pressed(Key::Enter), i.key_pressed(Key::Escape), i.key_pressed(Key::Backspace)));
        if enter {
            self.pathtool.paint_req = Some(self.pathtool.uv_last);
        }
        if esc {
            self.path_clear_last();
        }
        if back {
            self.path_pop_last();
        }
    }

    /// Clears the path last edited (3D or UV).
    fn path_clear_last(&mut self) {
        if self.pathtool.uv_last {
            self.pathtool.pts_uv.clear();
        } else {
            self.pathtool.pts3.clear();
        }
        self.pathtool.drag = None;
    }

    /// Removes the last point of the path last edited.
    fn path_pop_last(&mut self) {
        if self.pathtool.uv_last {
            self.pathtool.pts_uv.pop();
        } else {
            self.pathtool.pts3.pop();
        }
        self.pathtool.drag = None;
    }

    pub(super) fn path_panel(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.checkbox(&mut self.pathtool.closed, "Closed");
            ui.label("Taper");
            ui.add(egui::Slider::new(&mut self.pathtool.taper, 0.0..=0.5));
        });
        let (n3, nuv) = (self.pathtool.pts3.len(), self.pathtool.pts_uv.len());
        ui.horizontal(|ui| {
            if ui
                .add_enabled(n3 >= 2, egui::Button::new("Paint path on model"))
                .on_hover_text("Enter paints the path last edited")
                .clicked()
            {
                self.pathtool.paint_req = Some(false);
            }
            if ui.add_enabled(nuv >= 2, egui::Button::new("Paint UV path")).clicked() {
                self.pathtool.paint_req = Some(true);
            }
            if ui.button("Clear").on_hover_text("Esc").clicked() {
                self.path_clear_last();
            }
        });
        ui.label(format!(
            "{n3} points on the model, {nuv} in the UV view. Click adds, drag moves, right-click or Alt+click deletes, Backspace removes the last."
        ));
    }

    // ------------------------------------------------------------------------------------
    // Input

    /// Clicks in the 3D view: add a point on the surface, drag one, or delete one.
    /// `hover` is the pointer in viewport pixels; `size` the viewport size in pixels.
    pub(super) fn path_viewport_input(
        &mut self,
        resp: &egui::Response,
        pointer: &egui::PointerState,
        hover: Option<[f32; 2]>,
        alt: bool,
        size: [f32; 2],
        ppp: f32,
    ) {
        let vp = self.cam.view_proj(size[0] / size[1].max(1.0));
        let screen: Vec<Option<[f32; 2]>> =
            self.pathtool.pts3.iter().map(|p| symmetry_overlay::project(vp, p.pos, size)).collect();
        let grab = GRAB_PT * ppp;
        if resp.clicked_by(egui::PointerButton::Secondary) || (alt && resp.clicked_by(egui::PointerButton::Primary)) {
            if let Some(i) = hover.and_then(|h| nearest(&screen, h, grab)) {
                self.pathtool.pts3.remove(i);
                self.pathtool.drag = None;
            }
            return;
        }
        if alt {
            return; // Alt+drag orbits
        }
        if pointer.primary_pressed() && resp.hovered() {
            if let Some(h) = hover {
                match nearest(&screen, h, grab) {
                    Some(i) => self.pathtool.drag = Some((false, i)),
                    None => match self.path_hit(h, size) {
                        Some(pt) => {
                            self.pathtool.pts3.push(pt);
                            self.pathtool.uv_last = false;
                            self.pathtool.drag = Some((false, self.pathtool.pts3.len() - 1));
                        }
                        None => self.status = "No surface under the pointer".into(),
                    },
                }
            }
        }
        if let Some((false, i)) = self.pathtool.drag {
            if pointer.primary_down() {
                if let Some(pt) = hover.and_then(|h| self.path_hit(h, size)) {
                    if let Some(p) = self.pathtool.pts3.get_mut(i) {
                        *p = pt;
                    }
                }
            } else {
                self.pathtool.drag = None;
            }
        }
    }

    /// The surface point under a viewport pixel, in object space.
    fn path_hit(&self, h: [f32; 2], size: [f32; 2]) -> Option<PathPoint3> {
        let (origin, dir) = self.cam.ray(h[0], h[1], size[0], size[1]);
        let hit = self.engine.mesh.raycast(origin, dir)?;
        Some(PathPoint3 { pos: hit.pos })
    }

    /// Clicks in the 2D view: add a UV point, drag one, or delete one. `hover` is in the
    /// view's pixels; `ppp` converts points to pixels.
    pub(super) fn path_uv_input(
        &mut self,
        resp: &egui::Response,
        pointer: &egui::PointerState,
        hover: Option<[f32; 2]>,
        alt: bool,
        ppp: f32,
    ) {
        let view = self.uv.view;
        let screen: Vec<Option<[f32; 2]>> = self.pathtool.pts_uv.iter().map(|u| Some(view.uv_to_px(*u))).collect();
        let grab = GRAB_PT * ppp;
        if resp.clicked_by(egui::PointerButton::Secondary) || (alt && resp.clicked_by(egui::PointerButton::Primary)) {
            if let Some(i) = hover.and_then(|h| nearest(&screen, h, grab)) {
                self.pathtool.pts_uv.remove(i);
                self.pathtool.drag = None;
            }
            return;
        }
        if alt {
            return;
        }
        if pointer.primary_pressed() && resp.hovered() {
            if let Some(h) = hover {
                match nearest(&screen, h, grab) {
                    Some(i) => self.pathtool.drag = Some((true, i)),
                    None if view.contains_px(h) => {
                        self.pathtool.pts_uv.push(view.px_to_uv(h));
                        self.pathtool.uv_last = true;
                        self.pathtool.drag = Some((true, self.pathtool.pts_uv.len() - 1));
                    }
                    None => {}
                }
            }
        }
        if let Some((true, i)) = self.pathtool.drag {
            if pointer.primary_down() {
                if let (Some(h), Some(p)) = (hover, self.pathtool.pts_uv.get_mut(i)) {
                    *p = view.px_to_uv(h);
                }
            } else {
                self.pathtool.drag = None;
            }
        }
    }

    // ------------------------------------------------------------------------------------
    // Curves and painting

    /// The visible screen-space runs of the 3D path (viewport pixels).
    fn path_runs_3d(&self, size: [f32; 2]) -> Vec<Vec<[f32; 2]>> {
        let vp = self.cam.view_proj(size[0] / size[1].max(1.0));
        let pts: Vec<[f32; 3]> = self.pathtool.pts3.iter().map(|p| p.pos).collect();
        let curve = path_curve::dense(&pts, self.pathtool.closed, PER_SEG);
        let screen: Vec<Option<[f32; 2]>> = curve.iter().map(|p| symmetry_overlay::project(vp, *p, size)).collect();
        path_curve::visible_runs(&screen)
    }

    /// The UV path as runs in the 2D view's pixels.
    fn path_runs_uv(&self) -> Vec<Vec<[f32; 2]>> {
        let view = self.uv.view;
        let curve = path_curve::dense(&self.pathtool.pts_uv, self.pathtool.closed, PER_SEG);
        if curve.len() < 2 {
            return Vec::new();
        }
        vec![curve.iter().map(|u| view.uv_to_px(*u)).collect()]
    }

    /// Takes the paint request for one view (`in_uv` picks the 2D view). Called once per frame
    /// by that view, before it renders.
    pub(super) fn path_take_request(&mut self, in_uv: bool) -> bool {
        if self.pathtool.paint_req == Some(in_uv) {
            self.pathtool.paint_req = None;
            return true;
        }
        false
    }

    pub(super) fn path_paint_3d(&mut self, size: [f32; 2], ppp: f32) {
        let runs = self.path_runs_3d(size);
        self.path_stroke(false, runs, self.brush.radius * ppp);
    }

    pub(super) fn path_paint_uv(&mut self) {
        let runs = self.path_runs_uv();
        let radius = self.brush.radius * self.uv.view.texel_px(self.engine.res);
        self.path_stroke(true, runs, radius);
    }

    /// One undo step ("Path") with the brush along `runs`.
    fn path_stroke(&mut self, in_uv: bool, runs: Vec<Vec<[f32; 2]>>, radius_px: f32) {
        if runs.is_empty() {
            self.status = "The path needs two visible points".into();
            return;
        }
        let dabs = path_curve::dabs_for_runs(&runs, radius_px, &self.brush, self.pathtool.taper, &mut self.rng);
        let Some(id) = self.doc.selected else {
            self.status = "Select or add a layer first".into();
            return;
        };
        let is_fill = self.doc.layer(id).is_some_and(Layer::is_mask_only);
        let target = if is_fill { PaintTarget::Mask } else { self.target };
        self.commit_layer_edit();
        self.engine.sync_locks(&self.doc);
        if self.engine.is_locked(id) {
            self.status = "The layer is locked".into();
            return;
        }
        let started = if in_uv {
            let view = self.uv.view;
            self.engine.begin_stroke_uv(id, target, &view)
        } else {
            self.engine.begin_stroke_named(id, target, "Path")
        };
        if !started {
            self.status = "Nothing to paint into yet (the viewport must render first)".into();
            return;
        }
        if in_uv {
            self.engine.set_stroke_label("Path");
        }
        // Dabs follow the brush's own spacing; the engine splits them into MAX_DABS batches.
        self.engine.stroke_dabs(&dabs, &self.brush, Tool::Paint);
        self.engine.end_stroke();
        self.status = format!("Painted the path ({} dabs)", dabs.len());
    }

    // ------------------------------------------------------------------------------------
    // Overlays

    pub(super) fn path_overlay_3d(&self, painter: &egui::Painter, rect: egui::Rect, ppp: f32, size: [f32; 2]) {
        let to_pt = |p: [f32; 2]| egui::Pos2::new(rect.min.x + p[0] / ppp, rect.min.y + p[1] / ppp);
        let runs: Vec<Vec<egui::Pos2>> =
            self.path_runs_3d(size).iter().map(|r| r.iter().map(|p| to_pt(*p)).collect()).collect();
        let vp = self.cam.view_proj(size[0] / size[1].max(1.0));
        let dots: Vec<Option<egui::Pos2>> = self
            .pathtool
            .pts3
            .iter()
            .map(|p| symmetry_overlay::project(vp, p.pos, size).map(to_pt))
            .collect();
        draw_path(painter, &runs, &dots);
    }

    pub(super) fn path_overlay_uv(&self, painter: &egui::Painter, rect: egui::Rect, ppp: f32) {
        let to_pt = |p: [f32; 2]| egui::Pos2::new(rect.min.x + p[0] / ppp, rect.min.y + p[1] / ppp);
        let runs: Vec<Vec<egui::Pos2>> =
            self.path_runs_uv().iter().map(|r| r.iter().map(|p| to_pt(*p)).collect()).collect();
        let dots: Vec<Option<egui::Pos2>> =
            self.pathtool.pts_uv.iter().map(|u| Some(to_pt(self.uv.view.uv_to_px(*u)))).collect();
        draw_path(painter, &runs, &dots);
    }
}
