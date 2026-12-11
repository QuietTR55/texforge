//! Layer and mask commands of the layer panel: copy / paste, the layer context menu, mask
//! operations, export and import of layer content and masks, rasterize, and moving layers
//! to the top or bottom of the stack or into a new folder.

use super::*;

/// One command from the layer context menu. Applies to the layer the menu was opened on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum LayerCmd {
    Copy,
    Paste,
    Invert,
    ClearWhite,
    ClearBlack,
    MaskFromAlpha,
    BakeGenerators,
    MaskFromColorId,
    MaskEffects,
    ImportMask { alpha: bool },
    ExportMask,
    ExportContent { maps: bool },
    Rasterize,
    MoveTop,
    MoveBottom,
    NewFolder,
}

/// A context-menu pick: the layer it applies to and the command.
pub(super) type LayerPick = Option<(LayerId, LayerCmd)>;

/// One menu item: picks `cmd` for layer `id` when clicked.
fn pick_item(ui: &mut egui::Ui, pick: &mut LayerPick, id: LayerId, label: &str, cmd: LayerCmd, enabled: bool) {
    if ui.add_enabled(enabled, egui::Button::new(label)).clicked() {
        *pick = Some((id, cmd));
        ui.close();
    }
}

/// The layer context menu. Items that don't apply to the layer's kind are left out.
pub(super) fn layer_menu(ui: &mut egui::Ui, id: LayerId, kind: LayerKind, locked: bool, pick: &mut LayerPick) {
    let writable = !locked;
    pick_item(ui, pick, id, "Copy        Ctrl+C", LayerCmd::Copy, true);
    pick_item(ui, pick, id, "Paste        Ctrl+V", LayerCmd::Paste, true);
    ui.separator();
    pick_item(ui, pick, id, "Move to top", LayerCmd::MoveTop, true);
    pick_item(ui, pick, id, "Move to bottom", LayerCmd::MoveBottom, true);
    pick_item(ui, pick, id, "Move into new folder", LayerCmd::NewFolder, true);
    ui.separator();
    ui.menu_button("Mask", |ui| {
        pick_item(ui, pick, id, "Invert", LayerCmd::Invert, writable);
        pick_item(ui, pick, id, "Clear to white", LayerCmd::ClearWhite, writable);
        pick_item(ui, pick, id, "Clear to black", LayerCmd::ClearBlack, writable);
        let paint_or_fill = matches!(kind, LayerKind::Paint | LayerKind::Fill);
        pick_item(ui, pick, id, "From layer alpha", LayerCmd::MaskFromAlpha, writable && paint_or_fill);
        pick_item(ui, pick, id, "Bake generators into mask", LayerCmd::BakeGenerators, writable && kind != LayerKind::Paint);
        pick_item(ui, pick, id, "From color ID selection", LayerCmd::MaskFromColorId, writable);
        pick_item(ui, pick, id, "Mask effects…", LayerCmd::MaskEffects, writable);
        ui.separator();
        pick_item(ui, pick, id, "Import mask (luminance)…", LayerCmd::ImportMask { alpha: false }, writable);
        pick_item(ui, pick, id, "Import mask (alpha)…", LayerCmd::ImportMask { alpha: true }, writable);
        pick_item(ui, pick, id, "Export mask…", LayerCmd::ExportMask, true);
    });
    if matches!(kind, LayerKind::Paint | LayerKind::Fill) {
        ui.menu_button("Export content", |ui| {
            pick_item(ui, pick, id, "Color and alpha (PNG)…", LayerCmd::ExportContent { maps: false }, true);
            pick_item(ui, pick, id, "Color, alpha and PBR maps (PNG)…", LayerCmd::ExportContent { maps: true }, true);
        });
    }
    if kind == LayerKind::Fill {
        pick_item(ui, pick, id, "Rasterize to paint layer", LayerCmd::Rasterize, writable);
    }
}

impl TexForgeApp {
    /// Copies the selected layer (and its folder's contents) into the in-app clipboard.
    pub(super) fn copy_layer(&mut self) {
        let Some(id) = self.doc.selected else { return };
        match self.engine.copy_layers(&self.doc, id) {
            Some(clip) => {
                self.status = format!("Copied {} layer(s)", clip.layers.len());
                self.layer_clip = Some(clip);
            }
            None => self.status = "Nothing to copy".into(),
        }
    }

    /// Pastes the clipboard above the selected layer as one undo step.
    pub(super) fn paste_layer(&mut self) {
        let Some(clip) = self.layer_clip.take() else {
            self.status = "Nothing copied yet".into();
            return;
        };
        self.commit_layer_edit();
        self.engine.sync_locks(&self.doc);
        self.status = match self.engine.paste_layers(&mut self.doc, &clip) {
            Some(ids) => format!("Pasted {} layer(s)", ids.len()),
            None => "Nothing to paste".into(),
        };
        self.layer_clip = Some(clip);
    }

