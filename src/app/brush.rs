//! Editor side of the brush extras: presets, pen pressure, the stencil and the clone tool.
//! The behavior itself lives in `texforge::engine::brush` and `texforge::presets`.

use super::*;
use texforge::engine::brush::{StencilImage, StencilParams};
use texforge::presets::{self, AlphaRef, BrushPreset};
use texforge::brush_preview::BrushPreview;
use texforge::symmetry_overlay;
use std::hash::{Hash, Hasher};
use std::time::{Duration, Instant};

/// The brush panel's stroke preview: re-rendered when the brush changes, at most every 150 ms.
const PREVIEW_INTERVAL: Duration = Duration::from_millis(150);
/// Shown size of the preview in points.
const PREVIEW_SHOWN: f32 = 160.0;

#[derive(Default)]
pub struct PreviewUi {
    renderer: Option<BrushPreview>,
    tex: Option<egui::TextureHandle>,
    /// Hash of the brush the texture shows; `None` before the first render.
    shown: Option<u64>,
    last: Option<Instant>,
}

/// Longest side of the stencil preview drawn over the viewport.
const PREVIEW_SIDE: usize = 512;

/// Where the clone tool reads from: a viewport pixel, valid for the camera it was set with.
struct CloneSource {
    pos: Pos2,
    cam: OrbitCamera,
    /// With "Aligned", the offset from the first stroke after setting the source, reused by
    /// the following strokes.
    offset: Option<Vec2>,
}

/// The stencil image and its placements. Position and size are in points relative to the
/// panel's top-left corner, so they survive window resizing. The 3D viewport and the 2D view
/// each have their own placement (`params` / `params_uv`); the image and the on/off switch
/// are shared.
struct StencilUi {
    image: StencilImage,
    preview: egui::TextureHandle,
    enabled: bool,
    params: StencilParams,
    /// Set once the 3D stencil has been centered in the viewport.
    placed: bool,
    params_uv: StencilParams,
    /// Set once the 2D stencil has been centered in the 2D view.
    placed_uv: bool,
}

pub struct BrushUi {
    /// Pen pressure from the last touch/pen event (1.0 with a mouse).
    pressure: f32,
    /// Pressure at the previous pointer position of the stroke.
    last_pressure: f32,
    /// Where the current image alpha was loaded from (saved in presets).
    pub alpha_path: Option<PathBuf>,
    builtin: Vec<BrushPreset>,
    user: Vec<BrushPreset>,
    preset_name: String,
    current_preset: String,
    stencil: Option<StencilUi>,
    clone: Option<CloneSource>,
    preview: PreviewUi,
    pub(super) clone_aligned: bool,
}

impl BrushUi {
    pub fn new() -> Self {
        BrushUi {
            pressure: 1.0,
            last_pressure: 1.0,
            alpha_path: None,
            builtin: presets::builtin_presets(),
            user: presets::presets_dir().map(|d| presets::load_presets(&d)).unwrap_or_default(),
            preset_name: String::new(),
            current_preset: String::new(),
            stencil: None,
            clone: None,
            preview: PreviewUi::default(),
            clone_aligned: false,
        }
    }
}

impl TexForgeApp {
    // ------------------------------------------------------------------------------------
    // Pen pressure

    /// Reads the pen's pressure from this frame's touch events. A mouse never produces any,
    /// so its pressure stays at 1.
    pub(super) fn read_pen_pressure(&mut self, ctx: &egui::Context) {
        let latest = ctx.input(|i| {
            i.events.iter().rev().find_map(|e| match e {
                egui::Event::Touch { phase: egui::TouchPhase::End | egui::TouchPhase::Cancel, .. } => Some(1.0),
                egui::Event::Touch { force, .. } => Some(force.unwrap_or(1.0).clamp(0.0, 1.0)),
                _ => None,
            })
        });
        if let Some(p) = latest {
            self.bx.pressure = p;
        }
    }

    pub(super) fn pen_pressure(&self) -> f32 {
        self.bx.pressure
    }

    pub(super) fn last_pen_pressure(&self) -> f32 {
        self.bx.last_pressure
    }

    pub(super) fn set_last_pen_pressure(&mut self, p: f32) {
        self.bx.last_pressure = p;
    }

    // ------------------------------------------------------------------------------------
    // Presets

