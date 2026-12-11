//! Export window (maps list or custom templates), the export action and mesh reload.

use super::*;
use texforge::gltf_export::{self, GltfOptions};
use texforge::export::{export_textures, BitDepth, Channel, ChannelSource, ExportTemplate, FileFormat, Layout, MapKind, OutputFile, Padding};
use texforge::export_template::{
    delete_template_from, load_template_file, load_user_templates, save_last_settings, save_template_to, user_template_dir,
};

/// UI state of the export window.
#[derive(Default)]
pub struct ExportUi {
    /// The user's saved templates (read from the config folder when the window first opens).
    templates: Vec<ExportTemplate>,
    loaded: bool,
    /// Last message from saving, loading or deleting a template.
    note: String,
}

impl ExportUi {
    /// Called after settings were loaded from a project: pick the matching preset entry.
    pub fn sync_preset(&self, preset: &mut Preset, s: &ExportSettings) {
        if s.template.is_none() {
            if let Some(p) = Preset::ALL.into_iter().find(|p| {
                let mut t = ExportSettings::default();
                p.apply(&mut t);
                t.maps == s.maps
            }) {
                *preset = p;
            }
        }
    }
}

const PADDINGS: [u32; 7] = [0, 2, 4, 8, 12, 16, 32];

fn channel_combo(ui: &mut egui::Ui, id: String, src: &mut ChannelSource) {
    egui::ComboBox::from_id_salt(id).selected_text(src.channel.label()).width(150.0).show_ui(ui, |ui| {
        for c in Channel::ALL {
            ui.selectable_value(&mut src.channel, c, c.label());
        }
    });
    ui.checkbox(&mut src.invert, "invert");
}

fn depth_combo(ui: &mut egui::Ui, id: String, depth: &mut BitDepth, enabled: bool) {
    ui.add_enabled_ui(enabled, |ui| {
        egui::ComboBox::from_id_salt(id).selected_text(depth.label()).width(100.0).show_ui(ui, |ui| {
            for d in BitDepth::ALL {
                ui.selectable_value(depth, d, d.label());
            }
        });
    });
}

impl TexForgeApp {
    pub(super) fn export_textures(&mut self, dir: PathBuf) {
        self.export.normal_strength = self.view.normal_strength;
        if self.engine.composite_dirty {
            self.engine.composite(&self.doc);
        }
        // The project's name when it has been saved, else the mesh's.
        let name = self
            .project_path
            .as_ref()
            .and_then(|p| p.file_name())
            .map(|n| n.to_string_lossy().trim_end_matches(".tfproj").to_string())
            .unwrap_or_else(|| self.engine.mesh.name.clone())
            .replace(' ', "_");
        match export_textures(&self.engine, &dir, &name, &self.export) {
            Ok(files) => {
                self.status = format!("Exported {} files to {}", files.len(), dir.display());
                self.export_dir = Some(dir);
                self.show_export = false;
                save_last_settings(&self.export);
            }
            Err(e) => self.status = format!("Export failed: {e:#}"),
        }
    }

    /// File menu: asks for a .glb (or .gltf) and writes the mesh with the glTF textures.
    pub(super) fn export_gltf(&mut self) {
        let Some(path) = rfd::FileDialog::new()
            .set_title("Export model as glTF…")
            .set_file_name(format!("{}.glb", self.engine.mesh.name.replace(' ', "_")))
            .add_filter("glTF binary", &["glb"])
            .add_filter("glTF", &["gltf"])
            .save_file()
        else {
            return;
        };
        if self.engine.composite_dirty {
            self.engine.composite(&self.doc);
        }
        let opts = GltfOptions { original_scale: self.export.gltf_original_scale };
        match gltf_export::export_model(&self.engine, &opts, &self.export, &path) {
            Ok(files) => self.status = format!("Exported the model with {} file(s) to {}", files.len(), path.display()),
            Err(e) => self.status = format!("glTF export failed: {e:#}"),
        }
    }

