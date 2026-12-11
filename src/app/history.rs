//! The History window (Edit > History, Ctrl+H): every undo step by name, oldest first, with
//! the current position marked and undone steps dimmed. Clicking a row jumps to the state
//! after that step; the first row, "Original", is the state before any step.

use super::*;

#[derive(Default)]
pub(super) struct HistoryUi {
    pub open: bool,
}

impl TexForgeApp {
    pub(super) fn history_window(&mut self, ctx: &egui::Context) {
        if !self.history_ui.open {
            return;
        }
        let steps = self.engine.history();
        let current = self.engine.undo_len().0;
        let used = self.engine.history_bytes() >> 20;
        let budget = self.engine.undo_budget >> 20;
        let mut jump = None;
        let mut open = self.history_ui.open;
        egui::Window::new("History").open(&mut open).default_width(240.0).resizable(true).show(ctx, |ui| {
            ui.label(format!("{} steps, {used} of {budget} MB of undo memory", steps.len()));
            ui.separator();
            egui::ScrollArea::vertical().max_height(360.0).auto_shrink([false, false]).show(ui, |ui| {
                // Row k leaves k steps applied: row 0 is the original state, row k+1 is step k.
                if ui.selectable_label(current == 0, "Original").clicked() {
                    jump = Some(0);
                }
                for (k, (label, undone)) in steps.iter().enumerate() {
                    let text = if *undone { RichText::new(label).weak() } else { RichText::new(label) };
                    if ui.selectable_label(current == k + 1, text).clicked() {
                        jump = Some(k + 1);
                    }
                }
            });
        });
        self.history_ui.open = open;
        if let Some(applied) = jump {
            self.commit_layer_edit();
            self.status = if self.engine.jump_to(&mut self.doc, applied) { "History: jumped" } else { "Could not reach that step" }.into();
        }
    }
}