    fn current_alpha_ref(&self) -> AlphaRef {
        match (&self.brush_alpha, &self.bx.alpha_path) {
            (None, _) => AlphaRef::None,
            (Some(_), Some(path)) => AlphaRef::Image(path.clone()),
            (Some(a), None) => AlphaRef::Builtin(a.name.clone()),
        }
    }

    fn apply_preset(&mut self, preset: &BrushPreset) {
        preset.apply_to(&mut self.brush);
        match preset.alpha.load() {
            Ok(alpha) => {
                self.bx.alpha_path = if let AlphaRef::Image(p) = &preset.alpha { Some(p.clone()) } else { None };
                self.set_brush_alpha(alpha);
            }
            Err(e) => self.status = format!("Preset {:?}: keeping the current alpha ({e:#})", preset.name),
        }
        if let Some(tool) = preset.tool {
            self.tool = tool;
        }
        self.lazy_radius = preset.lazy_radius;
        self.bx.current_preset = preset.name.clone();
    }

    fn save_current_preset(&mut self) {
        let name = self.bx.preset_name.trim().to_string();
        if name.is_empty() {
            self.status = "Type a name for the preset first".into();
            return;
        }
        let Some(dir) = presets::presets_dir() else {
            self.status = "No folder to save presets in".into();
            return;
        };
        let preset = BrushPreset::capture(&name, &self.brush, self.current_alpha_ref(), self.tool, self.lazy_radius);
        match presets::save_preset(&dir, &preset) {
            Ok(path) => {
                self.status = format!("Saved brush preset to {}", path.display());
                self.bx.user = presets::load_presets(&dir);
                self.bx.current_preset = name;
            }
            Err(e) => self.status = format!("Could not save preset: {e:#}"),
        }
    }

    fn delete_current_preset(&mut self) {
        let name = self.bx.current_preset.clone();
        let Some(dir) = presets::presets_dir() else { return };
        match presets::delete_preset(&dir, &name) {
            Ok(()) => {
                self.status = format!("Deleted brush preset {name:?}");
                self.bx.user = presets::load_presets(&dir);
                self.bx.current_preset.clear();
            }
            Err(e) => self.status = format!("Could not delete preset: {e:#}"),
        }
    }

    /// The preset picker at the top of the brush panel.
    pub(super) fn preset_picker(&mut self, ui: &mut egui::Ui) {
        let mut pick: Option<BrushPreset> = None;
        ui.horizontal(|ui| {
            ui.label("Preset");
            let shown = if self.bx.current_preset.is_empty() { "Custom".to_string() } else { self.bx.current_preset.clone() };
            egui::ComboBox::from_id_salt("brush_preset").selected_text(shown).show_ui(ui, |ui| {
                for p in &self.bx.builtin {
                    if ui.selectable_label(self.bx.current_preset == p.name, &p.name).clicked() {
                        pick = Some(p.clone());
                    }
                }
                if !self.bx.user.is_empty() {
                    ui.separator();
                    ui.label(RichText::new("Saved").weak());
                    for p in &self.bx.user {
                        if ui.selectable_label(self.bx.current_preset == p.name, &p.name).clicked() {
                            pick = Some(p.clone());
                        }
                    }
                }
            });
        });
        ui.horizontal(|ui| {
            ui.add(egui::TextEdit::singleline(&mut self.bx.preset_name).hint_text("Name").desired_width(110.0));
            if ui.button("Save preset").on_hover_text("Saves all brush settings, the alpha and the paint color").clicked() {
                self.save_current_preset();
            }
            let is_user = self.bx.user.iter().any(|p| p.name == self.bx.current_preset);
            if ui.add_enabled(is_user, egui::Button::new("Delete")).clicked() {
                self.delete_current_preset();
            }
        });
        if let Some(p) = pick {
            self.apply_preset(&p);
        }
    }

    // ------------------------------------------------------------------------------------
    // Extra brush settings (pressure, flow jitter, stencil, clone)

