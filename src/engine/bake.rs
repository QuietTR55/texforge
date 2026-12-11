//! Mesh map baking: ambient occlusion and thickness.
//!
//! Both bakes are render passes only. For each of N directions spread over the sphere the
//! mesh is rendered as a depth map through an orthographic camera; a second pass then
//! walks the UV-space texels (position and normal come from `bake0` / `bake1`), projects
//! each into that depth map and accumulates a cosine-weighted result into an RG16F
//! accumulator (R = weighted sum, G = weight). A last pass divides, dilates into the UV
//! padding and writes the final maps, so the result can be shown after every step.
//!
//! - **AO**: the texel counts as visible from a direction when no surface lies between it
//!   and the light, within `distance`. Weight = cos(normal, direction).
//! - **Thickness**: the farthest surface along a ray from the texel into the mesh (the
//!   depth map keeps the maximum depth), capped at `thickness_max`. It is an
//!   approximation: a ray that leaves the mesh and re-enters (a torus hole) measures to the
//!   far side and so is clamped by the cap.
//!
//! A bake is a job that advances a few directions per call (`step_bake`), so the editor
//! stays responsive; `bake_blocking` runs one to the end for scripts and tests. The final
//! maps live in `Bakes::maps` (RGBA16F: R = AO, G = thickness, B / A = AO / thickness
//! baked) and are bound at `@group(1)` of the composite and viewport passes.

use super::{
    begin_pass, bgl, bind_group, color_attachment, create_tex, shader, target, vertex_layout, Bind, Engine, Res, Tex,
    FMT_DEPTH, LAYER_USAGE,
};
use crate::document::{AnchorSource, GeneratorParams, Layer, MaskGenerator, MaskOp, WorldGenParams, COLOR_SELECT_MAX, MASK_STACK_MAX};
use crate::wgpu;
use anyhow::{Context, Result};
use bytemuck::{Pod, Zeroable};
use glam::Vec3;
use serde::{Deserialize, Serialize};
use std::path::Path;
use wgpu::util::DeviceExt;

const FMT_MAPS: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;
const FMT_ACC: wgpu::TextureFormat = wgpu::TextureFormat::Rg16Float;

/// What to bake and how. Saved with the project.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct BakeSettings {
    pub ao: bool,
    pub thickness: bool,
    /// Directions over the sphere (about half of them face any given texel).
    pub samples: u32,
    /// Size of the per-direction depth map.
    pub depth_size: u32,
    /// Depth bias against self-shadowing, as a fraction of the mesh radius.
    pub bias: f32,
    /// Occluders farther away than this don't count (spread of the AO), as a fraction of
    /// the mesh radius. 2 or more covers the whole mesh.
    pub distance: f32,
    /// Longest ray the thickness bake measures, as a fraction of the mesh radius. Thickness
    /// is stored relative to it.
    pub thickness_max: f32,
}

impl Default for BakeSettings {
    fn default() -> Self {
        BakeSettings { ao: true, thickness: false, samples: 96, depth_size: 1024, bias: 0.012, distance: 1.0, thickness_max: 1.0 }
    }
}

impl BakeSettings {
    fn sanitized(mut self) -> Self {
        self.samples = self.samples.clamp(4, 2048);
        self.depth_size = self.depth_size.clamp(128, 4096);
        self.bias = self.bias.clamp(0.0, 0.5);
        self.distance = self.distance.max(0.01);
        self.thickness_max = self.thickness_max.max(0.01);
        self
    }
}

/// What the engine has baked, and the progress of a running bake.
#[derive(Clone, Copy, Debug, Default)]
pub struct BakeStatus {
    pub ao: bool,
    pub thickness: bool,
    /// (directions done, total) of the running job.
    pub progress: Option<(u32, u32)>,
}

/// The baked maps as plain data, for project files. Values are 16-bit.
#[derive(Clone, Debug, Default)]
pub struct BakedData {
    pub settings: Option<BakeSettings>,
    pub size: u32,
    pub ao: Option<Vec<u16>>,
    pub thickness: Option<Vec<u16>>,
}

impl BakedData {
    pub fn is_empty(&self) -> bool {
        self.ao.is_none() && self.thickness.is_none()
    }
}

/// The baked maps read back as floats (0..1), one value per texel.
pub struct BakeImages {
    pub size: u32,
    pub ao: Vec<f32>,
    pub thickness: Vec<f32>,
}

