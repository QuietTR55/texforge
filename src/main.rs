//! TexForge — open-source GPU 3D texture painter.

mod app;

use eframe::egui;

fn main() -> eframe::Result {
    texforge::logging::init();
    texforge::logging::install_panic_hook();
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("TexForge")
            .with_inner_size([1600.0, 960.0])
            .with_min_inner_size([900.0, 600.0]),
        renderer: eframe::Renderer::Wgpu,
        ..Default::default()
    };
    eframe::run_native("TexForge", options, Box::new(|cc| Ok(Box::new(app::TexForgeApp::new(cc)?))))
}