    /// Symmetry beyond the X/Y/Z toggles: plane center, radial copies, UV mirror and wrap.
    pub(super) fn symmetry_ui(&mut self, ui: &mut egui::Ui) {
        egui::Grid::new("symmetry_grid").num_columns(2).spacing([8.0, 4.0]).show(ui, |ui| {
            ui.label("Center");
            ui.horizontal(|ui| {
                for (i, axis) in ["X", "Y", "Z"].iter().enumerate() {
                    ui.add(egui::DragValue::new(&mut self.brush.symmetry_center[i]).speed(0.01).prefix(format!("{axis} ")));
                }
                if ui.button("Set from cursor").on_hover_text("Then click the mesh in the 3D view").clicked() {
                    self.pick_sym_center = true;
                    self.picking = false;
                }
            });
            ui.end_row();
            ui.label("Radial copies");
            ui.add(egui::Slider::new(&mut self.brush.radial, 0..=32))
                .on_hover_text("0 or 1 = off. Copies are spaced evenly around the radial axis, through the center");
            ui.end_row();
            ui.label("Radial axis");
            ui.horizontal(|ui| {
                for (i, axis) in ["X", "Y", "Z"].iter().enumerate() {
                    ui.radio_value(&mut self.brush.radial_axis, i as u8, *axis);
                }
            });
            ui.end_row();
            ui.label("UV mirror");
            ui.horizontal(|ui| {
                ui.toggle_value(&mut self.brush.uv_mirror[0], "U").on_hover_text("2D view: mirror across U = 0.5");
                ui.toggle_value(&mut self.brush.uv_mirror[1], "V").on_hover_text("2D view: mirror across V = 0.5");
            });
            ui.end_row();
            ui.label("UV wrap");
            ui.checkbox(&mut self.brush.uv_wrap, "Tile").on_hover_text("2D view: strokes at a UV border also paint the opposite border");
            ui.end_row();
        });
        let mirrors = self.brush.symmetry_bits().count_ones();
        ui.label(
            RichText::new(format!(
                "3D: {} radial copies x {} mirror images (at most {} images per texel)",
                self.brush.radial_copies(),
                1u32 << mirrors,
                MAX_SYMMETRY_IMAGES
            ))
            .weak(),
        );
    }

    /// Set-from-cursor: the mesh point under a viewport pixel becomes the symmetry center.
    pub(super) fn pick_symmetry_center(&mut self, p: Pos2, width: f32, height: f32) {
        self.pick_sym_center = false;
        let (origin, dir) = self.cam.ray(p.x, p.y, width, height);
        match self.engine.mesh.raycast(origin, dir) {
            Some(hit) => {
                self.brush.symmetry_center = hit.pos;
                self.status = "Symmetry center set".into();
            }
            None => self.status = "Nothing to set the symmetry center on there".into(),
        }
    }

    /// The stroke preview at the top of the brush panel.
    pub(super) fn brush_preview_ui(&mut self, ui: &mut egui::Ui) {
        let key = {
            let mut h = std::collections::hash_map::DefaultHasher::new();
            format!("{:?}", self.brush).hash(&mut h);
            self.brush_alpha.as_ref().map(|a| a.name.clone()).hash(&mut h);
            h.finish()
        };
        if self.bx.preview.shown != Some(key) {
            let due = self.bx.preview.last.is_none_or(|t| t.elapsed() >= PREVIEW_INTERVAL);
            if due {
                let (device, queue) = (self.render_state.device.clone(), self.render_state.queue.clone());
                let renderer = self.bx.preview.renderer.get_or_insert_with(|| BrushPreview::new(device, queue));
                if let Ok(img) = renderer.render(&self.brush, self.brush_alpha.as_ref()) {
                    let size = [img.width() as usize, img.height() as usize];
                    let color = egui::ColorImage::from_rgba_unmultiplied(size, img.as_raw());
                    self.bx.preview.tex = Some(ui.ctx().load_texture("brush-preview", color, egui::TextureOptions::LINEAR));
                }
                self.bx.preview.shown = Some(key);
                self.bx.preview.last = Some(Instant::now());
            } else {
                ui.ctx().request_repaint_after(PREVIEW_INTERVAL);
            }
        }
        if let Some(tex) = &self.bx.preview.tex {
            ui.image((tex.id(), Vec2::splat(PREVIEW_SHOWN)));
        }
    }

