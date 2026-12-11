//! Editor UI for the mask stack: the generator editor (shared by the primary generator and
//! each effect), the effects list, and the anchor controls.

use super::TexForgeApp;
use eframe::egui::{self, RichText};
use texforge::anchor_rules::{allowed_anchor_sources, anchor_mismatch, AnchorCtx, AnchorSlot};
use texforge::document::{AnchorSource, Document, GeneratorParams, LayerId, LayerKind, MaskEffect, MaskGenerator, MaskOp, ProceduralKind, WorldGenParams, MASK_STACK_MAX};
use texforge::engine::bake::BakeStatus;

/// The paint layers that can be referenced by an `Anchor` generator of layer `of`: the ones
/// with the anchor flag set (`Layer::anchor`), as (id, name).
pub(super) fn anchor_choices(doc: &Document, of: LayerId) -> Vec<(LayerId, String)> {
    doc.layers
        .iter()
        .filter(|l| l.kind == LayerKind::Paint && l.anchor && l.id != of)
        .map(|l| (l.id, l.name.clone()))
        .collect()
}

/// Editor of one generator: its mode, the level / contrast / noise / invert controls, the
/// world-space and baked-map controls, and the anchor controls. Returns true if the user wants
/// the bake window.
pub(super) fn generator_editor(
    ui: &mut egui::Ui,
    salt: &str,
    g: &mut GeneratorParams,
    w: &mut WorldGenParams,
    status: &BakeStatus,
    anchors: &[(LayerId, String)],
    anchor: AnchorCtx,
) -> bool {
    let mut open_window = false;
    egui::ComboBox::from_id_salt(format!("{salt}_mode")).selected_text(g.mode.label()).show_ui(ui, |ui| {
        for m in MaskGenerator::ALL {
            ui.selectable_value(&mut g.mode, m, m.label());
        }
    });
    if g.mode == MaskGenerator::None {
        return false;
    }
    if g.mode == MaskGenerator::HeightBlend {
        ui.weak("Shows where this layer's height rises above the stack below (folders: the folder's own stack).");
        egui::Grid::new(format!("{salt}_hb")).num_columns(2).spacing([8.0, 4.0]).show(ui, |ui| {
            // `level` is stored 0..1; the slider shows the offset in -1..1 (0 = same height).
            let mut offset = g.level * 2.0 - 1.0;
            ui.label("Height offset");
            if ui.add(egui::Slider::new(&mut offset, -1.0..=1.0)).changed() {
                g.level = (offset + 1.0) * 0.5;
            }
            ui.end_row();
            ui.label("Sharpness");
            ui.add(egui::Slider::new(&mut g.contrast, 0.0..=1.0));
            ui.end_row();
            ui.label("Invert");
            ui.checkbox(&mut g.invert, "");
            ui.end_row();
        });
        return false;
    }
    egui::Grid::new(format!("{salt}_grid")).num_columns(2).spacing([8.0, 4.0]).show(ui, |ui| {
        // Anchors copy the painted content as it is, so the threshold controls don't apply.
        if g.mode != MaskGenerator::Anchor {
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
        }
        ui.label("Invert");
        ui.checkbox(&mut g.invert, "");
        ui.end_row();
    });
    if g.mode == MaskGenerator::Anchor {
        anchor_controls(ui, salt, w, anchors, anchor);
    }
    if g.mode == MaskGenerator::Pattern {
        pattern_controls(ui, salt, w);
    }
    if TexForgeApp::bake_generator_ui(ui, g.mode, w, status) {
        open_window = true;
    }
    open_window
}

/// The pattern combo, scale and projection of a `Pattern` generator.
fn pattern_controls(ui: &mut egui::Ui, salt: &str, w: &mut WorldGenParams) {
    egui::Grid::new(format!("{salt}_pattern")).num_columns(2).spacing([8.0, 4.0]).show(ui, |ui| {
        ui.label("Pattern");
        egui::ComboBox::from_id_salt(format!("{salt}_pattern_kind")).selected_text(w.pattern.label()).show_ui(ui, |ui| {
            for k in ProceduralKind::ALL {
                ui.selectable_value(&mut w.pattern, k, k.label());
            }
        });
        ui.end_row();
        ui.label("Pattern scale");
        ui.add(egui::Slider::new(&mut w.pattern_scale, 0.5..=60.0).logarithmic(true));
        ui.end_row();
        ui.label("Projection");
        ui.horizontal(|ui| {
            ui.selectable_value(&mut w.pattern_uv, false, "Object (triplanar)");
            ui.selectable_value(&mut w.pattern_uv, true, "UV");
        });
        ui.end_row();
    });
}

