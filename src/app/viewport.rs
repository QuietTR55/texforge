//! Viewport settings UI (environment, background, shadows, SSAO, tone mapping, camera) and
//! the camera shortcuts. Kept out of `app.rs` so the rest of the editor stays untouched.

use super::*;
use texforge::engine::{BackgroundMode, EnvPreset, ToneMap};

impl TexForgeApp {
    pub(super) fn toggle_ortho(&mut self) {
        self.cam.ortho = !self.cam.ortho;
        self.status = if self.cam.ortho { "Orthographic view".into() } else { "Perspective view".into() };
    }

    /// Fits the whole mesh in the viewport.
    pub(super) fn frame_mesh(&mut self) {
        let aspect = self.engine.viewport_aspect();
        self.engine.frame_mesh(&mut self.cam, aspect);
    }

    /// Shift+F: the surface point under the cursor becomes the orbit center.
    pub(super) fn focus_cursor_key(&mut self, ctx: &egui::Context, cursor_px: Option<Pos2>, width: f32, height: f32) {
        let pressed = ctx.input(|i| i.key_pressed(Key::F) && i.modifiers.shift && !i.modifiers.command);
        if let (true, Some(p)) = (pressed, cursor_px) {
            if self.engine.focus_point_under(&mut self.cam, p.x, p.y, width, height) {
                self.status = "Orbiting around the point under the cursor".into();
            } else {
                self.status = "Nothing under the cursor to focus on".into();
            }
        }
    }

    fn load_hdri(&mut self) {
        let Some(path) = rfd::FileDialog::new()
            .set_title("Open an environment image")
            .add_filter("HDR environment", &["hdr", "exr", "png", "jpg", "jpeg"])
            .pick_file()
        else {
            return;
        };
        match self.engine.load_environment(&path) {
            Ok(name) => {
                self.view.env = EnvPreset::Custom;
                self.status = format!("Environment: {name}");
            }
            Err(e) => self.status = format!("Couldn't load the environment: {e:#}"),
        }
    }

    pub(super) fn view_menu(&mut self, ui: &mut egui::Ui) {
        ui.menu_button("View", |ui| {
            if ui.button("Frame mesh   F / Home").clicked() {
                self.frame_mesh();
                ui.close();
            }
            ui.label(RichText::new("Shift+F: orbit around the point under the cursor").small().weak());
            if ui.checkbox(&mut self.cam.ortho, "Orthographic   5").clicked() {
                ui.close();
            }
            ui.horizontal(|ui| {
                ui.label("Field of view");
                let mut fov = self.cam.fov_y.to_degrees();
                if ui.add(egui::Slider::new(&mut fov, 10.0..=100.0).suffix("°")).changed() {
                    self.cam.fov_y = fov.to_radians();
                }
            });
            ui.separator();
            ui.checkbox(&mut self.view.wireframe, "Wireframe   W");
            ui.checkbox(&mut self.view.shadows, "Shadows");
            ui.checkbox(&mut self.view.ssao, "Ambient occlusion (SSAO)");
            ui.separator();
            if ui.button("Load HDRI…").clicked() {
                ui.close();
                self.load_hdri();
            }
        });
    }

