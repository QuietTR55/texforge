//! Editor UI for mesh map baking: the "Bake mesh maps" window, the per-frame bake step, and
//! the controls of the world-space / baked-map mask generators.

use super::TexForgeApp;
use eframe::egui::{self, Color32, RichText};
use texforge::document::{MaskGenerator, WorldGenParams};
use texforge::engine::bake::{generator_needs, steps_per_frame, BakeSettings, BakeStatus};
use texforge::mesh::Mesh;

pub(super) struct BakeUi {
    pub show: bool,
    pub settings: BakeSettings,
    /// Bake on its own when there is no AO map (after opening or creating a project, or a
    /// mesh / resolution change).
    pub auto: bool,
    /// High-poly section: the loaded high-poly mesh (in the low mesh's normalized space).
    pub hp_high: Option<Mesh>,
    /// Rows done and total of a running high-poly bake, as of this frame.
    pub hp_progress: Option<(u32, u32)>,
    pub hp_error: String,
    /// Export the normal map with the DirectX convention (+Y down).
    pub dx_normals: bool,
}

impl Default for BakeUi {
    fn default() -> Self {
        BakeUi { show: false, settings: BakeSettings::default(), auto: true, hp_high: None, hp_progress: None, hp_error: String::new(), dx_normals: false }
    }
}

const SAMPLE_CHOICES: [u32; 6] = [16, 32, 64, 128, 256, 512];
const DEPTH_CHOICES: [u32; 4] = [512, 1024, 2048, 4096];

impl TexForgeApp {
    /// Advances a running bake by a few directions, or starts the automatic one.
    pub(super) fn bake_tick(&mut self, ctx: &egui::Context) {
        self.poll_hp_bake(ctx);
        let status = self.engine.bake_status();
        if status.progress.is_some() {
            if self.engine.step_bake(steps_per_frame(self.engine.res)).is_none() {
                self.status = "Mesh maps baked".into();
            }
            ctx.request_repaint();
            return;
        }
        if self.bake_ui.auto {
            let s = self.bake_ui.settings;
            let (ao, thickness) = (!status.ao, s.thickness && !status.thickness);
            if ao || thickness {
                self.engine.start_bake(BakeSettings { ao, thickness, ..s }, true);
                ctx.request_repaint();
            }
        }
    }

