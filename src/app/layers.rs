//! Layer panel pieces for the layer-stack features: folders, filter layers, merge down,
//! flatten, locks and thumbnails.

use super::*;
use std::collections::HashMap;

/// Thumbnail textures registered with egui, by layer: (color, mask).
pub(super) type ThumbTextures = HashMap<LayerId, (egui::TextureId, egui::TextureId)>;

const THUMB_PX: f32 = 24.0;

/// A padlock the user can click. Returns true if it was clicked.
/// The padlock of a layer row. `inherited`: the layer is locked by a folder above it, so the
/// padlock is drawn dimmed (the layer's own flag is off).
fn lock_toggle(ui: &mut egui::Ui, locked: bool, inherited: bool) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(14.0, 16.0), Sense::click());
    let resp = resp.on_hover_text(if inherited {
        "Locked by a folder above it: no painting, mask changes or deletion"
    } else if locked {
        "Locked: no painting, mask changes or deletion (for a folder, also of the layers inside it)"
    } else {
        "Lock layer (locking a folder also locks the layers inside it)"
    });
    let shown = locked || inherited;
    let col = if inherited {
        ui.visuals().weak_text_color().gamma_multiply(0.9)
    } else if locked {
        ui.visuals().strong_text_color()
    } else {
        ui.visuals().weak_text_color().gamma_multiply(0.6)
    };
    let p = ui.painter();
    let body = egui::Rect::from_min_max(rect.left_top() + Vec2::new(1.0, 7.0), rect.right_bottom() - Vec2::new(1.0, 1.0));
    let (l, r, top) = (body.left() + 2.5, body.right() - 2.5, rect.top() + 1.5);
    let stroke = Stroke::new(1.5, col);
    if shown {
        p.rect_filled(body, 2.0, col);
        p.line_segment([Pos2::new(l, body.top()), Pos2::new(l, top + 2.0)], stroke);
        p.line_segment([Pos2::new(l, top + 2.0), Pos2::new(l + 1.5, top)], stroke);
        p.line_segment([Pos2::new(l + 1.5, top), Pos2::new(r - 1.5, top)], stroke);
        p.line_segment([Pos2::new(r - 1.5, top), Pos2::new(r, top + 2.0)], stroke);
        p.line_segment([Pos2::new(r, top + 2.0), Pos2::new(r, body.top())], stroke);
    } else {
        p.rect_stroke(body, 2.0, stroke, egui::StrokeKind::Inside);
        p.line_segment([Pos2::new(l, body.top()), Pos2::new(l, top + 2.0)], stroke);
        p.line_segment([Pos2::new(l, top + 2.0), Pos2::new(l + 1.5, top)], stroke);
        p.line_segment([Pos2::new(l + 1.5, top), Pos2::new(r - 1.5, top)], stroke);
    }
    resp
}

impl TexForgeApp {
    /// Draws the thumbnails if the content changed and registers new ones with egui.
    pub(super) fn refresh_thumbnails(&mut self) {
        self.engine.update_thumbnails(&self.doc);
        for l in &self.doc.layers {
            if self.thumb_tex.contains_key(&l.id) {
                continue;
            }
            if let Some((c, m)) = self.engine.layer_thumbnail(l.id) {
                let mut r = self.render_state.renderer.write();
                let dev = &self.render_state.device;
                let ids = (
                    r.register_native_texture(dev, c, wgpu::FilterMode::Linear),
                    r.register_native_texture(dev, m, wgpu::FilterMode::Linear),
                );
                self.thumb_tex.insert(l.id, ids);
            }
        }
    }

    /// The extras at the start of a layer row (after the visibility box): lock, folder
    /// arrow, indent and thumbnails. `collapse` receives the folder to toggle.
    pub(super) fn layer_row_prefix(
        ui: &mut egui::Ui,
        l: &mut Layer,
        depth: usize,
        thumbs: Option<(egui::TextureId, egui::TextureId)>,
        i: usize,
        inherited: bool,
        collapse: &mut Option<usize>,
    ) {
        if lock_toggle(ui, l.locked, inherited).clicked() {
            l.locked = !l.locked;
        }
        // Indent by folder depth.
        ui.add_space(14.0 * depth as f32);
        if l.kind == LayerKind::Folder {
            let arrow = if l.collapsed { "▶" } else { "▼" };
            if ui.small_button(arrow).on_hover_text("Collapse or expand the folder").clicked() {
                *collapse = Some(i);
            }
        }
        let img = |id: egui::TextureId| egui::Image::new((id, Vec2::splat(THUMB_PX)));
        if let Some((color, mask)) = thumbs {
            match l.kind {
                LayerKind::Paint => {
                    ui.add(img(color));
                }
                LayerKind::Fill => {
                    ui.add(img(color));
                    ui.add(img(mask));
                }
                _ => {
                    ui.add(img(mask));
                }
            }
        }
    }

