//! Brush color extras: recent swatches, the hex field and HSV sliders under the brush color,
//! the PBR base color hint, and the Palettes window (named palettes, GIMP `.gpl` import and
//! export, applying a swatch to a fill layer). The data lives in `texforge::palette` and in
//! `AppPrefs` (`recent_colors`, `palettes`).

use super::*;
use texforge::palette::{self, Palette, Rgb8};

const BAD: Color32 = Color32::from_rgb(230, 90, 90);
const SWATCH: f32 = 14.0;

#[derive(Default)]
pub(super) struct ColorUi {
    /// Whether the Palettes window is open.
    pub open: bool,
    /// The hex field's text. Follows the brush color unless the field has focus or the text
    /// is invalid.
    hex_text: String,
    hex_bad: bool,
    /// Palettes window selection: 0 is the built-in PBR reference, n > 0 is `prefs.palettes[n - 1]`.
    sel: usize,
    /// The swatch clicked last, applied by the fill layer button.
    last_swatch: Option<Rgb8>,
    new_name: String,
    /// The HSV the sliders showed last. Kept while the brush color still matches it, so hue
    /// and saturation don't jump to 0 when the color turns gray or black.
    hsv: [f32; 3],
}

/// What the Palettes window asked for this frame. Applied after the window's closure, so the
/// closure only borrows the palette it draws.
#[derive(Default)]
struct PaletteEdits {
    set_brush: Option<Rgb8>,
    remove: Option<usize>,
    add: Option<Rgb8>,
    delete: bool,
    create: Option<String>,
    import: bool,
    export: bool,
    apply: bool,
}

/// A 14 px color square that reports clicks and shows a white outline on hover.
fn swatch(ui: &mut egui::Ui, c: Rgb8) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(SWATCH), Sense::click());
    ui.painter().rect_filled(rect, 2.0, Color32::from_rgb(c[0], c[1], c[2]));
    if resp.hovered() {
        ui.painter().rect_stroke(rect, 2.0, Stroke::new(1.0, Color32::WHITE), egui::StrokeKind::Inside);
    }
    resp
}

impl TexForgeApp {
    fn brush_rgb(&self) -> Rgb8 {
        palette::to_rgb8(self.brush.material.color)
    }

    /// Called after a stroke or polygon fill ends. Records the brush color when the tool
    /// painted content (not a mask, not a fill layer).
    pub(super) fn note_painted_color(&mut self) {
        let content = self.target == PaintTarget::Content && !self.doc.selected_layer().is_some_and(Layer::is_mask_only);
        if self.tool == Tool::Paint && content {
            let c = self.brush_rgb();
            palette::push_recent(&mut self.prefs.recent_colors, c);
        }
    }