    /// Loads the mesh file again (after it was edited elsewhere), keeping the layers.
    pub(super) fn reload_mesh(&mut self) {
        match &self.mesh_source {
            MeshSource::File(p) => {
                let p = p.clone();
                self.replace_mesh(p);
                self.status = format!("Reloaded '{}' from disk, layers kept", self.engine.mesh.name);
            }
            MeshSource::Builtin(_) => self.status = "The built-in mesh has no file to reload".into(),
        }
    }

    pub(super) fn export_window(&mut self, ctx: &egui::Context) {
        if !self.export_ui.loaded && self.show_export {
            self.export_ui.templates = load_user_templates();
            self.export_ui.loaded = true;
        }
        let mut open = self.show_export;
        let mut go = None;
        egui::Window::new("Export textures").open(&mut open).resizable(true).collapsible(false).default_width(560.0).show(ctx, |ui| {
            egui::ScrollArea::vertical().max_height(560.0).show(ui, |ui| {
                self.export_template_picker(ui);
                ui.separator();
                if self.export.template.is_some() {
                    self.export_template_editor(ui);
                } else {
                    self.export_maps_list(ui);
                }
                ui.separator();
                self.export_output_options(ui);
            });
            if !self.export_ui.note.is_empty() {
                ui.label(RichText::new(&self.export_ui.note).weak());
            }
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                let ok = if let Some(t) = &self.export.template { !t.files.is_empty() } else { !self.export.maps.is_empty() };
                if let Some(dir) = self.export_dir.clone() {
                    let name = dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                    if ui.add_enabled(ok, egui::Button::new(format!("Export to {name}"))).on_hover_text(dir.display().to_string()).clicked() {
                        go = Some(dir);
                    }
                }
                if ui
                    .add_enabled(ok, egui::Button::new("Export to folder…"))
                    .on_hover_text("Choose the output folder and export there. Once you have exported, an \"Export to <folder>\" button repeats it.")
                    .clicked()
                {
                    go = rfd::FileDialog::new().set_title("Export textures to…").pick_folder();
                }
            });
            if self.export_dir.is_none() {
                ui.label(RichText::new("\"Export to <folder>\" appears here after your first export.").weak());
            }
        });
        self.show_export = open && self.show_export;
        if let Some(dir) = go {
            self.export_textures(dir);
        }
    }

    /// Presets (built-in templates), saved templates, and "new custom template".
    fn export_template_picker(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.label("Preset");
            let current = match &self.export.template {
                Some(t) => format!("{} (custom)", t.name),
                None => self.export_preset.label().to_string(),
            };
            egui::ComboBox::from_id_salt("export_preset").selected_text(current).show_ui(ui, |ui| {
                for p in Preset::ALL {
                    if ui.selectable_label(self.export.template.is_none() && self.export_preset == p, p.label()).clicked() {
                        self.export_preset = p;
                        p.apply(&mut self.export);
                    }
                }
                if !self.export_ui.templates.is_empty() {
                    ui.separator();
                    ui.label(RichText::new("Saved templates").weak());
                }
                for t in self.export_ui.templates.clone() {
                    let on = self.export.template.as_ref().is_some_and(|c| c.name == t.name);
                    if ui.selectable_label(on, &t.name).clicked() {
                        self.export.template = Some(t);
                    }
                }
                ui.separator();
                if ui.button("New custom template").clicked() {
                    let mut t = self.export.active_template();
                    t.name = "Custom".into();
                    self.export.template = Some(t);
                    ui.close();
                }
            });
        });
    }

    fn export_maps_list(&mut self, ui: &mut egui::Ui) {
        let tga = self.export.format == FileFormat::Tga;
        egui::Grid::new("export_maps").num_columns(2).spacing([10.0, 4.0]).show(ui, |ui| {
            for m in MapKind::ALL {
                let mut on = self.export.maps.contains(&m);
                if ui.checkbox(&mut on, m.label()).changed() {
                    if on {
                        self.export.maps.push(m);
                        self.export.maps.sort_by_key(|k| MapKind::ALL.iter().position(|x| x == k));
                    } else {
                        self.export.maps.retain(|k| *k != m);
                    }
                }
                let mut d = self.export.depth_of(m);
                depth_combo(ui, format!("depth_{m:?}"), &mut d, !tga);
                if d != self.export.depth_of(m) {
                    self.export.set_depth(m, d);
                }
                ui.end_row();
            }
        });
        ui.horizontal(|ui| {
            ui.label("Normal map");
            ui.radio_value(&mut self.export.directx_normal, false, "OpenGL (Y+)");
            ui.radio_value(&mut self.export.directx_normal, true, "DirectX (Y−)");
        });
        ui.horizontal(|ui| {
            ui.label("File names");
            ui.text_edit_singleline(&mut self.export.pattern)
                .on_hover_text("Tokens: $project, $mesh, $map, $convention, $size");
        });
    }

    fn export_template_editor(&mut self, ui: &mut egui::Ui) {
        let tga = self.export.format == FileFormat::Tga;
        let Some(t) = self.export.template.as_mut() else { return };
        ui.horizontal(|ui| {
            ui.label("Name");
            ui.text_edit_singleline(&mut t.name);
        });
        ui.horizontal(|ui| {
            ui.label("File names");
            ui.text_edit_singleline(&mut t.pattern).on_hover_text("Tokens: $project, $mesh, $map, $convention, $size");
        });
        ui.horizontal(|ui| {
            ui.label("Normal map");
            ui.radio_value(&mut t.directx_normal, false, "OpenGL (Y+)");
            ui.radio_value(&mut t.directx_normal, true, "DirectX (Y−)");
        });
        let mut remove = None;
        for (fi, f) in t.files.iter_mut().enumerate() {
            ui.group(|ui| {
                ui.horizontal(|ui| {
                    ui.label("$map");
                    ui.add(egui::TextEdit::singleline(&mut f.map).desired_width(150.0));
                    egui::ComboBox::from_id_salt(format!("layout{fi}")).selected_text(f.layout.label()).width(60.0).show_ui(ui, |ui| {
                        for l in Layout::ALL {
                            ui.selectable_value(&mut f.layout, l, l.label());
                        }
                    });
                    depth_combo(ui, format!("tdepth{fi}"), &mut f.depth, !tga);
                    if ui.button("Remove").clicked() {
                        remove = Some(fi);
                    }
                });
                egui::Grid::new(format!("chan{fi}")).num_columns(3).spacing([8.0, 3.0]).show(ui, |ui| {
                    let n = f.layout.channels();
                    let labels = ["R", "G", "B", "A"];
                    let srcs = [&mut f.r, &mut f.g, &mut f.b, &mut f.a];
                    for (ci, (src, label)) in srcs.into_iter().zip(labels).enumerate().take(n) {
                        ui.label(label);
                        channel_combo(ui, format!("src{fi}_{ci}"), src);
                        ui.end_row();
                    }
                });
            });
        }
        if let Some(i) = remove {
            t.files.remove(i);
        }
        if ui.button("Add file").clicked() {
            t.files.push(OutputFile::rgb("Map", Channel::BaseR, Channel::BaseG, Channel::BaseB));
        }
        let snapshot = t.clone();
        ui.horizontal(|ui| {
            if ui.button("Save template").on_hover_text("Keep it in your config folder").clicked() {
                self.export_ui.note = match user_template_dir().ok_or_else(|| anyhow::anyhow!("no config folder")).and_then(|d| save_template_to(&d, &snapshot)) {
                    Ok(p) => {
                        self.export_ui.templates = load_user_templates();
                        format!("Saved {}", p.display())
                    }
                    Err(e) => format!("Could not save the template: {e:#}"),
                };
            }
            if ui.button("Delete saved").clicked() {
                if let Some(d) = user_template_dir() {
                    delete_template_from(&d, &snapshot.name);
                    self.export_ui.templates = load_user_templates();
                    self.export_ui.note = format!("Deleted saved template '{}'", snapshot.name);
                }
            }
            if ui.button("Save as file…").clicked() {
                if let Some(p) = rfd::FileDialog::new().add_filter("Template", &["json"]).set_file_name(format!("{}.json", snapshot.name)).save_file() {
                    self.export_ui.note = match serde_json::to_string_pretty(&snapshot).map_err(anyhow::Error::from).and_then(|j| Ok(std::fs::write(&p, j)?)) {
                        Ok(()) => format!("Saved {}", p.display()),
                        Err(e) => format!("Could not save the template: {e:#}"),
                    };
                }
            }
            if ui.button("Load file…").clicked() {
                if let Some(p) = rfd::FileDialog::new().add_filter("Template", &["json"]).pick_file() {
                    match load_template_file(&p) {
                        Ok(t) => self.export.template = Some(t),
                        Err(e) => self.export_ui.note = format!("{e:#}"),
                    }
                }
            }
            if ui.button("Back to presets").clicked() {
                self.export_preset.apply(&mut self.export);
            }
        });
    }

    fn export_output_options(&mut self, ui: &mut egui::Ui) {
        egui::Grid::new("export_grid").num_columns(2).spacing([10.0, 6.0]).show(ui, |ui| {
            ui.label("Format");
            ui.horizontal(|ui| {
                for f in FileFormat::ALL {
                    ui.radio_value(&mut self.export.format, f, f.label());
                }
            });
            ui.end_row();
            ui.label("Size");
            let label = |s: Option<u32>| match s {
                None => format!("Project ({0}×{0})", self.engine.res),
                Some(r) => format!("{r}×{r}"),
            };
            egui::ComboBox::from_id_salt("export_size").selected_text(label(self.export.size)).show_ui(ui, |ui| {
                ui.selectable_value(&mut self.export.size, None, label(None));
                for r in [256, 512, 1024, 2048, 4096] {
                    ui.selectable_value(&mut self.export.size, Some(r), label(Some(r)));
                }
            });
            ui.end_row();
            ui.label("Emissive");
            ui.add(egui::Slider::new(&mut self.export.emissive_intensity, 0.0..=16.0).text("intensity")).on_hover_text(
                "Multiplies the emissive light. EXR Emissive files keep the values above 1; 8-bit files and the glTF texture clamp to 0..1 (glTF writes the factor as KHR_materials_emissive_strength).",
            );
            ui.end_row();
            ui.label("Alpha");
            ui.checkbox(&mut self.export.opacity_in_base_alpha, "Opacity in base color alpha").on_hover_text(
                "Writes the opacity into the alpha of RGB or RGBA base color files (Unity and glTF-style presets). Off keeps the base color files unchanged.",
            );
            ui.end_row();
            ui.label("glTF");
            ui.checkbox(&mut self.export.gltf_original_scale, "Original scale").on_hover_text("Positions in the units of the source file (the glTF export)");
            ui.end_row();
            ui.label("Padding");
            ui.horizontal(|ui| {
                egui::ComboBox::from_id_salt("export_padding").selected_text(self.export.padding.label()).show_ui(ui, |ui| {
                    for p in PADDINGS {
                        ui.selectable_value(&mut self.export.padding, Padding::Pixels(p), Padding::Pixels(p).label());
                    }
                    ui.selectable_value(&mut self.export.padding, Padding::Infinite, Padding::Infinite.label());
                });
                if let Padding::Pixels(n) = &mut self.export.padding {
                    ui.add(egui::DragValue::new(n).range(0..=4096).suffix(" px"));
                }
            });
            ui.end_row();
        });
    }
}
