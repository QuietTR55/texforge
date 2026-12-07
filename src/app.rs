//! Editor UI (egui). All GPU work goes through `texforge::engine::Engine`.

use eframe::egui::{self, Color32, Key, Modifiers, Pos2, RichText, Sense, Stroke, Vec2};
use eframe::egui_wgpu;
use std::path::PathBuf;
use texforge::camera::OrbitCamera;
use texforge::document::*;
use texforge::engine::{Dab, Engine, ViewSettings};
use texforge::export::{export_textures, ExportSettings};
use texforge::project::{load_project, save_project, MeshSource};
use texforge::wgpu;

const RESOLUTIONS: [u32; 4] = [512, 1024, 2048, 4096];

pub struct TexForgeApp {
    engine: Engine,
    render_state: egui_wgpu::RenderState,
    doc: Document,
    brush: Brush,
    tool: Tool,
    target: PaintTarget,
    cam: OrbitCamera,
    view: ViewSettings,
    export: ExportSettings,
    mesh_source: MeshSource,
    project_path: Option<PathBuf>,

    vp_tex: Option<egui::TextureId>,
    vp_generation: u64,

    painting: bool,
    last_pointer: Option<Pos2>,
    next_dab_in: f32,
    pending_dabs: Vec<Dab>,
    /// Layer stack and selection from before a property edit that is still in progress
    /// (a slider drag, typing a name). It becomes one undo step once the edit ends.
    layer_edit: Option<(Vec<Layer>, Option<LayerId>)>,

    status: String,
    gpu_name: String,
    show_help: bool,
}

impl TexForgeApp {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Result<Self, Box<dyn std::error::Error + Send + Sync>> {
        let rs = cc.wgpu_render_state.clone().ok_or("TexForge needs the wgpu renderer")?;
        let info = rs.adapter.get_info();
        let mesh_source = MeshSource::Builtin("cube".into());
        let mesh = mesh_source.load()?;
        let engine = Engine::new(rs.device.clone(), rs.queue.clone(), mesh, 2048);
        let mut style = (*cc.egui_ctx.global_style()).clone();
        style.spacing.slider_width = 150.0;
        cc.egui_ctx.set_global_style(style);
        let mut app = TexForgeApp {
            engine,
            render_state: rs,
            doc: Document::default(),
            brush: Brush::default(),
            tool: Tool::Paint,
            target: PaintTarget::Content,
            cam: OrbitCamera::default(),
            view: ViewSettings::default(),
            export: ExportSettings::default(),
            mesh_source,
            project_path: None,
            vp_tex: None,
            vp_generation: 0,
            painting: false,
            last_pointer: None,
            next_dab_in: 0.0,
            pending_dabs: Vec::new(),
            layer_edit: None,
            status: "Ready. Left-drag to paint · Right-drag orbit · Middle-drag pan · Scroll zoom".into(),
            gpu_name: format!("{} ({:?})", info.name, info.backend),
            show_help: false,
        };
        app.default_layers();
        Ok(app)
    }

    fn default_layers(&mut self) {
        let mut base = self.doc.new_layer(LayerKind::Fill);
        base.name = "Base material".into();
        base.fill = Material { color: [0.5, 0.5, 0.5], roughness: 0.55, metallic: 0.0, height: 0.5, enabled: [true, true, true, false] };
        self.engine.add_layer(&base);
        self.doc.layers.push(base);
        let paint = self.doc.new_layer(LayerKind::Paint);
        self.engine.add_layer(&paint);
        self.doc.selected = Some(paint.id);
        self.doc.layers.push(paint);
    }

    // ------------------------------------------------------------------------------------
    // Actions

