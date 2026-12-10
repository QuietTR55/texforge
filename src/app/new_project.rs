//! New project dialog (File → New project…, Ctrl+N): mesh, texture size, normal map
//! convention, export preset, and whether to bake the mesh maps on create. It runs after the
//! unsaved-changes guard, and builds the project through `new_project`.

use super::*;
use texforge::export::{ExportSettings, Preset};

#[derive(Clone, Debug, PartialEq)]
pub(super) enum MeshChoice {
    Cube,
    Sphere,
    File(Option<PathBuf>),
}

/// The dialog's state while it is open.
#[derive(Clone, Debug)]
pub(super) struct NewDraft {
    pub mesh: MeshChoice,
    pub res: u32,
    pub preset: ExportChoice,
    pub directx: bool,
    pub bake: bool,
}

impl NewDraft {
    pub fn from_prefs(p: &AppPrefs) -> Self {
        NewDraft {
            mesh: MeshChoice::Cube,
            res: p.default_resolution,
            preset: p.default_export,
            directx: preset_directx(p.default_export.preset()),
            bake: false,
        }
    }
}

/// The normal map convention a preset uses.
fn preset_directx(p: Preset) -> bool {
    let mut s = ExportSettings::default();
    p.apply(&mut s);
    s.directx_normal
}

impl TexForgeApp {
    pub(super) fn new_project_window(&mut self, ctx: &egui::Context) {
        let Some(mut d) = self.new_dialog.take() else { return };
        let mut choice: Option<bool> = None;
        egui::Modal::new(egui::Id::unique("new_project")).show(ctx, |ui| {
            ui.set_max_width(380.0);
            ui.heading("New project");
            ui.add_space(6.0);
            egui::Grid::new("new_project_grid").num_columns(2).spacing([12.0, 8.0]).show(ui, |ui| {
                ui.label("Mesh");
                ui.vertical(|ui| {
                    ui.radio_value(&mut d.mesh, MeshChoice::Cube, "Rounded cube");
                    ui.radio_value(&mut d.mesh, MeshChoice::Sphere, "Sphere");
                    ui.horizontal(|ui| {
                        let file = match &d.mesh {
                            MeshChoice::File(p) => p.clone(),
                            _ => None,
                        };
                        let is_file = matches!(d.mesh, MeshChoice::File(_));
                        let name = file
                            .as_ref()
                            .and_then(|p| p.file_name())
                            .map(|n| n.to_string_lossy().into_owned())
                            .unwrap_or_else(|| "Mesh file".into());
                        if ui.radio(is_file, name).clicked() {
                            d.mesh = MeshChoice::File(file);
                        }
                        if ui.button("Choose file…").clicked() {
                            if let Some(p) = Self::pick_mesh() {
                                d.mesh = MeshChoice::File(Some(p));
                            }
                        }
                    });
                });
                ui.end_row();

                ui.label("Texture size");
                egui::ComboBox::from_id_salt("new_res").selected_text(format!("{0} × {0}", d.res)).show_ui(ui, |ui| {
                    for r in RESOLUTIONS {
                        ui.selectable_value(&mut d.res, r, format!("{r} × {r}"));
                    }
                });
                ui.end_row();

                ui.label("Export preset");
                let before = d.preset;
                egui::ComboBox::from_id_salt("new_preset").selected_text(d.preset.preset().label()).show_ui(ui, |ui| {
                    for c in ExportChoice::ALL {
                        ui.selectable_value(&mut d.preset, c, c.preset().label());
                    }
                });
                if d.preset != before {
                    d.directx = preset_directx(d.preset.preset());
                }
                ui.end_row();

                ui.label("Normal map");
                ui.horizontal(|ui| {
                    ui.radio_value(&mut d.directx, false, "OpenGL");
                    ui.radio_value(&mut d.directx, true, "DirectX");
                });
                ui.end_row();
            });
            ui.add_space(4.0);
            ui.checkbox(&mut d.bake, "Bake mesh maps on create").on_hover_text("AO and thickness, used by the generators and export");
            ui.add_space(8.0);
            let ready = !matches!(d.mesh, MeshChoice::File(None));
            ui.horizontal(|ui| {
                if ui.add_enabled(ready, egui::Button::new("Create")).on_disabled_hover_text("Choose a mesh file first").clicked() {
                    choice = Some(true);
                }
                if ui.button("Cancel").clicked() || ui.input(|i| i.key_pressed(Key::Escape)) {
                    choice = Some(false);
                }
            });
        });
        match choice {
            Some(true) => self.create_project(d),
            Some(false) => {}
            None => self.new_dialog = Some(d),
        }
    }

    /// Builds the project the dialog describes: mesh and texture size first, then the export
    /// settings, brush defaults and an optional bake.
    fn create_project(&mut self, d: NewDraft) {
        let source = match d.mesh {
            MeshChoice::Cube => MeshSource::Builtin("cube".into()),
            MeshChoice::Sphere => MeshSource::Builtin("sphere".into()),
            MeshChoice::File(Some(p)) => MeshSource::File(p),
            MeshChoice::File(None) => return,
        };
        if !self.new_project(source) {
            return;
        }
        if self.engine.res != d.res {
            self.engine.set_resolution(d.res);
        }
        let preset = d.preset.preset();
        preset.apply(&mut self.export);
        self.export.directx_normal = d.directx;
        self.export_preset = preset;
        self.prefs.apply_pen_defaults(&mut self.brush);
        if d.bake {
            self.engine.start_bake(self.bake_ui.settings, false);
        }
        self.mark_saved();
    }
}
