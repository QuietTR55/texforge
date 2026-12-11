//! The "Mask effects" window (layer panel > Mask > Mask effects…): blur, levels, grow / shrink,
//! sharpen and a gradient fill on the mask of one layer. With "Live preview" on, the result shows
//! on the model while the window is open (`Engine::mask_preview`; nothing is stored). Apply runs
//! the effect on the mask as one undo step (Ctrl+Z reverts it).

use super::*;
use texforge::engine::maskfx::MaskFx;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum MaskOp {
    Blur,
    Levels,
    Grow,
    Sharpen,
    Gradient,
}

impl MaskOp {
    const ALL: [MaskOp; 5] = [MaskOp::Blur, MaskOp::Levels, MaskOp::Grow, MaskOp::Sharpen, MaskOp::Gradient];

    fn label(self) -> &'static str {
        match self {
            MaskOp::Blur => "Blur",
            MaskOp::Levels => "Levels",
            MaskOp::Grow => "Grow / shrink",
            MaskOp::Sharpen => "Sharpen",
            MaskOp::Gradient => "Gradient fill",
        }
    }
}

/// The window's state: the layer it applies to and the parameters of every effect.
#[derive(Clone)]
pub(super) struct MaskFxUi {
    pub open: bool,
    layer: Option<LayerId>,
    op: MaskOp,
    blur: f32,
    in_black: f32,
    in_white: f32,
    gamma: f32,
    out_black: f32,
    out_white: f32,
    grow: i32,
    sharpen: f32,
    from: [f32; 2],
    to: [f32; 2],
    preview: bool,
    /// The preview currently shown: layer and effect.
    shown: Option<(LayerId, MaskFx)>,
}

impl Default for MaskFxUi {
    fn default() -> Self {
        MaskFxUi {
            open: false,
            layer: None,
            op: MaskOp::Blur,
            blur: 3.0,
            in_black: 0.0,
            in_white: 1.0,
            gamma: 1.0,
            out_black: 0.0,
            out_white: 1.0,
            grow: 2,
            sharpen: 0.5,
            from: [0.0, 0.0],
            to: [1.0, 0.0],
            preview: true,
            shown: None,
        }
    }
}

impl TexForgeApp {
    /// Opens the window on layer `id`.
    pub(super) fn open_mask_effects(&mut self, id: LayerId) {
        self.close_mask_preview();
        self.mask_fx_ui.open = true;
        self.mask_fx_ui.layer = Some(id);
    }

    /// Drops the live preview, if one is shown.
    fn close_mask_preview(&mut self) {
        self.engine.mask_preview_clear();
        self.mask_fx_ui.shown = None;
    }

    /// The effect the window's controls describe.
    fn mask_fx_of(s: &MaskFxUi) -> MaskFx {
        match s.op {
            MaskOp::Blur => MaskFx::Blur { radius: s.blur },
            MaskOp::Levels => MaskFx::Levels { input: [s.in_black, s.in_white], gamma: s.gamma, output: [s.out_black, s.out_white] },
            MaskOp::Grow => MaskFx::Grow { px: s.grow },
            MaskOp::Sharpen => MaskFx::Sharpen { amount: s.sharpen },
            MaskOp::Gradient => MaskFx::Gradient { from: s.from, to: s.to },
        }
    }

    pub(super) fn mask_fx_window(&mut self, ctx: &egui::Context) {
        if !self.mask_fx_ui.open {
            self.close_mask_preview();
            return;
        }
        let Some(id) = self.mask_fx_ui.layer else {
            self.mask_fx_ui.open = false;
            self.close_mask_preview();
            return;
        };
        let Some(name) = self.doc.layer(id).map(|l| l.name.clone()) else {
            self.mask_fx_ui.open = false;
            self.close_mask_preview();
            return;
        };
        let mut st = std::mem::take(&mut self.mask_fx_ui);
        let mut open = st.open;
        let mut apply = false;
        egui::Window::new("Mask effects").open(&mut open).resizable(false).collapsible(false).show(ctx, |ui| {
            ui.label(format!("Layer: {name}"));
            ui.horizontal(|ui| {
                ui.label("Effect");
                egui::ComboBox::from_id_salt("mask_fx_op").selected_text(st.op.label()).show_ui(ui, |ui| {
                    for op in MaskOp::ALL {
                        ui.selectable_value(&mut st.op, op, op.label());
                    }
                });
            });
            ui.separator();
            match st.op {
                MaskOp::Blur => {
                    ui.add(egui::Slider::new(&mut st.blur, 0.5..=64.0).text("Radius (texels)"));
                }
                MaskOp::Levels => {
                    ui.add(egui::Slider::new(&mut st.in_black, 0.0..=1.0).text("Input black"));
                    ui.add(egui::Slider::new(&mut st.in_white, 0.0..=1.0).text("Input white"));
                    ui.add(egui::Slider::new(&mut st.gamma, 0.1..=4.0).logarithmic(true).text("Gamma"));
                    ui.add(egui::Slider::new(&mut st.out_black, 0.0..=1.0).text("Output black"));
                    ui.add(egui::Slider::new(&mut st.out_white, 0.0..=1.0).text("Output white"));
                }
                MaskOp::Grow => {
                    ui.add(egui::Slider::new(&mut st.grow, -32..=32).text("Texels (negative shrinks)"));
                }
                MaskOp::Sharpen => {
                    ui.add(egui::Slider::new(&mut st.sharpen, 0.0..=4.0).text("Amount"));
                }
                MaskOp::Gradient => {
                    ui.label("Mask UV space: (0, 0) is the first texel. 0 at 'from', 1 at 'to'.");
                    ui.horizontal(|ui| {
                        ui.label("From");
                        ui.add(egui::DragValue::new(&mut st.from[0]).speed(0.01));
                        ui.add(egui::DragValue::new(&mut st.from[1]).speed(0.01));
                    });
                    ui.horizontal(|ui| {
                        ui.label("To");
                        ui.add(egui::DragValue::new(&mut st.to[0]).speed(0.01));
                        ui.add(egui::DragValue::new(&mut st.to[1]).speed(0.01));
                    });
                }
            }
            ui.separator();
            ui.horizontal(|ui| {
                if ui.button("Apply").clicked() {
                    apply = true;
                }
                ui.weak("Ctrl+Z reverts");
            });
            ui.checkbox(&mut st.preview, "Live preview");
        });
        st.open = open;
        // Keep the preview in step with the controls: a new effect or layer replaces it, turning
        // it off drops it. Apply runs with the preview dropped.
        let want = (st.preview && !apply && open).then(|| (id, Self::mask_fx_of(&st)));
        if want != st.shown {
            match want {
                Some((lid, fx)) => {
                    self.engine.mask_preview(&self.doc, lid, fx);
                }
                None => self.engine.mask_preview_clear(),
            }
            st.shown = want;
        }
        self.mask_fx_ui = st;
        if apply {
            self.apply_mask_fx(id);
        }
    }

    /// Runs the window's current effect on the mask of layer `id`.
    fn apply_mask_fx(&mut self, id: LayerId) {
        self.commit_layer_edit();
        self.close_mask_preview();
        self.engine.sync_locks(&self.doc);
        let s = self.mask_fx_ui.clone();
        let ok = self.engine.mask_fx_apply(&self.doc, id, Self::mask_fx_of(&s));
        self.status = if ok {
            format!("Applied {} to the mask", s.op.label().to_lowercase())
        } else {
            "Could not apply the mask effect (the layer is locked, or the gradient points coincide)".into()
        };
    }
}
