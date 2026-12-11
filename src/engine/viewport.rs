//! Viewport rendering beyond the bare mesh: environment lighting (equirectangular HDRIs
//! prefiltered into specular mips and an irradiance image, plus a split-sum BRDF table),
//! the background, shadows, SSAO, tone mapping and camera helpers.
//!
//! Everything here is render passes only. The lighting resources live in bind group 1 of
//! the viewport pipelines (`viewport.wgsl`); group 0 is the existing camera + material group.
//!
//! Painting is unaffected: the passes that decide what the user sees (the main pass with its
//! depth buffer) are the ones painting projects through. SSAO uses its own depth prepass
//! (`ao_depth`), so the depth used for occlusion while painting is never touched by effects.

use super::*;
use crate::environment::{rotate_y, DominantLight, EnvImage};
use glam::Vec3;
use std::path::Path;

const FMT_ENV: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;
const FMT_AO: wgpu::TextureFormat = wgpu::TextureFormat::R8Unorm;
/// Linear HDR format of the emissive (glow) target and the bloom pyramid.
pub(super) const FMT_HDR: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;
/// Halvings in the bloom pyramid (level 0 is half the viewport size).
const BLOOM_LEVELS: u32 = 5;
const SHADOW_SIZE: u32 = 2048;
/// Roughness levels in the prefiltered specular image (fewer for tiny environments).
const SPEC_LEVELS: u32 = 7;
const SPEC_BASE_WIDTH: u32 = 1024;
const IRR_SIZE: (u32, u32) = (64, 32);
const BRDF_LUT_SIZE: u32 = 64;

// --------------------------------------------------------------------------------------------
// Settings types (the fields live in `ViewSettings`)

/// Which lighting environment is used.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum EnvPreset {
    #[default]
    Studio,
    Sky,
    Neutral,
    /// The image loaded with [`Engine::load_environment`] (Studio until one is loaded).
    Custom,
}

impl EnvPreset {
    pub const ALL: [EnvPreset; 4] = [EnvPreset::Studio, EnvPreset::Sky, EnvPreset::Neutral, EnvPreset::Custom];

