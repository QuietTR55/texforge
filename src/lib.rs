//! TexForge — a GPU 3D texture painter.

/// Re-exported so the app, the engine and egui all share one wgpu version.
pub use eframe::egui_wgpu::wgpu;

pub mod alpha;
pub mod brush_preview;
pub mod anchor_rules;
pub mod autouv;
pub mod obj_export;
pub mod bvh;
pub mod camera;
pub mod display_prefs;
pub mod document;
pub mod engine;
pub mod environment;
pub mod export;
pub mod export_cli;
pub mod export_template;
pub mod fbx;
pub mod fbx_ascii;
pub mod gltf_export;
pub mod idmap;
pub mod lasso;
pub mod logging;
pub mod hpbake;
pub mod mesh;
pub mod mesh_maps;
pub mod mesh_topology;
pub mod palette;
pub mod path_curve;
pub mod presets;
pub mod robust;
pub mod prefs;
pub mod uv_stats;
pub mod project;
pub mod shortcuts;
pub mod symmetry_overlay;
pub mod smart_material;
pub mod smart_mask;
pub mod thumbs;
pub mod texset_import;
pub mod turntable;

/// Creates a headless device (used by tests and the CLI).
pub fn headless_device() -> anyhow::Result<(wgpu::Device, wgpu::Queue, String)> {
    // Creating instances on several threads at once crashes some drivers (NVIDIA's EGL setup,
    // probed by wgpu's GL backend, segfaults), which parallel tests do. One at a time.
    static CREATE: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _one_at_a_time = CREATE.lock().unwrap_or_else(|e| e.into_inner());
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle_from_env());
    let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
        power_preference: wgpu::PowerPreference::HighPerformance,
        force_fallback_adapter: false,
        compatible_surface: None,
        apply_limit_buckets: false,
    }))?;
    let info = adapter.get_info();
    let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        label: Some("texforge"),
        required_features: wgpu::Features::empty(),
        required_limits: wgpu::Limits::default(),
        ..Default::default()
    }))?;
    Ok((device, queue, format!("{} ({:?})", info.name, info.backend)))
}