    pub(super) fn brush_extras_ui(&mut self, ui: &mut egui::Ui) {
        egui::CollapsingHeader::new("Pressure & flow").show(ui, |ui| {
            egui::Grid::new("pressure_grid").num_columns(2).spacing([8.0, 4.0]).show(ui, |ui| {
                ui.label("Flow jitter");
                ui.add(egui::Slider::new(&mut self.brush.flow_jitter, 0.0..=1.0)).on_hover_text("Random flow per dab");
                ui.end_row();
                ui.label("Pen pressure");
                ui.horizontal(|ui| {
                    ui.checkbox(&mut self.brush.pressure_size, "Size");
                    ui.checkbox(&mut self.brush.pressure_flow, "Flow");
                });
                ui.end_row();
                ui.label("Minimum");
                ui.add(egui::Slider::new(&mut self.brush.pressure_min, 0.0..=1.0)).on_hover_text("Size / flow at the lightest touch");
                ui.end_row();
                ui.label("Curve");
                ui.add(egui::Slider::new(&mut self.brush.pressure_curve, 0.3..=3.0).logarithmic(true))
                    .on_hover_text("Above 1 needs a harder press");
                ui.end_row();
            });
            ui.label(RichText::new(format!("Pen pressure now: {:.2} (a mouse always reports 1.00)", self.bx.pressure)).weak());
        });
        egui::CollapsingHeader::new("Variation").show(ui, |ui| {
            self.brush_preview_ui(ui);
            ui.label(RichText::new("Each stroke draws one random offset, so a stroke stays even while strokes differ.").small().weak());
            egui::Grid::new("variation_grid").num_columns(2).spacing([8.0, 4.0]).show(ui, |ui| {
                ui.label("Hue");
                ui.add(egui::Slider::new(&mut self.brush.color_jitter[0], 0.0..=1.0)).on_hover_text("Random hue shift per stroke (up to half a turn at 1)");
                ui.end_row();
                ui.label("Saturation");
                ui.add(egui::Slider::new(&mut self.brush.color_jitter[1], 0.0..=1.0)).on_hover_text("Random saturation shift per stroke");
                ui.end_row();
                ui.label("Value");
                ui.add(egui::Slider::new(&mut self.brush.color_jitter[2], 0.0..=1.0)).on_hover_text("Random brightness shift per stroke");
                ui.end_row();
                ui.label("Roughness");
                ui.add(egui::Slider::new(&mut self.brush.material_jitter[0], 0.0..=1.0)).on_hover_text("Random roughness shift per stroke");
                ui.end_row();
                ui.label("Metallic");
                ui.add(egui::Slider::new(&mut self.brush.material_jitter[1], 0.0..=1.0)).on_hover_text("Random metallic shift per stroke");
                ui.end_row();
                ui.label("Seed");
                ui.add(egui::DragValue::new(&mut self.brush.jitter_seed)).on_hover_text("Same seed, same sequence of stroke variations");
                ui.end_row();
                ui.label("Per dab");
                ui.checkbox(&mut self.brush.jitter_per_dab, "").on_hover_text("Each stamp gets its own color, otherwise each stroke");
                ui.end_row();
            });
        });
        egui::CollapsingHeader::new("Material sources").show(ui, |ui| {
            ui.label(RichText::new("Images or patterns replace the flat material per channel. Flat = all constant.").small().weak());
            ui.horizontal(|ui| {
                ui.checkbox(&mut self.brush.normal, "Normal channel").on_hover_text("Strokes write the normal map: a constant tilt, or the Normal source below");
                if self.brush.normal && self.brush.sources.normal.kind != SourceKind::Image {
                    ui.label("Tilt");
                    ui.add(egui::Slider::new(&mut self.brush.normal_tilt[0], 0.0..=1.0).text("x"));
                    ui.add(egui::Slider::new(&mut self.brush.normal_tilt[1], 0.0..=1.0).text("y"));
                }
            });
            Self::sources_editor(ui, &mut self.engine, &mut self.status, &mut self.brush.sources, self.brush.material.enabled_all());
            if ui.button("Reset to flat").clicked() {
                self.brush.sources = FillSources::default();
            }
        });
        egui::CollapsingHeader::new("Symmetry & tiling").show(ui, |ui| self.symmetry_ui(ui));
        egui::CollapsingHeader::new("Stencil").show(ui, |ui| self.stencil_ui(ui));
        egui::CollapsingHeader::new("Clone").show(ui, |ui| {
            ui.checkbox(&mut self.bx.clone_aligned, "Aligned")
                .on_hover_text("Keep the same offset for every stroke, instead of restarting at the source point");
            ui.label(RichText::new("Pick the Clone tool (C), Ctrl+click the surface to set the source, then paint. Clone copies the selected layer's content and keeps the source until the camera moves.").weak());
        });
    }

    // ------------------------------------------------------------------------------------
    // Stencil

