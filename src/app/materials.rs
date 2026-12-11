//! Material browser (presets, smart materials) and the image / procedural source editor of
//! fill layers.

use super::*;
use texforge::smart_material::{self, LibraryEntry, Scope, SmartMaterial};
use texforge::thumbs::{material_key, preset_material};
use self::thumbs::ThumbCache;

#[derive(Clone, Copy, PartialEq, Eq)]
enum ScopeChoice {
    Selected,
    Below,
    AllEffects,
}

pub struct MaterialsUi {
    pub open: bool,
    builtin: Vec<SmartMaterial>,
    library: Vec<LibraryEntry>,
    pub(super) library_loaded: bool,
    save_name: String,
    scope: ScopeChoice,
    below: usize,
    /// Sphere previews of presets, built-ins, library files and the save preview.
    thumbs: ThumbCache,
    /// The save preview's material and the inputs it was built from (layers JSON, name), so
    /// it is rebuilt only when they change, not every frame.
    draft: Option<(String, Option<(u64, SmartMaterial)>)>,
    /// Smart masks section (built-ins and library `.tfmask` files).
    pub(super) masks: super::smartmask::SmartMaskUi,
}

impl Default for MaterialsUi {
    fn default() -> Self {
        MaterialsUi {
            open: false,
            builtin: smart_material::builtin(),
            library: Vec::new(),
            library_loaded: false,
            save_name: String::new(),
            scope: ScopeChoice::Selected,
            below: 2,
            thumbs: ThumbCache::default(),
            draft: None,
            masks: Default::default(),
        }
    }
}

fn scope_of(choice: ScopeChoice, below: usize) -> Scope {
    match choice {
        ScopeChoice::Selected => Scope::Selected,
        ScopeChoice::Below => Scope::SelectedAndBelow(below),
        ScopeChoice::AllEffects => Scope::AllEffects,
    }
}

enum Action {
    Preset(usize),
    Builtin(usize),
    File(PathBuf),
    Delete(PathBuf),
    Import,
    Save,
    Refresh,
    PaintBuiltin(usize),
    PaintFile(PathBuf),
}

/// Center and uniform stretch that fit the mesh's bounding box: the projection then covers
/// the mesh once per unit of scale.
fn mesh_fit(mesh: &texforge::mesh::Mesh) -> ([f32; 3], f32) {
    let mut lo = [f32::MAX; 3];
    let mut hi = [f32::MIN; 3];
    for v in &mesh.vertices {
        for k in 0..3 {
            lo[k] = lo[k].min(v.pos[k]);
            hi[k] = hi[k].max(v.pos[k]);
        }
    }
    if mesh.vertices.is_empty() {
        return ([0.0; 3], 1.0);
    }
    let center = [0, 1, 2].map(|k| 0.5 * (lo[k] + hi[k]));
    let half = [0, 1, 2].map(|k| 0.5 * (hi[k] - lo[k])).into_iter().fold(0.0f32, f32::max);
    (center, 1.0 / half.max(1e-4))
}

fn color32(c: [f32; 3]) -> Color32 {
    Color32::from_rgb((c[0].clamp(0.0, 1.0) * 255.0) as u8, (c[1].clamp(0.0, 1.0) * 255.0) as u8, (c[2].clamp(0.0, 1.0) * 255.0) as u8)
}

/// A button with a rendered thumbnail in front of its label, or the color swatch while the
/// thumbnail is not ready yet.
fn thumb_button(ui: &mut egui::Ui, thumb: Option<egui::TextureId>, color: [f32; 3], label: &str) -> egui::Response {
    ui.horizontal(|ui| {
        match thumb {
            Some(t) => {
                ui.add(egui::Image::new(egui::load::SizedTexture::new(t, Vec2::splat(28.0))));
            }
            None => {
                let (rect, _) = ui.allocate_exact_size(Vec2::splat(16.0), Sense::hover());
                ui.painter().rect_filled(rect, 3.0, color32(color));
            }
        }
        ui.button(label)
    })
    .inner
}