    pub fn label(self) -> &'static str {
        match self {
            EnvPreset::Studio => "Studio",
            EnvPreset::Sky => "Outdoor sky",
            EnvPreset::Neutral => "Neutral",
            EnvPreset::Custom => "HDRI file",
        }
    }

    fn index(self) -> usize {
        self as usize
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum BackgroundMode {
    /// The editor's dark vignette.
    #[default]
    Gradient,
    Color,
    /// The lighting environment, optionally blurred and faded over the background color.
    Environment,
}

impl BackgroundMode {
    pub const ALL: [BackgroundMode; 3] = [BackgroundMode::Gradient, BackgroundMode::Color, BackgroundMode::Environment];

    pub fn label(self) -> &'static str {
        match self {
            BackgroundMode::Gradient => "Dark gradient",
            BackgroundMode::Color => "Solid color",
            BackgroundMode::Environment => "Environment",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum ToneMap {
    #[default]
    Aces,
    /// AgX-style filmic curve.
    Filmic,
    /// No curve: values are clamped.
    Linear,
}

impl ToneMap {
    pub const ALL: [ToneMap; 3] = [ToneMap::Aces, ToneMap::Filmic, ToneMap::Linear];

    pub fn label(self) -> &'static str {
        match self {
            ToneMap::Aces => "ACES",
            ToneMap::Filmic => "Filmic (AgX)",
            ToneMap::Linear => "Linear",
        }
    }
}

// --------------------------------------------------------------------------------------------
// Uniforms (must match viewport.wgsl `Fx`, env.wgsl `EnvUniform`, shadow.wgsl, ssao.wgsl)

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct FxUniform {
    light_vp: [[f32; 4]; 4],
    view_dir: [f32; 4],
    cam_right: [f32; 4],
    cam_up: [f32; 4],
    cam_fwd: [f32; 4],
    light_dir: [f32; 4],
    light_rad: [f32; 4],
    env_light: [f32; 4],
    shadow: [f32; 4],
    ssao: [f32; 4],
    bg: [f32; 4],
    bg2: [f32; 4],
    /// x: ground height, yz: ground center (world xz), w: half extent (0 when no ground).
    ground: [f32; 4],
    /// x: shadow opacity on the ground, y: grid on, z: grid spacing, w: emissive intensity.
    ground2: [f32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct EnvUniform {
    params: [f32; 4],
    size: [f32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct ShadowUniform {
    light_vp: [[f32; 4]; 4],
    /// x: 1 when texels below half opacity cast no shadow (Cutout and Blend), 0 in Ignore.
    flags: [f32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct SsaoUniform {
    view_proj: [[f32; 4]; 4],
    inv_view_proj: [[f32; 4]; 4],
    params: [f32; 4],
    flags: [f32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct PostUniform {
    /// threshold, intensity, radius, bloom on.
    bloom: [f32; 4],
    /// contrast, saturation, temperature, tint.
    grade: [f32; 4],
    /// vignette amount, softness.
    vig: [f32; 4],
}

/// Color target of the second (glow) output of the scene pass. Pipelines that don't write
/// glow (background, ground, wireframe) pass `write: false`.
pub(super) fn glow_target(write: bool) -> Option<wgpu::ColorTargetState> {
    Some(wgpu::ColorTargetState {
        format: FMT_HDR,
        blend: None,
        write_mask: if write { wgpu::ColorWrites::ALL } else { wgpu::ColorWrites::empty() },
    })
}

impl ViewSettings {
    /// True when any post effect changes the image: bloom, vignette or non-neutral grading.
    /// When false the scene is drawn straight into the viewport target.
    pub fn post_effects_active(&self) -> bool {
        self.bloom
            || self.vignette > 0.0
            || self.grade_contrast != 1.0
            || self.grade_saturation != 1.0
            || self.grade_temperature != 0.0
            || self.grade_tint != 0.0
    }
}

// --------------------------------------------------------------------------------------------
// GPU state

/// One prepared environment: the source image with mips (background and filtered sampling),
/// the prefiltered specular chain, the irradiance image and the key light.
struct EnvGpu {
    bg: Tex,
    spec: Tex,
    irr: Tex,
    spec_levels: u32,
    light: DominantLight,
}

/// Lighting, shadow and SSAO resources of the viewport. Owned by the `Engine`.
pub struct ViewportFx {
    fx_layout: wgpu::BindGroupLayout,
    env_layout: wgpu::BindGroupLayout,
    shadow_layout: wgpu::BindGroupLayout,
    ssao_layout: wgpu::BindGroupLayout,

    env_samp: wgpu::Sampler,
    cmp_samp: wgpu::Sampler,

    p_down: wgpu::RenderPipeline,
    p_prefilter: wgpu::RenderPipeline,
    p_irradiance: wgpu::RenderPipeline,
    p_shadow: wgpu::RenderPipeline,
    p_prepass: wgpu::RenderPipeline,
    /// The SSAO prepass: like `p_prepass`, but transparent texels (Blend mode) are discarded.
    p_ao_prepass: wgpu::RenderPipeline,
    p_ssao: wgpu::RenderPipeline,
    p_blur: wgpu::RenderPipeline,
    p_ground: wgpu::RenderPipeline,

    fx_buf: wgpu::Buffer,
    env_buf: wgpu::Buffer,
    shadow_buf: wgpu::Buffer,
    ssao_buf: wgpu::Buffer,

    brdf: Tex,
    shadow_map: Tex,
    ao_depth: Option<Tex>,
    /// Shading depth of the Blend-mode viewport pass: the opaque surfaces only. `vp_depth`
    /// holds the frontmost surface of every texel, so painting also reaches transparent ones.
    shade_depth: Option<Tex>,
    /// The mesh's triangles sorted back to front from the last camera position, for the glass
    /// passes of Blend mode (`update_glass_order`).
    glass_order: Option<GlassOrder>,
    ssao_raw: Option<Tex>,
    ssao_blur: Option<Tex>,

    /// Studio, sky, neutral, custom; built on first use.
    envs: [Option<EnvGpu>; 4],
    custom: Option<EnvImage>,
    /// Bounding sphere of the mesh (center, radius); reset when the mesh changes.
    bounds: Option<(Vec3, f32)>,
    /// Lowest point of the mesh (the ground height); reset when the mesh changes.
    ground_y: Option<f32>,
    /// Set while `render_viewport_image_with(.., transparent: true)` runs: the background
    /// pass writes alpha 0 (see `fs_background`).
    transparent_bg: bool,

    /// Post chain (`shaders/post.wgsl`): the scene is drawn here when post effects are on.
    post_layout: wgpu::BindGroupLayout,
    post_samp: wgpu::Sampler,
    post_buf: wgpu::Buffer,
    p_bloom_pre: wgpu::RenderPipeline,
    p_bloom_down: wgpu::RenderPipeline,
    p_bloom_up: wgpu::RenderPipeline,
    p_post: wgpu::RenderPipeline,
    post_scene: Option<Tex>,
    /// Emissive light of the scene (second output of the scene pass).
    emis: Option<Tex>,
    /// Bloom pyramid, level 0 at half size.
    bloom: Vec<Tex>,
}

fn depth_only_pipeline(
    device: &wgpu::Device,
    label: &str,
    layout: &wgpu::PipelineLayout,
    module: &wgpu::ShaderModule,
    vs: &str,
    fs: Option<&str>,
) -> wgpu::RenderPipeline {
    let vbufs = [Some(vertex_layout())];
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some(label),
        layout: Some(layout),
        vertex: wgpu::VertexState {
            module,
            entry_point: Some(vs),
            compilation_options: Default::default(),
            buffers: &vbufs,
        },
        primitive: wgpu::PrimitiveState::default(),
        depth_stencil: Some(wgpu::DepthStencilState {
            format: FMT_DEPTH,
            depth_write_enabled: Some(true),
            depth_compare: Some(wgpu::CompareFunction::Less),
            stencil: Default::default(),
            bias: Default::default(),
        }),
        multisample: wgpu::MultisampleState::default(),
        // A fragment stage only when the pass discards texels (the shadow pass).
        fragment: fs.map(|fs| wgpu::FragmentState {
            module,
            entry_point: Some(fs),
            compilation_options: Default::default(),
            targets: &[],
        }),
        multiview_mask: None,
        cache: None,
    })
}

/// A mesh pipeline for one part of the Blend-mode split (`fs_mesh_opaque`, `fs_mesh_glass`):
/// the same targets as `vp_mesh`, with the culling and depth writes the part needs.
pub(super) fn mesh_part_pipeline(
    device: &wgpu::Device,
    layout: &wgpu::PipelineLayout,
    module: &wgpu::ShaderModule,
    fs: &str,
    cull: Option<wgpu::Face>,
    write_depth: bool,
    glow: bool,
) -> wgpu::RenderPipeline {
    let vbufs = [Some(vertex_layout())];
    let color = wgpu::ColorTargetState { format: FMT_VIEWPORT, blend: Some(wgpu::BlendState::ALPHA_BLENDING), write_mask: wgpu::ColorWrites::ALL };
    // Glass glow is added to the opaque glow (already in the target), scaled by its opacity.
    let glass_glow = wgpu::BlendComponent { src_factor: wgpu::BlendFactor::One, dst_factor: wgpu::BlendFactor::One, operation: wgpu::BlendOperation::Add };
    let glow_t = match glow && fs == "fs_mesh_glass" {
        true => Some(wgpu::ColorTargetState { format: FMT_HDR, blend: Some(wgpu::BlendState { color: glass_glow, alpha: glass_glow }), write_mask: wgpu::ColorWrites::ALL }),
        false => glow_target(glow),
    };
    let targets = [Some(color), glow_t];
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some(fs),
        layout: Some(layout),
        vertex: wgpu::VertexState {
            module,
            entry_point: Some("vs_mesh"),
            compilation_options: Default::default(),
            buffers: &vbufs,
        },
        primitive: wgpu::PrimitiveState { cull_mode: cull, ..Default::default() },
        depth_stencil: Some(wgpu::DepthStencilState {
            format: FMT_DEPTH,
            depth_write_enabled: Some(write_depth),
            depth_compare: Some(wgpu::CompareFunction::Less),
            stencil: Default::default(),
            bias: Default::default(),
        }),
        multisample: wgpu::MultisampleState::default(),
        fragment: Some(wgpu::FragmentState {
            module,
            entry_point: Some(fs),
            compilation_options: Default::default(),
            targets: &targets,
        }),
        multiview_mask: None,
        cache: None,
    })
}

/// Back-to-front triangle order of the mesh for one eye position (Blend mode glass passes).
pub(super) struct GlassOrder {
    buf: wgpu::Buffer,
    count: u32,
    eye: Vec3,
}

/// Meshes with more triangles keep their own order: sorting them every camera move costs too much.
const GLASS_SORT_MAX_TRIS: usize = 300_000;

/// Draws the glass passes with the sorted order when there is one, else in mesh order.
fn draw_glass(pass: &mut wgpu::RenderPass<'_>, mesh: &MeshGpu, order: Option<&GlassOrder>) {
    match order {
        Some(o) => {
            pass.set_vertex_buffer(0, mesh.vbuf.slice(..));
            pass.set_index_buffer(o.buf.slice(..), wgpu::IndexFormat::Uint32);
            pass.draw_indexed(0..o.count, 0, 0..1);
        }
        None => draw_mesh(pass, mesh),
    }
}

impl Engine {
    /// Re-sorts the triangles back to front when the eye moved (Blend mode only). Skipped for
    /// meshes over `GLASS_SORT_MAX_TRIS` and while a geometry mask hides faces (the visible
    /// index buffer is then the only index list on the GPU).
    pub(super) fn update_glass_order(&mut self, eye: Vec3) {
        let tris = self.mesh.indices.len() / 3;
        if self.mesh_gpu.vis.is_some() || tris == 0 || tris > GLASS_SORT_MAX_TRIS {
            self.fx.glass_order = None;
            return;
        }
        // The order only needs to be roughly right: re-sort after the eye has moved by 2% of
        // its distance, not on every frame of an orbit.
        if self.fx.glass_order.as_ref().is_some_and(|g| (g.eye - eye).length() <= 0.02 * eye.length().max(1e-3)) {
            return;
        }
        let mesh = &self.mesh;
        let pos = |i: u32| Vec3::from(mesh.vertices[i as usize].pos);
        let mut keys: Vec<(f32, u32)> = (0..tris)
            .map(|t| {
                let f = &mesh.indices[t * 3..t * 3 + 3];
                let c = (pos(f[0]) + pos(f[1]) + pos(f[2])) / 3.0;
                ((c - eye).length_squared(), t as u32)
            })
            .collect();
        // Farthest first: later triangles draw over earlier ones.
        keys.sort_unstable_by(|a, b| b.0.total_cmp(&a.0));
        let mut out: Vec<u32> = Vec::with_capacity(tris * 3);
        for (_, t) in keys {
            let b = t as usize * 3;
            out.extend_from_slice(&mesh.indices[b..b + 3]);
        }
        let bytes: &[u8] = bytemuck::cast_slice(&out);
        if let Some(g) = self.fx.glass_order.as_mut().filter(|g| g.count as usize == out.len()) {
            self.queue.write_buffer(&g.buf, 0, bytes);
            g.eye = eye;
            return;
        }
        let buf = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("glass_order"),
            size: bytes.len() as u64,
            usage: wgpu::BufferUsages::INDEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        self.queue.write_buffer(&buf, 0, bytes);
        self.fx.glass_order = Some(GlassOrder { buf, count: out.len() as u32, eye });
    }
}

fn draw_mesh(pass: &mut wgpu::RenderPass<'_>, mesh: &MeshGpu) {
    // Hidden faces (geometry mask) are left out of the visible index buffer.
    let (ibuf, count) = match &mesh.vis {
        Some((buf, n)) => (buf, *n),
        None => (&mesh.ibuf, mesh.index_count),
    };
    pass.set_vertex_buffer(0, mesh.vbuf.slice(..));
    pass.set_index_buffer(ibuf.slice(..), wgpu::IndexFormat::Uint32);
    pass.draw_indexed(0..count, 0, 0..1);
}

fn depth_att(view: &wgpu::TextureView) -> wgpu::RenderPassDepthStencilAttachment<'_> {
    wgpu::RenderPassDepthStencilAttachment {
        view,
        depth_ops: Some(wgpu::Operations { load: wgpu::LoadOp::Clear(1.0), store: wgpu::StoreOp::Store }),
        stencil_ops: None,
    }
}

fn layout_entry(binding: u32, ty: wgpu::BindingType) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry { binding, visibility: wgpu::ShaderStages::FRAGMENT, ty, count: None }
}

fn tex_entry(binding: u32, sample_type: wgpu::TextureSampleType) -> wgpu::BindGroupLayoutEntry {
    layout_entry(
        binding,
        wgpu::BindingType::Texture { sample_type, view_dimension: wgpu::TextureViewDimension::D2, multisampled: false },
    )
}

fn tex_with_mips(device: &wgpu::Device, label: &str, w: u32, h: u32, levels: u32, usage: wgpu::TextureUsages) -> Tex {
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some(label),
        size: wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
        mip_level_count: levels,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: FMT_ENV,
        usage,
        view_formats: &[],
    });
    let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
    Tex { texture, view, format: FMT_ENV, width: w, height: h }
}

fn f16_bytes(pixels: &[f32]) -> Vec<u8> {
    let halves: Vec<half::f16> = pixels.iter().map(|v| half::f16::from_f32(*v)).collect();
    bytemuck::cast_slice(&halves).to_vec()
}

fn srgb_to_linear(c: f32) -> f32 {
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

/// Height of the mesh's lowest vertex (0 for an empty mesh).
fn mesh_lowest_y(mesh: &Mesh) -> f32 {
    if mesh.vertices.is_empty() {
        return 0.0;
    }
    mesh.vertices.iter().map(|v| v.pos[1]).fold(f32::MAX, f32::min)
}

/// Bounding sphere of a mesh: the center of its bounding box and the farthest vertex from it.
fn mesh_sphere(mesh: &Mesh) -> (Vec3, f32) {
    if mesh.vertices.is_empty() {
        return (Vec3::ZERO, 1.0);
    }
    let (mut lo, mut hi) = (Vec3::splat(f32::MAX), Vec3::splat(f32::MIN));
    for v in &mesh.vertices {
        lo = lo.min(Vec3::from(v.pos));
        hi = hi.max(Vec3::from(v.pos));
    }
    let center = (lo + hi) * 0.5;
    let radius = mesh.vertices.iter().map(|v| (Vec3::from(v.pos) - center).length()).fold(0.0f32, f32::max);
    (center, radius.max(1e-3))
}

impl ViewportFx {
    pub(super) fn new(device: &wgpu::Device, queue: &wgpu::Queue, m_vp: &wgpu::ShaderModule, cam_layout: &wgpu::BindGroupLayout) -> ViewportFx {
        use wgpu::TextureSampleType as T;
        let fx_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("viewport_fx"),
            entries: &[
                // The vertex stage reads it too: the ground plane's corners come from `fx.ground`.
                wgpu::BindGroupLayoutEntry {
                    visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                    ..layout_entry(0, wgpu::BindingType::Buffer { ty: wgpu::BufferBindingType::Uniform, has_dynamic_offset: false, min_binding_size: None })
                },
                layout_entry(1, wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering)),
                tex_entry(2, T::Float { filterable: true }),
                tex_entry(3, T::Float { filterable: true }),
                tex_entry(4, T::Float { filterable: true }),
                tex_entry(5, T::Float { filterable: true }),
                tex_entry(6, T::Depth),
                layout_entry(7, wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Comparison)),
                tex_entry(8, T::Float { filterable: false }),
            ],
        });
        let env_layout = bgl(device, "env", &[Bind::Uniform, Bind::TexFilter, Bind::Sampler]);
        let shadow_layout = bgl(device, "shadow", &[Bind::Uniform, Bind::TexLoad]);
        let ssao_layout = bgl(device, "ssao", &[Bind::Uniform, Bind::TexDepth, Bind::TexLoad]);

        let m_env = shader(device, "env", include_str!("../shaders/env.wgsl"));
        let m_shadow = shader(device, "shadow", include_str!("../shaders/shadow.wgsl"));
        let m_ssao = shader(device, "ssao", include_str!("../shaders/ssao.wgsl"));
        let l_env = layout(device, &env_layout);
        let l_shadow = layout(device, &shadow_layout);
        let l_ssao = layout(device, &ssao_layout);
        let l_cam = layout(device, cam_layout);

        let env_pipe = |fs: &str, label: &str| {
            make_pipeline(device, PipeDesc {
                label,
                layout: &l_env,
                module: &m_env,
                vs: "vs_fullscreen",
                fs,
                mesh: false,
                targets: &[target(FMT_ENV)],
                depth: None,
            })
        };
        let ao_pipe = |fs: &str, label: &str| {
            make_pipeline(device, PipeDesc {
                label,
                layout: &l_ssao,
                module: &m_ssao,
                vs: "vs_fullscreen",
                fs,
                mesh: false,
                targets: &[target(FMT_AO)],
                depth: None,
            })
        };
        let p_down = env_pipe("fs_downsample", "env_downsample");
        let p_prefilter = env_pipe("fs_prefilter", "env_prefilter");
        let p_irradiance = env_pipe("fs_irradiance", "env_irradiance");
        let p_brdf = env_pipe("fs_brdf", "env_brdf");
        let p_ssao = ao_pipe("fs_ssao", "ssao");
        let p_blur = ao_pipe("fs_blur", "ssao_blur");
        let l_ground = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("viewport_ground_layout"),
            bind_group_layouts: &[Some(cam_layout), Some(&fx_layout)],
            immediate_size: 0,
        });
        let p_ground = make_pipeline(device, PipeDesc {
            label: "viewport_ground",
            layout: &l_ground,
            module: m_vp,
            vs: "vs_ground",
            fs: "fs_ground",
            mesh: false,
            targets: &[Some(wgpu::ColorTargetState {
                format: FMT_VIEWPORT,
                blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                write_mask: wgpu::ColorWrites::ALL,
            }), glow_target(false)],
            depth: Some(wgpu::DepthStencilState {
                format: FMT_DEPTH,
                depth_write_enabled: Some(false),
                depth_compare: Some(wgpu::CompareFunction::Less),
                stencil: Default::default(),
                bias: Default::default(),
            }),
        });
        let p_shadow = depth_only_pipeline(device, "shadow", &l_shadow, &m_shadow, "vs_shadow", Some("fs_shadow"));
        let post_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("viewport_post"),
            entries: &[
                layout_entry(0, wgpu::BindingType::Buffer { ty: wgpu::BufferBindingType::Uniform, has_dynamic_offset: false, min_binding_size: None }),
                layout_entry(1, wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering)),
                tex_entry(2, T::Float { filterable: true }),
                tex_entry(3, T::Float { filterable: true }),
            ],
        });
        let m_post = shader(device, "post", include_str!("../shaders/post.wgsl"));
        let l_post = layout(device, &post_layout);
        let post_pipe = |fs: &str, label: &str, targets: &[Option<wgpu::ColorTargetState>]| {
            make_pipeline(device, PipeDesc {
                label,
                layout: &l_post,
                module: &m_post,
                vs: "vs_post",
                fs,
                mesh: false,
                targets,
                depth: None,
            })
        };
        let add = wgpu::BlendComponent { src_factor: wgpu::BlendFactor::One, dst_factor: wgpu::BlendFactor::One, operation: wgpu::BlendOperation::Add };
        let additive = [Some(wgpu::ColorTargetState {
            format: FMT_HDR,
            blend: Some(wgpu::BlendState { color: add, alpha: add }),
            write_mask: wgpu::ColorWrites::ALL,
        })];
        let p_bloom_pre = post_pipe("fs_prefilter", "bloom_prefilter", &[target(FMT_HDR)]);
        let p_bloom_down = post_pipe("fs_down", "bloom_down", &[target(FMT_HDR)]);
        let p_bloom_up = post_pipe("fs_up", "bloom_up", &additive);
        let p_post = post_pipe("fs_final", "viewport_post", &[target(FMT_VIEWPORT)]);
        let post_samp = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("viewport_post"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        let p_prepass = depth_only_pipeline(device, "depth_prepass", &l_cam, m_vp, "vs_mesh", None);
        let p_ao_prepass = make_pipeline(device, PipeDesc {
            label: "ao_prepass",
            layout: &l_cam,
            module: m_vp,
            vs: "vs_mesh",
            fs: "fs_depth_ao",
            mesh: true,
            targets: &[],
            depth: Some(wgpu::DepthStencilState {
                format: FMT_DEPTH,
                depth_write_enabled: Some(true),
                depth_compare: Some(wgpu::CompareFunction::Less),
                stencil: Default::default(),
                bias: Default::default(),
            }),
        });

        let env_samp = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("env"),
            address_mode_u: wgpu::AddressMode::Repeat,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            ..Default::default()
        });
        let cmp_samp = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("shadow_cmp"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            compare: Some(wgpu::CompareFunction::LessEqual),
            ..Default::default()
        });
        let ubuf = |label: &str, size: usize| {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: Some(label),
                size: size as u64,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            })
        };
        let rt = wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING;
        let brdf = create_tex(device, "brdf_lut", BRDF_LUT_SIZE, BRDF_LUT_SIZE, FMT_ENV, rt);
        let shadow_map = create_tex(device, "shadow_map", SHADOW_SIZE, SHADOW_SIZE, FMT_DEPTH, rt);

        let fx = ViewportFx {
            fx_layout,
            env_layout,
            shadow_layout,
            ssao_layout,
            env_samp,
            cmp_samp,
            p_down,
            p_prefilter,
            p_irradiance,
            p_shadow,
            p_prepass,
            p_ao_prepass,
            p_ssao,
            p_blur,
            p_ground,
            fx_buf: ubuf("fx", std::mem::size_of::<FxUniform>()),
            env_buf: ubuf("env", std::mem::size_of::<EnvUniform>()),
            shadow_buf: ubuf("shadow", std::mem::size_of::<ShadowUniform>()),
            ssao_buf: ubuf("ssao", std::mem::size_of::<SsaoUniform>()),
            brdf,
            shadow_map,
            ao_depth: None,
            shade_depth: None,
            glass_order: None,
            ssao_raw: None,
            ssao_blur: None,
            envs: [None, None, None, None],
            custom: None,
            bounds: None,
            ground_y: None,
            transparent_bg: false,
            post_layout,
            post_samp,
            post_buf: ubuf("post", std::mem::size_of::<PostUniform>()),
            p_bloom_pre,
            p_bloom_down,
            p_bloom_up,
            p_post,
            post_scene: None,
            emis: None,
            bloom: Vec::new(),
        };

        // The BRDF table doesn't depend on anything: render it once.
        let dummy = create_tex(device, "env_dummy", 1, 1, FMT_ENV, rt);
        let bg = bind_group(device, &fx.env_layout, &[Res::Buf(&fx.env_buf), Res::View(&dummy.view), Res::Samp(&fx.env_samp)]);
        let mut enc = device.create_command_encoder(&Default::default());
        {
            let mut pass = begin_pass(&mut enc, "brdf_lut", &[color_attachment(&fx.brdf.view, None)], None);
            let size = BRDF_LUT_SIZE as f32;
            queue.write_buffer(&fx.env_buf, 0, bytemuck::bytes_of(&EnvUniform { params: [0.0; 4], size: [size, size, 0.0, 0.0] }));
            pass.set_pipeline(&p_brdf);
            pass.set_bind_group(0, &bg, &[]);
            pass.draw(0..3, 0..1);
        }
        queue.submit([enc.finish()]);
        fx
    }

    /// (Re)creates the screen-sized targets.
    pub(super) fn resize(&mut self, device: &wgpu::Device, w: u32, h: u32) {
        let rt = wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING;
        self.ao_depth = Some(create_tex(device, "ao_depth", w, h, FMT_DEPTH, rt));
        self.shade_depth = Some(create_tex(device, "shade_depth", w, h, FMT_DEPTH, rt));
        self.ssao_raw = Some(create_tex(device, "ssao_raw", w, h, FMT_AO, rt));
        self.ssao_blur = Some(create_tex(device, "ssao_blur", w, h, FMT_AO, rt));
        self.post_scene = Some(create_tex(device, "post_scene", w, h, FMT_VIEWPORT, rt));
        self.emis = Some(create_tex(device, "viewport_glow", w, h, FMT_HDR, rt));
        self.bloom = (0..BLOOM_LEVELS)
            .map(|k| create_tex(device, "bloom", (w >> (k + 1)).max(1), (h >> (k + 1)).max(1), FMT_HDR, rt))
            .collect();
    }

    pub(super) fn layout(&self) -> &wgpu::BindGroupLayout {
        &self.fx_layout
    }

    pub(super) fn mesh_changed(&mut self) {
        self.bounds = None;
        self.ground_y = None;
        self.glass_order = None;
    }

    /// Prepares a source image: uploads it, builds its mips, prefilters the specular chain
    /// and convolves the irradiance image.
    fn build_env(&self, device: &wgpu::Device, queue: &wgpu::Queue, img: &EnvImage) -> EnvGpu {
        let (w, h) = (img.width, img.height);
        let usage = wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST;
        // Mips stop at the level where the height reaches 1, so a 2x2 box never reads past an edge.
        let bg_levels = h.ilog2() + 1;
        let bg = tex_with_mips(device, "env_bg", w, h, bg_levels, usage);
        queue.write_texture(
            bg.texture.as_image_copy(),
            &f16_bytes(&img.pixels),
            wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(w * 8), rows_per_image: None },
            wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
        );
        let bg_views = mip_views(&bg);
        let mut enc = device.create_command_encoder(&Default::default());
        for level in 1..bg_levels as usize {
            let g = bind_group(device, &self.env_layout, &[Res::Buf(&self.env_buf), Res::View(&bg_views[level - 1]), Res::Samp(&self.env_samp)]);
            let mut pass = begin_pass(&mut enc, "env_mips", &[color_attachment(&bg_views[level], None)], None);
            pass.set_pipeline(&self.p_down);
            pass.set_bind_group(0, &g, &[]);
            pass.draw(0..3, 0..1);
        }
        queue.submit([enc.finish()]);

        let run = |pipe: &wgpu::RenderPipeline, dst: &wgpu::TextureView, size: (u32, u32), roughness: f32, samples: f32| {
            let u = EnvUniform { params: [roughness, samples, w as f32, h as f32], size: [size.0 as f32, size.1 as f32, 0.0, 0.0] };
            queue.write_buffer(&self.env_buf, 0, bytemuck::bytes_of(&u));
            let g = bind_group(device, &self.env_layout, &[Res::Buf(&self.env_buf), Res::View(&bg.view), Res::Samp(&self.env_samp)]);
            let mut enc = device.create_command_encoder(&Default::default());
            {
                let mut pass = begin_pass(&mut enc, "env_filter", &[color_attachment(dst, None)], None);
                pass.set_pipeline(pipe);
                pass.set_bind_group(0, &g, &[]);
                pass.draw(0..3, 0..1);
            }
            queue.submit([enc.finish()]);
        };

        let base_w = w.min(SPEC_BASE_WIDTH);
        let spec_levels = SPEC_LEVELS.min(base_w.ilog2() - 1);
        let spec = tex_with_mips(device, "env_spec", base_w, base_w / 2, spec_levels, wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING);
        for (level, view) in mip_views(&spec).iter().enumerate() {
            let size = ((base_w >> level).max(1), ((base_w / 2) >> level).max(1));
            let roughness = level as f32 / (spec_levels - 1) as f32;
            run(&self.p_prefilter, view, size, roughness, if level == 0 { 1.0 } else { 128.0 });
        }
        let irr = create_tex(device, "env_irr", IRR_SIZE.0, IRR_SIZE.1, FMT_ENV, wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING);
        run(&self.p_irradiance, &irr.view, IRR_SIZE, 0.0, 256.0);
        EnvGpu { bg, spec, irr, spec_levels, light: img.dominant_light() }
    }

    /// Index into `envs` of the environment to use, building it if needed.
    fn ensure_env(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, preset: EnvPreset) -> usize {
        let mut idx = preset.index();
        if preset == EnvPreset::Custom && self.custom.is_none() {
            idx = EnvPreset::Studio.index();
        }
        if self.envs[idx].is_none() {
            let img = match idx {
                0 => EnvImage::studio(),
                1 => EnvImage::sky(),
                2 => EnvImage::neutral(),
                _ => self.custom.clone().expect("checked above"),
            };
            self.envs[idx] = Some(self.build_env(device, queue, &img));
        }
        idx
    }
}

