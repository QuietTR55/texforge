//! "Auto unwrap UVs" in the Mesh menu: generates new UVs for the current mesh.

use super::*;
use texforge::autouv::{self, UnwrapOptions};

impl TexForgeApp {
    pub(super) fn unwrap_window(&mut self, ctx: &egui::Context) {
        if !self.show_unwrap {
            return;
        }
        let mut open = self.show_unwrap;
        let mut go = false;
        egui::Window::new("Auto unwrap UVs").open(&mut open).resizable(false).collapsible(false).show(ctx, |ui| {
            ui.label("Generates new UVs for the current mesh.");
            ui.colored_label(
                egui::Color32::from_rgb(230, 170, 60),
                "Existing paint is laid out by the old UVs and will not follow the new ones.\n\
                 Best for new projects. This is not undoable. The project is autosaved first.",
            );
            ui.separator();
            ui.add(egui::Slider::new(&mut self.unwrap_opts.angle_deg, 20.0..=89.0).text("Chart angle limit (degrees)"))
                .on_hover_text("Faces join a chart while their normal stays within this angle of the chart's average normal. Lower gives more, smaller charts.");
            ui.add(egui::Slider::new(&mut self.unwrap_opts.padding_px, 0.0..=16.0).text("Padding (texels at 2048)"));
            ui.separator();
            ui.horizontal(|ui| {
                if ui.button("Unwrap UVs").clicked() {
                    go = true;
                }
                if ui.button("Cancel").clicked() {
                    self.show_unwrap = false;
                }
            });
        });
        self.show_unwrap = open && self.show_unwrap && !go;
        if go {
            self.unwrap_mesh_now();
        }
    }

    fn unwrap_mesh_now(&mut self) {
        self.autosave_before_risky();
        let opts = UnwrapOptions { resolution: 2048.0, ..self.unwrap_opts };
        let mesh = autouv::unwrap(&self.engine.mesh, &opts);
        let n = mesh.vertices.len();
        self.status = format!("Generated new UVs for '{}' ({} vertices)", mesh.name, n);
        self.engine.set_mesh(mesh);
    }
}