// --------------------------------------------------------------------------------------------
// GPU state

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct DirUniform {
    view_proj: [[f32; 4]; 4],
    dir: [f32; 4],
    p0: [f32; 4],
    p1: [f32; 4],
}

/// Generator parameters for `composite.wgsl` (`GenUniform` there): `group(1) binding(1)`.
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct GenUniform {
    /// xyz: world gradient axis, w: range
    axis: [f32; 4],
    /// xyz: direction towards the light, w: wrap
    light: [f32; 4],
    /// x: gradient offset, y: edge width, z: AO influence on edge wear
    params: [f32; 4],
    /// Color selection: rgb of each selected id color (sRGB 0..1), w unused
    colors: [[f32; 4]; COLOR_SELECT_MAX],
    /// x: number of colors, y: tolerance, z: softness, w unused
    select: [f32; 4],
    /// The extra effects of the mask stack (`MaskEffect`), one `ENT_ROWS` block each:
    /// 0: mode, level, contrast, invert · 1: noise scale, noise amount, op, opacity ·
    /// 2: axis xyz, range · 3: light xyz, wrap · 4: offset, edge width, AO influence,
    /// enabled · 5: anchor valid, anchor source · 6: pattern kind, scale, UV projection.
    ents: [[[f32; 4]; ENT_ROWS]; MASK_STACK_MAX],
    /// The primary generator's anchor: x = valid, y = source (same layout as `ents[..][5]`).
    anchor: [f32; 4],
    /// The primary generator's pattern (same layout as `ents[..][6]`).
    pattern: [f32; 4],
}

const ENT_ROWS: usize = 7;

/// The world-space rows (axis, light, gradient/edge/AO params) of `w`, normalized the way the
/// shader expects them.
fn world_rows(w: &WorldGenParams) -> ([f32; 4], [f32; 4], [f32; 4]) {
    let norm = |v: [f32; 3], fallback: Vec3| Vec3::from(v).try_normalize().unwrap_or(fallback);
    let a = norm(w.axis, Vec3::Y);
    let l = norm(w.light_dir, Vec3::Y);
    (
        [a.x, a.y, a.z, w.axis_range.max(0.01)],
        [l.x, l.y, l.z, w.light_wrap.clamp(0.0, 1.0)],
        [w.axis_offset, w.edge_width.max(1e-4), w.ao_influence.clamp(0.0, 1.0), 0.0],
    )
}

/// Rows of one stack entry (see `GenUniform::ents`). `anchor_ok` is whether this entry may
/// read the layer's anchor.
fn entry_rows(g: &GeneratorParams, w: &WorldGenParams, op: MaskOp, opacity: f32, enabled: bool, anchor_ok: bool) -> [[f32; 4]; ENT_ROWS] {
    let (axis, light, params) = world_rows(w);
    [
        [g.mode.index() as f32, g.level, g.contrast, g.invert as u32 as f32],
        [g.noise_scale, g.noise_amount, op.index() as f32, opacity.clamp(0.0, 1.0)],
        axis,
        light,
        [params[0], params[1], params[2], enabled as u32 as f32],
        [anchor_ok as u32 as f32, w.anchor_source.index() as f32, 0.0, 0.0],
        pattern_row(w),
    ]
}

/// Pattern generator parameters (kind, scale, UV projection) of `w`.
fn pattern_row(w: &WorldGenParams) -> [f32; 4] {
    [w.pattern.index() as f32, w.pattern_scale.max(0.01), w.pattern_uv as u32 as f32, 0.0]
}

/// Whether the layer's anchor is read through the height (H) texture. Only one anchor texture is
/// bound per layer (the fragment stage has 16 sampled textures by default), so it is the first
/// Anchor-mode generator's source (the primary, then the mask stack): height, or else the
/// alpha / luminance of the color (A). Mask-stack Anchor entries with the other kind read nothing.
pub(super) fn anchor_reads_height(layer: &Layer) -> bool {
    let target = layer.anchor_target();
    std::iter::once((&layer.generator, &layer.world))
        .chain(layer.mask_stack.iter().map(|e| (&e.generator, &e.world)))
        .find(|(g, w)| g.mode == MaskGenerator::Anchor && target.is_some() && w.anchor_layer == target)
        .is_some_and(|(_, w)| w.anchor_source == AnchorSource::Height)
}

