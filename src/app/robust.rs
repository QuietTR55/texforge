//! Editor robustness: GPU error and device-loss handling, the GPU memory confirmation,
//! autosave before risky operations, and the Help entries (log folder, system info).

use super::TexForgeApp;
use eframe::egui;
use std::sync::{Arc, Mutex};
use texforge::robust;
use texforge::wgpu;

/// State shared with the wgpu callbacks, which run on other threads.
#[derive(Default)]
pub(super) struct RobustState {
    /// Validation errors reported by wgpu, waiting to be shown in the status bar.
    errors: Arc<Mutex<Vec<String>>>,
    /// Set once the device is lost; the editor stops issuing GPU work after that.
    device_lost: Arc<Mutex<Option<String>>>,
    /// A resolution that needs more GPU memory than the budget, waiting for confirmation.
    pub(super) mem_confirm: Option<(u32, u64)>,
}

impl RobustState {
    /// Installs the wgpu error and device-lost handlers. Validation errors are logged and
    /// queued for the status bar instead of the default panic.
    pub(super) fn install(device: &wgpu::Device) -> Self {
        let state = RobustState::default();
        let errors = state.errors.clone();
        device.on_uncaptured_error(Arc::new(move |e: wgpu::Error| {
            let msg = e.to_string();
            log::error!("GPU error: {msg}");
            if let Ok(mut q) = errors.lock() {
                if q.len() < 32 {
                    q.push(msg);
                }
            }
        }));
        let lost = state.device_lost.clone();
        device.set_device_lost_callback(Box::new(move |reason, msg| {
            log::error!("GPU device lost ({reason:?}): {msg}");
            if let Ok(mut l) = lost.lock() {
                *l = Some(format!("{reason:?}: {msg}"));
            }
        }));
        state
    }

    pub(super) fn lost_reason(&self) -> Option<String> {
        self.device_lost.lock().ok().and_then(|l| l.clone())
    }
}

/// Opens a folder in the platform file browser (best effort).
fn reveal_folder(dir: &std::path::Path) {
    let opener = if cfg!(target_os = "windows") {
        "explorer"
    } else if cfg!(target_os = "macos") {
        "open"
    } else {
        "xdg-open"
    };
    if let Err(e) = std::process::Command::new(opener).arg(dir).spawn() {
        log::warn!("could not open {}: {e}", dir.display());
    }
}

impl TexForgeApp {
    /// Moves queued wgpu errors into the status bar.
    pub(super) fn poll_gpu_errors(&mut self) {
        let pending: Vec<String> = self.robust.errors.lock().map(|mut q| q.drain(..).collect()).unwrap_or_default();
        if let Some(last) = pending.last() {
            self.status = format!("GPU error (see the log): {last}");
        }
    }

    /// Forces an autosave before an operation that may lose work (resolution change, mesh
    /// load, smart material, flatten). Skipped when nothing is unsaved or the last autosave
    /// is under 30 s old.
    pub(super) fn autosave_before_risky(&mut self) {
        if !self.is_dirty() || self.recovery_offer.is_some() {
            return;
        }
        if self.autosaved.1.elapsed() < std::time::Duration::from_secs(30) && self.autosaved.0 == self.engine.revision {
            return;
        }
        self.write_autosave();
    }

    /// Modal shown after the device is lost. Nothing more is drawn or computed.
    pub(super) fn device_lost_window(&mut self, ctx: &egui::Context) {
        let Some(reason) = self.robust.lost_reason() else { return };
        let autosave = super::recovery_dir().map(|d| d.display().to_string()).unwrap_or_else(|| "(no storage folder)".into());
        egui::Modal::new(egui::Id::unique("device_lost")).show(ctx, |ui| {
            ui.set_max_width(420.0);
            ui.heading("The GPU device was lost");
            ui.add_space(4.0);
            ui.label(format!(
                "The graphics device stopped responding ({reason}). Your last autosave is at {autosave}. Restart TexForge to continue."
            ));
            ui.add_space(8.0);
            if ui.button("Quit").clicked() {
                self.allow_close = true;
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
        });
    }

    /// Asks before a resolution change that would exceed the GPU memory budget.
    pub(super) fn memory_window(&mut self, ctx: &egui::Context) {
        let Some((res, bytes)) = self.robust.mem_confirm else { return };
        let mut choice = None;
        egui::Modal::new(egui::Id::unique("gpu_memory")).show(ctx, |ui| {
            ui.set_max_width(400.0);
            ui.heading("Large texture");
            ui.add_space(4.0);
            ui.label(format!(
                "{res}×{res} needs about {} of GPU memory, above the {} budget. It may be slow or fail on this GPU.",
                fmt_bytes(bytes),
                fmt_bytes(robust::DEFAULT_GPU_BUDGET)
            ));
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                if ui.button("Continue").clicked() {
                    choice = Some(true);
                }
                if ui.button("Cancel").clicked() {
                    choice = Some(false);
                }
            });
        });
        match choice {
            Some(true) => {
                self.robust.mem_confirm = None;
                self.apply_resolution(res);
            }
            Some(false) => self.robust.mem_confirm = None,
            None => {}
        }
    }

    /// Help menu entries.
    pub(super) fn help_robust_items(&mut self, ui: &mut egui::Ui) {
        if ui.button("Open log folder").clicked() {
            match texforge::logging::log_dir() {
                Some(dir) => reveal_folder(&dir),
                None => self.status = "No storage folder on this system".into(),
            }
            ui.close();
        }
        if ui.button("Copy system info").clicked() {
            let info = self.system_info();
            ui.ctx().copy_text(info);
            self.status = "Copied system info to the clipboard".into();
            ui.close();
        }
    }

    /// Plain-text summary for bug reports.
    pub(super) fn system_info(&self) -> String {
        let a = self.render_state.adapter.get_info();
        format!(
            "TexForge {}\nOS: {} {}\nGPU: {} ({:?}, {:?})\nDriver: {} {}\nResolution: {}²\nLayers: {}\nGPU memory estimate: {}\n",
            env!("CARGO_PKG_VERSION"),
            std::env::consts::OS,
            std::env::consts::ARCH,
            a.name,
            a.backend,
            a.device_type,
            a.driver,
            a.driver_info,
            self.engine.res,
            self.doc.layers.len(),
            fmt_bytes(self.engine.gpu_memory_estimate()),
        )
    }
}

/// "1.5 GB" / "52 MB" style size for messages and tooltips.
pub(super) fn fmt_bytes(b: u64) -> String {
    const GB: f64 = (1u64 << 30) as f64;
    const MB: f64 = (1u64 << 20) as f64;
    if b as f64 >= GB {
        format!("{:.1} GB", b as f64 / GB)
    } else {
        format!("{:.0} MB", b as f64 / MB)
    }
}