// --------------------------------------------------------------------------------------------
// Engine API

impl Engine {
    /// Loads an `.hdr` / `.exr` (or ordinary image) as the custom environment. Select it
    /// with `ViewSettings::env = EnvPreset::Custom`. Returns the environment's name.
    pub fn load_environment(&mut self, path: &Path) -> anyhow::Result<String> {
        let img = EnvImage::load(path)?;
        let name = img.name.clone();
        self.set_environment(img);
        Ok(name)
    }

    /// Makes `img` the custom environment.
    pub fn set_environment(&mut self, img: EnvImage) {
        self.fx.custom = Some(img);
        self.fx.envs[EnvPreset::Custom.index()] = None;
    }

    pub fn has_custom_environment(&self) -> bool {
        self.fx.custom.is_some()
    }

    /// The custom environment's name, if one is loaded.
    pub fn custom_environment_name(&self) -> Option<&str> {
        self.fx.custom.as_ref().map(|e| e.name.as_str())
    }

    /// Width / height of the last rendered viewport (1 before the first render).
    pub fn viewport_aspect(&self) -> f32 {
        self.vp_color.as_ref().map(|t| t.width as f32 / t.height as f32).unwrap_or(1.0)
    }

    /// Pixel size of the last rendered viewport (512 x 512 before the first render).
    pub fn viewport_size(&self) -> (u32, u32) {
        self.vp_color.as_ref().map(|t| (t.width, t.height)).unwrap_or((512, 512))
    }