impl GenUniform {
    /// `anchor_ok`: the layer's anchor layer exists and has textures to read.
    fn new(layer: &Layer, anchor_ok: bool) -> Self {
        let cs = &layer.color_select;
        let (axis, light, params) = world_rows(&layer.world);
        let mut colors = [[0.0; 4]; COLOR_SELECT_MAX];
        let count = cs.colors.len().min(COLOR_SELECT_MAX);
        for (dst, c) in colors.iter_mut().zip(&cs.colors) {
            *dst = [c[0], c[1], c[2], 0.0];
        }
        // Only the layer's one anchor layer is bound, so entries that name another one are
        // invalid.
        let target = layer.anchor_target();
        let height_bound = anchor_reads_height(layer);
        let ok = |g: &GeneratorParams, w: &WorldGenParams| {
            anchor_ok
                && target.is_some()
                && g.mode == MaskGenerator::Anchor
                && w.anchor_layer == target
                && (w.anchor_source == AnchorSource::Height) == height_bound
        };
        let mut ents = [[[0.0; 4]; ENT_ROWS]; MASK_STACK_MAX];
        for (dst, e) in ents.iter_mut().zip(&layer.mask_stack) {
            *dst = entry_rows(&e.generator, &e.world, e.op, e.opacity, e.enabled, ok(&e.generator, &e.world));
        }
        let primary_ok = ok(&layer.generator, &layer.world);
        GenUniform {
            axis,
            light,
            params,
            colors,
            select: [count as f32, cs.tolerance.max(0.0), cs.soft.max(0.0), 0.0],
            ents,
            anchor: [primary_ok as u32 as f32, layer.world.anchor_source.index() as f32, 0.0, 0.0],
            pattern: pattern_row(&layer.world),
        }
    }
}

struct BakePipes {
    depth_min: wgpu::RenderPipeline,
    depth_max: wgpu::RenderPipeline,
    ao: wgpu::RenderPipeline,
    thickness: wgpu::RenderPipeline,
    seed: wgpu::RenderPipeline,
    resolve: wgpu::RenderPipeline,
    l_depth: wgpu::BindGroupLayout,
    l_dir: wgpu::BindGroupLayout,
    l_seed: wgpu::BindGroupLayout,
    l_resolve: wgpu::BindGroupLayout,
}

struct BakeJob {
    settings: BakeSettings,
    /// Started by the editor on its own (after a load or a mesh change).
    auto: bool,
    dirs: Vec<Vec3>,
    next: usize,
    center: Vec3,
    radius: f32,
    depth_min: Tex,
    depth_max: Tex,
    ao_acc: Tex,
    th_acc: Tex,
}

pub struct Bakes {
    maps: Tex,
    ao_valid: bool,
    th_valid: bool,
    /// The settings of the last bake (or those loaded with the project).
    pub settings: BakeSettings,
    job: Option<BakeJob>,
    pipes: Option<BakePipes>,
    /// Layout of `@group(1)` in the composite pass: the maps, the generator uniform and the
    /// color ID map (binding 2, `engine/idmask.rs`).
    pub(super) comp_layout: wgpu::BindGroupLayout,
    /// Layout of `@group(2)` in the viewport pass: the maps, the color ID map (binding 1), the
    /// high-poly baked normal (binding 2) and the texel density map (binding 3).
    vp_layout: wgpu::BindGroupLayout,
}

fn flags_buf(device: &wgpu::Device, f: [f32; 4]) -> wgpu::Buffer {
    device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("bake_flags"),
        contents: bytemuck::bytes_of(&f),
        usage: wgpu::BufferUsages::UNIFORM,
    })
}

impl Bakes {
    pub(super) fn new(device: &wgpu::Device, queue: &wgpu::Queue, res: u32) -> Bakes {
        let comp_layout = bgl(device, "bake_maps_comp", &[Bind::TexFilter, Bind::Uniform, Bind::TexLoad, Bind::TexLoad]);
        let vp_layout = bgl(device, "bake_maps_vp", &[Bind::TexFilter, Bind::TexLoad, Bind::TexFilter, Bind::TexLoad]);
        let maps = Self::create_maps(device, queue, res);
        Bakes { maps, ao_valid: false, th_valid: false, settings: BakeSettings::default(), job: None, pipes: None, comp_layout, vp_layout }
    }

