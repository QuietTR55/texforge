//! Editor UI (egui). All GPU work goes through `texforge::engine::Engine`.

use eframe::egui::{self, Color32, Event, Key, Pos2, RichText, Sense, Stroke, Vec2};
use eframe::egui_wgpu;
use std::path::PathBuf;
use texforge::alpha::{BrushAlpha, Rng, BUILTIN};
use texforge::camera::OrbitCamera;
use texforge::document::*;
use texforge::engine::{Dab, Engine, ViewSettings, MAX_FOLDER_DEPTH};
use texforge::export::{ExportSettings, Preset};
use texforge::prefs::{AppPrefs, ExportChoice, ThemeChoice, RESOLUTIONS};
use texforge::project::{import_map, load_project, save_project_full, ImportChannel, MeshSource};
use texforge::shortcuts::{Action, Shortcuts};
use texforge::wgpu;

mod fill;
mod geomask;
mod uvtools;
mod uvview;
mod materials;
mod smartmask;
mod history;
mod matimport;
mod thumbs;
mod export;
mod autouv;
mod layers;
mod layerops;
mod maskfx;
mod adjust2;
mod bake;
mod idmask;
mod masks;
mod viewport;
mod preferences;
mod new_project;
mod cams;
mod references;
mod robust;
mod colors;
use robust::RobustState;

/// An action that throws away the current project, held back while the user decides what
/// to do with unsaved changes.
#[derive(Clone, Debug)]
enum Discarding {
    NewDialog,
    New(MeshSource),
    Open,
    OpenPath(PathBuf),
    Quit,
}

const RECENT_KEY: &str = "recent_projects";
const UNDO_BUDGET_KEY: &str = "undo_budget_mb";
const PREFS_KEY: &str = "app_prefs";
const SHORTCUTS_KEY: &str = "shortcuts";

/// Where autosaves go: a project folder inside the app's storage directory.
fn recovery_dir() -> Option<PathBuf> {
    eframe::storage_dir("TexForge").map(|d| d.join("recovery.tfproj"))
}

/// Remembers which project an autosave belongs to, so recovery can reattach it.
#[derive(serde::Serialize, serde::Deserialize, Default)]
struct RecoveryInfo {
    project_path: Option<PathBuf>,
}

fn is_project_dir(p: &std::path::Path) -> bool {
    p.is_dir() && p.join("project.json").is_file()
}

fn is_mesh_file(p: &std::path::Path) -> bool {
    let ext = p.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
    p.is_file() && matches!(ext.as_str(), "obj" | "gltf" | "glb" | "fbx")
}


mod brush;
use brush::BrushUi;
mod pathtool;
mod decal;
use pathtool::PathUi;

pub struct TexForgeApp {
    engine: Engine,
    render_state: egui_wgpu::RenderState,
    doc: Document,
    brush: Brush,
    brush_alpha: Option<BrushAlpha>,
    /// Presets, pen pressure, stencil and clone state (`app/brush.rs`).
    bx: BrushUi,
    cu: colors::ColorUi,
    pathtool: PathUi,
    rng: Rng,
    tool: Tool,
    target: PaintTarget,
    cam: OrbitCamera,
    view: ViewSettings,
    export: ExportSettings,
    export_preset: Preset,
    /// State of the export window (template editor, saved templates).
    export_ui: export::ExportUi,
    show_export: bool,
    /// Auto unwrap window and its options.
    show_unwrap: bool,
    unwrap_opts: texforge::autouv::UnwrapOptions,
    /// Last folder exported to; the export window offers it again.
    export_dir: Option<PathBuf>,
    mesh_source: MeshSource,
    project_path: Option<PathBuf>,

    vp_tex: Option<egui::TextureId>,
    vp_generation: u64,

    painting: bool,
    /// Eyedropper armed: the next click in the viewport picks the material under it.
    picking: bool,
    /// Set-from-cursor armed: the next click in the viewport sets the symmetry center.
    pick_sym_center: bool,
    last_pointer: Option<Pos2>,
    /// Where the last stroke ended (viewport pixels) and the camera it was painted with, for
    /// Shift+click straight lines.
    last_stroke_end: Option<(Pos2, OrbitCamera)>,
    /// Lazy mouse: the brush trails the cursor by this many points (0 = off).
    lazy_radius: f32,
    /// Lazy mouse: where the brush is, in points.
    lazy_pos: Option<Pos2>,
    next_dab_in: f32,
    pending_dabs: Vec<Dab>,
    /// Layer stack and selection from before a property edit that is still in progress
    /// (a slider drag, typing a name). It becomes one undo step once the edit ends.
    layer_edit: Option<(Vec<Layer>, Option<LayerId>)>,
    /// Focus the layer name field on the next frame (after a double-click on a layer).
    focus_layer_name: bool,
    /// Layer being dragged in the layer list, by its index in `doc.layers`.
    dragging_layer: Option<usize>,
    /// Layers copied with Ctrl+C, kept across New / Open (`app/layerops.rs`).
    layer_clip: Option<texforge::engine::layerops::LayerClipboard>,

    status: String,
    gpu_name: String,
    show_help: bool,

    /// `engine.revision` when the project was last saved, opened or created.
    saved_revision: u64,
    /// Waiting on the unsaved-changes dialog.
    confirm: Option<Discarding>,
    /// Set once the user agreed to quit, so the next close request goes through.
    allow_close: bool,
    window_title: String,
    /// `engine.revision` at the last autosave, and when it happened.
    autosaved: (u64, std::time::Instant),
    /// An autosave from a session that didn't close cleanly, waiting for the user's choice.
    recovery_offer: Option<PathBuf>,
    /// Another editor holds the session lock: this window doesn't autosave or clear recovery.
    other_instance: Option<u32>,
    /// When the session lock's heartbeat was last refreshed.
    heartbeat_at: std::time::Instant,
    robust: RobustState,
    /// Most recent first.
    recent: Vec<PathBuf>,
    fill: fill::FillUi,
    /// Geometry mask section and picker.
    geo: geomask::GeomUi,
    /// UV inspection toggles (seams, island hover).
    uvt: uvtools::UvToolsUi,
    /// The 2D texture view and the view layout.
    uv: uvview::UvPanel,
    /// The decal tool: image, placement and apply (`app/decal.rs`).
    decal: decal::DecalUi,
    /// Material browser window and its state.
    materials: materials::MaterialsUi,
    /// The History window (undo steps by name).
    history_ui: history::HistoryUi,
    mask_fx_ui: maskfx::MaskFxUi,
    /// Texture set import chooser.
    texset: matimport::TexsetUi,
    /// Layer thumbnails registered with egui.
    thumb_tex: layers::ThumbTextures,
    bake_ui: bake::BakeUi,
    /// The file behind the custom environment (persisted with the display settings).
    hdri_path: Option<PathBuf>,
    /// Preferences and the keyboard shortcut map (persisted).
    prefs: AppPrefs,
    keymap: Shortcuts,
    prefs_ui: preferences::PrefsUi,
    /// The New project dialog, while it is open.
    new_dialog: Option<new_project::NewDraft>,
    /// Turntable: the environment turns at `turntable_speed` degrees per second (not persisted).
    turntable: bool,
    turntable_speed: f32,
    /// Camera bookmarks, camera moves and the turntable and beauty windows (`app/cams.rs`).
    cams: cams::CamState,
    /// Reference image window (`app/references.rs`).
    refs: references::RefState,
    /// The "Add color from mesh" toggle of the color selection generator (`app/idmask.rs`).
    id_pick: bool,
}

impl TexForgeApp {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Result<Self, Box<dyn std::error::Error + Send + Sync>> {
        let rs = cc.wgpu_render_state.clone().ok_or("TexForge needs the wgpu renderer")?;
        let info = rs.adapter.get_info();
        let mesh_source = MeshSource::Builtin("cube".into());
        let mesh = mesh_source.load()?;
        let prefs: AppPrefs = cc.storage.and_then(|s| eframe::get_value::<AppPrefs>(s, PREFS_KEY)).unwrap_or_default().sanitized();
        let keymap: Shortcuts = cc.storage.and_then(|s| eframe::get_value(s, SHORTCUTS_KEY)).unwrap_or_default();
        let engine = Engine::new(rs.device.clone(), rs.queue.clone(), mesh, prefs.default_resolution);
        let robust = RobustState::install(&rs.device);
        // Last session's markers: an unclean exit or a panic makes the autosave worth offering.
        let prev = eframe::storage_dir("TexForge").map(|d| texforge::robust::begin_session(&d)).unwrap_or_default();
        let mut style = (*cc.egui_ctx.global_style()).clone();
        style.spacing.slider_width = 150.0;
        cc.egui_ctx.set_global_style(style);
        let mut app = TexForgeApp {
            engine,
            render_state: rs,
            doc: Document::default(),
            brush: Brush::default(),
            brush_alpha: None,
            bx: BrushUi::new(),
            cu: Default::default(),
            pathtool: PathUi::default(),
            rng: Rng(0x2545_F491_4F6C_DD1D),
            tool: Tool::Paint,
            target: PaintTarget::Content,
            cam: OrbitCamera::default(),
            view: ViewSettings::default(),
            export: texforge::export_template::load_last_settings().unwrap_or_default(),
            export_preset: Preset::AllMaps,
            export_ui: Default::default(),
            show_export: false,
            show_unwrap: false,
            unwrap_opts: Default::default(),
            export_dir: None,
            mesh_source,
            project_path: None,
            vp_tex: None,
            vp_generation: 0,
            painting: false,
            picking: false,
            pick_sym_center: false,
            last_pointer: None,
            last_stroke_end: None,
            lazy_radius: 0.0,
            lazy_pos: None,
            next_dab_in: 0.0,
            pending_dabs: Vec::new(),
            layer_edit: None,
            focus_layer_name: false,
            dragging_layer: None,
            layer_clip: None,
            status: "Ready. Left-drag to paint · Right-drag orbit · Middle-drag pan · Scroll zoom".into(),
            gpu_name: format!("{} ({:?})", info.name, info.backend),
            show_help: false,
            saved_revision: 0,
            confirm: None,
            allow_close: false,
            window_title: String::new(),
            autosaved: (0, std::time::Instant::now()),
            other_instance: prev.other_instance,
            heartbeat_at: std::time::Instant::now(),
            recovery_offer: recovery_dir()
                .filter(|d| is_project_dir(d))
                .filter(|_| texforge::robust::should_offer_recovery(true, prev.unclean_exit, prev.panic_message.is_some())),
            robust,
            recent: cc.storage.and_then(|s| eframe::get_value(s, RECENT_KEY)).unwrap_or_default(),
            fill: Default::default(),
            geo: Default::default(),
            uvt: Default::default(),
            uv: Default::default(),
            decal: Default::default(),
            materials: Default::default(),
            history_ui: Default::default(),
            mask_fx_ui: Default::default(),
            texset: Default::default(),
            thumb_tex: Default::default(),
            bake_ui: bake::BakeUi::default(),
            hdri_path: None,
            turntable: false,
            turntable_speed: 20.0,
            cams: Default::default(),
            refs: Default::default(),
            id_pick: false,
            prefs,
            keymap,
            prefs_ui: Default::default(),
            new_dialog: None,
        };
        app.prefs.apply_pen_defaults(&mut app.brush);
        if let Some(mb) = cc.storage.and_then(|s| eframe::get_value::<u64>(s, UNDO_BUDGET_KEY)) {
            app.engine.undo_budget = mb << 20;
        }
        app.restore_display_prefs(cc.storage);
        app.default_layers();
        app.mark_saved();
        if let Some(note) = prev.other_instance_note() {
            app.status = note;
        }
        Ok(app)
    }