impl TexForgeApp {
    /// Applies a smart material as one undo step.
    fn apply_smart_material(&mut self, sm: &SmartMaterial) {
        self.commit_layer_edit();
        self.autosave_before_risky();
        match sm.apply(&mut self.engine, &mut self.doc) {
            Ok(ids) => self.status = format!("Applied '{}' ({} layers)", sm.name, ids.len()),
            Err(e) => self.status = format!("Could not apply '{}': {e:#}", sm.name),
        }
    }

    /// Loads a smart material's first fill layer into the brush (`Brush::material` and
    /// `Brush::sources`). Brush changes aren't undoable.
    fn paint_with_smart_material(&mut self, sm: &SmartMaterial) {
        match sm.brush_material(&mut self.engine) {
            Ok((material, sources)) => {
                self.brush.material = material;
                self.brush.sources = sources;
                self.status = format!("Brush paints '{}'", sm.name);
            }
            Err(e) => self.status = format!("Could not load '{}' into the brush: {e:#}", sm.name),
        }
    }

    /// Adds a fill layer with a material preset's values.
    fn add_preset_layer(&mut self, preset: &MaterialPreset) {
        let (before, sel) = self.layers_before();
        let mut layer = self.doc.new_layer(LayerKind::Fill);
        layer.name = preset.name.to_string();
        layer.fill =
            Material { color: preset.color, roughness: preset.roughness, metallic: preset.metallic, height: 0.5, enabled: [true, true, true, false], ..Default::default() };
        self.engine.add_layer(&layer);
        let idx = self.doc.selected.and_then(|id| self.doc.index_of(id)).map(|i| i + 1).unwrap_or(self.doc.layers.len());
        self.doc.selected = Some(layer.id);
        self.doc.layers.insert(idx, layer);
        self.engine.record_layers_named(&self.doc, before, sel, "Add fill layer");
        self.status = format!("Added fill layer '{}'", preset.name);
    }

    fn save_smart_material(&mut self) {
        self.commit_layer_edit();
        let scope = scope_of(self.materials.scope, self.materials.below);
        let layers = smart_material::pick_layers(&self.doc, scope);
        let name = if self.materials.save_name.trim().is_empty() { "My material".to_string() } else { self.materials.save_name.clone() };
        let result = SmartMaterial::from_layers(&self.engine, &name, &layers).and_then(|sm| {
            smart_material::save_to_library(&sm).map(|p| (sm, p))
        });
        match result {
            Ok((sm, path)) => {
                let painted = if sm.pixels.is_empty() { String::new() } else { format!(", {} with pixels", sm.pixels.len()) };
                self.status = format!("Saved '{}' ({} layers{}) to {}", sm.name, sm.layers.len(), painted, path.display());
                self.materials.library_loaded = false;
            }
            Err(e) => self.status = format!("Could not save smart material: {e:#}"),
        }
    }