    /// Maps at their defaults (AO = 1, thickness = 0, nothing baked).
    fn create_maps(device: &wgpu::Device, queue: &wgpu::Queue, res: u32) -> Tex {
        let maps = create_tex(device, "bake_maps", res, res, FMT_MAPS, LAYER_USAGE);
        let mut enc = device.create_command_encoder(&Default::default());
        {
            let _p = begin_pass(&mut enc, "bake_maps_clear", &[color_attachment(&maps.view, Some([1.0, 0.0, 0.0, 0.0]))], None);
        }
        queue.submit([enc.finish()]);
        maps
    }

    /// Rebuilds the viewport's maps group around a new high-poly normal view.
    pub(super) fn comp_layout(&self) -> &wgpu::BindGroupLayout {
        &self.comp_layout
    }

    pub(super) fn vp_layout(&self) -> &wgpu::BindGroupLayout {
        &self.vp_layout
    }

    /// `@group(2)` for the viewport pass: the baked maps, the color ID map, the high-poly
    /// normal and the texel density map.
    pub(super) fn viewport_group(
        &self,
        device: &wgpu::Device,
        id_view: &wgpu::TextureView,
        hp_normal: &wgpu::TextureView,
        density_view: &wgpu::TextureView,
    ) -> wgpu::BindGroup {
        bind_group(device, &self.vp_layout, &[Res::View(&self.maps.view), Res::View(id_view), Res::View(hp_normal), Res::View(density_view)])
    }

    /// `@group(1)` for one layer's composite pass: the baked maps, the layer's generator
    /// parameters (primary and mask stack), the color ID map, and the anchor texture: the anchor
    /// layer's H when `anchor_reads_height`, else its A (`anchor`), or `dummy` with no anchor.
    pub(super) fn composite_group(
        &self,
        device: &wgpu::Device,
        layer: &Layer,
        id_view: &wgpu::TextureView,
        anchor: Option<&wgpu::TextureView>,
        dummy: &wgpu::TextureView,
    ) -> wgpu::BindGroup {
        let u = GenUniform::new(layer, anchor.is_some());
        let buf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("bake_gen"),
            contents: bytemuck::bytes_of(&u),
            usage: wgpu::BufferUsages::UNIFORM,
        });
        bind_group(device, &self.comp_layout, &[Res::View(&self.maps.view), Res::Buf(&buf), Res::View(id_view), Res::View(anchor.unwrap_or(dummy))])
    }

    fn ensure_pipes(&mut self, device: &wgpu::Device) {
        if self.pipes.is_some() {
            return;
        }
        let l_depth = bgl(device, "bake_depth", &[Bind::Uniform]);
        let l_dir = bgl(device, "bake_dir", &[Bind::Uniform, Bind::TexLoad, Bind::TexLoad, Bind::TexDepth]);
        let l_seed = bgl(device, "bake_seed", &[Bind::Uniform, Bind::TexLoad]);
        let l_resolve = bgl(device, "bake_resolve", &[Bind::Uniform, Bind::TexLoad, Bind::TexLoad, Bind::TexUint]);
        let pl = |l: &wgpu::BindGroupLayout| {
            device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: None, bind_group_layouts: &[Some(l)], immediate_size: 0 })
        };
        let m_depth = shader(device, "bake_depth", include_str!("../shaders/bake_depth.wgsl"));
        let m_ao = shader(device, "bake_ao", include_str!("../shaders/bake_ao.wgsl"));
        let m_seed = shader(device, "bake_seed", include_str!("../shaders/bake_seed.wgsl"));
        let m_res = shader(device, "bake_resolve", include_str!("../shaders/bake_resolve.wgsl"));
        let vbufs = [Some(vertex_layout())];
        let depth_pipe = |cmp: wgpu::CompareFunction, label: &str| {
            let layout = pl(&l_depth);
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(label),
                layout: Some(&layout),
                vertex: wgpu::VertexState {
                    module: &m_depth,
                    entry_point: Some("vs_depth"),
                    compilation_options: Default::default(),
                    buffers: &vbufs,
                },
                primitive: wgpu::PrimitiveState { cull_mode: None, ..Default::default() },
                depth_stencil: Some(wgpu::DepthStencilState {
                    format: FMT_DEPTH,
                    depth_write_enabled: Some(true),
                    depth_compare: Some(cmp),
                    stencil: Default::default(),
                    bias: Default::default(),
                }),
                multisample: wgpu::MultisampleState::default(),
                fragment: None,
                multiview_mask: None,
                cache: None,
            })
        };
        let add = wgpu::BlendComponent {
            src_factor: wgpu::BlendFactor::One,
            dst_factor: wgpu::BlendFactor::One,
            operation: wgpu::BlendOperation::Add,
        };
        let additive = [Some(wgpu::ColorTargetState {
            format: FMT_ACC,
            blend: Some(wgpu::BlendState { color: add, alpha: add }),
            write_mask: wgpu::ColorWrites::ALL,
        })];
        let fullscreen = |label: &str, layout: &wgpu::BindGroupLayout, module: &wgpu::ShaderModule, fs: &str, targets: &[Option<wgpu::ColorTargetState>]| {
            let layout = pl(layout);
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(label),
                layout: Some(&layout),
                vertex: wgpu::VertexState {
                    module,
                    entry_point: Some("vs_fullscreen"),
                    compilation_options: Default::default(),
                    buffers: &[],
                },
                primitive: wgpu::PrimitiveState::default(),
                depth_stencil: None,
                multisample: wgpu::MultisampleState::default(),
                fragment: Some(wgpu::FragmentState {
                    module,
                    entry_point: Some(fs),
                    compilation_options: Default::default(),
                    targets,
                }),
                multiview_mask: None,
                cache: None,
            })
        };
        self.pipes = Some(BakePipes {
            depth_min: depth_pipe(wgpu::CompareFunction::Less, "bake_depth_min"),
            depth_max: depth_pipe(wgpu::CompareFunction::Greater, "bake_depth_max"),
            ao: fullscreen("bake_ao", &l_dir, &m_ao, "fs_ao", &additive),
            thickness: fullscreen("bake_thickness", &l_dir, &m_ao, "fs_thickness", &additive),
            seed: fullscreen("bake_seed", &l_seed, &m_seed, "fs_seed", &[target(FMT_ACC), target(FMT_ACC)]),
            resolve: fullscreen("bake_resolve", &l_resolve, &m_res, "fs_resolve", &[target(FMT_MAPS)]),
            l_depth,
            l_dir,
            l_seed,
            l_resolve,
        });
    }
}