    fn default_layers(&mut self) {
        let mut base = self.doc.new_layer(LayerKind::Fill);
        base.name = "Base material".into();
        base.fill = Material { color: [0.5, 0.5, 0.5], roughness: 0.55, metallic: 0.0, height: 0.5, enabled: [true, true, true, false], ..Default::default() };
        self.engine.add_layer(&base);
        self.doc.layers.push(base);
        let paint = self.doc.new_layer(LayerKind::Paint);
        self.engine.add_layer(&paint);
        self.doc.selected = Some(paint.id);
        self.doc.layers.push(paint);
    }

    // ------------------------------------------------------------------------------------
    // Actions

    fn is_dirty(&self) -> bool {
        self.engine.revision != self.saved_revision
            || self.cams.meta_dirty
            || self.layer_edit.as_ref().is_some_and(|(b, _)| *b != self.doc.layers)
    }

    fn mark_saved(&mut self) {
        self.saved_revision = self.engine.revision;
        self.cams.meta_dirty = false;
    }

    /// Runs `action` now if nothing would be lost, otherwise asks first.
    fn request(&mut self, action: Discarding) {
        self.commit_layer_edit();
        if self.is_dirty() {
            self.confirm = Some(action);
        } else {
            self.run_discarding(action);
        }
    }

    fn run_discarding(&mut self, action: Discarding) {
        match action {
            Discarding::NewDialog => self.new_dialog = Some(new_project::NewDraft::from_prefs(&self.prefs)),
            Discarding::New(src) => {
                self.new_project(src);
            }
            Discarding::Open => {
                if let Some(dir) = rfd::FileDialog::new().set_title("Open a .tfproj folder").pick_folder() {
                    self.open_project(dir);
                }
            }
            Discarding::OpenPath(dir) => self.open_project(dir),
            Discarding::Quit => self.allow_close = true,
        }
    }