    pub(super) fn materials_window(&mut self, ctx: &egui::Context) {
        self.materials.thumbs.begin_frame();
        if !self.materials.open {
            return;
        }
        if !self.materials.library_loaded {
            self.materials.library = smart_material::list_library();
            self.materials.library_loaded = true;
            self.materials.thumbs.forget_keys();
        }
        // Thumbnails: rendered a few per frame, `None` while pending (swatch shown instead).
        let rs = self.render_state.clone();
        let thumbs = &mut self.materials.thumbs;
        let preset_thumbs: Vec<Option<egui::TextureId>> =
            PRESETS.iter().map(|p| thumbs.by_id(ctx, &rs, &format!("preset:{}", p.name), || Some(preset_material(p)))).collect();
        let builtin_thumbs: Vec<Option<egui::TextureId>> =
            self.materials.builtin.iter().map(|sm| thumbs.by_id(ctx, &rs, &format!("builtin:{}", sm.name), || Some(sm.clone()))).collect();
        let library_thumbs: Vec<Option<egui::TextureId>> = self
            .materials
            .library
            .iter()
            .map(|e| thumbs.by_id(ctx, &rs, &format!("file:{}", e.path.display()), || SmartMaterial::load(&e.path).ok()))
            .collect();
        // What "Save to library" would write right now, previewed in the save section.
        let draft = {
            let scope = scope_of(self.materials.scope, self.materials.below);
            let layers = smart_material::pick_layers(&self.doc, scope);
            let name = if self.materials.save_name.trim().is_empty() { "My material".to_string() } else { self.materials.save_name.clone() };
            let key = format!("{name}\u{0}{}", serde_json::to_string(&layers).unwrap_or_default());
            if self.materials.draft.as_ref().map(|(k, _)| k) != Some(&key) {
                let sm = SmartMaterial::from_layers_preview(&self.engine, &name, &layers).ok();
                self.materials.draft = Some((key, sm.map(|sm| (material_key(&sm), sm))));
            }
            self.materials.draft.as_ref().and_then(|(_, d)| d.as_ref())
        };
        let draft_thumb = draft.and_then(|(k, sm)| thumbs.by_key(ctx, &rs, *k, &|| Some(sm.clone())));
        let draft = draft.is_some().then_some(());

        let mut open = true;
        let mut action = None;
        let mut mask_action = None;
        egui::Window::new("Materials").open(&mut open).default_width(340.0).show(ctx, |ui| {
            egui::ScrollArea::vertical().max_height(560.0).show(ui, |ui| {
                ui.strong("Material presets");
                ui.label(RichText::new("Click to add a fill layer.").small().weak());
                ui.horizontal_wrapped(|ui| {
                    for (i, p) in PRESETS.iter().enumerate() {
                        if thumb_button(ui, preset_thumbs[i], p.color, p.name).clicked() {
                            action = Some(Action::Preset(i));
                        }
                    }
                });
                ui.separator();
                ui.strong("Smart materials");
                ui.label(RichText::new("Click to add their layers above the selected layer (one undo step).").small().weak());
                for (i, sm) in self.materials.builtin.iter().enumerate() {
                    ui.horizontal(|ui| {
                        if thumb_button(ui, builtin_thumbs[i], sm.swatch, &sm.name).on_hover_text(&sm.description).clicked() {
                            action = Some(Action::Builtin(i));
                        }
                        if ui.small_button("Load into brush").on_hover_text("Load its first fill layer into the brush").clicked() {
                            action = Some(Action::PaintBuiltin(i));
                        }
                    });
                }
                ui.separator();
                ui.horizontal(|ui| {
                    ui.strong("My smart materials");
                    if ui.small_button("Refresh").clicked() {
                        action = Some(Action::Refresh);
                    }
                    if ui.small_button("Open file…").on_hover_text("Apply a .tfmat file from anywhere").clicked() {
                        action = Some(Action::Import);
                    }
                });
                if let Some(dir) = smart_material::library_dir() {
                    ui.label(RichText::new(dir.display().to_string()).small().weak());
                }
                if self.materials.library.is_empty() {
                    ui.label(RichText::new("None saved yet.").weak());
                }
                for (i, e) in self.materials.library.iter().enumerate() {
                    ui.horizontal(|ui| {
                        if thumb_button(ui, library_thumbs[i], e.swatch, &e.name).on_hover_text(e.path.display().to_string()).clicked() {
                            action = Some(Action::File(e.path.clone()));
                        }
                        if ui.small_button("Load into brush").on_hover_text("Load its first fill layer into the brush").clicked() {
                            action = Some(Action::PaintFile(e.path.clone()));
                        }
                        if ui.small_button("Delete").clicked() {
                            action = Some(Action::Delete(e.path.clone()));
                        }
                    });
                }
                ui.separator();
                if let Some(a) = self.materials.masks.section(ui) {
                    mask_action = Some(a);
                }
                ui.separator();
                ui.strong("Save as smart material");
                ui.label(
                    RichText::new("Keeps fill, adjustment and paint layers with their generators and images. Paint and painted masks are saved as pixels and resampled to the project resolution. They only line up on a mesh with the same UV layout.")
                        .small()
                        .weak(),
                );
                ui.horizontal(|ui| {
                    ui.label("Name");
                    ui.text_edit_singleline(&mut self.materials.save_name);
                });
                ui.radio_value(&mut self.materials.scope, ScopeChoice::Selected, "Selected layer");
                ui.horizontal(|ui| {
                    ui.radio_value(&mut self.materials.scope, ScopeChoice::Below, "Selected + layers below:");
                    ui.add(egui::DragValue::new(&mut self.materials.below).range(1..=32));
                });
                ui.radio_value(&mut self.materials.scope, ScopeChoice::AllEffects, "All fill and adjustment layers");
                match (draft_thumb, &draft) {
                    (Some(t), Some(_)) => {
                        ui.horizontal(|ui| {
                            ui.add(egui::Image::new(egui::load::SizedTexture::new(t, Vec2::splat(64.0))));
                            ui.label(RichText::new("Preview of the saved material").small().weak());
                        });
                    }
                    (None, Some(_)) => {
                        ui.label(RichText::new("Preview rendering…").small().weak());
                    }
                    (_, None) => {
                        ui.label(RichText::new("Nothing to save: select a fill or adjustment layer.").small().weak());
                    }
                }
                if ui.button("Save to library").clicked() {
                    action = Some(Action::Save);
                }
            });
        });
        self.materials.open = open;
        if let Some(a) = mask_action {
            self.handle_smart_mask(a);
        }
        match action {
            Some(Action::Preset(i)) => self.add_preset_layer(&PRESETS[i]),
            Some(Action::Builtin(i)) => {
                let sm = self.materials.builtin[i].clone();
                self.apply_smart_material(&sm);
            }
            Some(Action::PaintBuiltin(i)) => {
                let sm = self.materials.builtin[i].clone();
                self.paint_with_smart_material(&sm);
            }
            Some(Action::PaintFile(p)) => match SmartMaterial::load(&p) {
                Ok(sm) => self.paint_with_smart_material(&sm),
                Err(e) => self.status = format!("{e:#}"),
            },
            Some(Action::File(p)) => match SmartMaterial::load(&p) {
                Ok(sm) => self.apply_smart_material(&sm),
                Err(e) => self.status = format!("{e:#}"),
            },
            Some(Action::Delete(p)) => {
                if let Err(e) = std::fs::remove_file(&p) {
                    self.status = format!("Could not delete {}: {e}", p.display());
                }
                self.materials.library_loaded = false;
            }
            Some(Action::Import) => {
                if let Some(p) = rfd::FileDialog::new().add_filter("Smart material", &[smart_material::EXTENSION]).pick_file() {
                    match SmartMaterial::load(&p) {
                        Ok(sm) => self.apply_smart_material(&sm),
                        Err(e) => self.status = format!("{e:#}"),
                    }
                }
            }
            Some(Action::Save) => self.save_smart_material(),
            Some(Action::Refresh) => self.materials.library_loaded = false,
            None => {}
        }
    }

