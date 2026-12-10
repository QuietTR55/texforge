//! High-poly bake on the engine side: the baked tangent-space normal texture (used by the
//! viewport), its CPU copy (used by export and project files), the high-poly AO (stored in
//! the AO slot of the bakes), the curvature derived from the normal (written over the vertex
//! curvature that the generators read), the ID map (an `IdSource::HighPoly` image), and a
//! background job that produces all of them.

use super::{create_tex, Engine, Tex};
use crate::idmap::IdSource;
use crate::wgpu;
use crate::hpbake::{self, HpBakeSettings, HpMaps, HpWant};
use crate::mesh::Mesh;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::Arc;
use std::thread::JoinHandle;

pub struct HpState {
    /// Settings for the next bake; also saved with the project.
    pub settings: HpBakeSettings,
    /// Which maps the next bake produces.
    pub want: HpWant,
    /// Baked normal map at engine resolution (Rgba8Unorm, rgb = encoded normal).
    tex: Option<Tex>,
    /// 1×1 flat normal, bound while nothing is baked: the viewport then shades the height only.
    flat: Tex,
    /// CPU copy of the baked normals, encoded 0..1, row-major.
    cpu: Option<Vec<[f32; 3]>>,
    /// Curvature derived from the normal, as written over the vertex curvature (0.5 flat).
    curv: Option<Vec<f32>>,
    /// Whether `curv` currently replaces the vertex curvature in the bake map.
    pub(super) curv_applied: bool,
    /// The AO in the bakes came from the high poly. An automatic low-poly bake then leaves it
    /// alone; a manual one replaces it.
    pub(super) ao_from_hp: bool,
    job: Option<Job>,
}