    fn confirm_window(&mut self, ctx: &egui::Context) {
        let Some(action) = self.confirm.clone() else { return };
        let mut choice = None;
        egui::Modal::new(egui::Id::unique("unsaved")).show(ctx, |ui| {
            ui.set_max_width(340.0);
            ui.heading("Unsaved changes");
            ui.add_space(4.0);
            ui.label("The current project has changes that haven't been saved.");
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                if ui.button("Save").clicked() {
                    choice = Some(1);
                }
                if ui.button("Discard").clicked() {
                    choice = Some(2);
                }
                if ui.button("Cancel").clicked() || ui.input(|i| i.key_pressed(Key::Escape)) {
                    choice = Some(0);
                }
            });
        });
        match choice {
            Some(1) => {
                self.confirm = None;
                self.save(false);
                if !self.is_dirty() {
                    self.finish_discarding(ctx, action);
                }
            }
            Some(2) => {
                self.confirm = None;
                self.finish_discarding(ctx, action);
            }
            Some(_) => self.confirm = None,
            None => {}
        }
    }

    fn finish_discarding(&mut self, ctx: &egui::Context, action: Discarding) {
        let quit = matches!(action, Discarding::Quit);
        self.run_discarding(action);
        if quit {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
    }

    /// Turns a finished property edit into an undo step. Call before anything else that
    /// touches the history, so steps stay in the order they happened.
    fn commit_layer_edit(&mut self) {
        if let Some((before, selected)) = self.layer_edit.take() {
            if before != self.doc.layers {
                self.engine.record_layers_named(&self.doc, before, selected, "Layer properties");
            }
        }
    }

    /// The layer stack as it is now, to pass to `record_layers` after a change.
    fn layers_before(&mut self) -> (Vec<Layer>, Option<LayerId>) {
        self.commit_layer_edit();
        (self.doc.layers.clone(), self.doc.selected)
    }

    fn add_layer(&mut self, kind: LayerKind) {
        let (before, sel) = self.layers_before();
        let mut layer = self.doc.new_layer(kind);
        // A new layer goes into the selected folder, or the selected layer's folder.
        layer.parent = match self.doc.selected_layer() {
            Some(l) if l.kind == LayerKind::Folder => Some(l.id),
            Some(l) => self.doc.folder_of(l),
            None => None,
        };
        if self.nesting_refused(layer.parent) {
            return;
        }
        self.engine.add_layer(&layer);
        let idx = self.doc.selected.and_then(|id| self.doc.index_of(id)).map(|i| i + 1).unwrap_or(self.doc.layers.len());
        self.doc.selected = Some(layer.id);
        self.doc.layers.insert(idx, layer);
        self.engine.record_layers_named(&self.doc, before, sel, "Add layer");
    }

    /// Adds a paint layer holding an image file in one channel.
    fn import_layer(&mut self, channel: ImportChannel) {
        let Some(path) = rfd::FileDialog::new()
            .set_title(format!("Import {} map", channel.label().to_lowercase()))
            .add_filter("Image", &["png", "jpg", "jpeg", "tga"])
            .pick_file()
        else {
            return;
        };
        let px = match import_map(&path, channel, self.engine.res) {
            Ok(px) => px,
            Err(e) => {
                self.status = format!("Import failed: {e:#}");
                return;
            }
        };
        let (before, sel) = self.layers_before();
        let mut layer = self.doc.new_layer(LayerKind::Paint);
        layer.name = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or(layer.name);
        self.engine.add_layer(&layer);
        self.engine.write_layer(layer.id, &px);
        let idx = self.doc.selected.and_then(|id| self.doc.index_of(id)).map(|i| i + 1).unwrap_or(self.doc.layers.len());
        self.doc.selected = Some(layer.id);
        self.doc.layers.insert(idx, layer);
        self.engine.record_layers_named(&self.doc, before, sel, "Import map");
        self.status = format!("Imported {} as {}", path.display(), channel.label().to_lowercase());
    }

    fn duplicate_layer(&mut self) {
        let Some(src) = self.doc.selected_layer().cloned() else { return };
        let (before, sel) = self.layers_before();
        let id = self.doc.next_id;
        self.doc.next_id += 1;
        let copy = Layer { id, name: format!("{} copy", src.name), ..src.clone() };
        self.engine.duplicate_layer(src.id, &copy);
        let idx = self.doc.index_of(src.id).unwrap() + 1;
        self.doc.layers.insert(idx, copy);
        self.doc.selected = Some(id);
        self.engine.record_layers_named(&self.doc, before, sel, "Duplicate layer");
    }

    fn delete_layer(&mut self) {
        let Some(id) = self.doc.selected else { return };
        let Some(idx) = self.doc.index_of(id) else { return };
        if self.doc.layers[idx].locked {
            self.status = "The layer is locked".into();
            return;
        }
        let (before, sel) = self.layers_before();
        self.doc.layers.remove(idx);
        // Direct members of a deleted folder move out to the top level (nested folders keep
        // their own members).
        for l in self.doc.layers.iter_mut().filter(|l| l.parent == Some(id)) {
            l.parent = None;
        }
        self.doc.selected = self.doc.layers.get(idx.saturating_sub(1)).or(self.doc.layers.first()).map(|l| l.id);
        // The GPU layer moves into the undo step rather than being freed.
        self.engine.record_layers_named(&self.doc, before, sel, "Delete layer");
    }

    fn move_layer(&mut self, up: bool) {
        let Some(idx) = self.doc.selected.and_then(|id| self.doc.index_of(id)) else { return };
        let j = if up { idx + 1 } else { idx.wrapping_sub(1) };
        if j < self.doc.layers.len() {
            let (before, sel) = self.layers_before();
            self.doc.layers.swap(idx, j);
            self.engine.record_layers_named(&self.doc, before, sel, "Move layer");
        }
    }

    fn undo(&mut self) {
        self.commit_layer_edit();
        self.status = if self.engine.undo(&mut self.doc) { "Undo" } else { "Nothing to undo" }.into();
    }

    fn redo(&mut self) {
        self.commit_layer_edit();
        self.status = if self.engine.redo(&mut self.doc) { "Redo" } else { "Nothing to redo" }.into();
    }

    /// Replaces the project with a fresh one on `source`. Returns false if the mesh didn't load.
    fn new_project(&mut self, source: MeshSource) -> bool {
        match source.load() {
            Ok(mesh) => {
                self.autosave_before_risky();
                self.status = format!("New project on '{}' ({} triangles)", mesh.name, mesh.triangle_count());
                self.layer_edit = None;
                self.engine.clear_all_layers();
                self.engine.set_mesh(mesh);
                self.doc = Document::default();
                self.default_layers();
                self.cams.bookmarks.clear();
                self.clear_references();
                self.mesh_source = source;
                self.project_path = None;
                self.cam = OrbitCamera::default();
                self.mark_saved();
                true
            }
            Err(e) => {
                self.status = format!("Could not load mesh: {e:#}");
                false
            }
        }
    }

    fn replace_mesh(&mut self, path: PathBuf) {
        let src = MeshSource::File(path);
        match src.load() {
            Ok(mesh) => {
                self.status = format!("Mesh replaced with '{}', layers kept", mesh.name);
                self.engine.set_mesh(mesh);
                self.mesh_source = src;
            }
            Err(e) => self.status = format!("Could not load mesh: {e:#}"),
        }
    }

    fn pick_mesh() -> Option<PathBuf> {
        rfd::FileDialog::new().add_filter("Mesh", &["obj", "gltf", "glb", "fbx"]).pick_file()
    }

    fn save(&mut self, save_as: bool) {
        self.commit_layer_edit();
        let path = match (&self.project_path, save_as) {
            (Some(p), false) => Some(p.clone()),
            _ => rfd::FileDialog::new()
                .set_title("Choose a folder for the project")
                .pick_folder()
                .map(|d| d.join(format!("{}.tfproj", self.engine.mesh.name.replace(' ', "_")))),
        };
        let Some(path) = path else { return };
        let (cameras, references) = (self.cams.bookmarks.clone(), self.reference_paths());
        match save_project_full(&path, &self.engine, &self.doc, &self.mesh_source, Some(&self.export), &cameras, &references) {
            Ok(()) => {
                self.status = format!("Saved {}", path.display());
                self.remember_recent(&path);
                // Single-file meshes were copied into the project: use that copy from now on.
                if let MeshSource::File(p) = &self.mesh_source {
                    let ext = p.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
                    let copy = path.join(format!("mesh.{ext}"));
                    if copy.is_file() {
                        self.mesh_source = MeshSource::File(copy);
                    }
                }
                self.project_path = Some(path);
                self.mark_saved();
            }
            Err(e) => self.status = format!("Save failed: {e:#}"),
        }
    }

    fn remember_recent(&mut self, dir: &std::path::Path) {
        let dir = std::fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf());
        if recovery_dir().and_then(|r| std::fs::canonicalize(r).ok()).is_some_and(|r| r == dir) {
            return;
        }
        self.recent.retain(|p| *p != dir);
        self.recent.insert(0, dir);
        self.recent.truncate(self.prefs.recent_count.max(1));
    }

    /// Copies unsaved work to the recovery folder every few minutes, between strokes.
    fn autosave(&mut self) {
        if self.painting || self.layer_edit.is_some() || self.recovery_offer.is_some() {
            return;
        }
        let minutes = self.prefs.autosave_minutes;
        if minutes == 0 {
            return;
        }
        let rev = self.engine.revision;
        if rev == self.autosaved.0 || self.autosaved.1.elapsed() < std::time::Duration::from_secs(60 * minutes as u64) {
            return;
        }
        self.write_autosave();
    }

    /// Writes the autosave now (see `autosave` for when it runs).
    fn write_autosave(&mut self) {
        self.autosaved = (self.engine.revision, std::time::Instant::now());
        // Another live editor owns recovery.tfproj; writing it would overwrite its autosave.
        if self.other_instance.is_some() {
            return;
        }
        let Some(dir) = recovery_dir() else { return };
        if !self.is_dirty() {
            return;
        }
        // Write a fresh copy next to the old one, then swap: the mesh may live in the old
        // copy (after a recovery), and a crash mid-save must not lose both.
        let tmp = dir.with_extension("tmp");
        let _ = std::fs::remove_dir_all(&tmp);
        let info = RecoveryInfo { project_path: self.project_path.clone() };
        let (cameras, references) = (self.cams.bookmarks.clone(), self.reference_paths());
        let res = save_project_full(&tmp, &self.engine, &self.doc, &self.mesh_source, Some(&self.export), &cameras, &references)
            .and_then(|_| Ok(std::fs::write(tmp.join("recovery.json"), serde_json::to_string(&info)?)?))
            .and_then(|_| {
                let _ = std::fs::remove_dir_all(&dir);
                Ok(std::fs::rename(&tmp, &dir)?)
            });
        match res {
            Ok(()) => log::info!("autosaved to {}", dir.display()),
            Err(e) => self.status = format!("Autosave failed: {e:#}"),
        }
    }

    /// Nothing unsaved is left, so an autosave would only be stale.
    fn clear_recovery() {
        if let Some(dir) = recovery_dir() {
            let _ = std::fs::remove_dir_all(dir);
        }
    }

    fn recovery_window(&mut self, ctx: &egui::Context) {
        let Some(dir) = self.recovery_offer.clone() else { return };
        let mut choice = None;
        egui::Modal::new(egui::Id::unique("recovery")).show(ctx, |ui| {
            ui.set_max_width(380.0);
            ui.heading("Recover unsaved work?");
            ui.add_space(4.0);
            ui.label("TexForge didn't close cleanly last time. An autosave of the unsaved project was found.");
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                if ui.button("Recover").clicked() {
                    choice = Some(true);
                }
                if ui.button("Discard").clicked() {
                    choice = Some(false);
                }
            });
        });
        match choice {
            Some(true) => {
                self.recovery_offer = None;
                let info: RecoveryInfo = std::fs::read_to_string(dir.join("recovery.json"))
                    .ok()
                    .and_then(|s| serde_json::from_str(&s).ok())
                    .unwrap_or_default();
                self.open_project(dir);
                // It's the original project, with changes not yet saved to it.
                self.project_path = info.project_path;
                self.saved_revision = self.engine.revision.wrapping_sub(1);
                self.status = "Recovered the autosave. Save to keep it.".into();
            }
            Some(false) => {
                self.recovery_offer = None;
                Self::clear_recovery();
            }
            None => {}
        }
    }

    fn open_project(&mut self, dir: PathBuf) {
        match load_project(&dir) {
            Ok(p) => {
                self.layer_edit = None;
                self.engine.clear_all_layers();
                for e in p.install_images(&mut self.engine) {
                    log::warn!("project image: {e}");
                }
                self.engine.set_resolution(p.resolution);
                self.engine.set_mesh(p.mesh);
                self.engine.set_baked(&p.bakes);
                self.engine.set_id_data(&p.id);
                if let Some((n, data, settings)) = p.hp_bake {
                    self.engine.hp.settings = settings;
                    self.engine.set_baked_normal(n, data);
                }
                if !p.bakes.is_empty() {
                    self.bake_ui.settings = self.engine.bake_settings();
                }
                for l in &p.doc.layers {
                    self.engine.add_layer(l);
                    if let Some(px) = p.pixels.get(&l.id) {
                        self.engine.write_layer(l.id, px);
                    }
                }
                self.doc = p.doc;
                self.mesh_source = p.mesh_source;
                self.cams.bookmarks = p.cameras;
                self.set_pending_references(p.references);
                if let Some(e) = p.export {
                    self.export = e;
                    self.export_ui.sync_preset(&mut self.export_preset, &self.export);
                }
                self.status = format!("Opened {}", dir.display());
                self.remember_recent(&dir);
                self.project_path = Some(dir);
                self.cam = OrbitCamera::default();
                self.mark_saved();
            }
            Err(e) => {
                self.status = format!("Open failed: {e:#}");
                self.recent.retain(|p| *p != dir);
            }
        }
    }

    fn set_resolution(&mut self, r: u32) {
        self.commit_layer_edit();
        // A larger texture that exceeds the GPU memory budget needs confirmation first.
        if r > self.engine.res {
            let est = self.engine.gpu_memory_estimate_at(r);
            if est > texforge::robust::DEFAULT_GPU_BUDGET {
                self.robust.mem_confirm = Some((r, est));
                return;
            }
        }
        self.apply_resolution(r);
    }

    fn apply_resolution(&mut self, r: u32) {
        self.commit_layer_edit();
        self.autosave_before_risky();
        self.engine.set_resolution(r);
        self.status = format!("Texture resolution {r}×{r}");
    }

    // ------------------------------------------------------------------------------------
    // Input

    fn shortcuts(&mut self, ctx: &egui::Context) {
        if ctx.egui_wants_keyboard_input() || self.prefs_ui.capture.is_some() {
            return;
        }
        // Actions that hold a key are handled in their own input code; these are presses.
        let (undo, redo, redo_alt, save, export, new, open, prefs) = ctx.input_mut(|i| {
            let k = &self.keymap;
            (
                k.consume(Action::Undo, i),
                k.consume(Action::Redo, i),
                k.consume(Action::RedoAlt, i),
                k.consume(Action::SaveProject, i),
                k.consume(Action::Export, i),
                k.consume(Action::NewProject, i),
                k.consume(Action::OpenProject, i),
                k.consume(Action::Preferences, i),
            )
        });
        if redo || redo_alt {
            self.redo();
        } else if undo {
            self.undo();
        }
        if save {
            self.save(false);
        }
        if export {
            self.show_export = true;
        }
        if new {
            self.request(Discarding::NewDialog);
        }
        if open {
            self.request(Discarding::Open);
        }
        if prefs {
            self.prefs_ui.open = true;
        }
        let fired: Vec<Action> = ctx.input(|i| Action::ALL.into_iter().filter(|a| self.keymap.matches(*a, i)).collect());
        for a in fired {
            match a {
                Action::BrushSmaller => self.brush.radius = (self.brush.radius / 1.15).max(1.0),
                Action::BrushLarger => self.brush.radius = (self.brush.radius * 1.15).min(600.0),
                Action::ToolPaint => {
                    self.tool = Tool::Paint;
                    self.picking = false;
                }
                Action::ToolClone => {
                    self.tool = Tool::Clone;
                    self.picking = false;
                }
                Action::Eyedropper => self.picking = !self.picking,
                Action::ToolErase => self.tool = Tool::Erase,
                Action::ToolSmudge => {
                    self.tool = Tool::Smudge;
                    self.picking = false;
                }
                Action::ToolBlur => {
                    self.tool = Tool::Blur;
                    self.picking = false;
                }
                Action::PathTool => {
                    self.tool = Tool::Path;
                    self.picking = false;
                }
                Action::DecalTool => {
                    self.tool = Tool::Decal;
                    self.picking = false;
                }
                Action::ToggleMask => {
                    self.target = match self.target {
                        PaintTarget::Content => PaintTarget::Mask,
                        PaintTarget::Mask => PaintTarget::Content,
                    };
                }
                Action::FrameMesh | Action::FrameHome => self.frame_mesh(),
                Action::Ortho => self.toggle_ortho(),
                Action::Wireframe => self.view.wireframe = !self.view.wireframe,
                Action::AxisFront => self.cam.axis_view(0, false),
                Action::AxisRight => self.cam.axis_view(1, false),
                Action::AxisTop => self.cam.axis_view(2, false),
                Action::AxisBack => self.cam.axis_view(0, true),
                Action::AxisLeft => self.cam.axis_view(1, true),
                Action::AxisBottom => self.cam.axis_view(2, true),
                Action::Help => self.show_help = !self.show_help,
                Action::History => self.history_ui.open = !self.history_ui.open,
                Action::CopyLayer => self.copy_layer(),
                Action::PasteLayer => self.paste_layer(),
                Action::NewPaintLayer => self.add_layer(LayerKind::Paint),
                Action::NewFillLayer => self.add_layer(LayerKind::Fill),
                Action::DuplicateLayer => self.duplicate_layer(),
                Action::DeleteLayer => self.delete_layer(),
                Action::MergeDown => self.merge_selected_down(),
                Action::Flatten => self.flatten_stack(),
                Action::GeoIsolate => self.geo_isolate(),
                Action::GeoUnhide => self.geo_unhide(),
                Action::SaveProjectAs => self.save(true),
                _ if a.bookmark_slot().is_some() => self.recall_bookmark(a.bookmark_slot().unwrap_or(0), ctx),
                // Handled elsewhere: fill mode and blur/erase input, stencil and pan (held),
                // focus on cursor (viewport), layouts (2D view).
                _ => {}
            }
        }
    }

    /// Eyedropper: copies the material under a viewport pixel into the brush. Only values
    /// change; which channels the brush paints stays as it was.
    fn pick_material(&mut self, p: Pos2, width: f32, height: f32) {
        self.picking = false;
        let (origin, dir) = self.cam.ray(p.x, p.y, width, height);
        let Some(hit) = self.engine.mesh.raycast(origin, dir) else {
            self.status = "Nothing to pick there".into();
            return;
        };
        if self.engine.composite_dirty {
            self.engine.composite(&self.doc);
        }
        let (color, rough, metal, height) = self.engine.sample_material(hit.uv);
        let (emissive, opacity) = self.engine.sample_material_ext(hit.uv);
        let m = &mut self.brush.material;
        m.color = color.map(|c| c.clamp(0.0, 1.0));
        m.roughness = rough.clamp(0.0, 1.0);
        m.metallic = metal.clamp(0.0, 1.0);
        m.height = height.clamp(0.0, 1.0);
        m.emissive = emissive.map(|c| c.clamp(0.0, 1.0));
        m.opacity = opacity.clamp(0.0, 1.0);
        self.status = format!(
            "Picked color #{:02X}{:02X}{:02X}, roughness {rough:.2}, metallic {metal:.2}",
            (m.color[0] * 255.0).round() as u8,
            (m.color[1] * 255.0).round() as u8,
            (m.color[2] * 255.0).round() as u8,
        );
    }

    fn queue_dabs_to(&mut self, p: Pos2, ppp: f32) {
        let radius = self.brush.radius * ppp;
        let pressure = self.pen_pressure();
        match self.last_pointer {
            None => {
                self.next_dab_in = self.push_dab(p, radius, Vec2::X, pressure);
            }
            Some(from) => {
                let d = p - from;
                let len = d.length();
                if len > 0.0 {
                    let dir = d / len;
                    let from_pressure = self.last_pen_pressure();
                    let mut t = self.next_dab_in;
                    while t <= len {
                        let pr = from_pressure + (pressure - from_pressure) * (t / len);
                        t += self.push_dab(from + dir * t, radius, dir, pr);
                    }
                    self.next_dab_in = t - len;
                }
            }
        }
        self.set_last_pen_pressure(pressure);
        self.last_pointer = Some(p);
    }

    /// Queues one dab, with the brush's rotation, jitter, scatter and pen pressure applied.
    /// Returns the distance to the next dab, which follows the dab's own (jittered) size.
    fn push_dab(&mut self, p: Pos2, radius: f32, dir: Vec2, pressure: f32) -> f32 {
        let (dab, step) = self.brush.make_dab(&mut self.rng, [p.x, p.y], radius, [dir.x, dir.y], pressure);
        self.pending_dabs.push(dab);
        step
    }

    fn set_brush_alpha(&mut self, alpha: Option<BrushAlpha>) {
        self.engine.set_brush_alpha(alpha.as_ref());
        self.brush_alpha = alpha;
    }

    fn alpha_editor(&mut self, ui: &mut egui::Ui) {
        let current = self.brush_alpha.as_ref().map(|a| a.name.clone()).unwrap_or_else(|| "Round (none)".into());
        let mut pick: Option<Option<BrushAlpha>> = None;
        let mut picked_path = None;
        egui::ComboBox::from_id_salt("alpha").selected_text(current).show_ui(ui, |ui| {
            if ui.selectable_label(self.brush_alpha.is_none(), "Round (none)").clicked() {
                pick = Some(None);
            }
            for name in BUILTIN {
                let on = self.brush_alpha.as_ref().is_some_and(|a| a.name == name);
                if ui.selectable_label(on, name).clicked() {
                    pick = Some(BrushAlpha::builtin(name));
                }
            }
            ui.separator();
            if ui.button("Load image…").clicked() {
                if let Some(path) = rfd::FileDialog::new().add_filter("Image", &["png", "jpg", "jpeg", "tga"]).pick_file() {
                    match BrushAlpha::load(&path) {
                        Ok(a) => {
                            pick = Some(Some(a));
                            picked_path = Some(path);
                        }
                        Err(e) => self.status = format!("Could not load alpha: {e:#}"),
                    }
                }
            }
        });
        if let Some(a) = pick {
            self.bx.alpha_path = picked_path;
            self.set_brush_alpha(a);
        }
    }

    // ------------------------------------------------------------------------------------
    // Panels

    fn menu_bar(&mut self, ui: &mut egui::Ui) {
        egui::MenuBar::new().ui(ui, |ui| {
            ui.menu_button("File", |ui| {
                if ui.button(format!("New project…        {}", self.keymap.label(Action::NewProject))).clicked() {
                    self.request(Discarding::NewDialog);
                    ui.close();
                }
                if ui.button("Replace mesh (keep layers)…").clicked() {
                    if let Some(p) = Self::pick_mesh() {
                        self.replace_mesh(p);
                    }
                    ui.close();
                }
                if ui.button("Auto unwrap UVs…").on_hover_text("Generate new UVs for the current mesh").clicked() {
                    self.show_unwrap = true;
                    ui.close();
                }
                if ui.add_enabled(matches!(self.mesh_source, MeshSource::File(_)), egui::Button::new("Reload mesh from disk")).clicked() {
                    self.reload_mesh();
                    ui.close();
                }
                ui.separator();
                if ui.button("Import texture set (file)…").on_hover_text("Pick one map; its set is imported").clicked() {
                    self.texset_pick(false);
                    ui.close();
                }
                if ui.button("Import texture set (folder)…").clicked() {
                    self.texset_pick(true);
                    ui.close();
                }
                ui.separator();
                if ui.button(format!("Open project…        {}", self.keymap.label(Action::OpenProject))).clicked() {
                    self.request(Discarding::Open);
                    ui.close();
                }
                ui.add_enabled_ui(!self.recent.is_empty(), |ui| {
                    ui.menu_button("Open recent", |ui| {
                        let mut pick = None;
                        for p in &self.recent {
                            let name = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                            if ui.button(name).on_hover_text(p.display().to_string()).clicked() {
                                pick = Some(p.clone());
                            }
                        }
                        ui.separator();
                        if ui.button("Clear list").clicked() {
                            self.recent.clear();
                            ui.close();
                        }
                        if let Some(p) = pick {
                            self.request(Discarding::OpenPath(p));
                            ui.close();
                        }
                    });
                });
                if ui.button(format!("Save project        {}", self.keymap.label(Action::SaveProject))).clicked() {
                    self.save(false);
                    ui.close();
                }
                if ui.button(format!("Save project as…    {}", self.keymap.label(Action::SaveProjectAs))).clicked() {
                    self.save(true);
                    ui.close();
                }
                ui.separator();
                if ui.button(format!("Export textures…    {}", self.keymap.label(Action::Export))).clicked() {
                    self.show_export = true;
                    ui.close();
                }
                if ui.button("Export model as glTF…").clicked() {
                    self.export_gltf();
                    ui.close();
                }
            });
            ui.menu_button("Edit", |ui| {
                let (u, r) = self.engine.undo_len();
                if ui.add_enabled(u > 0, egui::Button::new(format!("Undo   {}", self.keymap.label(Action::Undo)))).clicked() {
                    self.undo();
                    ui.close();
                }
                if ui.add_enabled(r > 0, egui::Button::new(format!("Redo   {}", self.keymap.label(Action::Redo)))).clicked() {
                    self.redo();
                    ui.close();
                }
                if ui.button(format!("History   {}", self.keymap.label(Action::History))).clicked() {
                    self.history_ui.open = !self.history_ui.open;
                    ui.close();
                }
                ui.separator();
                if ui.button(format!("Preferences…   {}", self.keymap.label(Action::Preferences))).clicked() {
                    self.prefs_ui.open = true;
                    ui.close();
                }
            });
            ui.menu_button("Texture", |ui| {
                ui.label("Resolution (resamples layers)");
                for r in RESOLUTIONS {
                    if ui.radio(self.engine.res == r, format!("{r} × {r}")).clicked() {
                        self.set_resolution(r);
                        ui.close();
                    }
                }
                ui.separator();
                if ui.button("Bake mesh maps…").clicked() {
                    self.bake_ui.show = true;
                    ui.close();
                }
            });
            if ui.button("Materials").on_hover_text("Material presets and smart materials").clicked() {
                self.materials.open = !self.materials.open;
            }
            self.view_menu(ui);
            ui.menu_button("Help", |ui| {
                self.help_robust_items(ui);
                ui.separator();
                if ui.button(format!("Controls   {}", self.keymap.label(Action::Help))).clicked() {
                    self.show_help = true;
                    ui.close();
                }
            });
            ui.separator();
            ui.label("View:");
            egui::ComboBox::from_id_salt("viewmode").selected_text(self.view.mode.label()).show_ui(ui, |ui| {
                for m in ViewMode::ALL {
                    // Vertex colors only show for a mesh that has them.
                    let enabled = m != ViewMode::VertexColor || self.engine.mesh.has_colors();
                    ui.add_enabled_ui(enabled, |ui| ui.selectable_value(&mut self.view.mode, m, m.label()))
                        .response
                        .on_disabled_hover_text("The mesh has no vertex colors");
                }
            });
            egui::ComboBox::from_id_salt("opacitymode").selected_text(format!("Opacity: {}", self.view.opacity_mode.label())).show_ui(ui, |ui| {
                for m in texforge::engine::OpacityMode::ALL {
                    ui.selectable_value(&mut self.view.opacity_mode, m, m.label());
                }
            }).response.on_hover_text("How the opacity channel shows on the mesh: Cutout drops texels below half opacity, Blend alpha-blends, Ignore disables it");
            self.layout_switcher(ui);
        });
    }

    fn material_editor(ui: &mut egui::Ui, m: &mut Material, id: &str) -> bool {
        let before = *m;
        egui::Grid::new(id).num_columns(3).spacing([6.0, 4.0]).show(ui, |ui| {
            ui.checkbox(&mut m.enabled[0], "");
            ui.label("Color");
            let mut c = m.color.map(|v| (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u8);
            if ui.color_edit_button_srgb(&mut c).changed() {
                m.color = c.map(|v| v as f32 / 255.0);
            }
            ui.end_row();
            ui.checkbox(&mut m.enabled[1], "");
            ui.label("Roughness");
            ui.add(egui::Slider::new(&mut m.roughness, 0.0..=1.0));
            ui.end_row();
            ui.checkbox(&mut m.enabled[2], "");
            ui.label("Metallic");
            ui.add(egui::Slider::new(&mut m.metallic, 0.0..=1.0));
            ui.end_row();
            ui.checkbox(&mut m.enabled[3], "");
            ui.label("Height");
            ui.add(egui::Slider::new(&mut m.height, 0.0..=1.0)).on_hover_text("0.5 = flat, above raises, below carves");
            ui.end_row();
            ui.checkbox(&mut m.enabled_ext[0], "");
            ui.label("Emissive");
            ui.color_edit_button_rgb(&mut m.emissive).on_hover_text("Light the surface emits (added after shading; export clamps to 0..1)");
            ui.end_row();
            ui.checkbox(&mut m.enabled_ext[1], "");
            ui.label("Opacity");
            ui.add(egui::Slider::new(&mut m.opacity, 0.0..=1.0)).on_hover_text("Coverage: 1 opaque, 0 cut out (see the viewport's Opacity mode)");
            ui.end_row();
        });
        ui.collapsing("Presets", |ui| {
            ui.horizontal_wrapped(|ui| {
                for p in PRESETS {
                    let swatch = Color32::from_rgb(
                        (p.color[0] * 255.0) as u8,
                        (p.color[1] * 255.0) as u8,
                        (p.color[2] * 255.0) as u8,
                    );
                    let resp = ui.add(egui::Button::new(format!("     {}", p.name)));
                    let r = egui::Rect::from_min_size(resp.rect.left_center() + Vec2::new(6.0, -6.0), Vec2::splat(12.0));
                    ui.painter().rect_filled(r, 2.0, swatch);
                    if resp.clicked() {
                        m.color = p.color;
                        m.roughness = p.roughness;
                        m.metallic = p.metallic;
                        m.enabled[0] = true;
                        m.enabled[1] = true;
                        m.enabled[2] = true;
                    }
                }
            });
        });
        *m != before
    }

    fn brush_panel(&mut self, ui: &mut egui::Ui) {
        ui.heading("Brush");
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            ui.selectable_value(&mut self.tool, Tool::Paint, "Paint (B)");
            ui.selectable_value(&mut self.tool, Tool::Erase, "Erase (E)");
            ui.selectable_value(&mut self.tool, Tool::Clone, "Clone (C)")
                .on_hover_text("Ctrl+click sets the source, then paint to copy the layer's content from it");
            ui.selectable_value(&mut self.tool, Tool::Smudge, "Smudge (U)")
                .on_hover_text("Drags the layer's existing content along the stroke");
            ui.selectable_value(&mut self.tool, Tool::Blur, "Blur (J)")
                .on_hover_text("Softens the layer's existing content under the stroke");
            ui.selectable_value(&mut self.tool, Tool::Path, "Path (P)")
                .on_hover_text("Click points on the model or in the UV view, then Enter paints a smooth stroke along them");
            ui.selectable_value(&mut self.tool, Tool::Decal, "Decal (K)")
                .on_hover_text("Place an image over the 3D view and project it once");
            ui.toggle_value(&mut self.picking, "Eyedropper (I)")
                .on_hover_text("Click the model to copy its color, roughness and metallic into the brush");
        });
        match self.tool {
            Tool::Smudge => {
                ui.horizontal(|ui| {
                    ui.label("Smudge strength");
                    ui.add(egui::Slider::new(&mut self.brush.smudge_strength, 0.0..=1.0));
                });
            }
            Tool::Blur => {
                ui.horizontal(|ui| {
                    ui.label("Blur radius");
                    ui.add(egui::Slider::new(&mut self.brush.blur_radius, 0.5..=40.0)).on_hover_text("In texels at 1024 px; scales with the resolution");
                });
            }
            Tool::Path => self.path_panel(ui),
            Tool::Decal => self.decal_panel(ui),
            _ => {}
        }
        self.fill_panel(ui);
        self.geomask_panel(ui);
        self.preset_picker(ui);
        let is_fill = self.doc.selected_layer().is_some_and(Layer::is_mask_only);
        ui.horizontal(|ui| {
            ui.label("Target:");
            if is_fill {
                ui.label(RichText::new("Mask (fill and adjustment layers only have a mask)").weak());
            } else {
                ui.selectable_value(&mut self.target, PaintTarget::Content, "Content");
                ui.selectable_value(&mut self.target, PaintTarget::Mask, "Mask (M)");
            }
        });
        ui.add_space(6.0);
        egui::Grid::new("brush_grid").num_columns(2).spacing([8.0, 4.0]).show(ui, |ui| {
            ui.label("Size");
            ui.add(egui::Slider::new(&mut self.brush.radius, 1.0..=600.0).logarithmic(true).suffix(" px"));
            ui.end_row();
            ui.label("Hardness");
            ui.add(egui::Slider::new(&mut self.brush.hardness, 0.0..=1.0));
            ui.end_row();
            ui.label("Flow");
            ui.add(egui::Slider::new(&mut self.brush.flow, 0.01..=1.0));
            ui.end_row();
            ui.label("Opacity");
            ui.add(egui::Slider::new(&mut self.brush.opacity, 0.0..=1.0));
            ui.end_row();
            ui.label("Spacing");
            ui.add(egui::Slider::new(&mut self.brush.spacing, 0.02..=1.0));
            ui.end_row();
            ui.label("Angle fade");
            ui.add(egui::Slider::new(&mut self.brush.angle_fade, 0.0..=1.0))
                .on_hover_text("Fades paint on surfaces turned away from the camera");
            ui.end_row();
            ui.label("Alpha");
            self.alpha_editor(ui);
            ui.end_row();
            ui.label("Rotation");
            ui.horizontal(|ui| {
                ui.add(egui::Slider::new(&mut self.brush.angle, -180.0..=180.0).suffix("°"));
                ui.checkbox(&mut self.brush.follow_stroke, "Follow").on_hover_text("Turn the alpha along the stroke");
            });
            ui.end_row();
            ui.label("Angle jitter");
            ui.add(egui::Slider::new(&mut self.brush.angle_jitter, 0.0..=1.0));
            ui.end_row();
            ui.label("Size jitter");
            ui.add(egui::Slider::new(&mut self.brush.size_jitter, 0.0..=1.0));
            ui.end_row();
            ui.label("Scatter");
            ui.add(egui::Slider::new(&mut self.brush.scatter, 0.0..=2.0)).on_hover_text("Random offset per dab, in brush radii");
            ui.end_row();
            ui.label("Lazy mouse");
            ui.add(egui::Slider::new(&mut self.lazy_radius, 0.0..=200.0).suffix(" px"))
                .on_hover_text("The brush trails the cursor on a string of this length, for smooth lines");
            ui.end_row();
            ui.label("Symmetry");
            ui.horizontal(|ui| {
                for (i, axis) in ["X", "Y", "Z"].iter().enumerate() {
                    ui.toggle_value(&mut self.brush.symmetry[i], *axis)
                        .on_hover_text(format!("Mirror strokes across the {axis} symmetry plane"));
                }
            });
            ui.end_row();
        });
        self.brush_extras_ui(ui);
        ui.separator();
        if is_fill || self.target == PaintTarget::Mask {
            ui.label(RichText::new("Painting the layer mask: Paint reveals, Erase hides.").weak());
        } else {
            ui.label("Channels");
            Self::material_editor(ui, &mut self.brush.material, "brush_mat");
            self.color_ui(ui);
        }
    }

    fn layers_panel(&mut self, ui: &mut egui::Ui) {
        ui.heading("Layers");
        ui.horizontal_wrapped(|ui| {
            if ui.button("+ Paint").clicked() {
                self.add_layer(LayerKind::Paint);
            }
            if ui.button("+ Fill").clicked() {
                self.add_layer(LayerKind::Fill);
            }
            if ui.button("+ Adjust").on_hover_text("Adjust the layers below: hue, saturation, brightness, contrast…").clicked() {
                self.add_layer(LayerKind::Adjustment);
            }
            ui.menu_button("Import", |ui| {
                for c in ImportChannel::ALL {
                    if ui.button(format!("{} map…", c.label())).clicked() {
                        self.import_layer(c);
                        ui.close();
                    }
                }
            })
            .response
            .on_hover_text("New paint layer from an image file");
            if ui.button("Duplicate").clicked() {
                self.duplicate_layer();
            }
            if ui.button("Delete").clicked() {
                self.delete_layer();
            }
            if ui.button("Up").on_hover_text("Move layer up").clicked() {
                self.move_layer(true);
            }
            if ui.button("Down").on_hover_text("Move layer down").clicked() {
                self.move_layer(false);
            }
        });
        self.stack_buttons(ui);
        self.refresh_thumbnails();
        ui.add_space(4.0);
        let mut before = self.doc.layers.clone();
        let mut collapse = None;
        let selected_before = self.doc.selected;
        let mut mask_action = None;
        let mut layer_pick: layerops::LayerPick = None;
        let mut solo = None;
        let mut drop_at = None;
        egui::Frame::group(ui.style()).show(ui, |ui| {
            egui::ScrollArea::vertical().id_salt("layer_list").max_height(260.0).show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                // Row rects top to bottom, with each row's index in `doc.layers`, to work out
                // where a dragged layer lands.
                let mut rows: Vec<(usize, egui::Rect)> = Vec::new();
                for i in self.doc.display_order() {
                    let selected = self.doc.selected == Some(self.doc.layers[i].id);
                    let row = ui.horizontal(|ui| {
                        let depth = self.doc.depth(self.doc.layers[i].id);
                        let thumbs = self.thumb_tex.get(&self.doc.layers[i].id).copied();
                        // Locked through a folder above it (its own lock is off).
                        let inherited = !self.doc.layers[i].locked
                            && self.doc.ancestors(self.doc.layers[i].id).iter().any(|a| self.doc.layer(*a).is_some_and(|f| f.locked));
                        let l = &mut self.doc.layers[i];
                        let eye = ui.checkbox(&mut l.visible, "").on_hover_text("Visible (Alt+click: solo)");
                        if eye.clicked() && ui.input(|inp| inp.modifiers.alt) {
                            l.visible = !l.visible; // undo the plain toggle; solo decides
                            solo = Some(i);
                        }
                        Self::layer_row_prefix(ui, l, depth, thumbs, i, inherited, &mut collapse);
                        let tag = match l.kind {
                            LayerKind::Paint if l.anchor => "paint · anchor",
                            LayerKind::Paint => "paint",
                            LayerKind::Fill if l.generator.mode != MaskGenerator::None || !l.mask_stack.is_empty() => "fill · gen",
                            LayerKind::Fill => "fill",
                            LayerKind::Adjustment if l.generator.mode != MaskGenerator::None || !l.mask_stack.is_empty() => "adjust · gen",
                            LayerKind::Adjustment => "adjust",
                            LayerKind::Filter => "filter",
                            LayerKind::Folder => "folder",
                        };
                        let name = ui
                            .add(egui::Button::selectable(selected, l.name.as_str()).sense(Sense::click_and_drag()))
                            .on_hover_text("Click to select · double-click to rename · drag to reorder");
                        if name.clicked() || name.drag_started() {
                            self.doc.selected = Some(l.id);
                        }
                        if name.double_clicked() {
                            self.focus_layer_name = true;
                        }
                        if name.drag_started() {
                            self.dragging_layer = Some(i);
                        }
                        let (lid, lkind, llocked) = (l.id, l.kind, l.locked);
                        name.context_menu(|ui| layerops::layer_menu(ui, lid, lkind, llocked, &mut layer_pick));
                        ui.label(RichText::new(tag).small().weak());
                    });
                    rows.push((i, row.response.rect));
                }
                if let Some(from) = self.dragging_layer {
                    let pointer = ui.input(|inp| inp.pointer.interact_pos());
                    // Insertion slot = number of rows (from the top) whose center is above the
                    // pointer; the list is drawn top layer first.
                    if let Some(p) = pointer {
                        let slot = rows.iter().filter(|(_, r)| r.center().y < p.y).count();
                        let y = match rows.get(slot) {
                            Some((_, r)) => r.top() - 1.0,
                            None => rows.last().map(|(_, r)| r.bottom() + 1.0).unwrap_or(p.y),
                        };
                        let x = ui.min_rect().x_range();
                        ui.painter().hline(x, y, Stroke::new(2.0, ui.visuals().selection.bg_fill));
                        if ui.input(|inp| inp.pointer.any_released()) {
                            // Insert above the row the line sits over, in bottom-to-top order;
                            // the layer joins that row's folder (a line above a folder's
                            // first member is inside the folder).
                            let to = rows.get(slot).map(|(i, _)| i + 1).unwrap_or(0);
                            let parent = rows.get(slot).and_then(|(i, _)| self.doc.folder_of(&self.doc.layers[*i]));
                            drop_at = Some((from, to, parent));
                        }
                    }
                    if !ui.input(|inp| inp.pointer.any_down()) {
                        self.dragging_layer = None;
                    }
                }
            });
        });
        if let Some(i) = solo {
            let others_hidden = self.doc.layers.iter().enumerate().all(|(j, l)| j == i || !l.visible);
            for (j, l) in self.doc.layers.iter_mut().enumerate() {
                l.visible = j == i || others_hidden;
            }
        }
        if let Some(i) = collapse {
            // Not an undoable edit, so keep it out of the change that `before` detects.
            self.doc.layers[i].collapsed ^= true;
            before[i].collapsed ^= true;
        }
        if let Some((from, to, parent)) = drop_at {
            self.dragging_layer = None;
            // `to` is an insertion point in the list before removal.
            let to = if to > from { to - 1 } else { to };
            if from < self.doc.layers.len() && to < self.doc.layers.len() {
                let moved = self.doc.layers[from].id;
                // A folder can't go into itself or into one of its own folders.
                let inside_itself = parent.is_some_and(|p| p == moved || self.doc.is_descendant(p, moved));
                if inside_itself {
                    self.status = "A folder can't be moved into itself".into();
                } else if self.nesting_refused(parent) {
                    // The status says why.
                } else {
                    let mut layer = self.doc.layers.remove(from);
                    layer.parent = parent;
                    self.doc.layers.insert(to, layer);
                }
            }
        }

        let folders = self.doc.selected.map(|id| Self::folder_list(&self.doc, id)).unwrap_or_default();
        let bake_status = self.engine.bake_status();
        let anchors = self.doc.selected.map(|id| masks::anchor_choices(&self.doc, id)).unwrap_or_default();
        if let Some(id) = self.doc.selected {
            if let Some(layer) = self.doc.layer_mut(id) {
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    ui.label("Name");
                    let r = ui.text_edit_singleline(&mut layer.name);
                    if std::mem::take(&mut self.focus_layer_name) {
                        r.request_focus();
                    }
                });
                egui::Grid::new("layer_props").num_columns(2).spacing([8.0, 4.0]).show(ui, |ui| {
                    ui.label("Opacity");
                    ui.add(egui::Slider::new(&mut layer.opacity, 0.0..=1.0));
                    ui.end_row();
                    if !matches!(layer.kind, LayerKind::Adjustment | LayerKind::Filter) {
                        ui.label("Color blend");
                        egui::ComboBox::from_id_salt("blend").selected_text(layer.blend.label()).show_ui(ui, |ui| {
                            for (i, group) in BlendMode::GROUPS.iter().enumerate() {
                                if i > 0 {
                                    ui.separator();
                                }
                                for &b in group.iter() {
                                    ui.selectable_value(&mut layer.blend, b, b.label());
                                }
                            }
                        });
                        ui.end_row();
                    }
                });
                if matches!(layer.kind, LayerKind::Paint | LayerKind::Fill | LayerKind::Folder) {
                    ui.horizontal(|ui| {
                        ui.label("Channels");
                        let cb = &mut layer.channel_blend;
                        for (salt, name, mode) in [("ch_rough", "Rough", &mut cb.rough), ("ch_metal", "Metal", &mut cb.metal)] {
                            ui.label(name);
                            egui::ComboBox::from_id_salt(salt).selected_text(mode.label()).show_ui(ui, |ui| {
                                for m in ScalarBlend::ALL {
                                    ui.selectable_value(mode, m, m.label());
                                }
                            });
                        }
                        // Height: the combo shows the effective mode; picking one replaces the
                        // old "Add to layers below" flag.
                        let mut h = layer.height_blend();
                        ui.label("Height");
                        egui::ComboBox::from_id_salt("ch_height").selected_text(h.label()).show_ui(ui, |ui| {
                            for m in ScalarBlend::ALL {
                                ui.selectable_value(&mut h, m, m.label());
                            }
                        });
                        if h != layer.height_blend() {
                            layer.channel_blend.height = h;
                            layer.height_add = false;
                        }
                        let mut nb = layer.channel_blend.normal;
                        ui.label("Normal");
                        egui::ComboBox::from_id_salt("ch_normal").selected_text(nb.label()).show_ui(ui, |ui| {
                            for m in NormalBlend::ALL {
                                ui.selectable_value(&mut nb, m, m.label());
                            }
                        });
                        layer.channel_blend.normal = nb;
                    });
                }
                Self::stack_props(ui, layer, &folders);
                if layer.kind == LayerKind::Paint {
                    ui.checkbox(&mut layer.anchor, "Anchor").on_hover_text(
                        "Other layers can reuse this layer's painted content through an Anchor mask generator. Keep the referencing layer above this one.",
                    );
                }
                if layer.kind == LayerKind::Adjustment {
                    ui.separator();
                    ui.label("Adjust layers below");
                    let a = &mut layer.adjust;
                    egui::Grid::new("adjust_grid").num_columns(2).spacing([8.0, 4.0]).show(ui, |ui| {
                        ui.label("Hue");
                        ui.add(egui::Slider::new(&mut a.hue, -0.5..=0.5));
                        ui.end_row();
                        ui.label("Saturation");
                        ui.add(egui::Slider::new(&mut a.saturation, 0.0..=2.0));
                        ui.end_row();
                        ui.label("Brightness");
                        ui.add(egui::Slider::new(&mut a.brightness, 0.0..=2.0));
                        ui.end_row();
                        ui.label("Contrast");
                        ui.add(egui::Slider::new(&mut a.contrast, 0.0..=2.0));
                        ui.end_row();
                        ui.label("Roughness");
                        ui.add(egui::Slider::new(&mut a.roughness, -1.0..=1.0));
                        ui.end_row();
                        ui.label("Metallic");
                        ui.add(egui::Slider::new(&mut a.metallic, -1.0..=1.0));
                        ui.end_row();
                    });
                    ui.add_space(4.0);
                    ui.label(RichText::new("Levels").strong());
                    egui::Grid::new("levels_grid").num_columns(2).spacing([8.0, 4.0]).show(ui, |ui| {
                        ui.label("Target");
                        egui::ComboBox::from_id_salt("levels_target").selected_text(a.levels_target.label()).show_ui(ui, |ui| {
                            for t in LevelsTarget::ALL {
                                ui.selectable_value(&mut a.levels_target, t, t.label());
                            }
                        });
                        ui.end_row();
                        ui.label("Input black");
                        ui.add(egui::Slider::new(&mut a.levels_in[0], 0.0..=1.0));
                        ui.end_row();
                        ui.label("Input white");
                        ui.add(egui::Slider::new(&mut a.levels_in[1], 0.0..=1.0));
                        ui.end_row();
                        ui.label("Gamma");
                        ui.add(egui::Slider::new(&mut a.levels_gamma, 0.1..=10.0).logarithmic(true));
                        ui.end_row();
                        ui.label("Output black");
                        ui.add(egui::Slider::new(&mut a.levels_out[0], 0.0..=1.0));
                        ui.end_row();
                        ui.label("Output white");
                        ui.add(egui::Slider::new(&mut a.levels_out[1], 0.0..=1.0));
                        ui.end_row();
                    });
                    ui.add_space(4.0);
                    Self::adjust_more_ui(ui, a);
                    ui.add_space(4.0);
                    if ui.button("Reset").clicked() {
                        *a = Adjustments::default();
                    }
                }
                if layer.is_mask_only() {
                    if layer.kind == LayerKind::Fill {
                        ui.separator();
                        ui.label("Fill");
                        Self::material_editor(ui, &mut layer.fill, "fill_mat");
                        Self::sources_editor(ui, &mut self.engine, &mut self.status, &mut layer.sources, layer.fill.enabled_all());
                        if ui.button("Copy to brush").on_hover_text("Copy this fill and its sources into the brush").clicked() {
                            self.brush.material = layer.fill;
                            self.brush.sources = layer.sources;
                            self.status = format!("Brush paints '{}' material", layer.name);
                        }
                    }
                    ui.separator();
                    ui.label("Mask generator");
                    let lead = texforge::anchor_rules::leading_anchor(layer);
                    let primary = texforge::anchor_rules::AnchorCtx { slot: texforge::anchor_rules::AnchorSlot::Primary, lead };
                    if masks::generator_editor(ui, "gen", &mut layer.generator, &mut layer.world, &bake_status, &anchors, primary) {
                        self.bake_ui.show = true;
                    }
                    ui.separator();
                    if masks::effects_editor(ui, &mut layer.mask_stack, &bake_status, &anchors, lead) {
                        self.bake_ui.show = true;
                    }
                    if layer.generator.mode == MaskGenerator::ColorSelect {
                        ui.separator();
                        if idmask::color_select_editor(ui, &mut layer.color_select, &mut self.id_pick, self.engine.id_source()) {
                            self.bake_ui.show = true;
                        }
                    }
                }
                ui.separator();
                ui.horizontal(|ui| {
                    ui.label("Mask:");
                    if ui.button("White").clicked() {
                        mask_action = Some((id, Some(1.0)));
                    }
                    if ui.button("Black").clicked() {
                        mask_action = Some((id, Some(0.0)));
                    }
                    if ui.button("Invert").clicked() {
                        mask_action = Some((id, None));
                    }
                });
            }
        }
        if before != self.doc.layers {
            self.engine.composite_dirty = true;
            if self.layer_edit.is_none() {
                self.layer_edit = Some((before, selected_before));
            }
        }
        if let Some((id, cmd)) = layer_pick {
            self.layer_command(id, cmd);
        }
        if let Some((id, value)) = mask_action {
            self.commit_layer_edit();
            self.engine.sync_locks(&self.doc);
            self.engine.mask_op(id, value);
        }

        ui.add_space(8.0);
        ui.collapsing("Display", |ui| {
            egui::Grid::new("display").num_columns(2).spacing([8.0, 4.0]).show(ui, |ui| {
                ui.label("Height → normal");
                ui.add(egui::Slider::new(&mut self.view.normal_strength, 0.0..=4.0));
                ui.end_row();
                ui.label("Wireframe");
                ui.checkbox(&mut self.view.wireframe, "Show mesh edges (W)");
                ui.end_row();
            });
            self.bookmarks_ui(ui);
            self.uv_display_ui(ui);
            self.viewport_settings_ui(ui);
        });
    }

    fn viewport(&mut self, ui: &mut egui::Ui) {
        let rect = ui.available_rect_before_wrap();
        self.tick_turntable(ui);
        let resp = ui.allocate_rect(rect, Sense::click_and_drag());
        let ctx = ui.ctx().clone();
        let ppp = ctx.pixels_per_point();
        let (px_w, px_h) = ((rect.width() * ppp).round() as u32, (rect.height() * ppp).round() as u32);

        // Pen pressure, and the stencil (S held: it takes over painting and orbiting)
        self.read_pen_pressure(&ctx);
        let stencil_edit = self.stencil_input(&resp, rect, &ctx, false);

        // Camera
        let (alt, scroll, pointer) = ctx.input(|i| (i.modifiers.alt, i.smooth_scroll_delta.y, i.pointer.clone()));
        let delta = pointer.delta();
        if resp.hovered() && scroll != 0.0 {
            self.cam.zoom(scroll);
        }
        if !stencil_edit && (resp.dragged_by(egui::PointerButton::Secondary) || (alt && resp.dragged_by(egui::PointerButton::Primary))) {
            self.cam.orbit(delta.x, delta.y);
        }
        if resp.dragged_by(egui::PointerButton::Middle) {
            self.cam.pan(delta.x, delta.y, rect.height());
        }

        self.engine.set_geometry_mask(&self.doc.geometry_mask);
        // Painting
        let to_px = |p: Pos2| Pos2::new((p.x - rect.min.x) * ppp, (p.y - rect.min.y) * ppp);
        let hover_pos = pointer.hover_pos().filter(|p| rect.contains(*p));
        let shift = ctx.input(|i| i.modifiers.shift);
        self.focus_cursor_key(&ctx, hover_pos.map(to_px), px_w as f32, px_h as f32);
        let press_pos = hover_pos.filter(|_| !self.painting && !alt && !stencil_edit && pointer.primary_pressed() && resp.hovered());
        let id_picking = self.id_pick_input(&ctx, &resp, rect, hover_pos, (px_w, px_h));
        self.uv_island_hover_3d(hover_pos.map(to_px).map(|p| [p.x, p.y]), (px_w, px_h));
        let geo_active = id_picking || self.geo_input(&ctx, &resp, rect, hover_pos, (px_w, px_h));
        let fill_active = geo_active || self.fill_input(&ctx, &resp, rect, hover_pos, (px_w, px_h));
        let decal_active = !fill_active && self.decal_input(&ctx, &resp, hover_pos, (px_w, px_h), ppp);
        let path_mode = self.tool == Tool::Path && !stencil_edit && !geo_active;
        if path_mode {
            let hover_px = hover_pos.map(to_px).map(|p| [p.x, p.y]);
            self.path_viewport_input(&resp, &pointer, hover_px, alt, [px_w as f32, px_h as f32], ppp);
        }
        let press_pos = press_pos.filter(|_| !fill_active && !path_mode && !decal_active);
        let press_pos = self.clone_source_click(press_pos, ctx.input(|i| i.modifiers.command), rect, ppp);
        if let (true, Some(p)) = (self.pick_sym_center, press_pos) {
            self.pick_symmetry_center(to_px(p), px_w as f32, px_h as f32);
        } else if let (true, Some(p)) = (self.picking, press_pos) {
            self.pick_material(to_px(p), px_w as f32, px_h as f32);
        } else if let Some(press_pos) = press_pos {
            if let Some(id) = self.doc.selected {
                let is_fill = self.doc.layer(id).is_some_and(Layer::is_mask_only);
                let target = if is_fill { PaintTarget::Mask } else { self.target };
                self.commit_layer_edit();
                self.engine.sync_locks(&self.doc);
                if self.engine.is_locked(id) {
                    self.status = "The layer is locked".into();
                } else if self.start_stroke_ok(to_px(press_pos), target)
                    && self.engine.begin_stroke_named(id, target, self.tool.stroke_name())
                {
                    self.painting = true;
                    self.last_pointer = None;
                    self.lazy_pos = Some(press_pos);
                    // Shift+click draws a straight line from where the last stroke ended,
                    // as long as the view hasn't moved since.
                    if let Some((end, _)) = self.last_stroke_end.filter(|(_, c)| shift && *c == self.cam) {
                        self.queue_dabs_to(end, ppp);
                    }
                    self.queue_dabs_to(to_px(press_pos), ppp);
                }
            } else {
                self.status = "Select or add a layer first".into();
            }
        } else if self.painting {
            if let Some(p) = pointer.latest_pos() {
                let brush_pos = match self.lazy_pos {
                    Some(lp) if self.lazy_radius > 0.0 => {
                        let d = p - lp;
                        let len = d.length();
                        let np = if len > self.lazy_radius { lp + d * ((len - self.lazy_radius) / len) } else { lp };
                        self.lazy_pos = Some(np);
                        np
                    }
                    _ => p,
                };
                self.queue_dabs_to(to_px(brush_pos), ppp);
            }
            if !pointer.primary_down() {
                self.painting = false;
                self.last_stroke_end = self.last_pointer.map(|p| (p, self.cam));
            }
        }
        self.sync_stencil(ppp);
        if self.path_take_request(false) {
            self.path_paint_3d([px_w as f32, px_h as f32], ppp);
        }
        if !self.pending_dabs.is_empty() {
            let dabs = std::mem::take(&mut self.pending_dabs);
            self.engine.stroke_dabs(&dabs, &self.brush, self.tool);
        }
        if !self.painting && self.engine.is_stroking() && !self.engine.is_uv_stroke() {
            self.engine.end_stroke();
            self.note_painted_color();
        }

        // Render
        if self.engine.composite_dirty {
            self.engine.composite(&self.doc);
        }
        self.engine.render_viewport(&self.cam, px_w, px_h, &self.view);
        self.fill_draw_highlight();
        self.geo_draw_highlight();
        self.uv_tools_draw_3d();
        if self.engine.viewport_generation != self.vp_generation {
            let view = self.engine.viewport_view().unwrap();
            let mut r = self.render_state.renderer.write();
            match self.vp_tex {
                None => {
                    self.vp_tex = Some(r.register_native_texture(&self.render_state.device, view, wgpu::FilterMode::Linear))
                }
                Some(id) => r.update_egui_texture_from_wgpu_texture(&self.render_state.device, view, wgpu::FilterMode::Linear, id),
            }
            self.vp_generation = self.engine.viewport_generation;
        }
        let painter = ui.painter_at(rect);
        if let Some(id) = self.vp_tex {
            painter.image(id, rect, egui::Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)), Color32::WHITE);
        }

        self.fill_overlay(&painter);
        self.decal_overlay(&painter, rect, ppp);
        self.stencil_overlay(&painter, rect, false);
        self.symmetry_overlay(&painter, rect);
        if self.tool == Tool::Path {
            self.path_overlay_3d(&painter, rect, ppp, [px_w as f32, px_h as f32]);
        }
        if self.tool == Tool::Clone {
            self.clone_overlay(&painter, rect, ppp, hover_pos);
        }

        // Brush cursor
        if let (true, Some(lp), Some(p)) = (self.painting && self.lazy_radius > 0.0, self.lazy_pos, hover_pos) {
            painter.line_segment([lp, p], Stroke::new(1.0, Color32::from_white_alpha(90)));
        }
        let brush_pos = if fill_active {
            None
        } else if self.painting && self.lazy_radius > 0.0 {
            self.lazy_pos
        } else {
            hover_pos
        };
        if let Some(p) = brush_pos {
            if self.picking || self.pick_sym_center {
                painter.circle_stroke(p, 6.0, Stroke::new(1.5, Color32::WHITE));
                painter.circle_stroke(p, 7.5, Stroke::new(1.0, Color32::BLACK));
                ctx.set_cursor_icon(egui::CursorIcon::Crosshair);
            } else if !resp.dragged_by(egui::PointerButton::Secondary) {
                let col = match self.tool {
                    Tool::Paint => Color32::from_white_alpha(200),
                    Tool::Erase => Color32::from_rgb(255, 120, 120),
                    Tool::Clone => Color32::from_rgb(120, 200, 255),
                    Tool::Smudge => Color32::from_rgb(160, 255, 160),
                    Tool::Blur => Color32::from_rgb(255, 220, 120),
                    Tool::Path => Color32::from_rgb(255, 160, 255),
                    Tool::Decal => Color32::from_rgb(255, 200, 120),
                };
                painter.circle_stroke(p, self.brush.radius, Stroke::new(1.2, col));
                painter.circle_stroke(p, self.brush.radius * self.brush.hardness.max(0.02), Stroke::new(1.0, col.gamma_multiply(0.4)));
                ctx.set_cursor_icon(egui::CursorIcon::Crosshair);
            }
        }
        let layer_name = self.doc.selected_layer().map(|l| l.name.clone()).unwrap_or_else(|| "no layer".into());
        let on_mask = self.target == PaintTarget::Mask
            || self.doc.selected_layer().is_some_and(Layer::is_mask_only);
        let target = if on_mask { " · mask" } else { "" };
        painter.text(
            rect.left_top() + Vec2::new(10.0, 8.0),
            egui::Align2::LEFT_TOP,
            format!("{layer_name}{target}"),
            egui::FontId::proportional(13.0),
            Color32::from_white_alpha(140),
        );
        if self.painting || resp.dragged() {
            ctx.request_repaint();
        }
    }

    fn help_window(&mut self, ctx: &egui::Context) {
        let mut open = self.show_help;
        egui::Window::new("Controls").open(&mut open).resizable(false).show(ctx, |ui| {
            egui::Grid::new("help").num_columns(2).spacing([16.0, 4.0]).show(ui, |ui| {
                for (k, v) in [
                    ("Left drag", "Paint"),
                    ("Shift + click", "Straight line from the last stroke"),
                    ("Right drag / Alt+Left drag", "Orbit"),
                    ("Middle drag", "Pan"),
                    ("Scroll", "Zoom"),
                    ("Ctrl + click (Clone)", "Set the clone source"),
                    ("2D view: Middle drag", "Pan (scroll zooms; brush size is in texels)"),
                ] {
                    ui.label(RichText::new(k).strong());
                    ui.label(v);
                    ui.end_row();
                }
                ui.label(RichText::new("Keys (changeable in Preferences)").weak());
                ui.label("");
                ui.end_row();
                for a in Action::ALL {
                    ui.label(RichText::new(self.keymap.label(a)).strong());
                    ui.label(a.describe());
                    ui.end_row();
                }
            });
        });
        self.show_help = open;
    }
}