    /// Editor for where a fill layer's channels come from (constants, images, patterns) and
    /// how images are projected.
    /// Shared by fill layers and the brush (`enabled` = the material's channel switches).
    pub(super) fn sources_editor(ui: &mut egui::Ui, engine: &mut Engine, status: &mut String, s: &mut FillSources, enabled: [bool; 6]) {
        let images = engine.images();
        ui.collapsing("Images & patterns", |ui| {
            ui.horizontal(|ui| {
                ui.label("Projection");
                egui::ComboBox::from_id_salt("src_proj").selected_text(s.projection.label()).show_ui(ui, |ui| {
                    for p in Projection::ALL {
                        ui.selectable_value(&mut s.projection, p, p.label());
                    }
                });
            });
            let mode = s.projection;
            egui::Grid::new("src_proj_grid").num_columns(2).spacing([8.0, 4.0]).show(ui, |ui| {
                if matches!(mode, Projection::Uv | Projection::Spherical | Projection::Cylindrical) {
                    ui.label("Tiling");
                    ui.horizontal(|ui| {
                        ui.add(egui::DragValue::new(&mut s.tiling[0]).speed(0.05).range(0.01..=64.0));
                        ui.add(egui::DragValue::new(&mut s.tiling[1]).speed(0.05).range(0.01..=64.0));
                    });
                    ui.end_row();
                }
                if matches!(mode, Projection::Triplanar | Projection::Planar | Projection::Cylindrical) {
                    ui.label("Scale");
                    ui.add(egui::Slider::new(&mut s.triplanar_scale, 0.1..=16.0).logarithmic(true));
                    ui.end_row();
                }
                if mode == Projection::Triplanar {
                    ui.label("Blend sharpness");
                    ui.add(egui::Slider::new(&mut s.sharpness, 1.0..=16.0));
                    ui.end_row();
                }
                if matches!(mode, Projection::Planar | Projection::Spherical | Projection::Cylindrical) {
                    ui.label("Axis");
                    egui::ComboBox::from_id_salt("src_axis").selected_text(s.axis.label()).show_ui(ui, |ui| {
                        for a in ProjAxis::ALL {
                            ui.selectable_value(&mut s.axis, a, a.label());
                        }
                    });
                    ui.end_row();
                }
                ui.label("Offset");
                ui.horizontal(|ui| {
                    ui.add(egui::DragValue::new(&mut s.offset[0]).speed(0.01));
                    ui.add(egui::DragValue::new(&mut s.offset[1]).speed(0.01));
                });
                ui.end_row();
                if matches!(mode, Projection::Uv | Projection::Triplanar) {
                    ui.label("Rotation");
                    ui.add(egui::Slider::new(&mut s.rotation, -180.0..=180.0).suffix("°"));
                    ui.end_row();
                }
            });
            if mode.uses_object_space() {
                egui::Grid::new("src_obj_grid").num_columns(2).spacing([8.0, 4.0]).show(ui, |ui| {
                    ui.label("Center");
                    ui.horizontal(|ui| {
                        for v in s.center.iter_mut() {
                            ui.add(egui::DragValue::new(v).speed(0.01));
                        }
                    });
                    ui.end_row();
                    ui.label("Rotation");
                    ui.horizontal(|ui| {
                        for v in s.rotation3.iter_mut() {
                            ui.add(egui::DragValue::new(v).speed(0.5).range(-360.0..=360.0).suffix("°"));
                        }
                    });
                    ui.end_row();
                    ui.label("Stretch");
                    ui.horizontal(|ui| {
                        for v in s.stretch.iter_mut() {
                            ui.add(egui::DragValue::new(v).speed(0.01).range(0.01..=64.0));
                        }
                    });
                    ui.end_row();
                });
                ui.horizontal(|ui| {
                    if ui.button("Fit to mesh").on_hover_text("Center on the mesh's bounds and stretch to its largest half-extent").clicked() {
                        let (center, stretch) = mesh_fit(&engine.mesh);
                        s.center = center;
                        s.stretch = [stretch; 3];
                    }
                });
            }
            for (c, name) in ["Color", "Roughness", "Metallic", "Height", "Emissive", "Opacity", "Normal"].into_iter().enumerate() {
                ui.separator();
                // The normal map (channel 6) has no flat constant: it is an image or nothing.
                let normal = c == 6;
                let ch = s.channel_mut(c);
                ui.horizontal(|ui| {
                    ui.label(RichText::new(name).strong());
                    egui::ComboBox::from_id_salt(("src_kind", c)).selected_text(ch.kind.label()).show_ui(ui, |ui| {
                        for k in SourceKind::ALL {
                            if !normal || k != SourceKind::Procedural {
                                ui.selectable_value(&mut ch.kind, k, k.label());
                            }
                        }
                    });
                    if ch.kind != SourceKind::Constant && !enabled.get(c).copied().unwrap_or(true) {
                        ui.label(RichText::new("(channel is off)").small().weak());
                    }
                });
                match ch.kind {
                    SourceKind::Constant => {}
                    SourceKind::Image => {
                        ui.horizontal(|ui| {
                            let current = ch
                                .image
                                .and_then(|id| images.iter().find(|i| i.0 == id))
                                .map(|i| i.1.clone())
                                .unwrap_or_else(|| "None".into());
                            egui::ComboBox::from_id_salt(("src_img", c)).selected_text(current).width(150.0).show_ui(ui, |ui| {
                                for (id, name, w, h) in &images {
                                    ui.selectable_value(&mut ch.image, Some(*id), format!("{name} ({w}×{h})"));
                                }
                            });
                            if ui.button("Load…").clicked() {
                                if let Some(p) = rfd::FileDialog::new().add_filter("Image", &["png", "jpg", "jpeg", "tga"]).pick_file() {
                                    match engine.import_image_file(&p) {
                                        Ok(id) => ch.image = Some(id),
                                        Err(e) => *status = format!("Could not load image: {e:#}"),
                                    }
                                }
                            }
                        });
                        if normal {
                            ui.horizontal(|ui| {
                                ui.label("Strength");
                                ui.add(egui::Slider::new(&mut ch.contrast, 0.0..=2.0)).on_hover_text("Scales the tilt: 1 keeps the map, 0 flattens it");
                            });
                            ui.checkbox(&mut ch.invert, "DirectX (flip green)").on_hover_text("For normal maps with +Y down (DirectX convention)");
                            ui.label(RichText::new("Tangent-space normal map, OpenGL (+Y up) unless flipped.").small().weak());
                        } else {
                        ui.horizontal(|ui| {
                            ui.checkbox(&mut ch.invert, "Invert");
                            if c > 0 {
                                ui.label("Contrast");
                                ui.add(egui::Slider::new(&mut ch.contrast, 0.1..=4.0).logarithmic(true));
                            }
                        });
                        }
                        if c == 0 {
                            ui.label(RichText::new("Colors are used as stored (sRGB).").small().weak());
                        }
                    }
                    SourceKind::Procedural => {
                        ui.horizontal(|ui| {
                            egui::ComboBox::from_id_salt(("src_pat", c)).selected_text(ch.procedural.label()).show_ui(ui, |ui| {
                                for k in ProceduralKind::ALL {
                                    ui.selectable_value(&mut ch.procedural, k, k.label());
                                }
                            });
                            ui.checkbox(&mut ch.invert, "Invert");
                        });
                        egui::Grid::new(("src_pat_grid", c)).num_columns(2).spacing([8.0, 4.0]).show(ui, |ui| {
                            ui.label("Scale");
                            ui.add(egui::Slider::new(&mut ch.scale, 0.5..=200.0).logarithmic(true));
                            ui.end_row();
                            if c > 0 {
                                ui.label("Contrast");
                                ui.add(egui::Slider::new(&mut ch.contrast, 0.1..=4.0).logarithmic(true));
                                ui.end_row();
                            }
                        });
                        if c == 0 {
                            ui.label(RichText::new("The pattern darkens the fill color.").small().weak());
                        }
                        if s.projection == Projection::Uv {
                            ui.label(RichText::new("Patterns in UV mode show seams; the other projections are seamless.").small().weak());
                        }
                    }
                }
            }
        });
    }
}