/// `n` directions spread evenly over the sphere (Fibonacci lattice).
fn sphere_directions(n: usize) -> Vec<Vec3> {
    let golden = std::f32::consts::PI * (3.0 - 5.0f32.sqrt());
    (0..n)
        .map(|i| {
            let y = 1.0 - 2.0 * (i as f32 + 0.5) / n as f32;
            let r = (1.0 - y * y).max(0.0).sqrt();
            let phi = golden * i as f32;
            Vec3::new(phi.cos() * r, y, phi.sin() * r)
        })
        .collect()
}

fn bounding_sphere(mesh: &crate::mesh::Mesh) -> (Vec3, f32) {
    let mut lo = Vec3::splat(f32::MAX);
    let mut hi = Vec3::splat(f32::MIN);
    for v in &mesh.vertices {
        let p = Vec3::from(v.pos);
        lo = lo.min(p);
        hi = hi.max(p);
    }
    if mesh.vertices.is_empty() {
        return (Vec3::ZERO, 1.0);
    }
    let center = (lo + hi) * 0.5;
    let radius = mesh.vertices.iter().map(|v| (Vec3::from(v.pos) - center).length()).fold(0.0f32, f32::max).max(1e-4);
    (center, radius)
}

fn f16_to_f32(raw: &[u8]) -> Vec<f32> {
    bytemuck::cast_slice::<u8, half::f16>(raw).iter().map(|v| v.to_f32()).collect()
}

// --------------------------------------------------------------------------------------------
// Engine API

impl Engine {
    /// What is baked, and how far the running bake is.
    pub fn bake_status(&self) -> BakeStatus {
        BakeStatus {
            ao: self.bakes.ao_valid,
            thickness: self.bakes.th_valid,
            progress: self.bakes.job.as_ref().map(|j| (j.next as u32, j.dirs.len() as u32)),
        }
    }

    /// Settings of the last bake.
    pub fn bake_settings(&self) -> BakeSettings {
        self.bakes.settings
    }