impl TexForgeApp {
    /// A mesh file dropped on the window starts a new project on it; a `.tfproj` folder
    /// opens. Other files are ignored with a status message.
    fn handle_dropped_files(&mut self, ctx: &egui::Context) {
        let dropped: Vec<PathBuf> = ctx.input(|i| i.raw.dropped_files.iter().map(|f| f.path().to_path_buf()).filter(|p| !p.as_os_str().is_empty()).collect());
        let Some(p) = dropped.into_iter().next() else { return };
        if self.drop_environment(&p) {
            return;
        }
        if is_project_dir(&p) {
            self.request(Discarding::OpenPath(p));
        } else if is_mesh_file(&p) {
            self.request(Discarding::New(MeshSource::File(p)));
        } else {
            self.status = format!("Can't open {}: drop an .obj/.gltf/.glb mesh or a .tfproj folder", p.display());
        }
    }

    fn drop_overlay(&self, ctx: &egui::Context) {
        if ctx.input(|i| i.raw.hovered_files.is_empty()) {
            return;
        }
        let screen = ctx.content_rect();
        let painter = ctx.layer_painter(egui::LayerId::new(egui::Order::Foreground, egui::Id::unique("drop")));
        painter.rect_filled(screen, 0.0, Color32::from_black_alpha(160));
        painter.text(
            screen.center(),
            egui::Align2::CENTER_CENTER,
            "Drop a mesh to start a new project, or a .tfproj folder to open it",
            egui::FontId::proportional(20.0),
            Color32::WHITE,
        );
    }
}