struct Job {
    handle: JoinHandle<Option<HpMaps>>,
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
            want: HpWant::default(),
            tex: None,
            flat: upload(device, queue, 1, &[[0.5, 0.5, 1.0]]),
            cpu: None,
            curv: None,
            curv_applied: false,
            ao_from_hp: false,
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
        let (settings, want) = (self.hp.settings, self.hp.want);
        let n = self.res;
        let progress = Arc::new(AtomicU32::new(0));
        let cancel = Arc::new(AtomicBool::new(false));
        let (p, c) = (progress.clone(), cancel.clone());
        let handle = std::thread::spawn(move || hpbake::bake_maps(&low, &high, n, &settings, want, Some(&p), Some(&c)));
        self.hp.job = Some(Job { handle, progress, cancel, total: n });
    }

    /// Bake on this thread. Returns whether a normal map was stored.
    pub fn hp_bake_blocking(&mut self, high: &Mesh) -> bool {
        self.cancel_hp_bake();
        self.hp.job = None;
        let (n, settings, want) = (self.res, self.hp.settings, self.hp.want);
        match hpbake::bake_maps(&self.mesh, high, n, &settings, want, None, None) {
            Some(maps) => self.store_hp(maps),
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
        if let Ok(Some(maps)) = job.handle.join() {
            self.store_hp(maps);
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

    /// Whether the AO in the bakes comes from the high poly.
    pub fn ao_from_high_poly(&self) -> bool {
        self.hp.ao_from_hp && self.bake_status().ao
    }

    /// Whether the high-poly curvature currently replaces the vertex curvature.
    pub fn has_hp_curvature(&self) -> bool {
        self.hp.curv_applied
    }

    pub fn clear_baked_normal(&mut self) {
        self.cancel_hp_bake();
        self.hp.job = None;
        let had = self.hp.cpu.take().is_some();
        self.hp.tex = None;
        self.restore_vertex_curvature();
        if had {
            self.revision += 1;
        }
    }

    /// CPU copy of the baked normals (encoded 0..1, row-major, engine resolution).
    pub fn read_baked_normal(&self) -> Option<Vec<[f32; 3]>> {
        self.hp.cpu.clone()
    }

    /// CPU copy of the high-poly curvature (0.5 flat, above convex), if it is applied.
    pub fn read_hp_curvature(&self) -> Option<Vec<f32>> {
        self.hp.curv.clone()
    }

    /// Stores a baked normal map computed elsewhere (e.g. loaded from a project). `n` must be
    /// the engine resolution. Returns false if the size does not match. The curvature is
    /// derived from it again, as the settings ask.
    pub fn set_baked_normal(&mut self, n: u32, data: Vec<[f32; 3]>) -> bool {
        if n != self.res || data.len() != (n as usize) * (n as usize) {
            return false;
        }
        self.hp.tex = Some(upload(&self.device, &self.queue, n, &data));
        self.apply_hp_curvature(&data);
        self.hp.cpu = Some(data);
        self.revision += 1;
        true
    }

    /// Writes the curvature of `normal` into the curvature channel (w) of the bake map that
    /// the generators read, or restores the vertex curvature when the settings turn it off.
    fn apply_hp_curvature(&mut self, normal: &[[f32; 3]]) {
        if !self.hp.settings.curvature {
            self.restore_vertex_curvature();
            return;
        }
        let n = self.res;
        let curv = hpbake::curvature_map(normal, n, hpbake::texel_size(&self.mesh, n));
        let mut raw = self.read_texture(&self.bake1);
        for (i, c) in curv.iter().enumerate() {
            raw[i * 8 + 6..i * 8 + 8].copy_from_slice(&half::f16::from_f32(*c).to_le_bytes());
        }
        self.queue.write_texture(
            self.bake1.texture.as_image_copy(),
            &raw,
            wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(8 * n), rows_per_image: None },
            wgpu::Extent3d { width: n, height: n, depth_or_array_layers: 1 },
        );
        self.hp.curv = Some(curv);
        self.hp.curv_applied = true;
        self.composite_dirty = true;
    }

    /// Puts the vertex curvature back into the bake map (a full low-poly bake rewrites it).
    fn restore_vertex_curvature(&mut self) {
        if !self.hp.curv_applied {
            return;
        }
        self.hp.curv_applied = false;
        self.hp.curv = None;
        self.bake();
    }

    /// Stores the maps of a finished high-poly bake. Returns whether a normal map was stored.
    fn store_hp(&mut self, maps: HpMaps) -> bool {
        let n = self.res;
        let mut stored = false;
        if let Some(normal) = maps.normal {
            if self.hp.want.normal {
                stored = self.set_baked_normal(n, normal);
            } else {
                self.apply_hp_curvature(&normal);
            }
        }
        if let Some(ao) = maps.ao {
            self.store_hp_ao(n, &ao);
        }
        if let Some(ids) = maps.ids {
            let raw: Vec<u8> = ids.iter().flatten().copied().collect();
            self.ids.image = Some((n, n, raw));
            self.ids.source = IdSource::HighPoly;
            self.ids_rebuild();
        }
        self.revision += 1;
        stored
    }

    /// Writes high-poly AO into the AO map, keeping the thickness map as it is.
    fn store_hp_ao(&mut self, n: u32, ao: &[f32]) {
        let mut data = self.export_baked();
        data.size = n;
        data.ao = Some(ao.iter().map(|v| (v.clamp(0.0, 1.0) * 65535.0 + 0.5) as u16).collect());
        self.set_baked(&data);
        self.hp.ao_from_hp = true;
    }

    /// Position and normal of the low mesh as baked (world space, RGBA f32). Position alpha is
    /// the coverage. Empty when the mesh has no maps yet.
    pub fn read_low_mesh_maps(&self) -> (Vec<[f32; 4]>, Vec<[f32; 4]>) {
        let decode = |raw: &[u8]| -> Vec<[f32; 4]> {
            raw.as_chunks::<8>().0.iter()
                .map(|c| std::array::from_fn(|k| half::f16::from_le_bytes([c[2 * k], c[2 * k + 1]]).to_f32()))
                .collect()
        };
        (decode(&self.read_texture(&self.bake0)), decode(&self.read_texture(&self.bake1)))
    }

    /// Drops the baked normal, the high-poly AO and curvature, and any running bake. Called
    /// when the mesh or resolution changes, since the baked texels no longer line up with the
    /// surface.
    pub(super) fn hp_invalidate(&mut self) {
        self.cancel_hp_bake();
        self.hp.job = None;
        self.hp.tex = None;
        self.hp.cpu = None;
        self.hp.ao_from_hp = false;
        self.restore_vertex_curvature();
        if self.ids.source == IdSource::HighPoly {
            self.ids.source = IdSource::None;
            self.ids.image = None;
            self.ids_rebuild();
        }
    }
}