    pub(super) fn bake_window(&mut self, ctx: &egui::Context) {
        let mut open = self.bake_ui.show;
        let status = self.engine.bake_status();
        let mut start = false;
        let mut cancel = false;
        egui::Window::new("Bake mesh maps").open(&mut open).resizable(false).collapsible(false).show(ctx, |ui| {
            let s = &mut self.bake_ui.settings;
            egui::Grid::new("bake_grid").num_columns(2).spacing([10.0, 6.0]).show(ui, |ui| {
                ui.label("Maps");
                ui.vertical(|ui| {
                    ui.checkbox(&mut s.ao, "Ambient occlusion");
                    ui.checkbox(&mut s.thickness, "Thickness");
                });
                ui.end_row();
                ui.label("Samples");
                egui::ComboBox::from_id_salt("bake_samples").selected_text(format!("{} directions", s.samples)).show_ui(ui, |ui| {
                    for n in SAMPLE_CHOICES {
                        ui.selectable_value(&mut s.samples, n, n.to_string());
                    }
                });
                ui.end_row();
                ui.label("Depth map");
                egui::ComboBox::from_id_salt("bake_depth").selected_text(format!("{0}×{0}", s.depth_size)).show_ui(ui, |ui| {
                    for n in DEPTH_CHOICES {
                        ui.selectable_value(&mut s.depth_size, n, format!("{n}×{n}"));
                    }
                });
                ui.end_row();
                ui.label("Bias");
                ui.add(egui::Slider::new(&mut s.bias, 0.0..=0.1).step_by(0.001))
                    .on_hover_text("Depth offset against self-shadowing, relative to the mesh radius. Raise it if flat areas show speckles.");
                ui.end_row();
                ui.label("AO distance");
                ui.add(egui::Slider::new(&mut s.distance, 0.05..=2.0).logarithmic(true))
                    .on_hover_text("Occluders farther away than this are ignored (relative to the mesh radius). Small = tight contact shadows.");
                ui.end_row();
                ui.label("Max thickness");
                ui.add(egui::Slider::new(&mut s.thickness_max, 0.05..=2.0).logarithmic(true))
                    .on_hover_text("Thickness is measured up to this distance and stored relative to it.");
                ui.end_row();
                ui.label("Automatic");
                ui.checkbox(&mut self.bake_ui.auto, "Bake when a project opens or the mesh changes");
                ui.end_row();
            });
            ui.separator();
            self.id_map_ui(ui);
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                let on = |b: bool| if b { RichText::new("baked").color(Color32::from_rgb(120, 200, 120)) } else { RichText::new("not baked").weak() };
                ui.label("AO:");
                ui.label(on(status.ao));
                ui.label("Thickness:");
                ui.label(on(status.thickness));
            });
            match status.progress {
                Some((done, total)) => {
                    ui.add(egui::ProgressBar::new(done as f32 / total.max(1) as f32).show_percentage());
                    if ui.button("Cancel").clicked() {
                        cancel = true;
                    }
                }
                None => {
                    let any = self.bake_ui.settings.ao || self.bake_ui.settings.thickness;
                    if ui.add_enabled(any, egui::Button::new("Bake")).clicked() {
                        start = true;
                    }
                }
            }
            ui.label(RichText::new("Baked AO also shades the viewport and drives the AO / edge wear generators.").small().weak());
            self.hp_section(ui);
        });
        self.bake_ui.show = open && self.bake_ui.show;
        if start {
            self.engine.start_bake(self.bake_ui.settings, false);
        }
        if cancel {
            self.engine.cancel_bake();
        }
    }

    /// Collects a finished high-poly bake and reports progress while one runs.
    fn poll_hp_bake(&mut self, ctx: &egui::Context) {
        let was_running = self.engine.hp_bake_running();
        self.bake_ui.hp_progress = self.engine.poll_hp_bake();
        if self.bake_ui.hp_progress.is_some() {
            ctx.request_repaint();
        }
        if was_running && !self.engine.hp_bake_running() {
            self.status = if self.engine.has_baked_normal() { "High-poly normal map baked".into() } else { "High-poly bake cancelled".into() };
        }
    }

    /// The "High poly" section of the bake window: load a high-poly mesh and bake its normals
    /// into the tangent-space normal map that the viewport and the Normal export blend in.
    fn hp_section(&mut self, ui: &mut egui::Ui) {
        ui.separator();
        ui.label(RichText::new("High poly").strong());
        ui.label(format!("Low poly: {} ({} triangles)", self.engine.mesh.name, self.engine.mesh.triangle_count()));
        let running = self.engine.hp_bake_running();
        ui.horizontal(|ui| {
            if ui.add_enabled(!running, egui::Button::new("Load high poly…")).clicked() {
                let picked = rfd::FileDialog::new().add_filter("Mesh", &["obj", "gltf", "glb", "fbx"]).pick_file();
                if let Some(path) = picked {
                    // Same space as the low poly: use its normalization, not the file's own.
                    let (center, scale) = self.engine.mesh.normalization;
                    match Mesh::load_with_transform(&path, center, scale) {
                        Ok(m) => {
                            self.bake_ui.hp_error.clear();
                            self.bake_ui.hp_high = Some(m);
                        }
                        Err(e) => self.bake_ui.hp_error = format!("{e:#}"),
                    }
                }
            }
            match &self.bake_ui.hp_high {
                Some(h) => ui.label(format!("{} ({} triangles)", h.name, h.triangle_count())),
                None => ui.weak("No high poly loaded"),
            };
        });
        ui.add(egui::Slider::new(&mut self.engine.hp.settings.front, 0.0..=0.5).text("Front distance"))
            .on_hover_text("How far in front of the low surface the ray starts (mesh radius = 1).");
        ui.add(egui::Slider::new(&mut self.engine.hp.settings.rear, 0.0..=0.5).text("Rear distance"))
            .on_hover_text("How far behind the low surface a high-poly hit may lie.");
        ui.checkbox(&mut self.engine.hp.settings.smooth_low_normals, "Smooth low-poly normals");
        ui.horizontal(|ui| {
            ui.label("Maps:");
            ui.checkbox(&mut self.engine.hp.want.normal, "Normal");
            ui.checkbox(&mut self.engine.hp.want.ao, "AO");
            ui.checkbox(&mut self.engine.hp.settings.curvature, "Curvature")
                .on_hover_text("Curvature comes from the baked normal, so the normal map is baked with it. It replaces the vertex curvature that Edges, Cavity and Edge wear read.");
            ui.checkbox(&mut self.engine.hp.want.ids, "ID")
                .on_hover_text("Colors each texel by the high-poly material it hits (or its mesh part). Sets the ID source to High poly.");
        });
        if self.engine.hp.want.ao {
            ui.add(egui::Slider::new(&mut self.engine.hp.settings.ao_samples, 8..=256).text("AO samples"));
            ui.add(egui::Slider::new(&mut self.engine.hp.settings.ao_distance, 0.02..=2.0).text("AO distance"))
                .on_hover_text("Rays longer than this do not occlude (mesh radius = 1).");
        }
        ui.horizontal(|ui| {
            let can_bake = !running && self.bake_ui.hp_high.is_some();
            if ui.add_enabled(can_bake, egui::Button::new("Bake high poly maps")).clicked() {
                if let Some(h) = self.bake_ui.hp_high.clone() {
                    self.engine.start_hp_bake(h);
                }
            }
            if ui.add_enabled(!running && self.engine.has_baked_normal(), egui::Button::new("Clear normal")).clicked() {
                self.engine.clear_baked_normal();
                self.status = "High-poly normal map cleared".into();
            }
        });
        ui.horizontal(|ui| {
            // The object normal and position always exist, so the export is always available.
            if ui.add_enabled(!running, egui::Button::new("Export mesh maps…")).on_hover_text("Writes the baked maps that exist, plus object normal, object position and vertex color (when the mesh has colors)").clicked() {
                if let Some(dir) = rfd::FileDialog::new().pick_folder() {
                    let conv = if self.bake_ui.dx_normals { texforge::mesh_maps::NormalConvention::DirectX } else { texforge::mesh_maps::NormalConvention::OpenGl };
                    self.status = match texforge::mesh_maps::export_mesh_maps(&self.engine, &dir, conv) {
                        Ok(files) => format!("Exported {} mesh maps", files.len()),
                        Err(e) => format!("Mesh map export failed: {e:#}"),
                    };
                }
            }
            ui.checkbox(&mut self.bake_ui.dx_normals, "DirectX normals");
        });
        if let Some((done, total)) = self.bake_ui.hp_progress.filter(|_| running) {
            ui.horizontal(|ui| {
                ui.add(egui::ProgressBar::new(done as f32 / total.max(1) as f32).show_percentage());
                if ui.button("Cancel").clicked() {
                    self.engine.cancel_hp_bake();
                }
            });
        }
        let text = if self.engine.has_baked_normal() {
            format!("Baked normal map: {0}×{0}, blended with the height normal", self.engine.res)
        } else {
            "No baked normal map (height only)".into()
        };
        ui.label(RichText::new(text).small().weak());
        if !self.bake_ui.hp_error.is_empty() {
            ui.colored_label(Color32::LIGHT_RED, &self.bake_ui.hp_error);
        }
    }

    /// Controls of the selected mask generator that live in `WorldGenParams`, plus a hint when
    /// the generator needs a bake that doesn't exist yet. Returns true if the user wants the
    /// bake window.
    pub(super) fn bake_generator_ui(ui: &mut egui::Ui, mode: MaskGenerator, w: &mut WorldGenParams, status: &BakeStatus) -> bool {
        let mut open_window = false;
        let (needs_ao, needs_th) = generator_needs(mode);
        if (needs_ao && !status.ao) || (needs_th && !status.thickness) {
            ui.horizontal_wrapped(|ui| {
                let what = if needs_ao { "ambient occlusion" } else { "thickness" };
                ui.colored_label(Color32::from_rgb(230, 170, 70), format!("Needs the {what} bake."));
                if ui.small_button("Bake mesh maps…").clicked() {
                    open_window = true;
                }
            });
        }
        let vec3 = |ui: &mut egui::Ui, v: &mut [f32; 3]| {
            ui.horizontal(|ui| {
                for c in v.iter_mut() {
                    ui.add(egui::DragValue::new(c).speed(0.02).range(-1.0..=1.0).fixed_decimals(2));
                }
            });
        };
        match mode {
            MaskGenerator::WorldGradient => {
                egui::Grid::new("world_grad").num_columns(2).spacing([8.0, 4.0]).show(ui, |ui| {
                    ui.label("Axis");
                    vec3(ui, &mut w.axis);
                    ui.end_row();
                    ui.label("Offset");
                    ui.add(egui::Slider::new(&mut w.axis_offset, -1.0..=1.0));
                    ui.end_row();
                    ui.label("Range");
                    ui.add(egui::Slider::new(&mut w.axis_range, 0.05..=2.0).logarithmic(true));
                    ui.end_row();
                });
            }
            MaskGenerator::EdgeWear => {
                egui::Grid::new("edge_wear").num_columns(2).spacing([8.0, 4.0]).show(ui, |ui| {
                    ui.label("Width");
                    ui.add(egui::Slider::new(&mut w.edge_width, 0.005..=0.5).logarithmic(true))
                        .on_hover_text("World units; the mesh has radius 1.");
                    ui.end_row();
                    ui.label("AO influence");
                    ui.add(egui::Slider::new(&mut w.ao_influence, 0.0..=1.0))
                        .on_hover_text("Keeps wear off edges that sit in occluded areas (uses the AO bake).");
                    ui.end_row();
                });
            }
            MaskGenerator::Light => {
                egui::Grid::new("light_gen").num_columns(2).spacing([8.0, 4.0]).show(ui, |ui| {
                    ui.label("Direction");
                    vec3(ui, &mut w.light_dir);
                    ui.end_row();
                    ui.label("Wrap");
                    ui.add(egui::Slider::new(&mut w.light_wrap, 0.0..=1.0));
                    ui.end_row();
                });
            }
            _ => {}
        }
        open_window
    }
}