    /// Runs a context-menu command on layer `id`.
    pub(super) fn layer_command(&mut self, id: LayerId, cmd: LayerCmd) {
        self.doc.selected = Some(id);
        let writes = !matches!(cmd, LayerCmd::Copy | LayerCmd::Paste | LayerCmd::ExportMask | LayerCmd::MaskEffects | LayerCmd::ExportContent { .. } | LayerCmd::MoveTop | LayerCmd::MoveBottom | LayerCmd::NewFolder);
        if writes && self.doc.layer(id).is_some_and(|l| l.locked) {
            self.status = "The layer is locked".into();
            return;
        }
        match cmd {
            LayerCmd::Copy => self.copy_layer(),
            LayerCmd::Paste => self.paste_layer(),
            LayerCmd::MoveTop => self.move_layer_to_end(id, true),
            LayerCmd::MoveBottom => self.move_layer_to_end(id, false),
            LayerCmd::NewFolder => self.new_folder_around(id),
            LayerCmd::MaskEffects => self.open_mask_effects(id),
            LayerCmd::ExportMask => {
                let Some(path) = rfd::FileDialog::new().set_file_name("mask.png").add_filter("PNG", &["png"]).save_file() else { return };
                self.status = match self.engine.export_layer_mask(id, &path) {
                    Ok(()) => format!("Exported mask to {}", path.display()),
                    Err(e) => format!("Export failed: {e:#}"),
                };
            }
            LayerCmd::ExportContent { maps } => {
                let Some(path) = rfd::FileDialog::new().set_file_name("layer.png").add_filter("PNG", &["png"]).save_file() else { return };
                self.status = match self.engine.export_layer_content(id, &path, maps) {
                    Ok(files) => format!("Exported {} file(s)", files.len()),
                    Err(e) => format!("Export failed: {e:#}"),
                };
            }
            _ => {
                self.commit_layer_edit();
                self.engine.sync_locks(&self.doc);
                self.run_mask_or_convert(id, cmd);
            }
        }
    }

    /// The mask and rasterize commands, which write the layer.
    fn run_mask_or_convert(&mut self, id: LayerId, cmd: LayerCmd) {
        let ok = match cmd {
            LayerCmd::Invert => {
                self.engine.mask_op(id, None);
                true
            }
            LayerCmd::ClearWhite => {
                self.engine.mask_op(id, Some(1.0));
                true
            }
            LayerCmd::ClearBlack => {
                self.engine.mask_op(id, Some(0.0));
                true
            }
            LayerCmd::MaskFromAlpha => self.engine.mask_from_alpha(&self.doc, id),
            LayerCmd::BakeGenerators => self.engine.bake_generators(&mut self.doc, id),
            LayerCmd::MaskFromColorId => self.engine.mask_from_color_id(&self.doc, id),
            LayerCmd::ImportMask { alpha } => {
                let Some(path) = rfd::FileDialog::new().add_filter("Image", &["png", "jpg", "jpeg", "tga"]).pick_file() else {
                    return;
                };
                match self.engine.import_mask(&self.doc, id, &path, alpha) {
                    Ok(()) => {
                        self.status = format!("Imported {} as mask", path.display());
                        return;
                    }
                    Err(e) => {
                        self.status = format!("Import failed: {e:#}");
                        return;
                    }
                }
            }
            LayerCmd::Rasterize => match self.engine.rasterize_fill(&mut self.doc, id) {
                Some(_) => {
                    self.status = "Rasterized the fill into a paint layer".into();
                    return;
                }
                None => false,
            },
            _ => false,
        };
        self.status = match (cmd, ok) {
            (_, true) => "Done".into(),
            (LayerCmd::MaskFromColorId, false) => "Color ID selection needs an ID map and at least one selected color".into(),
            (LayerCmd::BakeGenerators, false) => "Nothing to bake: the layer has no generator (or is a paint layer)".into(),
            (LayerCmd::MaskFromAlpha, false) => "Mask from alpha works on paint and fill layers".into(),
            _ => "Could not apply that to this layer".into(),
        };
    }

    /// Moves layer `id` to the top (end) or bottom (start) of the stack as one undo step.
    fn move_layer_to_end(&mut self, id: LayerId, top: bool) {
        let Some(idx) = self.doc.index_of(id) else { return };
        let (before, sel) = self.layers_before();
        let layer = self.doc.layers.remove(idx);
        if top {
            self.doc.layers.push(layer);
        } else {
            self.doc.layers.insert(0, layer);
        }
        self.engine.record_layers_named(&self.doc, before, sel, "Move layer");
    }

    /// Puts layer `id` into a new folder that takes its place in the stack, inside the
    /// layer's current folder, as one undo step. The folder is selected.
    fn new_folder_around(&mut self, id: LayerId) {
        let Some(idx) = self.doc.index_of(id) else { return };
        let container = self.doc.folder_of(&self.doc.layers[idx]);
        if self.nesting_refused(container) {
            return;
        }
        let (before, sel) = self.layers_before();
        let mut folder = self.doc.new_layer(LayerKind::Folder);
        folder.parent = container;
        let fid = folder.id;
        self.engine.add_layer(&folder);
        self.doc.layers[idx].parent = Some(fid);
        self.doc.layers.insert(idx, folder);
        self.doc.selected = Some(fid);
        self.engine.record_layers_named(&self.doc, before, sel, "New folder");
    }

    /// Refuses a layer or folder placed inside `parent` when that would go deeper than
    /// `MAX_FOLDER_DEPTH` levels (a member sits one level below its folder). Sets the status.
    pub(super) fn nesting_refused(&mut self, parent: Option<LayerId>) -> bool {
        if parent.is_some_and(|p| self.doc.depth(p) + 1 >= MAX_FOLDER_DEPTH) {
            self.status = format!("Folders nest at most {MAX_FOLDER_DEPTH} levels deep");
            return true;
        }
        false
    }
}