    /// Turns a finished property edit into an undo step. Call before anything else that
    /// touches the history, so steps stay in the order they happened.
    fn commit_layer_edit(&mut self) {
        if let Some((before, selected)) = self.layer_edit.take() {
            if before != self.doc.layers {
                self.engine.record_layers(&self.doc, before, selected);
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
        let layer = self.doc.new_layer(kind);
        self.engine.add_layer(&layer);
        let idx = self.doc.selected.and_then(|id| self.doc.index_of(id)).map(|i| i + 1).unwrap_or(self.doc.layers.len());
        self.doc.selected = Some(layer.id);
        self.doc.layers.insert(idx, layer);
        self.engine.record_layers(&self.doc, before, sel);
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
        self.engine.record_layers(&self.doc, before, sel);
    }

    fn delete_layer(&mut self) {
        let Some(id) = self.doc.selected else { return };
        let Some(idx) = self.doc.index_of(id) else { return };
        let (before, sel) = self.layers_before();
        self.doc.layers.remove(idx);
        self.doc.selected = self.doc.layers.get(idx.saturating_sub(1)).or(self.doc.layers.first()).map(|l| l.id);
        // The GPU layer moves into the undo step rather than being freed.
        self.engine.record_layers(&self.doc, before, sel);
    }

    fn move_layer(&mut self, up: bool) {
        let Some(idx) = self.doc.selected.and_then(|id| self.doc.index_of(id)) else { return };
        let j = if up { idx + 1 } else { idx.wrapping_sub(1) };
        if j < self.doc.layers.len() {
            let (before, sel) = self.layers_before();
            self.doc.layers.swap(idx, j);
            self.engine.record_layers(&self.doc, before, sel);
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

    fn new_project(&mut self, source: MeshSource) {
        match source.load() {
            Ok(mesh) => {
                self.status = format!("New project on '{}' ({} triangles)", mesh.name, mesh.triangle_count());
                self.layer_edit = None;
                self.engine.clear_all_layers();
                self.engine.set_mesh(mesh);
                self.doc = Document::default();
                self.default_layers();
                self.mesh_source = source;
                self.project_path = None;
                self.cam = OrbitCamera::default();
            }
            Err(e) => self.status = format!("Could not load mesh: {e:#}"),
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
        rfd::FileDialog::new().add_filter("Mesh", &["obj", "gltf", "glb"]).pick_file()
    }

    fn save(&mut self, save_as: bool) {
        let path = match (&self.project_path, save_as) {
            (Some(p), false) => Some(p.clone()),
            _ => rfd::FileDialog::new()
                .set_title("Choose a folder for the project")
                .pick_folder()
                .map(|d| d.join(format!("{}.tfproj", self.engine.mesh.name.replace(' ', "_")))),
        };
        let Some(path) = path else { return };
        match save_project(&path, &self.engine, &self.doc, &self.mesh_source) {
            Ok(()) => {
                self.status = format!("Saved {}", path.display());
                self.project_path = Some(path);
            }
            Err(e) => self.status = format!("Save failed: {e:#}"),
        }
    }

    fn open_project(&mut self) {
        let Some(dir) = rfd::FileDialog::new().set_title("Open a .tfproj folder").pick_folder() else { return };
        match load_project(&dir) {
            Ok(p) => {
                self.layer_edit = None;
                self.engine.clear_all_layers();
                self.engine.set_resolution(p.resolution);
                self.engine.set_mesh(p.mesh);
                for l in &p.doc.layers {
                    self.engine.add_layer(l);
                    if let Some(px) = p.pixels.get(&l.id) {
                        self.engine.write_layer(l.id, px);
                    }
                }
                self.doc = p.doc;
                self.mesh_source = p.mesh_source;
                self.status = format!("Opened {}", dir.display());
                self.project_path = Some(dir);
                self.cam = OrbitCamera::default();
            }
            Err(e) => self.status = format!("Open failed: {e:#}"),
        }
    }

    fn export_textures(&mut self) {
        let Some(dir) = rfd::FileDialog::new().set_title("Export textures to…").pick_folder() else { return };
        self.export.normal_strength = self.view.normal_strength;
        if self.engine.composite_dirty {
            self.engine.composite(&self.doc);
        }
        let name = self.engine.mesh.name.replace(' ', "_");
        match export_textures(&self.engine, &dir, &name, &self.export) {
            Ok(files) => self.status = format!("Exported {} maps to {}", files.len(), dir.display()),
            Err(e) => self.status = format!("Export failed: {e:#}"),
        }
    }

    fn set_resolution(&mut self, r: u32) {
        self.commit_layer_edit();
        self.engine.set_resolution(r);
        self.status = format!("Texture resolution {r}×{r} (undo history cleared)");
    }

    // ------------------------------------------------------------------------------------
    // Input

    fn shortcuts(&mut self, ctx: &egui::Context) {
        if ctx.egui_wants_keyboard_input() {
            return;
        }
        let shift_cmd = Modifiers::COMMAND | Modifiers::SHIFT;
        let (undo, redo, redo2, save, export) = ctx.input_mut(|i| {
            (
                i.consume_key(Modifiers::COMMAND, Key::Z),
                i.consume_key(shift_cmd, Key::Z),
                i.consume_key(Modifiers::COMMAND, Key::Y),
                i.consume_key(Modifiers::COMMAND, Key::S),
                i.consume_key(Modifiers::COMMAND, Key::E),
            )
        });
        if redo || redo2 {
            self.redo();
        } else if undo {
            self.undo();
        }
        if save {
            self.save(false);
        }
        if export {
            self.export_textures();
        }
        ctx.input(|i| {
            if i.key_pressed(Key::OpenBracket) {
                self.brush.radius = (self.brush.radius / 1.15).max(1.0);
            }
            if i.key_pressed(Key::CloseBracket) {
                self.brush.radius = (self.brush.radius * 1.15).min(600.0);
            }
            if i.key_pressed(Key::B) {
                self.tool = Tool::Paint;
            }
            if i.key_pressed(Key::E) && !i.modifiers.command {
                self.tool = Tool::Erase;
            }
            if i.key_pressed(Key::M) {
                self.target = match self.target {
                    PaintTarget::Content => PaintTarget::Mask,
                    PaintTarget::Mask => PaintTarget::Content,
                };
            }
            if i.key_pressed(Key::F) {
                self.cam.frame();
            }
            if i.key_pressed(Key::F1) {
                self.show_help = !self.show_help;
            }
        });
    }

    fn queue_dabs_to(&mut self, p: Pos2, ppp: f32) {
        let radius = self.brush.radius * ppp;
        let step = (radius * self.brush.spacing).max(1.0);
        let dab = |p: Pos2| Dab { x: p.x, y: p.y, radius, strength: self.brush.flow };
        match self.last_pointer {
            None => {
                self.pending_dabs.push(dab(p));
                self.next_dab_in = step;
            }
            Some(from) => {
                let d = p - from;
                let len = d.length();
                if len > 0.0 {
                    let dir = d / len;
                    let mut t = self.next_dab_in;
                    while t <= len {
                        self.pending_dabs.push(dab(from + dir * t));
                        t += step;
                    }
                    self.next_dab_in = t - len;
                }
            }
        }
        self.last_pointer = Some(p);
    }

    // ------------------------------------------------------------------------------------
    // Panels

    fn menu_bar(&mut self, ui: &mut egui::Ui) {
        egui::MenuBar::new().ui(ui, |ui| {
            ui.menu_button("File", |ui| {
                ui.menu_button("New project", |ui| {
                    if ui.button("From mesh file…").clicked() {
                        if let Some(p) = Self::pick_mesh() {
                            self.new_project(MeshSource::File(p));
                        }
                        ui.close();
                    }
                    if ui.button("Rounded cube").clicked() {
                        self.new_project(MeshSource::Builtin("cube".into()));
                        ui.close();
                    }
                    if ui.button("Sphere").clicked() {
                        self.new_project(MeshSource::Builtin("sphere".into()));
                        ui.close();
                    }
                });
                if ui.button("Replace mesh (keep layers)…").clicked() {
                    if let Some(p) = Self::pick_mesh() {
                        self.replace_mesh(p);
                    }
                    ui.close();
                }
                ui.separator();
                if ui.button("Open project…").clicked() {
                    self.open_project();
                    ui.close();
                }
                if ui.button("Save project        Ctrl+S").clicked() {
                    self.save(false);
                    ui.close();
                }
                if ui.button("Save project as…").clicked() {
                    self.save(true);
                    ui.close();
                }
                ui.separator();
                if ui.button("Export textures…    Ctrl+E").clicked() {
                    self.export_textures();
                    ui.close();
                }
                ui.checkbox(&mut self.export.directx_normal, "DirectX normal map (Unreal)");
            });
            ui.menu_button("Edit", |ui| {
                let (u, r) = self.engine.undo_len();
                if ui.add_enabled(u > 0, egui::Button::new("Undo   Ctrl+Z")).clicked() {
                    self.undo();
                    ui.close();
                }
                if ui.add_enabled(r > 0, egui::Button::new("Redo   Ctrl+Shift+Z")).clicked() {
                    self.redo();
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
            });
            ui.menu_button("Help", |ui| {
                if ui.button("Controls   F1").clicked() {
                    self.show_help = true;
                    ui.close();
                }
            });
            ui.separator();
            ui.label("View:");
            egui::ComboBox::from_id_salt("viewmode").selected_text(self.view.mode.label()).show_ui(ui, |ui| {
                for m in ViewMode::ALL {
                    ui.selectable_value(&mut self.view.mode, m, m.label());
                }
            });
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
        });
        let is_fill = self.doc.selected_layer().map(|l| l.kind == LayerKind::Fill).unwrap_or(false);
        ui.horizontal(|ui| {
            ui.label("Target:");
            if is_fill {
                ui.label(RichText::new("Mask (fill layers only have a mask)").weak());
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
        });
        ui.separator();
        if is_fill || self.target == PaintTarget::Mask {
            ui.label(RichText::new("Painting the layer mask: Paint reveals, Erase hides.").weak());
        } else {
            ui.label("Channels");
            Self::material_editor(ui, &mut self.brush.material, "brush_mat");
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
        ui.add_space(4.0);
        let before = self.doc.layers.clone();
        let selected_before = self.doc.selected;
        let mut mask_action = None;
        egui::Frame::group(ui.style()).show(ui, |ui| {
            egui::ScrollArea::vertical().id_salt("layer_list").max_height(260.0).show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                for i in (0..self.doc.layers.len()).rev() {
                    let selected = self.doc.selected == Some(self.doc.layers[i].id);
                    ui.horizontal(|ui| {
                        let l = &mut self.doc.layers[i];
                        ui.checkbox(&mut l.visible, "");
                        let tag = match l.kind {
                            LayerKind::Paint => "paint",
                            LayerKind::Fill if l.generator.mode != MaskGenerator::None => "fill · gen",
                            LayerKind::Fill => "fill",
                        };
                        if ui.selectable_label(selected, l.name.as_str()).clicked() {
                            self.doc.selected = Some(l.id);
                        }
                        ui.label(RichText::new(tag).small().weak());
                    });
                }
            });
        });

        if let Some(id) = self.doc.selected {
            if let Some(layer) = self.doc.layer_mut(id) {
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    ui.label("Name");
                    ui.text_edit_singleline(&mut layer.name);
                });
                egui::Grid::new("layer_props").num_columns(2).spacing([8.0, 4.0]).show(ui, |ui| {
                    ui.label("Opacity");
                    ui.add(egui::Slider::new(&mut layer.opacity, 0.0..=1.0));
                    ui.end_row();
                    ui.label("Color blend");
                    egui::ComboBox::from_id_salt("blend").selected_text(layer.blend.label()).show_ui(ui, |ui| {
                        for b in BlendMode::ALL {
                            ui.selectable_value(&mut layer.blend, b, b.label());
                        }
                    });
                    ui.end_row();
                    ui.label("Height");
                    ui.checkbox(&mut layer.height_add, "Add to layers below");
                    ui.end_row();
                });
                if layer.kind == LayerKind::Fill {
                    ui.separator();
                    ui.label("Fill");
                    Self::material_editor(ui, &mut layer.fill, "fill_mat");
                    ui.separator();
                    ui.label("Mask generator");
                    let g = &mut layer.generator;
                    egui::ComboBox::from_id_salt("gen").selected_text(g.mode.label()).show_ui(ui, |ui| {
                        for m in MaskGenerator::ALL {
                            ui.selectable_value(&mut g.mode, m, m.label());
                        }
                    });
                    if g.mode != MaskGenerator::None {
                        egui::Grid::new("gen_grid").num_columns(2).spacing([8.0, 4.0]).show(ui, |ui| {
                            ui.label("Level");
                            ui.add(egui::Slider::new(&mut g.level, 0.0..=1.0));
                            ui.end_row();
                            ui.label("Contrast");
                            ui.add(egui::Slider::new(&mut g.contrast, 0.0..=1.0));
                            ui.end_row();
                            ui.label("Noise scale");
                            ui.add(egui::Slider::new(&mut g.noise_scale, 0.5..=40.0).logarithmic(true));
                            ui.end_row();
                            if g.mode != MaskGenerator::Noise {
                                ui.label("Noise amount");
                                ui.add(egui::Slider::new(&mut g.noise_amount, 0.0..=1.0));
                                ui.end_row();
                            }
                            ui.label("Invert");
                            ui.checkbox(&mut g.invert, "");
                            ui.end_row();
                        });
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
        if let Some((id, value)) = mask_action {
            self.commit_layer_edit();
            self.engine.mask_op(id, value);
        }

        ui.add_space(8.0);
        ui.collapsing("Display", |ui| {
            egui::Grid::new("display").num_columns(2).spacing([8.0, 4.0]).show(ui, |ui| {
                ui.label("Exposure");
                ui.add(egui::Slider::new(&mut self.view.exposure, 0.2..=3.0));
                ui.end_row();
                ui.label("Environment");
                ui.add(egui::Slider::new(&mut self.view.env_rotation, -3.14159..=3.14159).text("rotation"));
                ui.end_row();
                ui.label("Height → normal");
                ui.add(egui::Slider::new(&mut self.view.normal_strength, 0.0..=4.0));
                ui.end_row();
            });
        });
    }

    fn viewport(&mut self, ui: &mut egui::Ui) {
        let rect = ui.available_rect_before_wrap();
        let resp = ui.allocate_rect(rect, Sense::click_and_drag());
        let ctx = ui.ctx().clone();
        let ppp = ctx.pixels_per_point();
        let (px_w, px_h) = ((rect.width() * ppp).round() as u32, (rect.height() * ppp).round() as u32);

        // Camera
        let (alt, scroll, pointer) = ctx.input(|i| (i.modifiers.alt, i.smooth_scroll_delta.y, i.pointer.clone()));
        let delta = pointer.delta();
        if resp.hovered() && scroll != 0.0 {
            self.cam.zoom(scroll);
        }
        if resp.dragged_by(egui::PointerButton::Secondary) || (alt && resp.dragged_by(egui::PointerButton::Primary)) {
            self.cam.orbit(delta.x, delta.y);
        }
        if resp.dragged_by(egui::PointerButton::Middle) {
            self.cam.pan(delta.x, delta.y, rect.height());
        }

        // Painting
        let to_px = |p: Pos2| Pos2::new((p.x - rect.min.x) * ppp, (p.y - rect.min.y) * ppp);
        let hover_pos = pointer.hover_pos().filter(|p| rect.contains(*p));
        if !self.painting && !alt && pointer.primary_pressed() && hover_pos.is_some() && resp.hovered() {
            if let Some(id) = self.doc.selected {
                let is_fill = self.doc.layer(id).map(|l| l.kind == LayerKind::Fill).unwrap_or(false);
                let target = if is_fill { PaintTarget::Mask } else { self.target };
                self.commit_layer_edit();
                if self.engine.begin_stroke(id, target) {
                    self.painting = true;
                    self.last_pointer = None;
                    self.queue_dabs_to(to_px(hover_pos.unwrap()), ppp);
                }
            } else {
                self.status = "Select or add a layer first".into();
            }
        } else if self.painting {
            if let Some(p) = pointer.latest_pos() {
                self.queue_dabs_to(to_px(p), ppp);
            }
            if !pointer.primary_down() {
                self.painting = false;
            }
        }
        if !self.pending_dabs.is_empty() {
            let dabs = std::mem::take(&mut self.pending_dabs);
            self.engine.stroke_dabs(&dabs, &self.brush, self.tool);
        }
        if !self.painting && self.engine.is_stroking() {
            self.engine.end_stroke();
        }

        // Render
        if self.engine.composite_dirty {
            self.engine.composite(&self.doc);
        }
        self.engine.render_viewport(&self.cam, px_w, px_h, &self.view);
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

        // Brush cursor
        if let Some(p) = hover_pos {
            if !resp.dragged_by(egui::PointerButton::Secondary) {
                let col = match self.tool {
                    Tool::Paint => Color32::from_white_alpha(200),
                    Tool::Erase => Color32::from_rgb(255, 120, 120),
                };
                painter.circle_stroke(p, self.brush.radius, Stroke::new(1.2, col));
                painter.circle_stroke(p, self.brush.radius * self.brush.hardness.max(0.02), Stroke::new(1.0, col.gamma_multiply(0.4)));
                ctx.set_cursor_icon(egui::CursorIcon::Crosshair);
            }
        }
        let layer_name = self.doc.selected_layer().map(|l| l.name.clone()).unwrap_or_else(|| "no layer".into());
        let on_mask = self.target == PaintTarget::Mask
            || self.doc.selected_layer().map(|l| l.kind == LayerKind::Fill).unwrap_or(false);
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
                    ("Right drag / Alt+Left drag", "Orbit"),
                    ("Middle drag", "Pan"),
                    ("Scroll", "Zoom"),
                    ("[  ]", "Brush size"),
                    ("B / E", "Paint / Erase"),
                    ("M", "Toggle content / mask"),
                    ("F", "Frame mesh"),
                    ("Ctrl+Z / Ctrl+Shift+Z", "Undo / Redo"),
                    ("Ctrl+S", "Save project"),
                    ("Ctrl+E", "Export textures"),
                ] {
                    ui.label(RichText::new(k).strong());
                    ui.label(v);
                    ui.end_row();
                }
            });
        });
        self.show_help = open;
    }
}

impl eframe::App for TexForgeApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.shortcuts(&ctx);
        egui::Panel::top("menu").show(ui, |ui| self.menu_bar(ui));
        egui::Panel::bottom("status").show(ui, |ui| {
            ui.horizontal(|ui| {
                let (u, r) = self.engine.undo_len();
                ui.label(RichText::new(&self.status).small());
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.label(
                        RichText::new(format!(
                            "{} · {} tris · {}² · undo {u}/{r} · {}",
                            self.engine.mesh.name,
                            self.engine.mesh.triangle_count(),
                            self.engine.res,
                            self.gpu_name
                        ))
                        .small()
                        .weak(),
                    );
                });
            });
        });
        egui::Panel::left("brush").resizable(true).default_size(300.0).show(ui, |ui| {
            egui::ScrollArea::vertical().show(ui, |ui| self.brush_panel(ui));
        });
        egui::Panel::right("layers").resizable(true).default_size(320.0).show(ui, |ui| {
            egui::ScrollArea::vertical().show(ui, |ui| self.layers_panel(ui));
        });
        egui::CentralPanel::default()
            .frame(egui::Frame::NONE)
            .show(ui, |ui| self.viewport(ui));
        self.help_window(&ctx);
        // A property edit ends when the mouse is up and no text field has focus, so one
        // slider drag or one rename is one undo step.
        if self.layer_edit.is_some() && !ctx.input(|i| i.pointer.any_down()) && !ctx.egui_wants_keyboard_input() {
            self.commit_layer_edit();
        }
    }
}