    /// Starts a bake that `step_bake` advances. Replaces a running one.
    pub fn start_bake(&mut self, settings: BakeSettings, auto: bool) {
        let mut settings = settings.sanitized();
        // AO from the high poly is kept by automatic bakes; a manual bake replaces it.
        if auto && self.hp.ao_from_hp {
            settings.ao = false;
        } else if settings.ao {
            self.hp.ao_from_hp = false;
        }
        if !settings.ao && !settings.thickness {
            return;
        }
        self.bakes.ensure_pipes(&self.device);
        let (center, radius) = bounding_sphere(&self.mesh);
        let res = self.res;
        let mk = |label: &str, format| {
            create_tex(&self.device, label, res, res, format, wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING)
        };
        let ds = settings.depth_size;
        let depth = |label: &str| {
            create_tex(
                &self.device,
                label,
                ds,
                ds,
                FMT_DEPTH,
                wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            )
        };
        let job = BakeJob {
            settings,
            auto,
            dirs: sphere_directions(settings.samples as usize),
            next: 0,
            center,
            radius,
            depth_min: depth("bake_depth_min"),
            depth_max: depth("bake_depth_max"),
            ao_acc: mk("bake_ao_acc", FMT_ACC),
            th_acc: mk("bake_th_acc", FMT_ACC),
        };
        // Seed the accumulators: the maps that aren't re-baked carry over.
        let p = self.bakes.pipes.as_ref().unwrap();
        let fresh = [if settings.ao { 1.0 } else { 0.0 }, if settings.thickness { 1.0 } else { 0.0 }, 0.0, 0.0];
        let buf = flags_buf(&self.device, fresh);
        let bg = bind_group(&self.device, &p.l_seed, &[Res::Buf(&buf), Res::View(&self.bakes.maps.view)]);
        let mut enc = self.device.create_command_encoder(&Default::default());
        {
            let mut pass = begin_pass(
                &mut enc,
                "bake_seed",
                &[color_attachment(&job.ao_acc.view, None), color_attachment(&job.th_acc.view, None)],
                None,
            );
            pass.set_pipeline(&p.seed);
            pass.set_bind_group(0, &bg, &[]);
            pass.draw(0..3, 0..1);
        }
        self.queue.submit([enc.finish()]);
        self.bakes.settings = settings;
        self.bakes.job = Some(job);
    }

    /// Abandons the running bake. Maps already written stay.
    pub fn cancel_bake(&mut self) {
        self.bakes.job = None;
    }