    /// Renders the scene at `width` x `height` and reads it back as the sRGB pixels the viewport
    /// shows (no UI). Painting keeps using the view of the last on-screen render: the paint
    /// view, the depth buffer and the SSAO targets are saved and restored around the render.
    pub fn render_viewport_image(&mut self, cam: &OrbitCamera, width: u32, height: u32, settings: &ViewSettings) -> image::RgbaImage {
        self.render_viewport_image_with(cam, width, height, settings, false)
    }

    /// Like `render_viewport_image`. With `transparent`, the background is alpha 0 (the mesh
    /// and any ground shadow keep alpha), for compositing renders.
    pub fn render_viewport_image_with(&mut self, cam: &OrbitCamera, width: u32, height: u32, settings: &ViewSettings, transparent: bool) -> image::RgbaImage {
        let saved = (self.vp_color.take(), self.vp_depth.take(), self.vp_ui_view.take());
        let saved_fx = (self.fx.ao_depth.take(), self.fx.ssao_raw.take(), self.fx.ssao_blur.take(), self.fx.shade_depth.take());
        let saved_post = (self.fx.post_scene.take(), self.fx.emis.take(), std::mem::take(&mut self.fx.bloom));
        let saved_paint = self.paint_view;
        let saved_generation = self.viewport_generation;

        self.fx.transparent_bg = transparent;
        self.render_viewport(cam, width, height, settings);
        self.fx.transparent_bg = false;
        let (w, h, px) = self.read_viewport().expect("viewport rendered");

        self.vp_color = saved.0;
        self.vp_depth = saved.1;
        self.vp_ui_view = saved.2;
        self.fx.ao_depth = saved_fx.0;
        self.fx.ssao_raw = saved_fx.1;
        self.fx.ssao_blur = saved_fx.2;
        self.fx.shade_depth = saved_fx.3;
        self.fx.post_scene = saved_post.0;
        self.fx.emis = saved_post.1;
        self.fx.bloom = saved_post.2;
        self.paint_view = saved_paint;
        self.viewport_generation = saved_generation;
        image::RgbaImage::from_raw(w, h, px).expect("viewport pixels match the texture size")
    }