impl eframe::App for TexForgeApp {
    fn on_exit(&mut self) {
        // Closing normally: either everything was saved or the user chose to discard it.
        if self.other_instance.is_none() {
            Self::clear_recovery();
        }
        if let Some(d) = eframe::storage_dir("TexForge") {
            texforge::robust::end_session(&d);
        }
    }

    fn save(&mut self, storage: &mut dyn eframe::Storage) {
        eframe::set_value(storage, RECENT_KEY, &self.recent);
        eframe::set_value(storage, UNDO_BUDGET_KEY, &(self.engine.undo_budget >> 20));
        eframe::set_value(storage, PREFS_KEY, &self.prefs);
        eframe::set_value(storage, SHORTCUTS_KEY, &self.keymap);
        self.save_display_prefs(storage);
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        if self.confirm.is_none() && self.recovery_offer.is_none() {
            self.handle_dropped_files(&ctx);
            self.path_hotkeys(&ctx);
        }
        if ctx.input(|i| i.viewport().close_requested()) && !self.allow_close {
            self.commit_layer_edit();
            if self.is_dirty() {
                ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
                self.confirm = Some(Discarding::Quit);
            }
        }
        let title = format!(
            "{}{} — TexForge",
            if self.is_dirty() { "● " } else { "" },
            self.project_path
                .as_ref()
                .and_then(|p| p.file_name())
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| "Untitled".into())
        );
        if title != self.window_title {
            ctx.send_viewport_cmd(egui::ViewportCommand::Title(title.clone()));
            self.window_title = title;
        }
        self.apply_look(&ctx);
        self.poll_gpu_errors();
        if self.robust.lost_reason().is_some() {
            // The GPU is gone: no more rendering or painting, only the notice.
            self.device_lost_window(&ctx);
            return;
        }
        if self.confirm.is_none() && self.recovery_offer.is_none() && self.new_dialog.is_none() {
            self.shortcuts(&ctx);
        }
        egui::Panel::top("menu").show(ui, |ui| self.menu_bar(ui));
        egui::Panel::bottom("status").show(ui, |ui| {
            ui.horizontal(|ui| {
                let (u, r) = self.engine.undo_len();
                ui.label(RichText::new(&self.status).small());
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.label(
                        RichText::new(format!(
                            "{} · {} tris · {}² · undo {u}/{r} ({} MB) · {}",
                            self.engine.mesh.name,
                            self.engine.mesh.triangle_count(),
                            self.engine.res,
                            self.engine.history_bytes() >> 20,
                            self.gpu_name
                        ))
                        .small()
                        .weak(),
                    )
                    .on_hover_text(format!("Estimated GPU memory: {}", robust::fmt_bytes(self.engine.gpu_memory_estimate())));
                });
            });
        });
        egui::Panel::left("brush").resizable(true).default_size(300.0).show(ui, |ui| {
            egui::ScrollArea::vertical().show(ui, |ui| self.brush_panel(ui));
        });
        egui::Panel::right("layers").resizable(true).default_size(320.0).show(ui, |ui| {
            egui::ScrollArea::vertical().show(ui, |ui| self.layers_panel(ui));
        });
        self.view_panels(ui);
        self.help_window(&ctx);
        self.prefs_window(&ctx);
        self.palettes_window(&ctx);
        self.new_project_window(&ctx);
        self.cams_windows(&ctx);
        self.reference_window(&ctx);
        self.export_window(&ctx);
        self.unwrap_window(&ctx);
        self.materials_window(&ctx);
        self.history_window(&ctx);
        self.mask_fx_window(&ctx);
        self.texset_window(&ctx);
        self.bake_window(&ctx);
        self.bake_tick(&ctx);
        self.confirm_window(&ctx);
        self.recovery_window(&ctx);
        self.memory_window(&ctx);
        self.autosave();
        if self.heartbeat_at.elapsed() >= std::time::Duration::from_secs(texforge::robust::HEARTBEAT_INTERVAL_SECS) {
            self.heartbeat_at = std::time::Instant::now();
            if let Some(d) = eframe::storage_dir("TexForge") {
                texforge::robust::heartbeat(&d);
            }
        }
        self.drop_overlay(&ctx);
        // A property edit ends when the mouse is up and no text field has focus, so one
        // slider drag or one rename is one undo step.
        if self.layer_edit.is_some() && !ctx.input(|i| i.pointer.any_down()) && !ctx.egui_wants_keyboard_input() {
            self.commit_layer_edit();
        }
    }
}