    /// Buttons for the layer-stack features, below the main layer buttons.
    pub(super) fn stack_buttons(&mut self, ui: &mut egui::Ui) {
        ui.horizontal_wrapped(|ui| {
            if ui.button("+ Folder").on_hover_text("Group layers: set a layer's Folder in its properties").clicked() {
                self.add_layer(LayerKind::Folder);
            }
            if ui.button("+ Filter").on_hover_text("Blur or sharpen the layers below").clicked() {
                self.add_layer(LayerKind::Filter);
            }
            let can_merge = self.doc.selected.is_some_and(|id| Engine::can_merge_down(&self.doc, id));
            if ui
                .add_enabled(can_merge, egui::Button::new("Merge down"))
                .on_hover_text("Merge the layer into the paint layer below it (bakes blend mode, opacity and masks)")
                .clicked()
            {
                self.merge_selected_down();
            }
            if ui
                .add_enabled(Engine::can_flatten(&self.doc), egui::Button::new("Flatten"))
                .on_hover_text("Replace the whole stack with one paint layer of what you see (undoable)")
                .clicked()
            {
                self.flatten_stack();
            }
        });
    }

    /// Merge down (Ctrl+Alt+M and the stack button): the selected layer into the one below.
    pub(super) fn merge_selected_down(&mut self) {
        self.commit_layer_edit();
        if let Some(id) = self.doc.selected {
            if self.engine.merge_down(&mut self.doc, id).is_some() {
                self.status = "Merged down".into();
            }
        }
    }

    /// Flatten (Ctrl+Alt+E and the stack button): the whole stack becomes one paint layer.
    pub(super) fn flatten_stack(&mut self) {
        self.commit_layer_edit();
        self.autosave_before_risky();
        if self.engine.flatten(&mut self.doc).is_some() {
            self.status = "Flattened the layer stack".into();
        }
    }

    /// Id and name of every folder that `for_layer` may be put into: not the layer itself
    /// and not one of its own folders (that would make a cycle).
    pub(super) fn folder_list(doc: &Document, for_layer: LayerId) -> Vec<(LayerId, String)> {
        doc.layers
            .iter()
            .filter(|f| f.kind == LayerKind::Folder && f.id != for_layer && !doc.is_descendant(f.id, for_layer))
            .map(|f| (f.id, f.name.clone()))
            .collect()
    }

    /// Properties that only some layer kinds have: the folder a layer is in, and filters.
    pub(super) fn stack_props(ui: &mut egui::Ui, layer: &mut Layer, folders: &[(LayerId, String)]) {
        if !folders.is_empty() {
            ui.horizontal(|ui| {
                ui.label("Folder");
                let current = layer.parent.and_then(|p| folders.iter().find(|f| f.0 == p)).map(|f| f.1.as_str()).unwrap_or("None");
                egui::ComboBox::from_id_salt("layer_folder").selected_text(current).show_ui(ui, |ui| {
                    ui.selectable_value(&mut layer.parent, None, "None");
                    for (id, name) in folders {
                        ui.selectable_value(&mut layer.parent, Some(*id), name);
                    }
                });
            });
        }
        if layer.kind == LayerKind::Filter {
            ui.separator();
            let f = &mut layer.filter;
            egui::Grid::new("filter_grid").num_columns(2).spacing([8.0, 4.0]).show(ui, |ui| {
                ui.label("Filter");
                egui::ComboBox::from_id_salt("filter_kind").selected_text(f.kind.label()).show_ui(ui, |ui| {
                    for k in FilterKind::ALL {
                        ui.selectable_value(&mut f.kind, k, k.label());
                    }
                });
                ui.end_row();
                match f.kind {
                    FilterKind::Blur | FilterKind::Sharpen => {
                        ui.label("Radius");
                        ui.add(egui::Slider::new(&mut f.radius, 0.5..=40.0).logarithmic(true));
                        ui.end_row();
                    }
                    FilterKind::DirectionalBlur => {
                        ui.label("Length");
                        ui.add(egui::Slider::new(&mut f.radius, 0.5..=40.0).logarithmic(true));
                        ui.end_row();
                        ui.label("Angle");
                        ui.add(egui::Slider::new(&mut f.angle, -180.0..=180.0).suffix("°"));
                        ui.end_row();
                    }
                    FilterKind::Warp => {
                        ui.label("Amount");
                        ui.add(egui::Slider::new(&mut f.radius, 0.5..=40.0).logarithmic(true).suffix(" px@1024"));
                        ui.end_row();
                        ui.label("Feature size");
                        ui.add(egui::Slider::new(&mut f.warp_scale, 8.0..=256.0).logarithmic(true).suffix(" px@1024"));
                        ui.end_row();
                    }
                    FilterKind::Noise => {
                        ui.label("Amount");
                        ui.add(egui::Slider::new(&mut f.strength, 0.0..=1.0));
                        ui.end_row();
                        ui.label("Grain size");
                        ui.add(egui::Slider::new(&mut f.noise_scale, 1.0..=16.0).logarithmic(true).suffix(" px@1024"));
                        ui.end_row();
                        ui.label("");
                        ui.checkbox(&mut f.monochrome, "Monochrome");
                        ui.end_row();
                    }
                }
                if f.kind == FilterKind::Sharpen {
                    ui.label("Strength");
                    ui.add(egui::Slider::new(&mut f.strength, 0.0..=4.0));
                    ui.end_row();
                }
                ui.label("Channels");
                ui.horizontal(|ui| {
                    for (on, name) in layer.fill.enabled.iter_mut().zip(["Color", "Rough", "Metal", "Height"]) {
                        ui.checkbox(on, name);
                    }
                });
                ui.end_row();
            });
        }
        if layer.kind == LayerKind::Folder {
            ui.label(RichText::new("Members composite together, then blend into the stack with this folder's blend mode, opacity and mask.").small().weak());
        }
    }
}