    /// Hex field, HSV sliders, recent swatches and the PBR hint. Called under the brush color
    /// picker.
    pub(super) fn color_ui(&mut self, ui: &mut egui::Ui) {
        let cur = self.brush_rgb();
        let lin = cur.map(|v| palette::srgb_to_linear(v as f32 / 255.0));
        ui.horizontal(|ui| {
            ui.label("Hex");
            let resp = ui.add(egui::TextEdit::singleline(&mut self.cu.hex_text).desired_width(72.0).char_limit(7));
            resp.clone().on_hover_text(format!(
                "sRGB {} {} {}\nlinear {:.3} {:.3} {:.3}",
                cur[0], cur[1], cur[2], lin[0], lin[1], lin[2]
            ));
            if resp.lost_focus() {
                match palette::parse_hex(&self.cu.hex_text) {
                    Some(c) => {
                        self.brush.material.color = palette::from_rgb8(c);
                        self.cu.hex_text = palette::format_hex(c);
                        self.cu.hex_bad = false;
                    }
                    None => self.cu.hex_bad = true,
                }
            } else if resp.has_focus() {
                self.cu.hex_bad = !self.cu.hex_text.trim().is_empty() && palette::parse_hex(&self.cu.hex_text).is_none();
            } else if !self.cu.hex_bad {
                self.cu.hex_text = palette::format_hex(cur);
            }
            if self.cu.hex_bad {
                ui.colored_label(BAD, "not #RRGGBB");
            }
        });
        let cur_rgb = self.brush.material.color;
        let kept = palette::hsv_to_rgb(self.cu.hsv);
        let mut hsv = if kept.iter().zip(cur_rgb).all(|(a, b)| (a - b).abs() < 1e-4) { self.cu.hsv } else { palette::rgb_to_hsv(cur_rgb) };
        let mut changed = false;
        ui.horizontal(|ui| {
            for (i, (label, max)) in [("H", 360.0), ("S", 1.0), ("V", 1.0)].into_iter().enumerate() {
                ui.label(label);
                changed |= ui.add(egui::Slider::new(&mut hsv[i], 0.0..=max)).changed();
            }
        });
        if changed {
            self.brush.material.color = palette::hsv_to_rgb(hsv);
        }
        self.cu.hsv = hsv;
        if !self.prefs.recent_colors.is_empty() {
            ui.label(RichText::new("Recent").weak());
            ui.horizontal_wrapped(|ui| {
                for c in self.prefs.recent_colors.clone() {
                    if swatch(ui, c).on_hover_text(palette::format_hex(c)).clicked() {
                        self.brush.material.color = palette::from_rgb8(c);
                        self.cu.last_swatch = Some(c);
                    }
                }
            });
        }
        if ui.small_button("Palettes…").on_hover_text("Create palettes, import or export GIMP .gpl files").clicked() {
            self.cu.open = true;
        }
        if let Some(w) = palette::pbr_warning(cur, self.brush.material.metallic) {
            ui.label(RichText::new(w).small().color(BAD));
        }
    }

    pub(super) fn palettes_window(&mut self, ctx: &egui::Context) {
        if !self.cu.open {
            return;
        }
        let mut open = self.cu.open;
        egui::Window::new("Palettes").open(&mut open).default_width(320.0).resizable(false).show(ctx, |ui| {
            self.palettes_body(ui);
        });
        self.cu.open = open;
    }