    fn load_stencil(&mut self, ctx: &egui::Context, path: &std::path::Path) {
        match StencilImage::load(path) {
            Ok(image) => {
                self.engine.set_stencil(Some(&image));
                let side = image.width.max(image.height) as usize;
                let step = side.div_ceil(PREVIEW_SIDE).max(1);
                let (w, h) = ((image.width as usize / step).max(1), (image.height as usize / step).max(1));
                let gray: Vec<u8> = (0..w * h).map(|i| image.pixels[(i / w * step) * image.width as usize + (i % w) * step]).collect();
                let preview = ctx.load_texture("stencil", egui::ColorImage::from_gray([w, h], &gray), egui::TextureOptions::LINEAR);
                self.status = format!("Stencil {}: hold S and drag to move it, right-drag to scale and rotate", image.name);
                self.bx.stencil = Some(StencilUi {
                image,
                preview,
                enabled: true,
                params: StencilParams::default(),
                placed: false,
                params_uv: StencilParams::default(),
                placed_uv: false,
            });
            }
            Err(e) => self.status = format!("Could not load stencil: {e:#}"),
        }
    }

    fn stencil_ui(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        let mut load = None;
        let mut remove = false;
        ui.horizontal(|ui| {
            if ui.button("Load image…").clicked() {
                load = rfd::FileDialog::new().add_filter("Image", &["png", "jpg", "jpeg", "tga"]).pick_file();
            }
            if ui.add_enabled(self.bx.stencil.is_some(), egui::Button::new("Remove")).clicked() {
                remove = true;
            }
        });
        if let Some(path) = load {
            self.load_stencil(&ctx, &path);
        }
        if remove {
            self.bx.stencil = None;
            self.engine.set_stencil(None);
        }
        let Some(st) = &mut self.bx.stencil else {
            ui.label(RichText::new("A screen-space image that multiplies the brush: white paints, black blocks.").weak());
            return;
        };
        ui.label(&st.image.name);
        ui.checkbox(&mut st.enabled, "Active");
        ui.horizontal(|ui| {
            ui.checkbox(&mut st.params.tile, "Tile");
            ui.checkbox(&mut st.params.invert, "Invert");
        });
        let aspect = st.image.aspect();
        let mut width = st.params.size[0];
        egui::Grid::new("stencil_grid").num_columns(2).spacing([8.0, 4.0]).show(ui, |ui| {
            ui.label("Scale");
            ui.add(egui::Slider::new(&mut width, 16.0..=4000.0).logarithmic(true).suffix(" px"));
            ui.end_row();
            ui.label("Rotation");
            let mut deg = st.params.rotation.to_degrees();
            if ui.add(egui::Slider::new(&mut deg, -180.0..=180.0).suffix("°")).changed() {
                st.params.rotation = deg.to_radians();
            }
            ui.end_row();
            ui.label("Strength");
            ui.add(egui::Slider::new(&mut st.params.strength, 0.0..=1.0));
            ui.end_row();
        });
        st.params.size = [width, width / aspect];
        if ui.button("Center").clicked() {
            st.placed = false;
        }
        ui.label(RichText::new("Hold S: left-drag moves, right-drag scales (up/down) and rotates (left/right).").weak());
    }

    /// Moves, scales and rotates the stencil while S is held over a view (`uv`: the 2D view,
    /// else the 3D viewport). Returns true while S is down, so the caller keeps painting and
    /// orbiting off.
    pub(super) fn stencil_input(&mut self, resp: &egui::Response, rect: egui::Rect, ctx: &egui::Context, uv: bool) -> bool {
        let Some(st) = &mut self.bx.stencil else { return false };
        let (params, placed) = if uv { (&mut st.params_uv, &mut st.placed_uv) } else { (&mut st.params, &mut st.placed) };
        if !*placed {
            let side = rect.width().min(rect.height()) * 0.5;
            let aspect = st.image.aspect();
            params.size = if aspect >= 1.0 { [side, side / aspect] } else { [side * aspect, side] };
            params.center = [rect.width() / 2.0, rect.height() / 2.0];
            *placed = true;
        }
        let held = self.prefs_ui.capture.is_none() && ctx.input(|i| self.keymap.held(Action::Stencil, i));
        if !held || !st.enabled || !(resp.hovered() || resp.dragged()) {
            return false;
        }
        let delta = ctx.input(|i| i.pointer.delta());
        if resp.dragged_by(egui::PointerButton::Primary) {
            params.center[0] += delta.x;
            params.center[1] += delta.y;
        } else if resp.dragged_by(egui::PointerButton::Secondary) {
            params.rotation += delta.x * 0.01;
            let k = (-delta.y * 0.01).exp();
            params.size = [(params.size[0] * k).clamp(16.0, 4000.0), (params.size[1] * k).clamp(16.0, 4000.0)];
        }
        ctx.set_cursor_icon(egui::CursorIcon::Move);
        true
    }

