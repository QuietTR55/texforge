//! Viewport settings UI (environment, background, shadows, SSAO, tone mapping, camera) and
//! the camera shortcuts. Kept out of `app.rs` so the rest of the editor stays untouched.

use super::*;
use std::f32::consts::{PI, TAU};
use std::path::Path;
use texforge::display_prefs::DisplayPrefs;
use texforge::engine::{BackgroundMode, EnvPreset, ToneMap};

/// eframe storage key of the persisted display settings.
const DISPLAY_KEY: &str = "display_prefs";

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
        let pressed = self.prefs_ui.capture.is_none() && ctx.input(|i| self.keymap.matches(Action::FocusCursor, i));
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
        self.load_hdri_path(&path);
    }

    fn load_hdri_path(&mut self, path: &Path) {
        match self.engine.load_environment(path) {
            Ok(name) => {
                self.view.env = EnvPreset::Custom;
                self.hdri_path = Some(path.to_path_buf());
                self.status = format!("Environment: {name}");
            }
            Err(e) => self.status = format!("Couldn't load the environment: {e:#}"),
        }
    }

    /// A dropped `.hdr` / `.exr` becomes the environment, as "Load HDRI…" does. Returns false
    /// for other files.
    pub(super) fn drop_environment(&mut self, path: &Path) -> bool {
        let is_hdri = path.extension().and_then(|e| e.to_str()).is_some_and(|e| e.eq_ignore_ascii_case("hdr") || e.eq_ignore_ascii_case("exr"));
        if is_hdri {
            self.load_hdri_path(path);
        }
        is_hdri
    }

    /// The display settings as they are now, for eframe's storage.
    pub(super) fn save_display_prefs(&self, storage: &mut dyn eframe::Storage) {
        let prefs = DisplayPrefs::from_view(&self.view, self.hdri_path.clone());
        eframe::set_value(storage, DISPLAY_KEY, &prefs);
    }

    /// Restores the saved display settings. A custom environment that no longer loads falls
    /// back to the studio light with a status message.
    pub(super) fn restore_display_prefs(&mut self, storage: Option<&dyn eframe::Storage>) {
        let Some(prefs) = storage.and_then(|s| eframe::get_value::<DisplayPrefs>(s, DISPLAY_KEY)) else {
            return;
        };
        self.view = prefs.to_view();
        self.hdri_path = prefs.hdri_path.clone();
        if prefs.env == EnvPreset::Custom {
            let loaded = match &prefs.hdri_path {
                Some(path) => self.engine.load_environment(path).map(|_| ()).map_err(|e| format!("{e:#}")),
                None => Err("no file was saved".to_owned()),
            };
            if let Err(e) = loaded {
                self.view.env = EnvPreset::Studio;
                self.hdri_path = None;
                self.status = format!("Saved environment couldn't be loaded ({e}); using the studio light");
            }
        }
    }

    /// Advances the turntable: the environment turns at `turntable_speed` degrees per second.
    pub(super) fn tick_turntable(&mut self, ui: &egui::Ui) {
        if !self.turntable {
            return;
        }
        let dt = ui.input(|i| i.stable_dt);
        self.view.env_rotation = (self.view.env_rotation + self.turntable_speed.to_radians() * dt + PI).rem_euclid(TAU) - PI;
        ui.ctx().request_repaint();
    }

    /// Renders the viewport offscreen at `size` and saves it as a PNG.
    fn save_viewport_image(&mut self, (w, h): (u32, u32)) {
        let Some(path) = rfd::FileDialog::new()
            .set_title("Save viewport image")
            .set_file_name("viewport.png")
            .add_filter("PNG image", &["png"])
            .save_file()
        else {
            return;
        };
        let image = self.engine.render_viewport_image(&self.cam, w, h, &self.view);
        self.status = match image.save(&path) {
            Ok(()) => format!("Saved {} ({w}×{h})", path.display()),
            Err(e) => format!("Couldn't save the image: {e}"),
        };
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
            ui.menu_button("Save viewport image…", |ui| {
                let (w, h) = self.engine.viewport_size();
                let sizes = [
                    (format!("Window size ({w}×{h})"), (w, h)),
                    (format!("2× ({}×{})", w * 2, h * 2), (w * 2, h * 2)),
                    ("4K square (3840×3840)".to_owned(), (3840, 3840)),
                ];
                for (label, size) in sizes {
                    if ui.button(label).clicked() {
                        ui.close();
                        self.save_viewport_image(size);
                    }
                }
            });
            self.cams_menu(ui);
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
                    if ui.button("Browse for HDRI…").on_hover_text(".hdr, .exr or an ordinary image. Same as View > Load HDRI…").clicked() {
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
                ui.label("Emissive");
                ui.add(egui::Slider::new(&mut self.view.emissive_intensity, 0.0..=16.0)).on_hover_text(
                    "Multiplies the emissive light on the model (before tone mapping). Applies to the whole project, not one material: painted emissive is stored 0..1.",
                );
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
        ui.collapsing("Post effects", |ui| {
            egui::Grid::new("post_grid").num_columns(2).spacing([8.0, 4.0]).show(ui, |ui| {
                ui.label("Bloom");
                ui.checkbox(&mut self.view.bloom, "Glow from emissive and bright areas");
                ui.end_row();
                if self.view.bloom {
                    ui.label("Threshold");
                    ui.add(egui::Slider::new(&mut self.view.bloom_threshold, 0.0..=1.0));
                    ui.end_row();
                    ui.label("Intensity");
                    ui.add(egui::Slider::new(&mut self.view.bloom_intensity, 0.0..=2.0));
                    ui.end_row();
                    ui.label("Radius");
                    ui.add(egui::Slider::new(&mut self.view.bloom_radius, 0.25..=3.0));
                    ui.end_row();
                }
                ui.label("Vignette");
                ui.add(egui::Slider::new(&mut self.view.vignette, 0.0..=1.0).text("amount"));
                ui.end_row();
                if self.view.vignette > 0.0 {
                    ui.label("Softness");
                    ui.add(egui::Slider::new(&mut self.view.vignette_softness, 0.0..=1.0));
                    ui.end_row();
                }
                ui.label("Contrast");
                ui.add(egui::Slider::new(&mut self.view.grade_contrast, 0.0..=2.0));
                ui.end_row();
                ui.label("Saturation");
                ui.add(egui::Slider::new(&mut self.view.grade_saturation, 0.0..=2.0));
                ui.end_row();
                ui.label("Temperature");
                ui.add(egui::Slider::new(&mut self.view.grade_temperature, -1.0..=1.0));
                ui.end_row();
                ui.label("Tint");
                ui.add(egui::Slider::new(&mut self.view.grade_tint, -1.0..=1.0));
                ui.end_row();
                ui.label("");
                if ui.button("Reset post effects").clicked() {
                    let d = ViewSettings::default();
                    self.view.bloom = d.bloom;
                    self.view.bloom_threshold = d.bloom_threshold;
                    self.view.bloom_intensity = d.bloom_intensity;
                    self.view.bloom_radius = d.bloom_radius;
                    self.view.vignette = d.vignette;
                    self.view.vignette_softness = d.vignette_softness;
                    self.view.grade_contrast = d.grade_contrast;
                    self.view.grade_saturation = d.grade_saturation;
                    self.view.grade_temperature = d.grade_temperature;
                    self.view.grade_tint = d.grade_tint;
                }
                ui.end_row();
            });
        });
        ui.collapsing("Ground & turntable", |ui| {
            egui::Grid::new("ground_grid").num_columns(2).spacing([8.0, 4.0]).show(ui, |ui| {
                ui.label("Ground");
                ui.checkbox(&mut self.view.ground, "Shadow-catcher plane")
                    .on_hover_text("A plane at the mesh's lowest point that shows its shadow. Painting never hits it.");
                ui.end_row();
                if self.view.ground {
                    ui.label("Shadow opacity");
                    ui.add(egui::Slider::new(&mut self.view.ground_shadow_opacity, 0.0..=1.0));
                    ui.end_row();
                    ui.label("Grid");
                    ui.checkbox(&mut self.view.ground_grid, "Faint grid lines");
                    ui.end_row();
                }
                ui.label("Turntable");
                ui.checkbox(&mut self.turntable, "Rotate the environment").on_hover_text("Not saved between sessions");
                ui.end_row();
                if self.turntable {
                    ui.label("Speed");
                    ui.add(egui::Slider::new(&mut self.turntable_speed, -90.0..=90.0).suffix("°/s"));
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