    /// Largest square size `render_viewport_image` is asked for: the device's 2D texture limit,
    /// capped at 8192.
    pub fn max_render_size(&self) -> u32 {
        self.device.limits().max_texture_dimension_2d.min(8192)
    }

    /// Bounding sphere (center, radius) of the mesh.
    pub fn mesh_bounds(&self) -> (Vec3, f32) {
        self.fx.bounds.unwrap_or_else(|| mesh_sphere(&self.mesh))
    }

    /// Frames the whole mesh: centers the camera on it and zooms until it fits `aspect`.
    pub fn frame_mesh(&self, cam: &mut OrbitCamera, aspect: f32) {
        let (c, r) = self.mesh_bounds();
        cam.frame_sphere(c, r, aspect);
    }

    /// Makes the surface point under a viewport pixel the camera's orbit target. Returns
    /// false (and changes nothing) when the pixel doesn't show the mesh.
    pub fn focus_point_under(&self, cam: &mut OrbitCamera, x: f32, y: f32, width: f32, height: f32) -> bool {
        let (origin, dir) = cam.ray(x, y, width, height);
        match self.mesh.raycast(origin, dir) {
            Some(hit) => {
                cam.focus_point(Vec3::from(hit.pos));
                true
            }
            None => false,
        }
    }

