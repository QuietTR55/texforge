//! Preferences window (Edit → Preferences…, Ctrl+,): interface, files, painting, and the
//! keyboard shortcut editor. The values live in `TexForgeApp::prefs` and `keymap`.

use super::*;
use texforge::shortcuts::KeyCombo;

const CONFLICT: Color32 = Color32::from_rgb(230, 90, 90);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Tab {
    #[default]
    Interface,
    Files,
    Painting,
    Shortcuts,
}

#[derive(Default)]
pub(super) struct PrefsUi {
    pub open: bool,
    tab: Tab,
    /// The action whose key combination is being recorded. The next key press becomes its
    /// binding (Escape cancels). Shortcuts don't fire while this is set.
    pub capture: Option<Action>,
    /// Interface scale and theme last applied to the egui context.
    applied_look: Option<(f32, ThemeChoice)>,
}

impl TexForgeApp {
    /// Applies the interface scale and theme when they change.
    pub(super) fn apply_look(&mut self, ctx: &egui::Context) {
        let want = (self.prefs.ui_scale, self.prefs.theme);
        if self.prefs_ui.applied_look == Some(want) {
            return;
        }
        ctx.set_zoom_factor(want.0);
        ctx.set_theme(match want.1 {
            ThemeChoice::System => egui::ThemePreference::System,
            ThemeChoice::Dark => egui::ThemePreference::Dark,
            ThemeChoice::Light => egui::ThemePreference::Light,
        });
        self.prefs_ui.applied_look = Some(want);
    }

    pub(super) fn prefs_window(&mut self, ctx: &egui::Context) {
        if !self.prefs_ui.open {
            return;
        }
        let mut open = true;
        egui::Window::new("Preferences").open(&mut open).resizable(true).default_width(480.0).show(ctx, |ui| {
            ui.horizontal(|ui| {
                for (t, label) in [(Tab::Interface, "Interface"), (Tab::Files, "Files"), (Tab::Painting, "Painting"), (Tab::Shortcuts, "Shortcuts")] {
                    ui.selectable_value(&mut self.prefs_ui.tab, t, label);
                }
            });
            ui.separator();
            match self.prefs_ui.tab {
                Tab::Interface => self.prefs_interface(ui),
                Tab::Files => self.prefs_files(ui),
                Tab::Painting => self.prefs_painting(ui),
                Tab::Shortcuts => self.prefs_shortcuts(ui),
            }
        });
        if !open {
            self.prefs_ui.open = false;
            self.prefs_ui.capture = None;
        }
    }

    fn prefs_interface(&mut self, ui: &mut egui::Ui) {
        egui::Grid::new("prefs_interface").num_columns(2).spacing([12.0, 8.0]).show(ui, |ui| {
            ui.label("UI scale");
            ui.add(egui::Slider::new(&mut self.prefs.ui_scale, 0.75..=2.0).fixed_decimals(2))
                .on_hover_text("Size of the whole interface");
            ui.end_row();
            ui.label("Theme");
            let name = |t: ThemeChoice| match t {
                ThemeChoice::System => "Follow system",
                ThemeChoice::Dark => "Dark",
                ThemeChoice::Light => "Light",
            };
            egui::ComboBox::from_id_salt("prefs_theme").selected_text(name(self.prefs.theme)).show_ui(ui, |ui| {
                for t in [ThemeChoice::System, ThemeChoice::Dark, ThemeChoice::Light] {
                    ui.selectable_value(&mut self.prefs.theme, t, name(t));
                }
            });
            ui.end_row();
        });
    }

    fn prefs_files(&mut self, ui: &mut egui::Ui) {
        egui::Grid::new("prefs_files").num_columns(2).spacing([12.0, 8.0]).show(ui, |ui| {
            ui.label("Autosave every");
            ui.add(egui::Slider::new(&mut self.prefs.autosave_minutes, 0..=60).suffix(" min"))
                .on_hover_text("Unsaved work is copied to the recovery folder. 0 turns autosave off.");
            ui.end_row();
            ui.label("Recent projects");
            let resp = ui.add(egui::Slider::new(&mut self.prefs.recent_count, 1..=20));
            if resp.changed() {
                self.recent.truncate(self.prefs.recent_count);
            }
            ui.end_row();
            ui.label("Default export preset");
            egui::ComboBox::from_id_salt("prefs_export").selected_text(self.prefs.default_export.preset().label()).show_ui(ui, |ui| {
                for c in ExportChoice::ALL {
                    ui.selectable_value(&mut self.prefs.default_export, c, c.preset().label());
                }
            });
            ui.end_row();
        });
        ui.label(RichText::new("The export preset is used by New project; the normal map convention is set there too.").weak());
    }

