//! File > Import texture set: picks a file or folder, lists the texture sets found in it and
//! imports the chosen set as one fill layer whose channels are the set's images.

use super::*;
use std::path::{Path, PathBuf};
use texforge::smart_material::{self, SmartMaterial};
use texforge::texset_import::{self, ImportPlan, TextureSet};

#[derive(Default)]
pub struct TexsetUi {
    /// Sets found by the last pick; the chooser window is open while this is non-empty.
    sets: Vec<TextureSet>,
    /// Also save the imported layer to the smart material library.
    save_smart: bool,
}

/// Image files in a folder (not recursive), sorted by name.
fn folder_images(dir: &Path) -> Vec<PathBuf> {
    let mut files: Vec<PathBuf> = std::fs::read_dir(dir)
        .map(|rd| rd.filter_map(|e| e.ok().map(|e| e.path())).filter(|p| p.is_file() && texset_import::is_image_path(p)).collect())
        .unwrap_or_default();
    files.sort();
    files
}

impl TexForgeApp {
    /// Opens the chooser for the texture sets of a folder, or, for a picked map, the set it
    /// belongs to (other sets in the same folder are left out).
    pub(super) fn texset_pick(&mut self, folder: bool) {
        let (files, picked) = if folder {
            let Some(dir) = rfd::FileDialog::new().set_title("Folder with a texture set").pick_folder() else { return };
            (folder_images(&dir), None)
        } else {
            let Some(file) = rfd::FileDialog::new().set_title("A map of the texture set").add_filter("Image", texset_import::IMAGE_EXTENSIONS).pick_file() else {
                return;
            };
            let dir = file.parent().map(Path::to_path_buf).unwrap_or_default();
            (folder_images(&dir), Some(file))
        };
        let mut sets = texset_import::group_sets(&files);
        if let Some(file) = picked {
            let name = file.file_name();
            sets.retain(|s| s.maps.values().any(|p| p.file_name() == name));
        }
        if sets.is_empty() {
            self.status = "No texture set found (no file name matches a known map name)".into();
            return;
        }
        self.status = format!("Found {} texture set(s)", sets.len());
        self.texset.sets = sets;
    }

    /// Imports one set as a fill layer above the selected layer (one undo step).
    fn import_texture_set(&mut self, set: &TextureSet, save_smart: bool) {
        let plan: ImportPlan = texset_import::plan(set);
        let (before, sel) = self.layers_before();
        let mut layer = self.doc.new_layer(LayerKind::Fill);
        layer.name = if set.name.is_empty() { "Texture set".to_string() } else { set.name.clone() };
        if let Err(e) = self.engine.bind_texture_set(&mut layer, &plan) {
            self.status = format!("Import failed: {e:#}");
            return;
        }
        self.engine.add_layer(&layer);
        let idx = self.doc.selected.and_then(|id| self.doc.index_of(id)).map(|i| i + 1).unwrap_or(self.doc.layers.len());
        self.doc.selected = Some(layer.id);
        let mut saved = String::new();
        if save_smart {
            match SmartMaterial::from_layers(&self.engine, &layer.name, std::slice::from_ref(&layer)).and_then(|sm| smart_material::save_to_library(&sm)) {
                Ok(path) => {
                    saved = format!("; saved to {}", path.display());
                    self.materials.library_loaded = false;
                }
                Err(e) => saved = format!("; could not save smart material: {e:#}"),
            }
        }
        let name = layer.name.clone();
        self.doc.layers.insert(idx, layer);
        self.engine.record_layers_named(&self.doc, before, sel, "Import texture set");
        let notes = if plan.notes.is_empty() { String::new() } else { format!(" ({})", plan.notes.join("; ")) };
        self.status = format!("Imported '{}': {}{}{}", name, plan.used_labels().join(", "), notes, saved);
    }

    pub(super) fn texset_window(&mut self, ctx: &egui::Context) {
        if self.texset.sets.is_empty() {
            return;
        }
        let mut open = true;
        let mut close = false;
        let mut chosen: Option<usize> = None;
        let mut save_smart = self.texset.save_smart;
        egui::Window::new("Import texture set").open(&mut open).collapsible(false).resizable(true).default_width(420.0).show(ctx, |ui| {
            for (i, set) in self.texset.sets.iter().enumerate() {
                ui.push_id(i, |ui| {
                    ui.heading(if set.name.is_empty() { "(no name)" } else { set.name.as_str() });
                    for (role, path) in &set.maps {
                        let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                        ui.label(format!("{}: {}", role.label(), name));
                    }
                    let plan = texset_import::plan(set);
                    for note in &plan.notes {
                        ui.weak(note.as_str());
                    }
                    if ui.button("Import as fill layer").clicked() {
                        chosen = Some(i);
                    }
                    ui.separator();
                });
            }
            ui.checkbox(&mut save_smart, "Also save as smart material");
            if ui.button("Close").clicked() {
                close = true;
            }
        });
        self.texset.save_smart = save_smart;
        if let Some(i) = chosen {
            let set = self.texset.sets[i].clone();
            self.import_texture_set(&set, save_smart);
            self.texset.sets.clear();
        }
        if !open || close {
            self.texset.sets.clear();
        }
    }
}