    fn palettes_body(&mut self, ui: &mut egui::Ui) {
        let mut names = vec!["PBR reference (built-in)".to_string()];
        names.extend(self.prefs.palettes.iter().map(|p| if p.name.is_empty() { "Untitled".into() } else { p.name.clone() }));
        if self.cu.sel >= names.len() {
            self.cu.sel = 0;
        }
        let builtin = self.cu.sel == 0;
        let mut edits = PaletteEdits::default();
        let cur = self.brush_rgb();
        let mut pal: Palette = if builtin { palette::pbr_reference() } else { self.prefs.palettes[self.cu.sel - 1].clone() };
        ui.horizontal(|ui| {
            egui::ComboBox::from_id_salt("palette_sel").selected_text(names[self.cu.sel].clone()).show_ui(ui, |ui| {
                for (i, name) in names.iter().enumerate() {
                    ui.selectable_value(&mut self.cu.sel, i, name);
                }
            });
        });
        ui.horizontal(|ui| {
            ui.add_enabled(!builtin, egui::TextEdit::singleline(&mut pal.name).desired_width(170.0)).on_hover_text("Rename");
            if ui.add_enabled(!builtin, egui::Button::new("Delete")).clicked() {
                edits.delete = true;
            }
        });
        // Renames are written back below; `pal` is a copy of the stored palette.
        let renamed = pal.name.clone();
        ui.horizontal(|ui| {
            ui.add(egui::TextEdit::singleline(&mut self.cu.new_name).hint_text("New palette").desired_width(170.0));
            if ui.button("Create").clicked() && !self.cu.new_name.trim().is_empty() {
                edits.create = Some(self.cu.new_name.trim().to_string());
            }
        });
        ui.separator();
        ui.horizontal_wrapped(|ui| {
            if pal.colors.is_empty() {
                ui.label(RichText::new("Empty. Add the brush color below.").weak());
            }
            for (i, c) in pal.colors.iter().enumerate() {
                let resp = swatch(ui, *c).on_hover_text(palette::format_hex(*c));
                if resp.clicked() {
                    edits.set_brush = Some(*c);
                }
                if !builtin {
                    resp.context_menu(|ui| {
                        if ui.button("Remove swatch").clicked() {
                            edits.remove = Some(i);
                            ui.close();
                        }
                    });
                }
            }
        });
        ui.horizontal(|ui| {
            if ui.add_enabled(!builtin, egui::Button::new("Add brush color")).clicked() {
                edits.add = Some(cur);
            }
            if ui.button("Import .gpl…").clicked() {
                edits.import = true;
            }
            if ui.button("Export .gpl…").clicked() {
                edits.export = true;
            }
        });
        ui.separator();
        let fill_selected = self.doc.selected_layer().is_some_and(|l| matches!(l.kind, LayerKind::Fill));
        let label = match self.cu.last_swatch {
            Some(c) => format!("Set fill layer color to {}", palette::format_hex(c)),
            None => "Set fill layer color (click a swatch first)".to_string(),
        };
        if ui.add_enabled(fill_selected && self.cu.last_swatch.is_some(), egui::Button::new(label)).clicked() {
            edits.apply = true;
        }
        if !fill_selected {
            ui.label(RichText::new("Select a fill layer to apply a swatch to it.").weak().small());
        }

        // Apply what the window asked for.
        if let Some(c) = edits.set_brush {
            self.brush.material.color = palette::from_rgb8(c);
            self.cu.last_swatch = Some(c);
        }
        if edits.apply {
            if let Some(c) = self.cu.last_swatch {
                self.apply_to_fill(c);
            }
        }
        if !builtin {
            let i = self.cu.sel - 1;
            if edits.delete {
                self.prefs.palettes.remove(i);
                self.cu.sel = 0;
            } else {
                let p = &mut self.prefs.palettes[i];
                p.name = renamed;
                if let Some(r) = edits.remove.filter(|&r| r < p.colors.len()) {
                    p.colors.remove(r);
                }
                if let Some(c) = edits.add.filter(|c| !p.colors.contains(c)) {
                    p.colors.push(c);
                }
            }
        }
        if let Some(name) = edits.create {
            self.prefs.palettes.push(Palette { name, colors: Vec::new() });
            self.cu.sel = self.prefs.palettes.len();
            self.cu.new_name.clear();
        }
        if edits.import {
            self.import_gpl();
        }
        if edits.export {
            self.export_gpl(&pal);
        }
    }

    fn import_gpl(&mut self) {
        let Some(path) = rfd::FileDialog::new().add_filter("GIMP palette", &["gpl"]).pick_file() else { return };
        match std::fs::read_to_string(&path).map_err(|e| e.to_string()).and_then(|t| palette::parse_gpl(&t)) {
            Ok(p) => {
                self.status = format!("Imported palette {:?} with {} colors", p.name, p.colors.len());
                self.prefs.palettes.push(p);
                self.cu.sel = self.prefs.palettes.len();
            }
            Err(e) => self.status = format!("Could not import {}: {e}", path.display()),
        }
    }

    fn export_gpl(&mut self, pal: &Palette) {
        let file = format!("{}.gpl", pal.name.trim().replace(['/', '\\'], "_"));
        let Some(path) = rfd::FileDialog::new().add_filter("GIMP palette", &["gpl"]).set_file_name(file).save_file() else {
            return;
        };
        match std::fs::write(&path, palette::write_gpl(pal)) {
            Ok(()) => self.status = format!("Exported palette to {}", path.display()),
            Err(e) => self.status = format!("Could not export palette: {e}"),
        }
    }

    /// Sets the selected fill layer's base color to `c`, as one undoable layer edit.
    fn apply_to_fill(&mut self, c: Rgb8) {
        let Some(id) = self.doc.selected else { return };
        let locked = self.doc.layer(id).is_some_and(|l| l.locked) || self.engine.is_locked(id);
        if locked {
            self.status = "The layer is locked".into();
            return;
        }
        let (before, sel) = self.layers_before();
        if let Some(layer) = self.doc.layers.iter_mut().find(|l| l.id == id) {
            layer.fill.color = palette::from_rgb8(c);
        }
        self.engine.composite_dirty = true;
        self.layer_edit = Some((before, sel));
        self.status = format!("Fill layer color set to {}", palette::format_hex(c));
    }
}
