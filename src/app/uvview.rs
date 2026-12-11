//! The 2D texture view panel: the composited texture as a flat image with pan/zoom, a UV
//! wireframe, and painting directly in UV space. See `engine/uvview.rs` for the GPU side.

use super::*;
use texforge::engine::brush::clone_offset_uv_for_stroke;
use texforge::engine::{UvMode, UvView, UvViewOptions};

/// Which of the two views the central area shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum ViewLayout {
    #[default]
    ThreeD,
    TwoD,
    /// 3D on the left, 2D on the right.
    Split,
}

impl ViewLayout {
    fn label(self) -> &'static str {
        match self {
            ViewLayout::ThreeD => "3D",
            ViewLayout::TwoD => "2D",
            ViewLayout::Split => "3D | 2D",
        }
    }
}

/// UI state of the 2D view.
pub struct UvPanel {
    layout: ViewLayout,
    /// Pan and zoom, in pixels of the panel (the same units the engine paints in).
    pub(super) view: UvView,
    /// False until the view has been fitted to a real panel size (or after "Fit").
    fitted: bool,
    opts: UvViewOptions,
    tex: Option<egui::TextureId>,
    generation: u64,
    /// A 2D stroke is in progress.
    stroking: bool,
    /// Where the last 2D stroke ended, in UV, for Shift+click lines.
    last_end: Option<[f32; 2]>,
    /// `engine.revision` after the last frame, to redraw the 2D view when a 3D stroke ends.
    seen_revision: u64,
    /// The clone source in UV (Ctrl+click with the clone tool). Separate from the 3D source.
    clone_src: Option<[f32; 2]>,
    /// The clone offset in UV (source = texel + offset) of the current "Aligned" run.
    clone_offset: Option<[f32; 2]>,
}

impl UvPanel {
    /// True when only the 2D view is shown (the 3D view is hidden).
    pub(super) fn layout_is_two_d(&self) -> bool {
        self.layout == ViewLayout::TwoD
    }
}

impl Default for UvPanel {
    fn default() -> Self {
        UvPanel {
            layout: ViewLayout::default(),
            view: UvView::fit(512, 512),
            fitted: false,
            opts: UvViewOptions::default(),
            tex: None,
            generation: 0,
            stroking: false,
            last_end: None,
            seen_revision: 0,
            clone_src: None,
            clone_offset: None,
        }
    }
}

impl TexForgeApp {
    /// The central area: the 3D view, the 2D view, or both side by side.
    pub(super) fn view_panels(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        self.layout_shortcuts(&ctx);
        if self.uv.layout == ViewLayout::Split {
            let half = ui.available_width() * 0.5;
            egui::Panel::right("uv2d").resizable(true).default_size(half).frame(egui::Frame::NONE).show(ui, |ui| self.uv_viewport(ui));
        }
        egui::CentralPanel::default().frame(egui::Frame::NONE).show(ui, |ui| match self.uv.layout {
            ViewLayout::TwoD => self.uv_viewport(ui),
            _ => self.viewport(ui),
        });
        // A 3D stroke that ended this frame is applied after the 2D panel was drawn.
        if self.engine.revision != self.uv.seen_revision {
            self.uv.seen_revision = self.engine.revision;
            ctx.request_repaint();
        }
    }

    /// The 3D / 2D / split switcher for the menu bar.
    pub(super) fn layout_switcher(&mut self, ui: &mut egui::Ui) {
        ui.separator();
        ui.label("Layout:");
        for l in [ViewLayout::ThreeD, ViewLayout::TwoD, ViewLayout::Split] {
            ui.selectable_value(&mut self.uv.layout, l, l.label());
        }
    }

    /// F2 / F3 / F4 pick 3D / 2D / split (F1 is the help window).
    fn layout_shortcuts(&mut self, ctx: &egui::Context) {
        if ctx.egui_wants_keyboard_input() || self.confirm.is_some() || self.recovery_offer.is_some() || self.new_dialog.is_some() || self.prefs_ui.capture.is_some() {
            return;
        }
        ctx.input(|i| {
            for (action, l) in [(Action::Layout3d, ViewLayout::ThreeD), (Action::Layout2d, ViewLayout::TwoD), (Action::LayoutSplit, ViewLayout::Split)] {
                if self.keymap.matches(action, i) {
                    self.uv.layout = l;
                }
            }
        });
    }