    /// Advances the running bake by up to `max_dirs` directions. Returns the progress
    /// (done, total), or None when no bake is running (including the call that finishes one).
    pub fn step_bake(&mut self, max_dirs: u32) -> Option<(u32, u32)> {
        let mut job = self.bakes.job.take()?;
        let total = job.dirs.len();
        let n = (max_dirs.max(1) as usize).min(total - job.next);
        let s = job.settings;
        // Maps that this bake covers hold a bake from its first step on.
        self.bakes.ao_valid |= s.ao;
        self.bakes.th_valid |= s.thickness;
        let p = self.bakes.pipes.as_ref().unwrap();
        let mut enc = self.device.create_command_encoder(&Default::default());
        let weight = 1.0 / total as f32;
        for i in job.next..job.next + n {
            let l = job.dirs[i];
            let up = if l.y.abs() > 0.99 { Vec3::X } else { Vec3::Y };
            let eye = job.center + l * job.radius * 2.0;
            let (near, far) = (0.01, job.radius * 4.0);
            let h = job.radius * 1.05;
            let vp = glam::camera::rh::proj::directx::orthographic(-h, h, -h, h, near, far) * glam::camera::rh::view::look_at_mat4(eye, job.center, up);
            let u = DirUniform {
                view_proj: vp.to_cols_array_2d(),
                dir: [l.x, l.y, l.z, weight],
                p0: [s.bias * job.radius, s.distance * job.radius, far - near, s.depth_size as f32],
                p1: [s.bias * job.radius * 2.0, s.thickness_max * job.radius, 0.0, 0.0],
            };
            let buf = self.device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("bake_dir"),
                contents: bytemuck::bytes_of(&u),
                usage: wgpu::BufferUsages::UNIFORM,
            });
            let depth_bg = bind_group(&self.device, &p.l_depth, &[Res::Buf(&buf)]);
            let passes = [
                (s.ao, &p.depth_min, &job.depth_min, 1.0, &p.ao, &job.ao_acc),
                (s.thickness, &p.depth_max, &job.depth_max, 0.0, &p.thickness, &job.th_acc),
            ];
            for (on, depth_pipe, depth_tex, clear, acc_pipe, acc) in passes {
                if !on {
                    continue;
                }
                {
                    let mut pass = begin_pass(
                        &mut enc,
                        "bake_depth",
                        &[],
                        Some(wgpu::RenderPassDepthStencilAttachment {
                            view: &depth_tex.view,
                            depth_ops: Some(wgpu::Operations { load: wgpu::LoadOp::Clear(clear), store: wgpu::StoreOp::Store }),
                            stencil_ops: None,
                        }),
                    );
                    pass.set_pipeline(depth_pipe);
                    pass.set_bind_group(0, &depth_bg, &[]);
                    pass.set_vertex_buffer(0, self.mesh_gpu.vbuf.slice(..));
                    pass.set_index_buffer(self.mesh_gpu.ibuf.slice(..), wgpu::IndexFormat::Uint32);
                    pass.draw_indexed(0..self.mesh_gpu.index_count, 0, 0..1);
                }
                let bg = bind_group(&self.device, &p.l_dir, &[
                    Res::Buf(&buf),
                    Res::View(&self.bake0.view),
                    Res::View(&self.bake1.view),
                    Res::View(&depth_tex.view),
                ]);
                let mut pass = begin_pass(&mut enc, "bake_accumulate", &[color_attachment(&acc.view, None)], None);
                pass.set_pipeline(acc_pipe);
                pass.set_bind_group(0, &bg, &[]);
                pass.draw(0..3, 0..1);
            }
        }
        // Resolve after every step, so the viewport shows the bake as it converges.
        let flags = flags_buf(&self.device, [self.bakes.ao_valid as u32 as f32, self.bakes.th_valid as u32 as f32, 0.0, 0.0]);
        let bg = bind_group(&self.device, &p.l_resolve, &[
            Res::Buf(&flags),
            Res::View(&job.ao_acc.view),
            Res::View(&job.th_acc.view),
            Res::View(&self.nearest.view),
        ]);
        {
            let mut pass = begin_pass(&mut enc, "bake_resolve", &[color_attachment(&self.bakes.maps.view, None)], None);
            pass.set_pipeline(&p.resolve);
            pass.set_bind_group(0, &bg, &[]);
            pass.draw(0..3, 0..1);
        }
        self.queue.submit([enc.finish()]);
        // Keep the queue from running far ahead of the UI.
        let _ = self.device.poll(wgpu::PollType::Poll);
        job.next += n;
        self.composite_dirty = true;
        if job.next >= total {
            if !job.auto {
                self.revision += 1;
            }
            return None;
        }
        let progress = (job.next as u32, total as u32);
        self.bakes.job = Some(job);
        Some(progress)
    }

    /// Runs a bake to the end (headless use and tests).
    pub fn bake_blocking(&mut self, settings: BakeSettings) {
        self.start_bake(settings, false);
        while self.step_bake(16).is_some() {}
        self.device.poll(wgpu::PollType::wait_indefinitely()).expect("poll failed");
    }

    /// The baked maps as floats.
    pub fn read_bake_images(&self) -> BakeImages {
        let raw = f16_to_f32(&self.read_texture(&self.bakes.maps));
        BakeImages {
            size: self.res,
            ao: raw.chunks(4).map(|c| c[0]).collect(),
            thickness: raw.chunks(4).map(|c| c[1]).collect(),
        }
    }

    /// The baked maps for saving: 16-bit values, or None for a map that isn't baked.
    pub fn export_baked(&self) -> BakedData {
        // Maps that a running bake is still refining aren't saved: the bake isn't final.
        let busy = self.bakes.job.as_ref().map(|j| j.settings);
        let ao = self.bakes.ao_valid && !busy.is_some_and(|s| s.ao);
        let th = self.bakes.th_valid && !busy.is_some_and(|s| s.thickness);
        if !ao && !th {
            return BakedData::default();
        }
        let img = self.read_bake_images();
        let q = |v: &[f32]| v.iter().map(|x| (x.clamp(0.0, 1.0) * 65535.0 + 0.5) as u16).collect::<Vec<u16>>();
        BakedData {
            settings: Some(self.bakes.settings),
            size: self.res,
            ao: ao.then(|| q(&img.ao)),
            thickness: th.then(|| q(&img.thickness)),
        }
    }

    /// Loads saved maps. They are ignored when the resolution doesn't match.
    pub fn set_baked(&mut self, data: &BakedData) {
        if data.is_empty() || data.size != self.res {
            return;
        }
        self.bakes.job = None;
        let n = (self.res * self.res) as usize;
        fn ok(v: &Option<Vec<u16>>, n: usize) -> Option<&Vec<u16>> {
            v.as_ref().filter(|v| v.len() == n)
        }
        let (ao, th) = (ok(&data.ao, n), ok(&data.thickness, n));
        let h = |v: f32| half::f16::from_f32(v);
        let mut out = Vec::with_capacity(n * 4);
        for i in 0..n {
            out.push(h(ao.map_or(1.0, |a| a[i] as f32 / 65535.0)));
            out.push(h(th.map_or(0.0, |t| t[i] as f32 / 65535.0)));
            out.push(h(ao.is_some() as u32 as f32));
            out.push(h(th.is_some() as u32 as f32));
        }
        self.write_tex(&self.bakes.maps, bytemuck::cast_slice(&out));
        self.bakes.ao_valid = ao.is_some();
        self.bakes.th_valid = th.is_some();
        if let Some(s) = data.settings {
            self.bakes.settings = s.sanitized();
        }
        self.composite_dirty = true;
    }

    /// The mesh changed: the baked maps no longer fit it.
    pub(super) fn bakes_invalidate(&mut self) {
        self.bakes.job = None;
        self.bakes.ao_valid = false;
        self.bakes.th_valid = false;
        self.bakes.maps = Bakes::create_maps(&self.device, &self.queue, self.res);
    }
}

