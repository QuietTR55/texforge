//! "Auto unwrap UVs" in the File menu: generates new UVs for the current mesh.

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
        // The project keeps a mesh file, not the mesh: write the unwrapped one and use it, so
        // saving and reopening keep the new UVs (the original file is left alone).
        let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0);
        let written = eframe::storage_dir("TexForge")
            .map(|d| d.join("meshes"))
            .ok_or_else(|| anyhow::anyhow!("no storage folder"))
            .and_then(|dir| {
                std::fs::create_dir_all(&dir)?;
                let stem = if mesh.name.is_empty() { "mesh".to_string() } else { mesh.name.replace(|c: char| !c.is_ascii_alphanumeric(), "_") };
                let path = dir.join(format!("{stem}_unwrapped_{stamp}.obj"));
                texforge::obj_export::write_obj(&mesh, &path)?;
                Ok(path)
            });
        self.status = match &written {
            Ok(_) => format!("Generated new UVs for '{}' ({} vertices)", mesh.name, n),
            Err(e) => format!("Generated new UVs for '{}', but the mesh file could not be written ({e:#}): save the project before reloading the mesh", mesh.name),
        };
        if let Ok(path) = written {
            self.mesh_source = texforge::project::MeshSource::File(path);
        }
        self.engine.set_mesh(mesh);
    }
}
