//! Editor UI for mesh map baking: the "Bake mesh maps" window, the per-frame bake step, and
//! the controls of the world-space / baked-map mask generators.

use super::TexForgeApp;
use eframe::egui::{self, Color32, RichText};
use texforge::document::{MaskGenerator, WorldGenParams};
use texforge::engine::bake::{generator_needs, steps_per_frame, BakeSettings, BakeStatus};

pub(super) struct BakeUi {
    pub show: bool,
    pub settings: BakeSettings,
    /// Bake on its own when there is no AO map (after opening or creating a project, or a
    /// mesh / resolution change).
    pub auto: bool,
}

impl Default for BakeUi {
    fn default() -> Self {
        BakeUi { show: false, settings: BakeSettings::default(), auto: true }
    }
}

const SAMPLE_CHOICES: [u32; 6] = [16, 32, 64, 128, 256, 512];
const DEPTH_CHOICES: [u32; 4] = [512, 1024, 2048, 4096];

impl TexForgeApp {
    /// Advances a running bake by a few directions, or starts the automatic one.
    pub(super) fn bake_tick(&mut self, ctx: &egui::Context) {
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
        });
        self.bake_ui.show = open && self.bake_ui.show;
        if start {
            self.engine.start_bake(self.bake_ui.settings, false);
        }
        if cancel {
            self.engine.cancel_bake();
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