/// The anchor layer combo and the channel combo of an `Anchor` generator.
fn anchor_controls(ui: &mut egui::Ui, salt: &str, w: &mut WorldGenParams, anchors: &[(LayerId, String)], anchor: AnchorCtx) {
    let current = match w.anchor_layer {
        None => "None".to_string(),
        Some(id) => anchors.iter().find(|(a, _)| *a == id).map(|(_, n)| n.clone()).unwrap_or_else(|| "(missing layer)".into()),
    };
    egui::Grid::new(format!("{salt}_anchor")).num_columns(2).spacing([8.0, 4.0]).show(ui, |ui| {
        ui.label("Anchor");
        egui::ComboBox::from_id_salt(format!("{salt}_anchor_layer")).selected_text(current).show_ui(ui, |ui| {
            ui.selectable_value(&mut w.anchor_layer, None, "None");
            for (id, name) in anchors {
                ui.selectable_value(&mut w.anchor_layer, Some(*id), name);
            }
        });
        ui.end_row();
        ui.label("Read");
        egui::ComboBox::from_id_salt(format!("{salt}_anchor_src")).selected_text(w.anchor_source.label()).show_ui(ui, |ui| {
            for s in allowed_anchor_sources(anchor.lead, anchor.slot) {
                ui.selectable_value(&mut w.anchor_source, s, s.label());
            }
        });
        ui.end_row();
    });
    if let Some(msg) = anchor_mismatch(anchor.lead, anchor.slot, w.anchor_source) {
        ui.label(RichText::new(format!("Warning: {msg}")).color(egui::Color32::from_rgb(230, 170, 60)));
    }
    if anchors.is_empty() {
        ui.label(RichText::new("No anchor layers yet: tick Anchor on a paint layer.").small().weak());
    } else {
        ui.label(RichText::new("Anchors read the paint layer's content. Keep the anchor below this layer.").small().weak());
    }
}

/// The effects of a layer's mask stack: each one's enable, op, opacity and generator, plus
/// add, remove and reorder. Returns true if the user wants the bake window.
pub(super) fn effects_editor(
    ui: &mut egui::Ui,
    stack: &mut Vec<MaskEffect>,
    status: &BakeStatus,
    anchors: &[(LayerId, String)],
    lead: Option<(AnchorSlot, AnchorSource)>,
) -> bool {
    let mut open_window = false;
    let n = stack.len();
    let mut remove = None;
    let mut swap = None;
    ui.label(RichText::new("Effects: combined in order with the generator above").small().weak());
    for (i, e) in stack.iter_mut().enumerate() {
        let title = format!("{}. {}", i + 1, e.generator.mode.label());
        egui::CollapsingHeader::new(title).id_salt(("mask_fx", i)).default_open(true).show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.checkbox(&mut e.enabled, "On");
                egui::ComboBox::from_id_salt(("mask_fx_op", i)).selected_text(e.op.label()).show_ui(ui, |ui| {
                    for op in MaskOp::ALL {
                        ui.selectable_value(&mut e.op, op, op.label());
                    }
                });
                ui.add(egui::Slider::new(&mut e.opacity, 0.0..=1.0)).on_hover_text("Opacity of this effect");
            });
            ui.horizontal(|ui| {
                if ui.add_enabled(i > 0, egui::Button::new("Up").small()).clicked() {
                    swap = Some(i - 1);
                }
                if ui.add_enabled(i + 1 < n, egui::Button::new("Down").small()).clicked() {
                    swap = Some(i);
                }
                if ui.small_button("Remove").clicked() {
                    remove = Some(i);
                }
            });
            let anchor = AnchorCtx { slot: AnchorSlot::Stack(i), lead };
            if generator_editor(ui, &format!("mask_fx_gen{i}"), &mut e.generator, &mut e.world, status, anchors, anchor) {
                open_window = true;
            }
        });
    }
    if let Some(i) = remove {
        stack.remove(i);
    }
    if let Some(i) = swap {
        stack.swap(i, i + 1);
    }
    let full = stack.len() >= MASK_STACK_MAX;
    if ui.add_enabled(!full, egui::Button::new("Add effect")).on_disabled_hover_text("A layer holds up to 3 extra effects").clicked() {
        stack.push(MaskEffect::default());
    }
    open_window
}