    fn prefs_painting(&mut self, ui: &mut egui::Ui) {
        egui::Grid::new("prefs_painting").num_columns(2).spacing([12.0, 8.0]).show(ui, |ui| {
            ui.label("Texture size");
            egui::ComboBox::from_id_salt("prefs_res").selected_text(format!("{0} × {0}", self.prefs.default_resolution)).show_ui(ui, |ui| {
                for r in RESOLUTIONS {
                    ui.selectable_value(&mut self.prefs.default_resolution, r, format!("{r} × {r}"));
                }
            });
            ui.end_row();
            ui.label("Undo memory (GPU)");
            let mut mb = (self.engine.undo_budget >> 20) as u32;
            let resp = ui.add(egui::Slider::new(&mut mb, 256..=8192).logarithmic(true).suffix(" MB"));
            if resp.changed() {
                self.engine.undo_budget = (mb as u64) << 20;
            }
            if resp.drag_stopped() || resp.lost_focus() {
                self.engine.trim_history();
            }
            ui.end_row();
        });
        ui.separator();
        ui.label("Pen pressure defaults").on_hover_text("Copied into the brush at startup and for each New project");
        egui::Grid::new("prefs_pen").num_columns(2).spacing([12.0, 8.0]).show(ui, |ui| {
            ui.label("Pressure affects");
            ui.horizontal(|ui| {
                ui.checkbox(&mut self.prefs.pen_size, "Size");
                ui.checkbox(&mut self.prefs.pen_flow, "Flow");
            });
            ui.end_row();
            ui.label("Minimum");
            ui.add(egui::Slider::new(&mut self.prefs.pen_min, 0.0..=1.0).fixed_decimals(2));
            ui.end_row();
            ui.label("Curve");
            ui.add(egui::Slider::new(&mut self.prefs.pen_curve, 0.3..=3.0).logarithmic(true).fixed_decimals(2));
            ui.end_row();
        });
    }

    fn prefs_shortcuts(&mut self, ui: &mut egui::Ui) {
        // The key pressed while recording becomes the binding; Escape alone cancels.
        if let Some(action) = self.prefs_ui.capture {
            let press = ui.input(|i| {
                i.events.iter().find_map(|e| match e {
                    Event::Key { key, pressed: true, modifiers, .. } => Some((*key, *modifiers)),
                    _ => None,
                })
            });
            if let Some((key, m)) = press {
                let plain = !(m.command || m.shift || m.alt);
                if !(key == Key::Escape && plain) {
                    self.keymap.set(action, KeyCombo::from_press(key, m));
                }
                self.prefs_ui.capture = None;
            }
        }
        ui.horizontal(|ui| {
            ui.label(RichText::new("Click a binding, then press the new key. Escape cancels.").weak());
            if ui.button("Reset all").clicked() {
                self.keymap.reset_all();
                self.prefs_ui.capture = None;
            }
        });
        if !self.keymap.conflicts().is_empty() {
            ui.label(RichText::new("Red bindings are used by more than one action; both fire.").color(CONFLICT));
        }
        egui::ScrollArea::vertical().max_height(420.0).show(ui, |ui| {
            egui::Grid::new("prefs_keys").num_columns(4).spacing([12.0, 4.0]).striped(true).show(ui, |ui| {
                for a in Action::ALL {
                    let clash = self.keymap.conflicts_with(a);
                    let mut name = RichText::new(a.describe());
                    let mut shown = RichText::new(if self.prefs_ui.capture == Some(a) { "Press a key…".to_string() } else { self.keymap.label(a) });
                    if !clash.is_empty() {
                        name = name.color(CONFLICT);
                        shown = shown.color(CONFLICT);
                    }
                    ui.label(name);
                    if ui.button(shown).on_hover_text("Click, then press the new key combination").clicked() {
                        self.prefs_ui.capture = Some(a);
                    }
                    if clash.is_empty() {
                        ui.label("");
                    } else {
                        let others: Vec<&str> = clash.iter().map(|b| b.describe()).collect();
                        ui.label(RichText::new(format!("Also bound to: {}", others.join("; "))).color(CONFLICT).small());
                    }
                    if ui.add_enabled(!self.keymap.is_default(a), egui::Button::new("Reset")).clicked() {
                        self.keymap.reset(a);
                    }
                    ui.end_row();
                }
            });
        });
    }
}
