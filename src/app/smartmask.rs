//! Smart masks in the Materials window: built-in and library mask setups applied to the
//! selected layer, and saving the selected layer's mask setup to the library.

use super::*;
use texforge::engine::bake::missing_bake;
use texforge::smart_mask::{self, LibraryMask, SmartMask};

/// What the smart mask section asks the app to do this frame.
pub enum MaskAction {
    Apply(SmartMask),
    ApplyFile(PathBuf),
    Delete(PathBuf),
    Save(String),
}

pub struct SmartMaskUi {
    builtin: Vec<SmartMask>,
    library: Vec<LibraryMask>,
    pub(super) loaded: bool,
    save_name: String,
}

impl Default for SmartMaskUi {
    fn default() -> Self {
        SmartMaskUi { builtin: smart_mask::builtin(), library: Vec::new(), loaded: false, save_name: String::new() }
    }
}

impl SmartMaskUi {
    /// Draws the section. Returns the action the user clicked, if any.
    pub fn section(&mut self, ui: &mut egui::Ui) -> Option<MaskAction> {
        if !self.loaded {
            self.library = smart_mask::list_library();
            self.loaded = true;
        }
        let mut action = None;
        ui.strong("Smart masks");
        ui.label(RichText::new("Click to replace the selected layer's mask generator (one undo step).").small().weak());
        ui.horizontal_wrapped(|ui| {
            for sm in &self.builtin {
                if ui.button(&sm.name).on_hover_text(&sm.description).clicked() {
                    action = Some(MaskAction::Apply(sm.clone()));
                }
            }
        });
        ui.label(RichText::new("My smart masks").strong());
        if self.library.is_empty() {
            ui.label(RichText::new("None saved yet.").weak());
        }
        for e in &self.library {
            ui.horizontal(|ui| {
                let hover = if e.description.is_empty() { e.path.display().to_string() } else { e.description.clone() };
                if ui.button(&e.name).on_hover_text(hover).clicked() {
                    action = Some(MaskAction::ApplyFile(e.path.clone()));
                }
                if ui.small_button("Delete").clicked() {
                    action = Some(MaskAction::Delete(e.path.clone()));
                }
            });
        }
        ui.horizontal(|ui| {
            ui.label("Name");
            ui.text_edit_singleline(&mut self.save_name);
            if ui.button("Save current mask as smart mask").clicked() {
                let name = if self.save_name.trim().is_empty() { "My smart mask".to_string() } else { self.save_name.clone() };
                action = Some(MaskAction::Save(name));
            }
        });
        if action.is_some() {
            self.loaded = false;
        }
        action
    }
}

impl TexForgeApp {
    pub(super) fn handle_smart_mask(&mut self, action: MaskAction) {
        self.commit_layer_edit();
        match action {
            MaskAction::ApplyFile(path) => match SmartMask::load(&path) {
                Ok(sm) => self.apply_smart_mask(&sm),
                Err(e) => self.status = format!("{e:#}"),
            },
            MaskAction::Apply(sm) => self.apply_smart_mask(&sm),
            MaskAction::Delete(path) => {
                if let Err(e) = std::fs::remove_file(&path) {
                    self.status = format!("Could not delete {}: {e}", path.display());
                }
                self.materials.masks.loaded = false;
            }
            MaskAction::Save(name) => {
                let result = match self.doc.selected_layer() {
                    Some(layer) => SmartMask::from_layer(layer, &name).map(|mut sm| {
                        sm.description = format!("Saved from '{}'", layer.name);
                        sm
                    }),
                    None => Err(anyhow::anyhow!("select a layer with a mask generator first")),
                };
                match result.and_then(|sm| sm.save_to_library().map(|p| (sm, p))) {
                    Ok((sm, path)) => {
                        self.status = format!("Saved smart mask '{}' to {}", sm.name, path.display());
                        self.materials.masks.loaded = false;
                    }
                    Err(e) => self.status = format!("Could not save smart mask: {e:#}"),
                }
            }
        }
    }

    fn apply_smart_mask(&mut self, sm: &SmartMask) {
        let Some(id) = self.doc.selected else {
            self.status = "Select a layer to apply the smart mask to".into();
            return;
        };
        let name = self.doc.layer(id).map(|l| l.name.clone()).unwrap_or_default();
        match sm.apply(&mut self.engine, &mut self.doc, id) {
            Ok(()) => {
                let status = self.engine.bake_status();
                let needs_bake = std::iter::once(&sm.generator)
                    .chain(sm.mask_stack.iter().map(|e| &e.generator))
                    .find_map(|g| missing_bake(g, &status));
                self.status = match needs_bake {
                    Some(bake) => format!("Applied '{}' to '{name}'. Bake {bake} first to see it.", sm.name),
                    None => format!("Applied '{}' to '{name}'", sm.name),
                };
            }
            Err(e) => self.status = format!("Could not apply '{}': {e:#}", sm.name),
        }
    }
}