    /// Environment, lighting effects and camera settings, shown inside the Display panel.
    pub(super) fn viewport_settings_ui(&mut self, ui: &mut egui::Ui) {
        ui.collapsing("Environment & tone", |ui| {
            egui::Grid::new("env_grid").num_columns(2).spacing([8.0, 4.0]).show(ui, |ui| {
                ui.label("Environment");
                ui.horizontal(|ui| {
                    let custom = self.engine.custom_environment_name().map(str::to_owned);
                    let label = match (self.view.env, &custom) {
                        (EnvPreset::Custom, Some(n)) => n.clone(),
                        (e, _) => e.label().to_owned(),
                    };
                    egui::ComboBox::from_id_salt("env_preset").selected_text(label).show_ui(ui, |ui| {
                        for p in EnvPreset::ALL {
                            if p == EnvPreset::Custom && custom.is_none() {
                                continue;
                            }
                            let text = match (p, &custom) {
                                (EnvPreset::Custom, Some(n)) => n.clone(),
                                _ => p.label().to_owned(),
                            };
                            ui.selectable_value(&mut self.view.env, p, text);
                        }
                    });
                    if ui.button("Load HDRI…").on_hover_text(".hdr, .exr or an ordinary image").clicked() {
                        self.load_hdri();
                    }
                });
                ui.end_row();
                ui.label("Rotation");
                ui.add(egui::Slider::new(&mut self.view.env_rotation, -std::f32::consts::PI..=std::f32::consts::PI));
                ui.end_row();
                ui.label("Intensity");
                ui.add(egui::Slider::new(&mut self.view.env_intensity, 0.0..=4.0));
                ui.end_row();
                ui.label("Exposure");
                ui.add(egui::Slider::new(&mut self.view.exposure, 0.1..=8.0).logarithmic(true));
                ui.end_row();
                ui.label("Tone mapping");
                egui::ComboBox::from_id_salt("tone_map").selected_text(self.view.tone_map.label()).show_ui(ui, |ui| {
                    for t in ToneMap::ALL {
                        ui.selectable_value(&mut self.view.tone_map, t, t.label());
                    }
                });
                ui.end_row();
                ui.label("Background");
                egui::ComboBox::from_id_salt("bg_mode").selected_text(self.view.background.label()).show_ui(ui, |ui| {
                    for b in BackgroundMode::ALL {
                        ui.selectable_value(&mut self.view.background, b, b.label());
                    }
                });
                ui.end_row();
                if self.view.background != BackgroundMode::Gradient {
                    ui.label("Color");
                    ui.color_edit_button_rgb(&mut self.view.bg_color);
                    ui.end_row();
                }
                if self.view.background == BackgroundMode::Environment {
                    ui.label("Blur");
                    ui.add(egui::Slider::new(&mut self.view.bg_blur, 0.0..=1.0));
                    ui.end_row();
                    ui.label("Opacity");
                    ui.add(egui::Slider::new(&mut self.view.bg_opacity, 0.0..=1.0));
                    ui.end_row();
                }
            });
        });
        ui.collapsing("Shadows & occlusion", |ui| {
            egui::Grid::new("fx_grid").num_columns(2).spacing([8.0, 4.0]).show(ui, |ui| {
                ui.label("Shadows");
                ui.checkbox(&mut self.view.shadows, "Cast by the key light");
                ui.end_row();
                if self.view.shadows {
                    ui.label("Strength");
                    ui.add(egui::Slider::new(&mut self.view.shadow_strength, 0.0..=1.0));
                    ui.end_row();
                    ui.label("Softness");
                    ui.add(egui::Slider::new(&mut self.view.shadow_softness, 0.0..=8.0));
                    ui.end_row();
                    ui.label("Light");
                    ui.checkbox(&mut self.view.light_auto, "Follow the environment")
                        .on_hover_text("Off: set the light direction by hand");
                    ui.end_row();
                    if !self.view.light_auto {
                        ui.label("Light yaw");
                        ui.add(egui::Slider::new(&mut self.view.light_yaw, -std::f32::consts::PI..=std::f32::consts::PI));
                        ui.end_row();
                        ui.label("Light height");
                        ui.add(egui::Slider::new(&mut self.view.light_pitch, 0.05..=1.55));
                        ui.end_row();
                    }
                }
                ui.label("SSAO");
                ui.checkbox(&mut self.view.ssao, "Darken creases and contacts")
                    .on_hover_text("Screen-space ambient occlusion; only dims the lighting, never the paint");
                ui.end_row();
                if self.view.ssao {
                    ui.label("Radius");
                    ui.add(egui::Slider::new(&mut self.view.ssao_radius, 0.02..=1.0).logarithmic(true));
                    ui.end_row();
                    ui.label("Strength");
                    ui.add(egui::Slider::new(&mut self.view.ssao_strength, 0.0..=2.0));
                    ui.end_row();
                }
            });
        });
        ui.collapsing("Camera", |ui| {
            egui::Grid::new("cam_grid").num_columns(2).spacing([8.0, 4.0]).show(ui, |ui| {
                ui.label("Projection");
                ui.checkbox(&mut self.cam.ortho, "Orthographic (5)");
                ui.end_row();
                ui.label("Field of view");
                let mut fov = self.cam.fov_y.to_degrees();
                if ui.add(egui::Slider::new(&mut fov, 10.0..=100.0).suffix("°")).changed() {
                    self.cam.fov_y = fov.to_radians();
                }
                ui.end_row();
            });
            if ui.button("Frame mesh (F)").clicked() {
                self.frame_mesh();
            }
        });
    }
}
