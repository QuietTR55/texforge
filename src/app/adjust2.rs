//! Adjustment layer controls beyond HSV and Levels: gradient map, color balance, invert,
//! posterize and threshold. Each section is collapsible.

use super::*;

impl TexForgeApp {
    /// The sections of an adjustment layer below Levels. Edits go through the layer's
    /// property panel, so they are undoable like the other adjustment settings.
    pub(super) fn adjust_more_ui(ui: &mut egui::Ui, a: &mut Adjustments) {
        egui::CollapsingHeader::new("Gradient map").id_salt("adj_gradient").default_open(false).show(ui, |ui| {
            ui.checkbox(&mut a.gradient_enabled, "Enabled");
            ui.add(egui::Slider::new(&mut a.gradient_mix, 0.0..=1.0).text("Mix"));
            Self::gradient_preview(ui, a);
            let mut remove = None;
            for i in 0..a.gradient_count {
                ui.horizontal(|ui| {
                    ui.add(egui::Slider::new(&mut a.gradient[i].pos, 0.0..=1.0).text("Pos"));
                    ui.color_edit_button_rgb(&mut a.gradient[i].color);
                    if ui.add_enabled(a.gradient_count > 2, egui::Button::new("Remove")).clicked() {
                        remove = Some(i);
                    }
                });
            }
            if let Some(i) = remove {
                for j in i..a.gradient_count - 1 {
                    a.gradient[j] = a.gradient[j + 1];
                }
                a.gradient_count -= 1;
            }
            if a.gradient_count < MAX_GRADIENT_STOPS && ui.button("+ Stop").clicked() {
                a.gradient[a.gradient_count] = GradientStop { pos: 0.5, color: a.gradient_at(0.5) };
                a.gradient_count += 1;
            }
        });

        egui::CollapsingHeader::new("Color balance").id_salt("adj_balance").default_open(false).show(ui, |ui| {
            for (row, tone) in ["Shadows", "Midtones", "Highlights"].into_iter().enumerate() {
                ui.label(tone);
                for (ch, name) in ["R", "G", "B"].into_iter().enumerate() {
                    ui.add(egui::Slider::new(&mut a.balance[row][ch], -1.0..=1.0).text(name));
                }
            }
        });

        egui::CollapsingHeader::new("Invert").id_salt("adj_invert").default_open(false).show(ui, |ui| {
            ui.horizontal(|ui| {
                for (on, name) in a.invert.iter_mut().zip(["Color", "Rough", "Metal", "Height"]) {
                    ui.checkbox(on, name);
                }
            });
        });

        egui::CollapsingHeader::new("Posterize / threshold").id_salt("adj_post").default_open(false).show(ui, |ui| {
            ui.add(egui::Slider::new(&mut a.posterize, 0..=32).text("Levels (0 = off)"));
            ui.checkbox(&mut a.threshold_enabled, "Threshold");
            ui.add_enabled(a.threshold_enabled, egui::Slider::new(&mut a.threshold, 0.0..=1.0).text("Level"));
        });
    }

    /// A strip showing the gradient map from black (left) to white (right) by luminance.
    fn gradient_preview(ui: &mut egui::Ui, a: &Adjustments) {
        let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width().min(220.0), 14.0), Sense::hover());
        let painter = ui.painter_at(rect);
        let n = 64;
        let to8 = |c: [f32; 3]| Color32::from_rgb((c[0] * 255.0) as u8, (c[1] * 255.0) as u8, (c[2] * 255.0) as u8);
        for k in 0..n {
            let (t0, t1) = (k as f32 / n as f32, (k + 1) as f32 / n as f32);
            let x0 = rect.left() + rect.width() * t0;
            let x1 = rect.left() + rect.width() * t1;
            let cell = egui::Rect::from_min_max(Pos2::new(x0, rect.top()), Pos2::new(x1, rect.bottom()));
            painter.rect_filled(cell, 0.0, to8(a.gradient_at((t0 + t1) * 0.5)));
        }
    }
}
