//! Editor UI for the color ID map: the source and image controls in the bake window, the
//! color selection editor of the mask generator, and the "Pick" click on the mesh.

use super::TexForgeApp;
use eframe::egui::{self, Color32, Pos2, Rect, RichText, Sense};
use texforge::document::{ColorSelectParams, MaskGenerator, COLOR_SELECT_MAX};
use texforge::idmap::IdSource;

impl TexForgeApp {
    /// Source of the color ids, the ID image, and a regenerate button (bake window).
    pub(super) fn id_map_ui(&mut self, ui: &mut egui::Ui) {
        let current = self.engine.id_source();
        let mut chosen = current;
        ui.label(RichText::new("Color ID map").strong());
        ui.horizontal(|ui| {
            ui.label("Source");
            egui::ComboBox::from_id_salt("id_source").selected_text(current.label()).show_ui(ui, |ui| {
                for s in IdSource::ALL {
                    // Vertex colors need a mesh that has them.
                    let enabled = s != IdSource::VertexColors || self.engine.mesh.has_colors();
                    ui.add_enabled_ui(enabled, |ui| ui.selectable_value(&mut chosen, s, s.label()))
                        .response
                        .on_disabled_hover_text("The mesh has no vertex colors");
                }
            });
        });
        if chosen != current {
            self.engine.set_id_source(chosen);
            self.engine.composite_dirty = true;
        }
        ui.horizontal(|ui| {
            if ui.button("Load ID map…").on_hover_text("An image whose colors mark the parts (for example baked in Blender or Marmoset)").clicked() {
                let picked = rfd::FileDialog::new().add_filter("Image", &["png", "jpg", "jpeg", "tga"]).pick_file();
                if let Some(path) = picked {
                    match self.engine.load_id_image(&path) {
                        Ok(()) => {
                            self.status = format!("ID map loaded from {}", path.display());
                            self.engine.composite_dirty = true;
                        }
                        Err(e) => self.status = format!("Could not load the ID map: {e:#}"),
                    }
                }
            }
            if ui.button("Regenerate").clicked() {
                self.engine.set_id_source(current);
                self.engine.composite_dirty = true;
            }
        });
        match current {
            IdSource::None => ui.label(RichText::new("No ID map: color selection generators select nothing.").small().weak()),
            IdSource::Image if !self.engine.has_id_image() => {
                ui.label(RichText::new("No ID image loaded yet.").small().weak())
            }
            _ => ui.label(RichText::new("Generated from the mesh; each color is one part.").small().weak()),
        };
    }

    /// Consumes the viewport click while the "Pick" toggle is on: the clicked mesh point's color
    /// id is added to the selected color selection layer. Returns true while picking, so
    /// the click never paints.
    pub(super) fn id_pick_input(&mut self, ctx: &egui::Context, resp: &egui::Response, rect: Rect, hover_pos: Option<Pos2>, size: (u32, u32)) -> bool {
        if !self.id_pick {
            return false;
        }
        if hover_pos.is_some() {
            ctx.set_cursor_icon(egui::CursorIcon::Crosshair);
        }
        if resp.hovered() && ctx.input(|i| i.pointer.primary_pressed()) {
            if let Some(p) = hover_pos {
                let ppp = ctx.pixels_per_point();
                self.id_pick_at([(p.x - rect.min.x) * ppp, (p.y - rect.min.y) * ppp], size);
            }
        }
        true
    }

    fn id_pick_at(&mut self, px: [f32; 2], size: (u32, u32)) {
        let (origin, dir) = self.cam.ray(px[0], px[1], size.0 as f32, size.1 as f32);
        let Some(hit) = self.engine.mesh.raycast(origin, dir) else {
            self.status = "Pick: no mesh under the cursor".into();
            return;
        };
        let Some(color) = self.engine.id_at_uv(hit.uv) else {
            self.status = "Pick: no color id at that point (check the ID map source)".into();
            return;
        };
        let Some(id) = self.doc.selected else { return };
        if !self.doc.layer(id).is_some_and(|l| l.generator.mode == MaskGenerator::ColorSelect) {
            self.status = "Pick: select a layer whose generator is Color selection (ID)".into();
            return;
        }
        if self.engine.is_locked(id) {
            self.status = "The layer is locked".into();
            return;
        }
        let rgb = color.map(|c| c as f32 / 255.0);
        let already = self.doc.layer(id).is_some_and(|l| l.color_select.colors.contains(&rgb));
        if already {
            self.status = "Pick: that color is already selected".into();
            return;
        }
        if self.doc.layer(id).is_some_and(|l| l.color_select.colors.len() >= COLOR_SELECT_MAX) {
            self.status = format!("Pick: a color selection holds at most {COLOR_SELECT_MAX} colors");
            return;
        }
        let (before, selected) = self.layers_before();
        if let Some(l) = self.doc.layer_mut(id) {
            l.color_select.colors.push(rgb);
        }
        self.engine.record_layers_named(&self.doc, before, selected, "Pick color");
        self.engine.composite_dirty = true;
        self.status = format!("Pick: added color {:02x}{:02x}{:02x}", color[0], color[1], color[2]);
    }
}

/// Editor of the color selection generator: the selected colors, tolerance and softness, and
/// the "Pick" toggle. Edits go through the layer's undo snapshot like the other generator
/// settings. Returns true if the user asks for the bake window (to set up an ID map).
pub(super) fn color_select_editor(ui: &mut egui::Ui, cs: &mut ColorSelectParams, pick: &mut bool, source: IdSource) -> bool {
    let mut open_bake = false;
    if source == IdSource::None {
        ui.horizontal(|ui| {
            ui.label(RichText::new("Needs a color ID map.").color(Color32::from_rgb(230, 180, 90)));
            if ui.small_button("Set up…").clicked() {
                open_bake = true;
            }
        });
    }
    ui.label("Selected colors");
    ui.horizontal_wrapped(|ui| {
        let mut remove = None;
        for (i, c) in cs.colors.iter().enumerate() {
            let rgb = c.map(|v| (v * 255.0).round() as u8);
            let (rect, _) = ui.allocate_exact_size(egui::vec2(16.0, 16.0), Sense::hover());
            ui.painter().rect_filled(rect, 2.0, Color32::from_rgb(rgb[0], rgb[1], rgb[2]));
            if ui.small_button("×").on_hover_text("Remove this color").clicked() {
                remove = Some(i);
            }
        }
        if let Some(i) = remove {
            cs.colors.remove(i);
        }
        if cs.colors.is_empty() {
            ui.label(RichText::new("none").weak());
        }
    });
    ui.horizontal(|ui| {
        ui.toggle_value(pick, "Add color from mesh").on_hover_text("While on, click the mesh to add the color of that part. Clicks don't paint.");
        if ui.add_enabled(!cs.colors.is_empty(), egui::Button::new("Clear")).clicked() {
            cs.colors.clear();
        }
    });
    egui::Grid::new("color_select_grid").num_columns(2).spacing([8.0, 4.0]).show(ui, |ui| {
        ui.label("Tolerance");
        ui.add(egui::Slider::new(&mut cs.tolerance, 0.0..=0.5));
        ui.end_row();
        ui.label("Softness");
        ui.add(egui::Slider::new(&mut cs.soft, 0.0..=0.5));
        ui.end_row();
    });
    open_bake
}