    /// Eyedropper for the 2D view: like `pick_material`, but the point is a pixel of the view.
    fn pick_uv(&mut self, px: Pos2) {
        self.picking = false;
        let uv = self.uv.view.px_to_uv([px.x, px.y]);
        if !(0.0..1.0).contains(&uv[0]) || !(0.0..1.0).contains(&uv[1]) {
            self.status = "Nothing to pick there".into();
            return;
        }
        if self.engine.composite_dirty {
            self.engine.composite(&self.doc);
        }
        let (color, rough, metal, height) = self.engine.sample_material(uv);
        let (emissive, opacity) = self.engine.sample_material_ext(uv);
        let m = &mut self.brush.material;
        m.color = color.map(|c| c.clamp(0.0, 1.0));
        m.roughness = rough.clamp(0.0, 1.0);
        m.metallic = metal.clamp(0.0, 1.0);
        m.height = height.clamp(0.0, 1.0);
        m.emissive = emissive.map(|c| c.clamp(0.0, 1.0));
        m.opacity = opacity.clamp(0.0, 1.0);
        self.status = format!(
            "Picked color #{:02X}{:02X}{:02X}, roughness {rough:.2}, metallic {metal:.2}",
            (m.color[0] * 255.0).round() as u8,
            (m.color[1] * 255.0).round() as u8,
            (m.color[2] * 255.0).round() as u8,
        );
    }

    /// Called when a 2D stroke is about to start at `press` (view pixels) with the clone tool:
    /// fixes the UV offset from the source. False when the stroke can't clone.
    fn uv_clone_start(&mut self, press: [f32; 2], target: PaintTarget) -> bool {
        if target == PaintTarget::Mask {
            self.status = "Clone copies layer content; switch the target to Content".into();
            return false;
        }
        let Some(src) = self.uv.clone_src else {
            self.status = "Ctrl+click the texture to set a clone source first".into();
            return false;
        };
        let press = self.uv.view.px_to_uv(press);
        let offset = clone_offset_uv_for_stroke(src, press, self.uv.clone_offset, self.bx.clone_aligned);
        self.uv.clone_offset = Some(offset);
        self.engine.set_clone_offset_uv(Some(offset));
        true
    }

    /// Draws a clone source marker: crosshair and ring, in points.
    fn clone_mark(painter: &egui::Painter, p: Pos2) {
        let col = Color32::from_rgb(90, 200, 255);
        painter.circle_stroke(p, 9.0, Stroke::new(1.5, col));
        painter.line_segment([p - Vec2::new(14.0, 0.0), p + Vec2::new(14.0, 0.0)], Stroke::new(1.0, col));
        painter.line_segment([p - Vec2::new(0.0, 14.0), p + Vec2::new(0.0, 14.0)], Stroke::new(1.0, col));
    }

