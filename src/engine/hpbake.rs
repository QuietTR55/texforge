//! High-poly normal bake on the engine side: the baked tangent-space normal texture (used by
//! the viewport), its CPU copy (used by export and project files), and a background job.

use super::{create_tex, Engine, Tex};
use crate::wgpu;
use crate::hpbake::{self, HpBakeSettings};
use crate::mesh::Mesh;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::Arc;
use std::thread::JoinHandle;

pub struct HpState {
    /// Settings for the next bake; also saved with the project.
    pub settings: HpBakeSettings,
    /// Baked normal map at engine resolution (Rgba8Unorm, rgb = encoded normal).
    tex: Option<Tex>,
    /// 1×1 flat normal, bound while nothing is baked: the viewport then shades the height only.
    flat: Tex,
    /// CPU copy of the baked normals, encoded 0..1, row-major.
    cpu: Option<Vec<[f32; 3]>>,
    job: Option<Job>,
}

struct Job {
    handle: JoinHandle<Option<Vec<[f32; 3]>>>,
    progress: Arc<AtomicU32>,
    cancel: Arc<AtomicBool>,
    total: u32,
}

const FMT_HP: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;

fn encode(data: &[[f32; 3]]) -> Vec<u8> {
    data.iter()
        .flat_map(|c| c.map(|v| (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u8).into_iter().chain([255]))
        .collect()
}

fn upload(device: &wgpu::Device, queue: &wgpu::Queue, n: u32, data: &[[f32; 3]]) -> Tex {
    let tex = create_tex(device, "hp_normal", n, n, FMT_HP, wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST);
    queue.write_texture(
        tex.texture.as_image_copy(),
        &encode(data),
        wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(4 * n), rows_per_image: None },
        wgpu::Extent3d { width: n, height: n, depth_or_array_layers: 1 },
    );
    tex
}

impl HpState {
    pub(super) fn new(device: &wgpu::Device, queue: &wgpu::Queue) -> HpState {
        HpState {
            settings: HpBakeSettings::default(),
            tex: None,
            flat: upload(device, queue, 1, &[[0.5, 0.5, 1.0]]),
            cpu: None,
            job: None,
        }
    }

    /// View bound to the viewport as the baked normal (the flat 1×1 one when nothing is baked).
    pub(super) fn view(&self) -> &wgpu::TextureView {
        &self.tex.as_ref().unwrap_or(&self.flat).view
    }
}

impl Engine {
    /// Starts a bake of `high` onto the current mesh in the background. Any running bake is
    /// cancelled. Progress comes from `poll_hp_bake`.
    pub fn start_hp_bake(&mut self, high: Mesh) {
        self.cancel_hp_bake();
        let low = self.mesh.clone();
        let settings = self.hp.settings;
        let n = self.res;
        let progress = Arc::new(AtomicU32::new(0));
        let cancel = Arc::new(AtomicBool::new(false));
        let (p, c) = (progress.clone(), cancel.clone());
        let handle = std::thread::spawn(move || hpbake::bake_normal_map(&low, &high, n, &settings, Some(&p), Some(&c)));
        self.hp.job = Some(Job { handle, progress, cancel, total: n });
    }

    /// Bake on this thread. Returns whether a normal map was stored.
    pub fn hp_bake_blocking(&mut self, high: &Mesh) -> bool {
        self.cancel_hp_bake();
        self.hp.job = None;
        let n = self.res;
        match hpbake::bake_normal_map(&self.mesh, high, n, &self.hp.settings, None, None) {
            Some(data) => self.set_baked_normal(n, data),
            None => false,
        }
    }

    /// Whether a background bake is still running.
    pub fn hp_bake_running(&self) -> bool {
        self.hp.job.is_some()
    }

    /// While a bake runs, returns (rows done, rows total). Once it finishes, the result is
    /// stored (if it was not cancelled) and this returns None.
    pub fn poll_hp_bake(&mut self) -> Option<(u32, u32)> {
        let job = self.hp.job.as_ref()?;
        if !job.handle.is_finished() {
            return Some((job.progress.load(Ordering::Relaxed), job.total));
        }
        let job = self.hp.job.take()?;
        if let Ok(Some(data)) = job.handle.join() {
            let n = self.res;
            self.set_baked_normal(n, data);
        }
        None
    }

    /// Asks a running bake to stop. It ends at the next row, and `poll_hp_bake` reports it.
    pub fn cancel_hp_bake(&mut self) {
        if let Some(job) = &self.hp.job {
            job.cancel.store(true, Ordering::Relaxed);
        }
    }

    pub fn has_baked_normal(&self) -> bool {
        self.hp.cpu.is_some()
    }

    pub fn clear_baked_normal(&mut self) {
        self.cancel_hp_bake();
        self.hp.job = None;
        if self.hp.cpu.take().is_some() {
            self.revision += 1;
        }
        self.hp.tex = None;
        self.sync_hp_view();
    }

    /// CPU copy of the baked normals (encoded 0..1, row-major, engine resolution).
    pub fn read_baked_normal(&self) -> Option<Vec<[f32; 3]>> {
        self.hp.cpu.clone()
    }

    /// Stores a baked normal map computed elsewhere (e.g. loaded from a project). `n` must be
    /// the engine resolution. Returns false if the size does not match.
    pub fn set_baked_normal(&mut self, n: u32, data: Vec<[f32; 3]>) -> bool {
        if n != self.res || data.len() != (n as usize) * (n as usize) {
            return false;
        }
        self.hp.tex = Some(upload(&self.device, &self.queue, n, &data));
        self.hp.cpu = Some(data);
        self.sync_hp_view();
        self.revision += 1;
        true
    }

    /// Drops the baked normal and any running bake. Called when the mesh or resolution changes,
    /// since the baked texels no longer line up with the surface.
    pub(super) fn hp_invalidate(&mut self) {
        self.cancel_hp_bake();
        self.hp.job = None;
        self.hp.tex = None;
        self.hp.cpu = None;
        self.sync_hp_view();
    }

    /// The viewport reads the baked normal through the bake maps' bind group.
    fn sync_hp_view(&mut self) {
        self.bakes.set_hp_view(&self.device, self.hp.view());
    }
}