    /// Draws background, mesh (and wireframe) with all lighting effects into the viewport
    /// color/depth targets, which `render_viewport` has already sized.
    pub(super) fn draw_viewport(&mut self, cam: &OrbitCamera, settings: &ViewSettings, cam_bg: &wgpu::BindGroup) {
        if settings.opacity_mode == OpacityMode::Blend {
            self.update_glass_order(cam.eye());
        }
        let (width, height) = {
            let c = self.vp_color.as_ref().unwrap();
            (c.width, c.height)
        };
        let aspect = width as f32 / height as f32;
        let env_idx = self.fx.ensure_env(&self.device, &self.queue, settings.env);
        if self.fx.bounds.is_none() {
            self.fx.bounds = Some(mesh_sphere(&self.mesh));
        }
        if self.fx.ground_y.is_none() {
            self.fx.ground_y = Some(mesh_lowest_y(&self.mesh));
        }
        let (center, radius) = self.fx.bounds.unwrap();
        let ground_y = self.fx.ground_y.unwrap();
        let fx = &self.fx;
        let env = fx.envs[env_idx].as_ref().unwrap();

        // Key light: the environment's own, or the user's direction.
        let rot = settings.env_rotation;
        let env_light = rotate_y(env.light.dir, -rot);
        let light_dir = if settings.light_auto {
            env_light
        } else {
            let (y, p) = (settings.light_yaw, settings.light_pitch);
            Vec3::new(p.cos() * y.sin(), p.sin(), p.cos() * y.cos()).normalize()
        };
        let up = if light_dir.y.abs() > 0.95 { Vec3::Z } else { Vec3::Y };
        let reach = radius * 1.05;
        let (l_near, l_far) = (radius * 0.9, radius * 3.2);
        let light_vp = glam::camera::rh::proj::directx::orthographic(-reach, reach, -reach, reach, l_near, l_far)
            * glam::camera::rh::view::look_at_mat4(center + light_dir * radius * 2.0, center, up);

        let tan_half = (cam.fov_y * 0.5).tan();
        let (right, cam_up, fwd) = cam.basis();
        let bg_levels = env.bg.texture.mip_level_count() as f32;
        // Magnifying the background needs no blur, but a shrunk one (wide field of view,
        // small window) would alias: start at the level matching the screen resolution.
        let env_px_per_rad = env.bg.width as f32 / std::f32::consts::TAU;
        let screen_px_per_rad = height as f32 / cam.fov_y.max(0.05);
        let min_lod = (env_px_per_rad / screen_px_per_rad).max(1.0).log2();
        let bg_lod = (settings.bg_blur.clamp(0.0, 1.0) * (bg_levels - 1.0)).max(min_lod);
        let bg_color = settings.bg_color.map(srgb_to_linear);
        let shadows = settings.shadows;
        let fxu = FxUniform {
            light_vp: light_vp.to_cols_array_2d(),
            view_dir: [cam.view_dir().x, cam.view_dir().y, cam.view_dir().z, cam.ortho as u32 as f32],
            cam_right: [right.x * tan_half * aspect, right.y * tan_half * aspect, right.z * tan_half * aspect, 0.0],
            cam_up: [cam_up.x * tan_half, cam_up.y * tan_half, cam_up.z * tan_half, settings.env_intensity],
            cam_fwd: [fwd.x, fwd.y, fwd.z, settings.tone_map as u32 as f32],
            light_dir: [light_dir.x, light_dir.y, light_dir.z, settings.shadow_strength.clamp(0.0, 1.0)],
            light_rad: {
                let r = env.light.radiance * settings.env_intensity;
                [r.x, r.y, r.z, shadows as u32 as f32]
            },
            env_light: [env_light.x, env_light.y, env_light.z, 0.0],
            shadow: [SHADOW_SIZE as f32, settings.shadow_softness.max(0.0), l_far - l_near, 2.0 * reach / SHADOW_SIZE as f32],
            ssao: [settings.ssao as u32 as f32, 0.0, 0.0, 0.0],
            bg: [bg_color[0], bg_color[1], bg_color[2], settings.bg_opacity.clamp(0.0, 1.0)],
            bg2: [settings.background as u32 as f32, bg_lod, (env.spec_levels - 1) as f32, fx.transparent_bg as u32 as f32],
            ground: [ground_y, center.x, center.z, if settings.ground { radius * 4.0 } else { 0.0 }],
            ground2: [settings.ground_shadow_opacity.clamp(0.0, 1.0), settings.ground_grid as u32 as f32, 0.25, settings.emissive_intensity.clamp(0.0, 16.0)],
        };
        self.queue.write_buffer(&fx.fx_buf, 0, bytemuck::bytes_of(&fxu));
        let cast = settings.opacity_mode != OpacityMode::Ignore;
        self.queue.write_buffer(&fx.shadow_buf, 0, bytemuck::bytes_of(&ShadowUniform {
            light_vp: light_vp.to_cols_array_2d(),
            flags: [cast as u32 as f32, 0.0, 0.0, 0.0],
        }));

        let vp = cam.view_proj(aspect);
        let ssao_raw = fx.ssao_raw.as_ref().unwrap();
        let ssao_blur = fx.ssao_blur.as_ref().unwrap();
        let ao_depth = fx.ao_depth.as_ref().unwrap();
        if settings.ssao {
            let su = SsaoUniform {
                view_proj: vp.to_cols_array_2d(),
                inv_view_proj: vp.inverse().to_cols_array_2d(),
                params: [settings.ssao_radius.max(0.005), settings.ssao_strength.max(0.0), cam.near(), cam.far()],
                flags: [cam.ortho as u32 as f32, width as f32, height as f32, 0.0],
            };
            self.queue.write_buffer(&fx.ssao_buf, 0, bytemuck::bytes_of(&su));
        }

        let fx_bg = bind_group(&self.device, &fx.fx_layout, &[
            Res::Buf(&fx.fx_buf),
            Res::Samp(&fx.env_samp),
            Res::View(&env.spec.view),
            Res::View(&env.irr.view),
            Res::View(&env.bg.view),
            Res::View(&fx.brdf.view),
            Res::View(&fx.shadow_map.view),
            Res::Samp(&fx.cmp_samp),
            Res::View(&ssao_blur.view),
        ]);

        let color = self.vp_color.as_ref().unwrap();
        let depth = self.vp_depth.as_ref().unwrap();
        let post_on = settings.post_effects_active();
        let post_scene = fx.post_scene.as_ref().unwrap();
        let glow = fx.emis.as_ref().unwrap();
        let mesh = &self.mesh_gpu;
        let mut enc = self.device.create_command_encoder(&Default::default());

        if shadows {
            let g = bind_group(&self.device, &fx.shadow_layout, &[Res::Buf(&fx.shadow_buf), Res::View(&self.mat2.view)]);
            let mut pass = begin_pass(&mut enc, "shadow", &[], Some(depth_att(&fx.shadow_map.view)));
            pass.set_pipeline(&fx.p_shadow);
            pass.set_bind_group(0, &g, &[]);
            draw_mesh(&mut pass, mesh);
        }
        if settings.ssao {
            {
                let mut pass = begin_pass(&mut enc, "ao_prepass", &[], Some(depth_att(&ao_depth.view)));
                pass.set_pipeline(&fx.p_ao_prepass);
                pass.set_bind_group(0, cam_bg, &[]);
                draw_mesh(&mut pass, mesh);
            }
            // Raw occlusion, then the blur (the `ao_in` slot of the first pass is unused).
            let g1 = bind_group(&self.device, &fx.ssao_layout, &[Res::Buf(&fx.ssao_buf), Res::View(&ao_depth.view), Res::View(&ssao_blur.view)]);
            let g2 = bind_group(&self.device, &fx.ssao_layout, &[Res::Buf(&fx.ssao_buf), Res::View(&ao_depth.view), Res::View(&ssao_raw.view)]);
            for (label, pipe, g, dst) in [("ssao", &fx.p_ssao, &g1, ssao_raw), ("ssao_blur", &fx.p_blur, &g2, ssao_blur)] {
                let mut pass = begin_pass(&mut enc, label, &[color_attachment(&dst.view, Some([1.0; 4]))], None);
                pass.set_pipeline(pipe);
                pass.set_bind_group(0, g, &[]);
                pass.draw(0..3, 0..1);
            }
        }
        let vp_bg = self.bakes.viewport_group(&self.device, &self.ids.tex.view, self.hp.view(), &self.uvt.density.view);
        // Blend mode: `depth` gets the frontmost surface of every texel (painting reads it), and
        // the shaded passes depth-test against the opaque surfaces only (`shade`).
        let blend = settings.opacity_mode == OpacityMode::Blend;
        let shade = if blend { fx.shade_depth.as_ref().unwrap() } else { depth };
        if blend {
            let mut pass = begin_pass(&mut enc, "depth_prepass", &[], Some(depth_att(&depth.view)));
            pass.set_pipeline(&fx.p_prepass);
            pass.set_bind_group(0, cam_bg, &[]);
            draw_mesh(&mut pass, mesh);
        }
        {
            // With post effects the scene goes to its own target and the post pass writes the viewport.
            let scene_view = if post_on { &post_scene.view } else { &color.view };
            let mut pass = begin_pass(
                &mut enc,
                "viewport",
                &[color_attachment(scene_view, Some([0.0, 0.0, 0.0, 1.0])), color_attachment(&glow.view, Some([0.0; 4]))],
                Some(depth_att(&shade.view)),
            );
            pass.set_bind_group(0, cam_bg, &[]);
            pass.set_bind_group(1, &fx_bg, &[]);
            pass.set_bind_group(2, &vp_bg, &[]);
            pass.set_pipeline(&self.pipes.vp_background);
            pass.draw(0..3, 0..1);
            if settings.ground {
                pass.set_pipeline(&fx.p_ground);
                pass.draw(0..6, 0..1);
            }
            if blend {
                // Opaque texels first (depth written), then the transparent ones: back faces,
                // then front faces, depth tested but not written.
                pass.set_pipeline(&self.pipes.vp_mesh_opaque);
                draw_mesh(&mut pass, mesh);
                pass.set_pipeline(&self.pipes.vp_glass_back);
                draw_glass(&mut pass, mesh, self.fx.glass_order.as_ref());
                pass.set_pipeline(&self.pipes.vp_glass_front);
                draw_glass(&mut pass, mesh, self.fx.glass_order.as_ref());
            } else {
                pass.set_pipeline(&self.pipes.vp_mesh);
                draw_mesh(&mut pass, mesh);
            }
            if settings.wireframe && mesh.edge_count > 0 {
                let (edges, n) = match &mesh.vis_edge {
                    Some((buf, n)) => (buf, *n),
                    None => (&mesh.edge_buf, mesh.edge_count),
                };
                pass.set_pipeline(&self.pipes.vp_wire);
                pass.set_index_buffer(edges.slice(..), wgpu::IndexFormat::Uint32);
                pass.draw_indexed(0..n, 0, 0..1);
            }
        }
        if post_on {
            let u = PostUniform {
                bloom: [settings.bloom_threshold.max(0.0), settings.bloom_intensity.max(0.0), settings.bloom_radius.max(0.0), settings.bloom as u32 as f32],
                grade: [settings.grade_contrast, settings.grade_saturation, settings.grade_temperature, settings.grade_tint],
                vig: [settings.vignette.clamp(0.0, 1.0), settings.vignette_softness.clamp(0.0, 1.0), 0.0, 0.0],
            };
            self.queue.write_buffer(&fx.post_buf, 0, bytemuck::bytes_of(&u));
            let post_pass = |enc: &mut wgpu::CommandEncoder, label: &str, pipe: &wgpu::RenderPipeline, a: &wgpu::TextureView, b: &wgpu::TextureView, dst: &wgpu::TextureView, clear: Option<[f64; 4]>| {
                let g = bind_group(&self.device, &fx.post_layout, &[Res::Buf(&fx.post_buf), Res::Samp(&fx.post_samp), Res::View(a), Res::View(b)]);
                let mut pass = begin_pass(enc, label, &[color_attachment(dst, clear)], None);
                pass.set_pipeline(pipe);
                pass.set_bind_group(0, &g, &[]);
                pass.draw(0..3, 0..1);
            };
            if settings.bloom && fx.bloom.len() > 1 {
                let levels = &fx.bloom;
                post_pass(&mut enc, "bloom_prefilter", &fx.p_bloom_pre, &post_scene.view, &glow.view, &levels[0].view, Some([0.0; 4]));
                for k in 1..levels.len() {
                    post_pass(&mut enc, "bloom_down", &fx.p_bloom_down, &levels[k - 1].view, &levels[k - 1].view, &levels[k].view, Some([0.0; 4]));
                }
                for k in (1..levels.len()).rev() {
                    post_pass(&mut enc, "bloom_up", &fx.p_bloom_up, &levels[k].view, &levels[k].view, &levels[k - 1].view, None);
                }
            }
            // Without bloom the level-0 texture is still bound, multiplied by zero in the shader.
            let bloom0 = &fx.bloom[0].view;
            post_pass(&mut enc, "viewport_post", &fx.p_post, &post_scene.view, bloom0, &color.view, Some([0.0; 4]));
        }
        self.queue.submit([enc.finish()]);
    }
}