    fn uv_viewport(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        ui.horizontal(|ui| {
            ui.label("2D view");
            egui::ComboBox::from_id_salt("uvmode").selected_text(self.uv.opts.mode.label()).show_ui(ui, |ui| {
                for m in UvMode::ALL {
                    ui.selectable_value(&mut self.uv.opts.mode, m, m.label());
                }
            });
            ui.checkbox(&mut self.uv.opts.wireframe, "UV edges");
            ui.checkbox(&mut self.uv.opts.checker, "Checker");
            if ui.button("Fit").on_hover_text("Show the whole texture (Home)").clicked() {
                self.uv.fitted = false;
            }
            ui.weak("brush size in texels · UV mirror and wrap in the brush panel");
        });
        let rect = ui.available_rect_before_wrap();
        let resp = ui.allocate_rect(rect, Sense::click_and_drag());
        let ppp = ctx.pixels_per_point();
        let (px_w, px_h) = (((rect.width() * ppp).round() as u32).max(8), ((rect.height() * ppp).round() as u32).max(8));
        let res = self.engine.res;
        if !self.uv.stroking {
            if !self.uv.fitted || (resp.hovered() && ctx.input(|i| self.keymap.matches(Action::FrameHome, i))) {
                self.uv.view = UvView::fit(px_w, px_h);
                self.uv.fitted = true;
            }
            self.uv.view.width = px_w;
            self.uv.view.height = px_h;
        }

        let (alt, scroll, pointer, space, shift, ctrl) = ctx.input(|i| {
            let space = self.prefs_ui.capture.is_none() && self.keymap.held(Action::PanHold, i);
            (i.modifiers.alt, i.smooth_scroll_delta.y, i.pointer.clone(), space, i.modifiers.shift, i.modifiers.command)
        });
        let to_px = |p: Pos2| Pos2::new((p.x - rect.min.x) * ppp, (p.y - rect.min.y) * ppp);
        let hover_pos = pointer.hover_pos().filter(|p| rect.contains(*p));

        // Stencil: S + drag moves / scales it in this view (it then doesn't paint).
        let stencil_edit = self.stencil_input(&resp, rect, &ctx, true);
        self.sync_stencil(ppp);

        // Pan (middle drag, or Space + drag) and zoom around the cursor. Not mid-stroke: the
        // engine paints through the view the stroke started with.
        if !self.uv.stroking {
            let pan = resp.dragged_by(egui::PointerButton::Middle) || (space && resp.dragged_by(egui::PointerButton::Primary));
            if pan {
                let d = pointer.delta();
                self.uv.view.pan(d.x * ppp, d.y * ppp);
            }
            if let (true, Some(p)) = (scroll != 0.0 && resp.hovered(), hover_pos) {
                let c = to_px(p);
                self.uv.view.zoom_at([c.x, c.y], (scroll * 0.002).exp(), res);
            }
        }

        // Fill tool with a lasso shape: the outline selects faces by their UV centroid.
        let uv_lasso = !self.uv.stroking && !stencil_edit && self.uv_lasso_input(&ctx, &resp, rect, hover_pos, space);

        // Painting
        let mut press_pos = hover_pos.filter(|_| {
            !self.uv.stroking && !self.painting && !space && !alt && !stencil_edit && !uv_lasso && pointer.primary_pressed() && resp.hovered()
        });
        // Ctrl+click with the clone tool sets the source instead of painting.
        if let (true, true, Some(p)) = (self.tool == Tool::Clone, ctrl, press_pos) {
            let px = to_px(p);
            self.uv.clone_src = Some(self.uv.view.px_to_uv([px.x, px.y]));
            self.uv.clone_offset = None;
            self.status = "Clone source set. Paint to copy from it.".into();
            press_pos = None;
        }
        let path_mode = self.tool == Tool::Path && !space;
        if path_mode {
            let hover_px = hover_pos.map(to_px).map(|p| [p.x, p.y]);
            self.path_uv_input(&resp, &pointer, hover_px, alt, ppp);
        }
        let press_pos = press_pos.filter(|_| !path_mode);
        if let (true, Some(p)) = (self.picking, press_pos) {
            self.pick_uv(to_px(p));
        } else if let Some(press_pos) = press_pos {
            if let Some(id) = self.doc.selected {
                let is_fill = self.doc.layer(id).is_some_and(Layer::is_mask_only);
                let target = if is_fill { PaintTarget::Mask } else { self.target };
                self.commit_layer_edit();
                let view = self.uv.view;
                let press_px = to_px(press_pos);
                let clone_ok = self.tool != Tool::Clone || self.uv_clone_start([press_px.x, press_px.y], target);
                if clone_ok && self.engine.begin_stroke_uv(id, target, &view) {
                    self.engine.set_stroke_label(self.tool.stroke_name());
                    self.uv.stroking = true;
                    self.last_pointer = None;
                    self.lazy_pos = Some(press_pos);
                    let texel = view.texel_px(res);
                    if let Some(end) = self.uv.last_end.filter(|_| shift) {
                        let e = view.uv_to_px(end);
                        self.queue_dabs_to(Pos2::new(e[0], e[1]), texel);
                    }
                    self.queue_dabs_to(to_px(press_pos), texel);
                }
            } else {
                self.status = "Select or add a layer first".into();
            }
        } else if self.uv.stroking {
            let texel = self.uv.view.texel_px(res);
            if let Some(p) = pointer.latest_pos() {
                let brush_pos = match self.lazy_pos {
                    Some(lp) if self.lazy_radius > 0.0 => {
                        let d = p - lp;
                        let len = d.length();
                        let np = if len > self.lazy_radius { lp + d * ((len - self.lazy_radius) / len) } else { lp };
                        self.lazy_pos = Some(np);
                        np
                    }
                    _ => p,
                };
                self.queue_dabs_to(to_px(brush_pos), texel);
            }
            if !pointer.primary_down() {
                self.uv.stroking = false;
                self.uv.last_end = self.last_pointer.map(|p| self.uv.view.px_to_uv([p.x, p.y]));
            }
        }
        if !self.pending_dabs.is_empty() && self.engine.is_uv_stroke() {
            let dabs = std::mem::take(&mut self.pending_dabs);
            self.engine.stroke_dabs(&dabs, &self.brush, self.tool);
        }
        if !self.uv.stroking && self.engine.is_uv_stroke() {
            self.engine.end_stroke();
            self.note_painted_color();
        }

        if self.path_take_request(true) {
            self.path_paint_uv();
        }

        // Render
        if self.engine.composite_dirty {
            self.engine.composite(&self.doc);
        }
        self.uv.opts.layer = self.doc.selected;
        self.uv.opts.normal_strength = self.view.normal_strength;
        self.engine.render_uv_view(&self.uv.view, &self.uv.opts);
        if self.engine.uv_view_generation() != self.uv.generation {
            let view = self.engine.uv_view_texture().unwrap();
            let mut r = self.render_state.renderer.write();
            match self.uv.tex {
                None => self.uv.tex = Some(r.register_native_texture(&self.render_state.device, view, wgpu::FilterMode::Linear)),
                Some(id) => r.update_egui_texture_from_wgpu_texture(&self.render_state.device, view, wgpu::FilterMode::Linear, id),
            }
            self.uv.generation = self.engine.uv_view_generation();
        }
        let painter = ui.painter_at(rect);
        if let Some(id) = self.uv.tex {
            painter.image(id, rect, egui::Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)), Color32::WHITE);
        }
        self.stencil_overlay(&painter, rect, true);
        self.uv_mirror_overlay(&painter, rect, ppp);
        if self.tool == Tool::Path {
            self.path_overlay_uv(&painter, rect, ppp);
        }
        // Clone source: at its UV, or following the cursor by the offset while painting.
        if let (true, Some(src)) = (self.tool == Tool::Clone, self.uv.clone_src) {
            let k = self.uv.view.scale / ppp;
            let at = |uv: [f32; 2]| {
                let p = self.uv.view.uv_to_px(uv);
                rect.min + Vec2::new(p[0] / ppp, p[1] / ppp)
            };
            let marker = match (self.uv.clone_offset.filter(|_| self.bx.clone_aligned || self.uv.stroking), hover_pos) {
                (Some(o), Some(h)) => h + Vec2::new(o[0] * k, o[1] * k),
                _ => at(src),
            };
            Self::clone_mark(&painter, marker);
        }

        // Cursor: the brush circle (its size is in texels), or the eyedropper
        let brush_pos = if self.uv.stroking && self.lazy_radius > 0.0 { self.lazy_pos } else { hover_pos };
        if let Some(p) = brush_pos {
            if space || resp.dragged_by(egui::PointerButton::Middle) {
                ctx.set_cursor_icon(egui::CursorIcon::Grab);
            } else if self.picking {
                painter.circle_stroke(p, 6.0, Stroke::new(1.5, Color32::WHITE));
                painter.circle_stroke(p, 7.5, Stroke::new(1.0, Color32::BLACK));
                ctx.set_cursor_icon(egui::CursorIcon::Crosshair);
            } else {
                let col = match self.tool {
                    Tool::Paint => Color32::from_white_alpha(200),
                    Tool::Erase => Color32::from_rgb(255, 120, 120),
                    Tool::Clone => Color32::from_white_alpha(60),
                    Tool::Smudge => Color32::from_rgb(160, 255, 160),
                    Tool::Blur => Color32::from_rgb(255, 220, 120),
                    Tool::Path => Color32::from_rgb(255, 160, 255),
                    Tool::Decal => Color32::from_rgb(255, 200, 120),
                };
                let r = self.brush.radius * self.uv.view.texel_px(res) / ppp;
                painter.circle_stroke(p, r, Stroke::new(1.2, col));
                painter.circle_stroke(p, r * self.brush.hardness.max(0.02), Stroke::new(1.0, col.gamma_multiply(0.4)));
                ctx.set_cursor_icon(egui::CursorIcon::Crosshair);
            }
        }
        self.uv_island_overlay_2d(&painter, rect, ppp, hover_pos);
        self.fill_overlay(&painter);
        let layer_name = self.doc.selected_layer().map(|l| l.name.clone()).unwrap_or_else(|| "no layer".into());
        let on_mask = self.target == PaintTarget::Mask || self.doc.selected_layer().is_some_and(Layer::is_mask_only);
        let mut info = format!("{layer_name}{} · {:.0}%", if on_mask { " · mask" } else { "" }, self.uv.view.texel_px(res) * 100.0);
        if let Some(p) = hover_pos {
            let c = to_px(p);
            let uv = self.uv.view.px_to_uv([c.x, c.y]);
            if (0.0..1.0).contains(&uv[0]) && (0.0..1.0).contains(&uv[1]) {
                info += &format!(" · UV {:.3}, {:.3} · texel {}, {}", uv[0], uv[1], (uv[0] * res as f32) as u32, (uv[1] * res as f32) as u32);
            }
        }
        painter.text(
            rect.left_top() + Vec2::new(10.0, 8.0),
            egui::Align2::LEFT_TOP,
            info,
            egui::FontId::proportional(13.0),
            Color32::from_white_alpha(140),
        );
        if self.uv.stroking || resp.dragged() {
            ctx.request_repaint();
        }
    }
}
