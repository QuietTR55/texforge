//! Geometry mask panel: limit painting to chosen mesh parts (or UV islands, or file
//! materials), hide parts, and pick them in the viewport. The selection is tinted while the
//! section is open. The mask itself is applied by the engine (`engine/geomask.rs`).

use super::*;
use texforge::document::{GeomMode, GeometryMask};
use texforge::engine::geomask::{geo_faces_of, geo_unit, geo_units};

/// What a click in the viewport does while the geometry mask picks.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub enum GeoPick {
    #[default]
    Off,
    Add,
    Remove,
}

#[derive(Default)]
pub struct GeomUi {
    pub pick: GeoPick,
    /// Whether the section was open last frame (the tint follows it).
    pub open: bool,
    /// Engine revision the tint was last uploaded for.
    shown: Option<u64>,
}

fn normalize(v: &mut Vec<u32>) {
    v.sort_unstable();
    v.dedup();
}

impl TexForgeApp {
    /// The "Geometry mask" section of the Layers column.
    pub(super) fn geomask_panel(&mut self, ui: &mut egui::Ui) {
        let resp = egui::CollapsingHeader::new("Geometry mask").default_open(false).show(ui, |ui| self.geomask_body(ui));
        self.geo.open = resp.body_returned.is_some();
    }

    fn geomask_body(&mut self, ui: &mut egui::Ui) {
        let before = self.doc.geometry_mask.clone();
        let mut gm = before.clone();
        ui.checkbox(&mut gm.enabled, "Restrict painting to selection").on_hover_text(
            "Brush, smudge, clone and polygon fill only change the selected parts. Nothing is selected means nothing can be painted.",
        );
        ui.horizontal(|ui| {
            ui.label("Units");
            egui::ComboBox::from_id_salt("geo_mode").selected_text(gm.mode.label()).show_ui(ui, |ui| {
                for m in GeomMode::ALL {
                    ui.selectable_value(&mut gm.mode, m, m.label());
                }
            });
        });
        if gm.mode != before.mode {
            // The lists hold units of the old mode, which mean something else now.
            gm.selected.clear();
            gm.hidden.clear();
        }
        ui.horizontal(|ui| {
            let add = self.geo.pick == GeoPick::Add;
            if ui.selectable_label(add, "Add under cursor").clicked() {
                self.geo.pick = if add { GeoPick::Off } else { GeoPick::Add };
            }
            let remove = self.geo.pick == GeoPick::Remove;
            if ui.selectable_label(remove, "Remove under cursor").clicked() {
                self.geo.pick = if remove { GeoPick::Off } else { GeoPick::Remove };
            }
        });
        ui.horizontal_wrapped(|ui| {
            let all = geo_units(&self.engine.mesh, gm.mode);
            if ui.button("Select all").clicked() {
                gm.selected = all.clone();
            }
            if ui.button("Clear").clicked() {
                gm.selected.clear();
            }
            if ui.button("Invert").clicked() {
                gm.selected = all.iter().copied().filter(|u| !gm.selected.contains(u)).collect();
            }
        });
        ui.horizontal_wrapped(|ui| {
            if ui.button("Hide selected").on_hover_text("Hides the selected parts and deselects them.").clicked() {
                gm.hidden.append(&mut gm.selected);
            }
            if ui.button("Isolate").on_hover_text("Hides everything except the selected parts (Alt+I).").clicked() {
                gm.hidden = self.geo_isolated(&gm);
                gm.selected.clear();
            }
            if ui.button("Unhide all").on_hover_text("Shows every part again (Alt+H).").clicked() {
                gm.hidden.clear();
            }
        });
        let total = geo_units(&self.engine.mesh, gm.mode).len();
        ui.label(format!("{} of {total} selected, {} hidden", gm.selected.len(), gm.hidden.len()));
        normalize(&mut gm.selected);
        normalize(&mut gm.hidden);
        if gm != before {
            self.doc.geometry_mask = gm;
        }
    }

    /// Hidden units that isolate the selection: every unit but the selected ones.
    fn geo_isolated(&self, gm: &GeometryMask) -> Vec<u32> {
        geo_units(&self.engine.mesh, gm.mode).into_iter().filter(|u| !gm.selected.contains(u)).collect()
    }

    /// Alt+I: hide everything but the selected parts.
    pub(super) fn geo_isolate(&mut self) {
        let mut gm = self.doc.geometry_mask.clone();
        if gm.selected.is_empty() {
            self.status = "Select parts first".into();
            return;
        }
        gm.hidden = self.geo_isolated(&gm);
        gm.selected.clear();
        self.doc.geometry_mask = gm;
        self.status = "Isolated the selected parts".into();
    }

    /// Alt+H: show every part again.
    pub(super) fn geo_unhide(&mut self) {
        if !self.doc.geometry_mask.hidden.is_empty() {
            self.doc.geometry_mask.hidden.clear();
            self.status = "All parts shown".into();
        }
    }

    /// Viewport input while Add or Remove is on: a click changes the part under the cursor.
    /// Returns true while the picker owns the mouse (so the brush and fill stay idle).
    pub(super) fn geo_input(
        &mut self,
        ctx: &egui::Context,
        resp: &egui::Response,
        rect: egui::Rect,
        hover_pos: Option<Pos2>,
        size: (u32, u32),
    ) -> bool {
        if self.geo.pick == GeoPick::Off || self.picking || self.fill.active {
            return false;
        }
        let Some(hover) = hover_pos else { return false };
        ctx.set_cursor_icon(egui::CursorIcon::Crosshair);
        let (alt, pressed) = ctx.input(|i| (i.modifiers.alt, i.pointer.primary_pressed()));
        if !pressed || !resp.hovered() || alt {
            return true;
        }
        let ppp = ctx.pixels_per_point();
        let px = [(hover.x - rect.min.x) * ppp, (hover.y - rect.min.y) * ppp];
        let (origin, dir) = self.cam.ray(px[0], px[1], size.0 as f32, size.1 as f32);
        let Some(hit) = self.engine.mesh.raycast(origin, dir) else { return true };
        let mut gm = self.doc.geometry_mask.clone();
        let Some(unit) = geo_unit(&self.engine.mesh, gm.mode, hit.triangle) else {
            self.status = "This part has no id".into();
            return true;
        };
        match self.geo.pick {
            GeoPick::Add => gm.selected.push(unit),
            GeoPick::Remove => gm.selected.retain(|u| *u != unit),
            GeoPick::Off => {}
        }
        normalize(&mut gm.selected);
        self.doc.geometry_mask = gm;
        true
    }

    /// Tints the selected parts in the viewport while the section is open. Call after
    /// `render_viewport`, next to the polygon fill highlight (which takes the slot while active).
    pub(super) fn geo_draw_highlight(&mut self) {
        if self.fill.active {
            self.geo.shown = None;
            return;
        }
        let gm = &self.doc.geometry_mask;
        if !self.geo.open || gm.selected.is_empty() {
            if self.geo.shown.take().is_some() {
                self.engine.set_highlight(None);
            }
            return;
        }
        if self.geo.shown != Some(self.engine.revision) {
            let visible: Vec<u32> = gm.selected.iter().copied().filter(|u| !gm.hidden.contains(u)).collect();
            let faces = geo_faces_of(&self.engine.mesh, gm.mode, &visible);
            self.engine.set_highlight(Some(&faces));
            self.geo.shown = Some(self.engine.revision);
        }
        if self.engine.has_highlight() {
            self.engine.draw_highlight([0.1, 0.7, 0.95, 0.35]);
        }
    }
}