    /// Hands both stencil placements to the engine, converting points to pixels.
    pub(super) fn sync_stencil(&mut self, ppp: f32) {
        let to_px = |p: &StencilParams| StencilParams { center: p.center.map(|v| v * ppp), size: p.size.map(|v| v * ppp), ..*p };
        let (params, params_uv) = match self.bx.stencil.as_ref().filter(|s| s.enabled) {
            Some(s) => (s.placed.then(|| to_px(&s.params)), s.placed_uv.then(|| to_px(&s.params_uv))),
            None => (None, None),
        };
        self.engine.set_stencil_params(params);
        self.engine.set_stencil_params_uv(params_uv);
    }

    /// Draws the stencil as a translucent overlay over the 3D viewport or the 2D view.
    pub(super) fn stencil_overlay(&self, painter: &egui::Painter, rect: egui::Rect, uv: bool) {
        let Some(st) = self.bx.stencil.as_ref().filter(|s| s.enabled) else { return };
        let (p, placed) = if uv { (&st.params_uv, st.placed_uv) } else { (&st.params, st.placed) };
        if !placed {
            return;
        }
        let size = Vec2::new(p.size[0], p.size[1]);
        let center = rect.min + Vec2::new(p.center[0], p.center[1]);
        let tint = Color32::from_rgba_unmultiplied(255, 90, 90, 110);
        let mut mesh = egui::Mesh::with_texture(st.preview.id());
        let uv = egui::Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0));
        let rot = egui::emath::Rot2::from_angle(p.rotation);
        if p.tile {
            // Cover the viewport with copies; skip the overlay when that would be thousands.
            let reach = (rect.size().length() / size.x.min(size.y).max(1.0)).ceil() as i32 + 1;
            if reach > 12 {
                return;
            }
            for j in -reach..=reach {
                for i in -reach..=reach {
                    let c = Pos2::new(i as f32 * size.x, j as f32 * size.y);
                    mesh.add_rect_with_uv(egui::Rect::from_center_size(c, size), uv, tint);
                }
            }
            mesh.rotate(rot, Pos2::ZERO);
            mesh.translate(center.to_vec2());
        } else {
            mesh.add_rect_with_uv(egui::Rect::from_center_size(Pos2::ZERO, size), uv, tint);
            mesh.rotate(rot, Pos2::ZERO);
            mesh.translate(center.to_vec2());
        }
        painter.add(egui::Shape::mesh(mesh));
        // Outline of one copy, rotated with it.
        let corners = [(-0.5, -0.5), (0.5, -0.5), (0.5, 0.5), (-0.5, 0.5), (-0.5, -0.5)]
            .map(|(x, y)| center + rot * Vec2::new(x * size.x, y * size.y));
        painter.add(egui::Shape::line(corners.to_vec(), Stroke::new(1.0, Color32::from_rgb(255, 160, 160))));
    }

    // ------------------------------------------------------------------------------------
    // Clone

    /// Ctrl+click with the clone tool sets the source instead of painting. Returns the press
    /// position to paint at (None when the click was consumed).
    pub(super) fn clone_source_click(&mut self, press: Option<Pos2>, ctrl: bool, rect: egui::Rect, ppp: f32) -> Option<Pos2> {
        let (true, true, Some(p)) = (self.tool == Tool::Clone, ctrl, press) else { return press };
        let pos = Pos2::new((p.x - rect.min.x) * ppp, (p.y - rect.min.y) * ppp);
        self.bx.clone = Some(CloneSource { pos, cam: self.cam, offset: None });
        self.status = "Clone source set. Paint to copy from it.".into();
        None
    }

    /// Called when a stroke is about to start at `press` (viewport pixels): fixes the clone
    /// offset. False when a clone stroke can't start (no source, camera moved, mask target).
    pub(super) fn start_stroke_ok(&mut self, press: Pos2, target: PaintTarget) -> bool {
        if self.tool != Tool::Clone {
            return true;
        }
        if target == PaintTarget::Mask {
            self.status = "Clone copies layer content; switch the target to Content".into();
            return false;
        }
        let aligned = self.bx.clone_aligned;
        let cam = self.cam;
        let Some(src) = self.bx.clone.as_mut().filter(|s| s.cam == cam) else {
            self.bx.clone = None;
            self.status = "Ctrl+click the surface to set a clone source first".into();
            return false;
        };
        let offset = match src.offset.filter(|_| aligned) {
            Some(o) => o,
            None => {
                let o = src.pos - press;
                src.offset = Some(o);
                o
            }
        };
        self.engine.set_clone_offset(Some([offset.x, offset.y]));
        true
    }

    /// Marks the clone source and, while hovering, where it reads from.
    /// Mirror planes and the radial axis of the brush symmetry, drawn over the 3D viewport while
    /// symmetry is on. Their positions come from `symmetry_overlay`.
    pub(super) fn symmetry_overlay(&self, painter: &egui::Painter, rect: egui::Rect) {
        let mirror = self.brush.symmetry;
        let radial = self.brush.radial >= 2;
        if !mirror.iter().any(|m| *m) && !radial {
            return;
        }
        let vp = self.cam.view_proj(rect.width() / rect.height());
        let size = [rect.width(), rect.height()];
        let to_screen = |p: [f32; 3]| symmetry_overlay::project(vp, p, size).map(|q| rect.min + Vec2::new(q[0], q[1]));
        let c = self.brush.symmetry_center;
        let line = Stroke::new(1.0, Color32::from_rgba_unmultiplied(120, 220, 255, 150));
        for quad in symmetry_overlay::mirror_planes(c, mirror, symmetry_overlay::GUIDE_EXTENT) {
            let pts: Option<Vec<Pos2>> = quad.iter().map(|p| to_screen(*p)).collect();
            if let Some(pts) = pts {
                painter.add(egui::Shape::convex_polygon(pts, Color32::from_rgba_unmultiplied(120, 220, 255, 16), line));
            }
        }
        if radial {
            if let Some((a, b)) = symmetry_overlay::radial_axis(c, self.brush.radial_axis, symmetry_overlay::GUIDE_EXTENT) {
                if let (Some(a), Some(b)) = (to_screen(a), to_screen(b)) {
                    painter.line_segment([a, b], Stroke::new(1.5, Color32::from_rgba_unmultiplied(255, 200, 90, 170)));
                }
            }
        }
    }

    /// The U and V mirror lines of the 2D view while UV mirror is on. `ppp` is the points per
    /// pixel of the view, as in `uvview.rs`.
    pub(super) fn uv_mirror_overlay(&self, painter: &egui::Painter, rect: egui::Rect, ppp: f32) {
        let stroke = Stroke::new(1.0, Color32::from_rgba_unmultiplied(120, 220, 255, 170));
        for (a, b) in symmetry_overlay::uv_mirror_lines(self.brush.uv_mirror) {
            let at = |uv: [f32; 2]| {
                let p = self.uv.view.uv_to_px(uv);
                rect.min + Vec2::new(p[0] / ppp, p[1] / ppp)
            };
            painter.line_segment([at(a), at(b)], stroke);
        }
    }

    pub(super) fn clone_overlay(&self, painter: &egui::Painter, rect: egui::Rect, ppp: f32, hover: Option<Pos2>) {
        let Some(src) = self.bx.clone.as_ref().filter(|s| s.cam == self.cam) else { return };
        let at = |p: Pos2| rect.min + Vec2::new(p.x / ppp, p.y / ppp);
        let mark = |p: Pos2| {
            painter.circle_stroke(p, 9.0, Stroke::new(1.5, Color32::from_rgb(90, 200, 255)));
            painter.line_segment([p - Vec2::new(14.0, 0.0), p + Vec2::new(14.0, 0.0)], Stroke::new(1.0, Color32::from_rgb(90, 200, 255)));
            painter.line_segment([p - Vec2::new(0.0, 14.0), p + Vec2::new(0.0, 14.0)], Stroke::new(1.0, Color32::from_rgb(90, 200, 255)));
        };
        match (src.offset.filter(|_| self.bx.clone_aligned || self.painting), hover) {
            // Following the brush: the source marker moves with the cursor.
            (Some(o), Some(h)) => mark(h + Vec2::new(o.x / ppp, o.y / ppp)),
            _ => mark(at(src.pos)),
        }
    }
}