/// Number of directions worth stepping per UI frame at texture size `res`.
pub fn steps_per_frame(res: u32) -> u32 {
    (((1u64 << 24) / (res as u64 * res as u64)).clamp(1, 32)) as u32
}

// --------------------------------------------------------------------------------------------
// Generators

/// Whether a generator reads the baked AO / thickness maps.
pub fn generator_needs(mode: MaskGenerator) -> (bool, bool) {
    match mode {
        MaskGenerator::AoDirt => (true, false),
        MaskGenerator::Thickness => (false, true),
        _ => (false, false),
    }
}

/// Convenience for UI code: does `g` need a bake that doesn't exist yet?
pub fn missing_bake(g: &GeneratorParams, status: &BakeStatus) -> Option<&'static str> {
    match generator_needs(g.mode) {
        (true, _) if !status.ao => Some("ambient occlusion"),
        (_, true) if !status.thickness => Some("thickness"),
        _ => None,
    }
}

// --------------------------------------------------------------------------------------------
// Project files

const AO_FILE: &str = "bake_ao.png";
const THICKNESS_FILE: &str = "bake_thickness.png";
const SETTINGS_FILE: &str = "bake.json";

/// Writes the baked maps into a project folder. Maps that aren't baked have their files
/// removed, so an overwritten project doesn't keep stale ones.
pub fn save_bakes(dir: &Path, engine: &Engine) -> Result<()> {
    let data = engine.export_baked();
    let n = data.size;
    for (name, px) in [(AO_FILE, &data.ao), (THICKNESS_FILE, &data.thickness)] {
        let path = dir.join(name);
        match px {
            Some(px) => {
                image::ImageBuffer::<image::Luma<u16>, Vec<u16>>::from_raw(n, n, px.clone())
                    .context("bake map size")?
                    .save(&path)?
            }
            None => {
                let _ = std::fs::remove_file(&path);
            }
        }
    }
    match data.settings {
        Some(s) if !data.is_empty() => std::fs::write(dir.join(SETTINGS_FILE), serde_json::to_string_pretty(&s)?)?,
        _ => {
            let _ = std::fs::remove_file(dir.join(SETTINGS_FILE));
        }
    }
    Ok(())
}

/// Reads the baked maps of a project. Projects saved without them, or with unreadable ones,
/// give empty data (the editor then bakes again).
pub fn load_bakes(dir: &Path) -> BakedData {
    let read = |name: &str| -> Option<(u32, Vec<u16>)> {
        let img = image::open(dir.join(name)).ok()?.to_luma16();
        let (w, h) = img.dimensions();
        (w == h).then(|| (w, img.into_raw()))
    };
    let ao = read(AO_FILE);
    let th = read(THICKNESS_FILE);
    let size = ao.as_ref().or(th.as_ref()).map_or(0, |(s, _)| *s);
    let settings = std::fs::read_to_string(dir.join(SETTINGS_FILE)).ok().and_then(|t| serde_json::from_str(&t).ok());
    BakedData {
        settings,
        size,
        ao: ao.filter(|(s, _)| *s == size).map(|(_, v)| v),
        thickness: th.filter(|(s, _)| *s == size).map(|(_, v)| v),
    }
}
