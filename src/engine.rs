//! GPU side of the painter: baking, projection painting, layer compositing,
//! UV dilation and the PBR viewport. Independent of the UI so it can run headless.

use crate::camera::OrbitCamera;
use crate::document::{Brush, Document, Layer, LayerId, LayerKind, PaintTarget, Tool, ViewMode};
use crate::mesh::{Mesh, Vertex};
use crate::wgpu;
use bytemuck::{Pod, Zeroable};
use glam::Mat4;
use std::borrow::Cow;
use std::collections::{HashMap, HashSet, VecDeque};
use wgpu::util::DeviceExt;

pub const FMT_A: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm; // color rgb + alpha
pub const FMT_B: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm; // rough, metal, rough_a, metal_a
pub const FMT_H: wgpu::TextureFormat = wgpu::TextureFormat::Rg16Float; // height, height_a
pub const FMT_MASK: wgpu::TextureFormat = wgpu::TextureFormat::R8Unorm;
const FMT_STROKE: wgpu::TextureFormat = wgpu::TextureFormat::R16Float;
pub const FMT_MAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;
const FMT_BAKE: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;
const FMT_NEAREST: wgpu::TextureFormat = wgpu::TextureFormat::Rg16Uint;
pub const FMT_VIEWPORT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8UnormSrgb;
const FMT_DEPTH: wgpu::TextureFormat = wgpu::TextureFormat::Depth32Float;

pub const MAX_DABS: usize = 128;
const MAX_UNDO: usize = 32;
const DILATE_RADIUS: u8 = 12;

const SHADER_COMMON: &str = include_str!("shaders/common.wgsl");

// --------------------------------------------------------------------------------------------
// Uniforms

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct PaintUniform {
    view_proj: [[f32; 4]; 4],
    cam_pos: [f32; 4],
    viewport: [f32; 4],
    params: [f32; 4],
    dabs: [[f32; 4]; MAX_DABS],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct BrushUniform {
    color: [f32; 4],
    values: [f32; 4],
    channels: [f32; 4],
    mode: [f32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct LayerUniform {
    fill_color: [f32; 4],
    fill_vals: [f32; 4],
    fill_en: [f32; 4],
    params: [f32; 4],
    gen: [f32; 4],
    gen2: [f32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct CameraUniform {
    view_proj: [[f32; 4]; 4],
    cam_pos: [f32; 4],
    params: [f32; 4],
    viewport: [f32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct BlitUniform {
    dst_size: [f32; 4],
}

// --------------------------------------------------------------------------------------------
// Resources

pub struct Tex {
    pub texture: wgpu::Texture,
    pub view: wgpu::TextureView,
    pub format: wgpu::TextureFormat,
    pub width: u32,
    pub height: u32,
}

const LAYER_USAGE: wgpu::TextureUsages = wgpu::TextureUsages::RENDER_ATTACHMENT
    .union(wgpu::TextureUsages::TEXTURE_BINDING)
    .union(wgpu::TextureUsages::COPY_SRC)
    .union(wgpu::TextureUsages::COPY_DST);

fn create_tex(device: &wgpu::Device, label: &str, w: u32, h: u32, format: wgpu::TextureFormat, usage: wgpu::TextureUsages) -> Tex {
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some(label),
        size: wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage,
        view_formats: &[],
    });
    let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
    Tex { texture, view, format, width: w, height: h }
}

pub struct LayerGpu {
    pub a: Tex,
    pub b: Tex,
    pub h: Tex,
    pub mask: Tex,
    uniform: wgpu::Buffer,
}

/// Raw pixels of one layer, used for saving/loading projects.
pub struct LayerPixels {
    pub size: u32,
    /// Rgba8 (color + alpha); empty for fill layers
    pub a: Vec<u8>,
    /// Rgba8 (rough, metal, rough_a, metal_a); empty for fill layers
    pub b: Vec<u8>,
    /// Rg16Float (height, height_a) as raw f16 bytes; empty for fill layers
    pub h: Vec<u8>,
    /// R8
    pub mask: Vec<u8>,
}

struct Snapshot {
    layer: LayerId,
    target: PaintTarget,
    textures: Vec<Tex>,
}

/// One step of undo history. Applying an entry swaps its contents with the live state, so
/// the same entry then serves as the redo (or undo) step.
enum UndoEntry {
    /// One layer's pixels from the other side of a stroke or mask operation.
    Pixels(Snapshot),
    /// The layer stack and selection from the other side of a structural or property change.
    /// GPU layers that exist on only one side wait in `stash` while the other side is live.
    Layers { layers: Vec<Layer>, selected: Option<LayerId>, stash: HashMap<LayerId, LayerGpu> },
}

#[derive(Clone, Copy, Debug)]
pub struct Dab {
    /// Viewport pixel coordinates.
    pub x: f32,
    pub y: f32,
    pub radius: f32,
    pub strength: f32,
}

#[derive(Clone, Copy, Debug)]
pub struct ViewSettings {
    pub mode: ViewMode,
    pub normal_strength: f32,
    pub exposure: f32,
    pub env_rotation: f32,
}

impl Default for ViewSettings {
    fn default() -> Self {
        ViewSettings { mode: ViewMode::Material, normal_strength: 1.0, exposure: 1.0, env_rotation: 0.0 }
    }
}

/// Camera state captured at the last viewport render; painting projects through it.
#[derive(Clone, Copy)]
struct PaintView {
    view_proj: Mat4,
    eye: glam::Vec3,
    width: u32,
    height: u32,
    near: f32,
    far: f32,
}

struct MeshGpu {
    vbuf: wgpu::Buffer,
    ibuf: wgpu::Buffer,
    index_count: u32,
}

struct Pipelines {
    bake: wgpu::RenderPipeline,
    dab: wgpu::RenderPipeline,
    apply_content: wgpu::RenderPipeline,
    apply_mask: wgpu::RenderPipeline,
    composite: wgpu::RenderPipeline,
    dilate: wgpu::RenderPipeline,
    vp_mesh: wgpu::RenderPipeline,
    vp_background: wgpu::RenderPipeline,
    blit_module: wgpu::ShaderModule,
    blit_layout: wgpu::PipelineLayout,
    blit_cache: HashMap<(wgpu::TextureFormat, &'static str), wgpu::RenderPipeline>,
}

struct Layouts {
    empty: wgpu::BindGroupLayout,
    dab: wgpu::BindGroupLayout,
    apply: wgpu::BindGroupLayout,
    composite: wgpu::BindGroupLayout,
    dilate: wgpu::BindGroupLayout,
    viewport: wgpu::BindGroupLayout,
    blit: wgpu::BindGroupLayout,
}

pub struct Engine {
    pub device: wgpu::Device,
    pub queue: wgpu::Queue,
    pub res: u32,
    pub mesh: Mesh,
    mesh_gpu: MeshGpu,
    layouts: Layouts,
    pipes: Pipelines,
    linear_sampler: wgpu::Sampler,

    bake0: Tex,
    bake1: Tex,
    nearest: Tex,
    accum: [[Tex; 2]; 2],
    pub mat0: Tex,
    pub mat1: Tex,
    stroke_mask: Tex,
    dummy: [Tex; 3],

    pub layers: HashMap<LayerId, LayerGpu>,

    vp_color: Option<Tex>,
    vp_ui_view: Option<wgpu::TextureView>,
    vp_depth: Option<Tex>,
    /// Bumped whenever the viewport texture is recreated (UI must re-register it).
    pub viewport_generation: u64,

    camera_buf: wgpu::Buffer,
    paint_buf: wgpu::Buffer,
    brush_buf: wgpu::Buffer,
    blit_buf: wgpu::Buffer,

    paint_view: Option<PaintView>,
    stroke: Option<Snapshot>,
    undo_stack: Vec<UndoEntry>,
    redo_stack: Vec<UndoEntry>,
    pub composite_dirty: bool,
}

// --------------------------------------------------------------------------------------------
// Helpers for layouts / pipelines

enum Bind {
    Uniform,
    TexLoad,
    TexFilter,
    TexUint,
    TexDepth,
    Sampler,
}

fn bgl(device: &wgpu::Device, label: &str, binds: &[Bind]) -> wgpu::BindGroupLayout {
    let vis = wgpu::ShaderStages::VERTEX | wgpu::ShaderStages::FRAGMENT;
    let entries: Vec<wgpu::BindGroupLayoutEntry> = binds
        .iter()
        .enumerate()
        .map(|(i, b)| {
            let ty = match b {
                Bind::Uniform => wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                Bind::TexLoad | Bind::TexFilter | Bind::TexUint | Bind::TexDepth => wgpu::BindingType::Texture {
                    sample_type: match b {
                        Bind::TexLoad => wgpu::TextureSampleType::Float { filterable: false },
                        Bind::TexFilter => wgpu::TextureSampleType::Float { filterable: true },
                        Bind::TexUint => wgpu::TextureSampleType::Uint,
                        _ => wgpu::TextureSampleType::Depth,
                    },
                    view_dimension: wgpu::TextureViewDimension::D2,
                    multisampled: false,
                },
                Bind::Sampler => wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
            };
            wgpu::BindGroupLayoutEntry { binding: i as u32, visibility: vis, ty, count: None }
        })
        .collect();
    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor { label: Some(label), entries: &entries })
}

enum Res<'a> {
    Buf(&'a wgpu::Buffer),
    View(&'a wgpu::TextureView),
    Samp(&'a wgpu::Sampler),
}

fn bind_group(device: &wgpu::Device, layout: &wgpu::BindGroupLayout, res: &[Res]) -> wgpu::BindGroup {
    let entries: Vec<wgpu::BindGroupEntry> = res
        .iter()
        .enumerate()
        .map(|(i, r)| wgpu::BindGroupEntry {
            binding: i as u32,
            resource: match r {
                Res::Buf(b) => b.as_entire_binding(),
                Res::View(v) => wgpu::BindingResource::TextureView(v),
                Res::Samp(s) => wgpu::BindingResource::Sampler(s),
            },
        })
        .collect();
    device.create_bind_group(&wgpu::BindGroupDescriptor { label: None, layout, entries: &entries })
}

fn shader(device: &wgpu::Device, label: &str, src: &str) -> wgpu::ShaderModule {
    device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some(label),
        source: wgpu::ShaderSource::Wgsl(Cow::Owned(format!("{SHADER_COMMON}\n{src}"))),
    })
}

const VERTEX_ATTRS: [wgpu::VertexAttribute; 5] =
    wgpu::vertex_attr_array![0 => Float32x3, 1 => Float32x3, 2 => Float32x2, 3 => Float32x4, 4 => Float32];

fn vertex_layout() -> wgpu::VertexBufferLayout<'static> {
    wgpu::VertexBufferLayout {
        array_stride: std::mem::size_of::<Vertex>() as u64,
        step_mode: wgpu::VertexStepMode::Vertex,
        attributes: &VERTEX_ATTRS,
    }
}

struct PipeDesc<'a> {
    label: &'a str,
    layout: &'a wgpu::PipelineLayout,
    module: &'a wgpu::ShaderModule,
    vs: &'a str,
    fs: &'a str,
    mesh: bool,
    targets: &'a [Option<wgpu::ColorTargetState>],
    depth: Option<wgpu::DepthStencilState>,
}

fn make_pipeline(device: &wgpu::Device, d: PipeDesc) -> wgpu::RenderPipeline {
    let vbufs = [Some(vertex_layout())];
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some(d.label),
        layout: Some(d.layout),
        vertex: wgpu::VertexState {
            module: d.module,
            entry_point: Some(d.vs),
            compilation_options: Default::default(),
            buffers: if d.mesh { &vbufs } else { &[] },
        },
        primitive: wgpu::PrimitiveState {
            topology: wgpu::PrimitiveTopology::TriangleList,
            cull_mode: None,
            ..Default::default()
        },
        depth_stencil: d.depth,
        multisample: wgpu::MultisampleState::default(),
        fragment: Some(wgpu::FragmentState {
            module: d.module,
            entry_point: Some(d.fs),
            compilation_options: Default::default(),
            targets: d.targets,
        }),
        multiview_mask: None,
        cache: None,
    })
}

fn target(format: wgpu::TextureFormat) -> Option<wgpu::ColorTargetState> {
    Some(wgpu::ColorTargetState { format, blend: None, write_mask: wgpu::ColorWrites::ALL })
}

fn layout(device: &wgpu::Device, bgl: &wgpu::BindGroupLayout) -> wgpu::PipelineLayout {
    device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: None,
        bind_group_layouts: &[Some(bgl)],
        immediate_size: 0,
    })
}

fn color_attachment(view: &wgpu::TextureView, clear: Option<[f64; 4]>) -> Option<wgpu::RenderPassColorAttachment<'_>> {
    Some(wgpu::RenderPassColorAttachment {
        view,
        depth_slice: None,
        resolve_target: None,
        ops: wgpu::Operations {
            load: match clear {
                Some(c) => wgpu::LoadOp::Clear(wgpu::Color { r: c[0], g: c[1], b: c[2], a: c[3] }),
                None => wgpu::LoadOp::Load,
            },
            store: wgpu::StoreOp::Store,
        },
    })
}

fn begin_pass<'e>(
    enc: &'e mut wgpu::CommandEncoder,
    label: &str,
    colors: &[Option<wgpu::RenderPassColorAttachment<'_>>],
    depth: Option<wgpu::RenderPassDepthStencilAttachment<'_>>,
) -> wgpu::RenderPass<'e> {
    enc.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some(label),
        color_attachments: colors,
        depth_stencil_attachment: depth,
        timestamp_writes: None,
        occlusion_query_set: None,
        multiview_mask: None,
    })
}

fn copy_tex(enc: &mut wgpu::CommandEncoder, src: &Tex, dst: &Tex) {
    enc.copy_texture_to_texture(
        src.texture.as_image_copy(),
        dst.texture.as_image_copy(),
        wgpu::Extent3d { width: src.width, height: src.height, depth_or_array_layers: 1 },
    );
}

// --------------------------------------------------------------------------------------------

impl Engine {
    pub fn new(device: wgpu::Device, queue: wgpu::Queue, mesh: Mesh, res: u32) -> Engine {
        let layouts = Layouts {
            empty: bgl(&device, "empty", &[]),
            dab: bgl(&device, "dab", &[Bind::Uniform, Bind::TexDepth]),
            apply: bgl(&device, "apply", &[Bind::Uniform, Bind::TexLoad, Bind::TexLoad, Bind::TexLoad, Bind::TexLoad]),
            composite: bgl(
                &device,
                "composite",
                &[
                    Bind::Uniform,
                    Bind::TexLoad,
                    Bind::TexLoad,
                    Bind::TexLoad,
                    Bind::TexLoad,
                    Bind::TexLoad,
                    Bind::TexLoad,
                    Bind::TexLoad,
                    Bind::TexLoad,
                ],
            ),
            dilate: bgl(&device, "dilate", &[Bind::TexLoad, Bind::TexLoad, Bind::TexUint]),
            viewport: bgl(
                &device,
                "viewport",
                &[Bind::Uniform, Bind::Sampler, Bind::TexFilter, Bind::TexFilter, Bind::TexFilter],
            ),
            blit: bgl(&device, "blit", &[Bind::Uniform, Bind::TexFilter, Bind::Sampler]),
        };

        let m_bake = shader(&device, "bake", include_str!("shaders/bake.wgsl"));
        let m_dab = shader(&device, "dab", include_str!("shaders/dab.wgsl"));
        let m_apply = shader(&device, "apply", include_str!("shaders/apply.wgsl"));
        let m_comp = shader(&device, "composite", include_str!("shaders/composite.wgsl"));
        let m_dil = shader(&device, "dilate", include_str!("shaders/dilate.wgsl"));
        let m_vp = shader(&device, "viewport", include_str!("shaders/viewport.wgsl"));
        let m_blit = shader(&device, "blit", include_str!("shaders/blit.wgsl"));

        let l_empty = layout(&device, &layouts.empty);
        let l_dab = layout(&device, &layouts.dab);
        let l_apply = layout(&device, &layouts.apply);
        let l_comp = layout(&device, &layouts.composite);
        let l_dil = layout(&device, &layouts.dilate);
        let l_vp = layout(&device, &layouts.viewport);
        let l_blit = layout(&device, &layouts.blit);

        let over_blend = wgpu::BlendComponent {
            src_factor: wgpu::BlendFactor::OneMinusDst,
            dst_factor: wgpu::BlendFactor::One,
            operation: wgpu::BlendOperation::Add,
        };
        let depth_test = |write: bool, cmp: wgpu::CompareFunction| wgpu::DepthStencilState {
            format: FMT_DEPTH,
            depth_write_enabled: Some(write),
            depth_compare: Some(cmp),
            stencil: Default::default(),
            bias: Default::default(),
        };

        let pipes = Pipelines {
            bake: make_pipeline(&device, PipeDesc {
                label: "bake",
                layout: &l_empty,
                module: &m_bake,
                vs: "vs_bake",
                fs: "fs_bake",
                mesh: true,
                targets: &[target(FMT_BAKE), target(FMT_BAKE)],
                depth: None,
            }),
            dab: make_pipeline(&device, PipeDesc {
                label: "dab",
                layout: &l_dab,
                module: &m_dab,
                vs: "vs_dab",
                fs: "fs_dab",
                mesh: true,
                targets: &[Some(wgpu::ColorTargetState {
                    format: FMT_STROKE,
                    blend: Some(wgpu::BlendState { color: over_blend, alpha: over_blend }),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
                depth: None,
            }),
            apply_content: make_pipeline(&device, PipeDesc {
                label: "apply_content",
                layout: &l_apply,
                module: &m_apply,
                vs: "vs_fullscreen",
                fs: "fs_apply_content",
                mesh: false,
                targets: &[target(FMT_A), target(FMT_B), target(FMT_H)],
                depth: None,
            }),
            apply_mask: make_pipeline(&device, PipeDesc {
                label: "apply_mask",
                layout: &l_apply,
                module: &m_apply,
                vs: "vs_fullscreen",
                fs: "fs_apply_mask",
                mesh: false,
                targets: &[target(FMT_MASK)],
                depth: None,
            }),
            composite: make_pipeline(&device, PipeDesc {
                label: "composite",
                layout: &l_comp,
                module: &m_comp,
                vs: "vs_fullscreen",
                fs: "fs_composite",
                mesh: false,
                targets: &[target(FMT_MAT), target(FMT_MAT)],
                depth: None,
            }),
            dilate: make_pipeline(&device, PipeDesc {
                label: "dilate",
                layout: &l_dil,
                module: &m_dil,
                vs: "vs_fullscreen",
                fs: "fs_dilate",
                mesh: false,
                targets: &[target(FMT_MAT), target(FMT_MAT)],
                depth: None,
            }),
            vp_mesh: make_pipeline(&device, PipeDesc {
                label: "viewport_mesh",
                layout: &l_vp,
                module: &m_vp,
                vs: "vs_mesh",
                fs: "fs_mesh",
                mesh: true,
                targets: &[target(FMT_VIEWPORT)],
                depth: Some(depth_test(true, wgpu::CompareFunction::Less)),
            }),
            vp_background: make_pipeline(&device, PipeDesc {
                label: "viewport_bg",
                layout: &l_vp,
                module: &m_vp,
                vs: "vs_fullscreen",
                fs: "fs_background",
                mesh: false,
                targets: &[target(FMT_VIEWPORT)],
                depth: Some(depth_test(false, wgpu::CompareFunction::Always)),
            }),
            blit_module: m_blit,
            blit_layout: l_blit,
            blit_cache: HashMap::new(),
        };

        let linear_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("linear"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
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
        let camera_buf = ubuf("camera", std::mem::size_of::<CameraUniform>());
        let paint_buf = ubuf("paint", std::mem::size_of::<PaintUniform>());
        let brush_buf = ubuf("brush", std::mem::size_of::<BrushUniform>());
        let blit_buf = ubuf("blit", std::mem::size_of::<BlitUniform>());

        let dummy = [
            create_tex(&device, "dummy_a", 1, 1, FMT_A, LAYER_USAGE),
            create_tex(&device, "dummy_b", 1, 1, FMT_B, LAYER_USAGE),
            create_tex(&device, "dummy_h", 1, 1, FMT_H, LAYER_USAGE),
        ];

        let mesh_gpu = Self::upload_mesh(&device, &mesh);
        let rt = Self::create_res_targets(&device, res);

        let mut engine = Engine {
            device,
            queue,
            res,
            mesh,
            mesh_gpu,
            layouts,
            pipes,
            linear_sampler,
            bake0: rt.0,
            bake1: rt.1,
            nearest: rt.2,
            accum: rt.3,
            mat0: rt.4,
            mat1: rt.5,
            stroke_mask: rt.6,
            dummy,
            layers: HashMap::new(),
            vp_color: None,
            vp_ui_view: None,
            vp_depth: None,
            viewport_generation: 0,
            camera_buf,
            paint_buf,
            brush_buf,
            blit_buf,
            paint_view: None,
            stroke: None,
            undo_stack: Vec::new(),
            redo_stack: Vec::new(),
            composite_dirty: true,
        };
        engine.prepare_blit_pipelines();
        engine.bake();
        engine
    }

    fn upload_mesh(device: &wgpu::Device, mesh: &Mesh) -> MeshGpu {
        MeshGpu {
            vbuf: device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("vertices"),
                contents: bytemuck::cast_slice(&mesh.vertices),
                usage: wgpu::BufferUsages::VERTEX,
            }),
            ibuf: device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("indices"),
                contents: bytemuck::cast_slice(&mesh.indices),
                usage: wgpu::BufferUsages::INDEX,
            }),
            index_count: mesh.indices.len() as u32,
        }
    }

    #[allow(clippy::type_complexity)]
    fn create_res_targets(device: &wgpu::Device, res: u32) -> (Tex, Tex, Tex, [[Tex; 2]; 2], Tex, Tex, Tex) {
        let rt = wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING;
        let rt_rb = rt | wgpu::TextureUsages::COPY_SRC;
        let acc = |l: &str| create_tex(device, l, res, res, FMT_MAT, rt);
        (
            create_tex(device, "bake0", res, res, FMT_BAKE, rt_rb),
            create_tex(device, "bake1", res, res, FMT_BAKE, rt_rb),
            create_tex(device, "nearest", res, res, FMT_NEAREST, wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST),
            [[acc("accum_a0"), acc("accum_a1")], [acc("accum_b0"), acc("accum_b1")]],
            create_tex(device, "mat0", res, res, FMT_MAT, rt_rb),
            create_tex(device, "mat1", res, res, FMT_MAT, rt_rb),
            create_tex(device, "stroke", res, res, FMT_STROKE, rt),
        )
    }

    // ----------------------------------------------------------------------------------------
    // Mesh & baking

    /// Replaces the mesh. Layers are kept (their pixels follow the UVs).
    pub fn set_mesh(&mut self, mesh: Mesh) {
        self.mesh_gpu = Self::upload_mesh(&self.device, &mesh);
        self.mesh = mesh;
        self.bake();
    }

    /// Bakes object-space position/normal/curvature into UV space and rebuilds the
    /// dilation lookup.
    fn bake(&mut self) {
        let mut enc = self.device.create_command_encoder(&Default::default());
        {
            let mut pass = begin_pass(
                &mut enc,
                "bake",
                &[color_attachment(&self.bake0.view, Some([0.0; 4])), color_attachment(&self.bake1.view, Some([0.0, 1.0, 0.0, 0.5]))],
                None,
            );
            pass.set_pipeline(&self.pipes.bake);
            pass.set_vertex_buffer(0, self.mesh_gpu.vbuf.slice(..));
            pass.set_index_buffer(self.mesh_gpu.ibuf.slice(..), wgpu::IndexFormat::Uint32);
            pass.draw_indexed(0..self.mesh_gpu.index_count, 0, 0..1);
        }
        self.queue.submit([enc.finish()]);

        let raw = self.read_texture(&self.bake0);
        let n = self.res as usize;
        let coverage: Vec<bool> = (0..n * n)
            .map(|i| {
                let a = half::f16::from_le_bytes([raw[i * 8 + 6], raw[i * 8 + 7]]).to_f32();
                a > 0.5
            })
            .collect();
        let map = nearest_covered_map(&coverage, n, DILATE_RADIUS);
        self.queue.write_texture(
            self.nearest.texture.as_image_copy(),
            bytemuck::cast_slice(&map),
            wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(self.res * 4), rows_per_image: None },
            wgpu::Extent3d { width: self.res, height: self.res, depth_or_array_layers: 1 },
        );
        self.composite_dirty = true;
    }

    /// Fraction of texels covered by UV islands (useful diagnostics).
    pub fn uv_coverage(&self) -> f32 {
        let raw = self.read_texture(&self.bake0);
        let n = (self.res * self.res) as usize;
        let c = (0..n)
            .filter(|i| half::f16::from_le_bytes([raw[i * 8 + 6], raw[i * 8 + 7]]).to_f32() > 0.5)
            .count();
        c as f32 / n as f32
    }

    // ----------------------------------------------------------------------------------------
    // Layers

    pub fn add_layer(&mut self, layer: &Layer) {
        let (w, d) = (self.res, &self.device);
        let (a, b, h) = match layer.kind {
            LayerKind::Paint => (
                create_tex(d, "layer_a", w, w, FMT_A, LAYER_USAGE),
                create_tex(d, "layer_b", w, w, FMT_B, LAYER_USAGE),
                create_tex(d, "layer_h", w, w, FMT_H, LAYER_USAGE),
            ),
            LayerKind::Fill => (
                create_tex(d, "fill_a", 1, 1, FMT_A, LAYER_USAGE),
                create_tex(d, "fill_b", 1, 1, FMT_B, LAYER_USAGE),
                create_tex(d, "fill_h", 1, 1, FMT_H, LAYER_USAGE),
            ),
        };
        let mask = create_tex(d, "layer_mask", w, w, FMT_MASK, LAYER_USAGE);
        let uniform = d.create_buffer(&wgpu::BufferDescriptor {
            label: Some("layer_uniform"),
            size: std::mem::size_of::<LayerUniform>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        self.clear_tex(&mask, 1.0);
        self.layers.insert(layer.id, LayerGpu { a, b, h, mask, uniform });
        self.composite_dirty = true;
    }

    /// Frees a layer's GPU resources and drops its pixel history. This can't be undone: to
    /// delete a layer undoably, remove it from the document and call `record_layers`.
    pub fn remove_layer(&mut self, id: LayerId) {
        self.layers.remove(&id);
        let other_layer = |e: &UndoEntry| !matches!(e, UndoEntry::Pixels(s) if s.layer == id);
        self.undo_stack.retain(other_layer);
        self.redo_stack.retain(other_layer);
        self.composite_dirty = true;
    }

    /// Records a change to the layer stack (add, delete, duplicate, reorder, or any property
    /// edit) as one undo step. Call it after applying the change to `doc`, and after
    /// `add_layer` / `duplicate_layer` for new layers. `before` and `selected` are the stack
    /// and selection as they were. GPU layers that `doc` no longer contains are kept with the
    /// undo step instead of being freed.
    pub fn record_layers(&mut self, doc: &Document, before: Vec<Layer>, selected: Option<LayerId>) {
        let mut stash = HashMap::new();
        self.sync_layers(&doc.layers, &mut stash);
        self.push_undo(UndoEntry::Layers { layers: before, selected, stash });
    }

    /// Makes the GPU layers match `layers`: moves layers that aren't listed into `stash`, and
    /// listed layers that are in `stash` back out of it.
    fn sync_layers(&mut self, layers: &[Layer], stash: &mut HashMap<LayerId, LayerGpu>) {
        let keep: HashSet<LayerId> = layers.iter().map(|l| l.id).collect();
        let gone: Vec<LayerId> = self.layers.keys().copied().filter(|id| !keep.contains(id)).collect();
        for id in gone {
            if let Some(gpu) = self.layers.remove(&id) {
                stash.insert(id, gpu);
            }
        }
        for id in keep {
            if !self.layers.contains_key(&id) {
                if let Some(gpu) = stash.remove(&id) {
                    self.layers.insert(id, gpu);
                }
            }
        }
        self.composite_dirty = true;
    }

    pub fn clear_all_layers(&mut self) {
        self.layers.clear();
        self.undo_stack.clear();
        self.redo_stack.clear();
        self.stroke = None;
        self.composite_dirty = true;
    }

    pub fn duplicate_layer(&mut self, src: LayerId, dst: &Layer) {
        self.add_layer(dst);
        let mut enc = self.device.create_command_encoder(&Default::default());
        if let (Some(s), Some(d)) = (self.layers.get(&src), self.layers.get(&dst.id)) {
            if s.a.width == d.a.width {
                copy_tex(&mut enc, &s.a, &d.a);
                copy_tex(&mut enc, &s.b, &d.b);
                copy_tex(&mut enc, &s.h, &d.h);
            }
            copy_tex(&mut enc, &s.mask, &d.mask);
        }
        self.queue.submit([enc.finish()]);
    }

    fn clear_tex(&self, tex: &Tex, v: f64) {
        let mut enc = self.device.create_command_encoder(&Default::default());
        {
            let _p = begin_pass(&mut enc, "clear", &[color_attachment(&tex.view, Some([v, v, v, v]))], None);
        }
        self.queue.submit([enc.finish()]);
    }

    fn snapshot_textures(&self, enc: &mut wgpu::CommandEncoder, layer: &LayerGpu, target: PaintTarget) -> Vec<Tex> {
        let srcs: Vec<&Tex> = match target {
            PaintTarget::Content => vec![&layer.a, &layer.b, &layer.h],
            PaintTarget::Mask => vec![&layer.mask],
        };
        srcs.into_iter()
            .map(|s| {
                let t = create_tex(&self.device, "snapshot", s.width, s.height, s.format, LAYER_USAGE);
                copy_tex(enc, s, &t);
                t
            })
            .collect()
    }

    fn push_undo(&mut self, entry: UndoEntry) {
        self.undo_stack.push(entry);
        if self.undo_stack.len() > MAX_UNDO {
            self.undo_stack.remove(0);
        }
        self.redo_stack.clear();
    }

    /// Fills or inverts a layer mask (undoable). `value`: Some(v) fills, None inverts.
    pub fn mask_op(&mut self, id: LayerId, value: Option<f32>) {
        let Some(layer) = self.layers.get(&id) else { return };
        let mut enc = self.device.create_command_encoder(&Default::default());
        let snap = self.snapshot_textures(&mut enc, layer, PaintTarget::Mask);
        self.queue.submit([enc.finish()]);
        match value {
            Some(v) => self.clear_tex(&self.layers[&id].mask, v as f64),
            None => {
                let mut enc = self.device.create_command_encoder(&Default::default());
                self.blit(&mut enc, &snap[0], &self.layers[&id].mask, "fs_invert");
                self.queue.submit([enc.finish()]);
            }
        }
        self.push_undo(UndoEntry::Pixels(Snapshot { layer: id, target: PaintTarget::Mask, textures: snap }));
        self.composite_dirty = true;
    }

    // ----------------------------------------------------------------------------------------
    // Painting

    pub fn can_paint(&self) -> bool {
        self.paint_view.is_some()
    }

    pub fn begin_stroke(&mut self, id: LayerId, target: PaintTarget) -> bool {
        let Some(layer) = self.layers.get(&id) else { return false };
        if self.paint_view.is_none() {
            return false;
        }
        let mut enc = self.device.create_command_encoder(&Default::default());
        let textures = self.snapshot_textures(&mut enc, layer, target);
        {
            let _p = begin_pass(&mut enc, "clear_stroke", &[color_attachment(&self.stroke_mask.view, Some([0.0; 4]))], None);
        }
        self.queue.submit([enc.finish()]);
        self.stroke = Some(Snapshot { layer: id, target, textures });
        true
    }

    pub fn is_stroking(&self) -> bool {
        self.stroke.is_some()
    }

    /// Stamps dabs into the stroke mask and re-applies the stroke onto the layer.
    pub fn stroke_dabs(&mut self, dabs: &[Dab], brush: &Brush, tool: Tool) {
        let (Some(snap), Some(view)) = (&self.stroke, self.paint_view) else { return };
        let Some(layer) = self.layers.get(&snap.layer) else { return };
        let Some(vp_depth) = &self.vp_depth else { return };

        for chunk in dabs.chunks(MAX_DABS) {
            let mut u = PaintUniform::zeroed();
            u.view_proj = view.view_proj.to_cols_array_2d();
            u.cam_pos = [view.eye.x, view.eye.y, view.eye.z, 1.0];
            u.viewport = [view.width as f32, view.height as f32, view.near, view.far];
            u.params = [brush.hardness, brush.angle_fade, 0.0, 0.0];
            for (i, d) in chunk.iter().enumerate() {
                u.dabs[i] = [d.x, d.y, d.radius, d.strength];
            }
            self.queue.write_buffer(&self.paint_buf, 0, bytemuck::bytes_of(&u));
            let bg = bind_group(&self.device, &self.layouts.dab, &[Res::Buf(&self.paint_buf), Res::View(&vp_depth.view)]);
            let mut enc = self.device.create_command_encoder(&Default::default());
            {
                let mut pass = begin_pass(&mut enc, "dabs", &[color_attachment(&self.stroke_mask.view, None)], None);
                pass.set_pipeline(&self.pipes.dab);
                pass.set_bind_group(0, &bg, &[]);
                pass.set_vertex_buffer(0, self.mesh_gpu.vbuf.slice(..));
                pass.set_index_buffer(self.mesh_gpu.ibuf.slice(..), wgpu::IndexFormat::Uint32);
                pass.draw_indexed(0..self.mesh_gpu.index_count, 0, 0..chunk.len() as u32);
            }
            self.queue.submit([enc.finish()]);
        }

        let m = &brush.material;
        let en = |b: bool| if b { 1.0 } else { 0.0 };
        let bu = BrushUniform {
            color: [m.color[0], m.color[1], m.color[2], brush.opacity],
            values: [m.roughness, m.metallic, m.height, 0.0],
            channels: [en(m.enabled[0]), en(m.enabled[1]), en(m.enabled[2]), en(m.enabled[3])],
            mode: [en(tool == Tool::Erase), 0.0, 0.0, 0.0],
        };
        self.queue.write_buffer(&self.brush_buf, 0, bytemuck::bytes_of(&bu));

        let mut enc = self.device.create_command_encoder(&Default::default());
        match snap.target {
            PaintTarget::Content => {
                let bg = bind_group(&self.device, &self.layouts.apply, &[
                    Res::Buf(&self.brush_buf),
                    Res::View(&self.stroke_mask.view),
                    Res::View(&snap.textures[0].view),
                    Res::View(&snap.textures[1].view),
                    Res::View(&snap.textures[2].view),
                ]);
                let mut pass = begin_pass(
                    &mut enc,
                    "apply_content",
                    &[color_attachment(&layer.a.view, None), color_attachment(&layer.b.view, None), color_attachment(&layer.h.view, None)],
                    None,
                );
                pass.set_pipeline(&self.pipes.apply_content);
                pass.set_bind_group(0, &bg, &[]);
                pass.draw(0..3, 0..1);
            }
            PaintTarget::Mask => {
                let bg = bind_group(&self.device, &self.layouts.apply, &[
                    Res::Buf(&self.brush_buf),
                    Res::View(&self.stroke_mask.view),
                    Res::View(&snap.textures[0].view),
                    Res::View(&self.dummy[0].view),
                    Res::View(&self.dummy[0].view),
                ]);
                let mut pass = begin_pass(&mut enc, "apply_mask", &[color_attachment(&layer.mask.view, None)], None);
                pass.set_pipeline(&self.pipes.apply_mask);
                pass.set_bind_group(0, &bg, &[]);
                pass.draw(0..3, 0..1);
            }
        }
        self.queue.submit([enc.finish()]);
        self.composite_dirty = true;
    }

    pub fn end_stroke(&mut self) {
        if let Some(s) = self.stroke.take() {
            self.push_undo(UndoEntry::Pixels(s));
        }
    }

    fn swap_snapshot(&mut self, snap: &mut Snapshot) -> bool {
        let Some(layer) = self.layers.get_mut(&snap.layer) else { return false };
        match snap.target {
            PaintTarget::Content => {
                std::mem::swap(&mut layer.a, &mut snap.textures[0]);
                std::mem::swap(&mut layer.b, &mut snap.textures[1]);
                std::mem::swap(&mut layer.h, &mut snap.textures[2]);
            }
            PaintTarget::Mask => std::mem::swap(&mut layer.mask, &mut snap.textures[0]),
        }
        self.composite_dirty = true;
        true
    }

    /// Applies an entry to the live state and `doc`. Returns false if its layer is gone.
    fn swap_entry(&mut self, entry: &mut UndoEntry, doc: &mut Document) -> bool {
        match entry {
            UndoEntry::Pixels(s) => {
                if !self.swap_snapshot(s) {
                    return false;
                }
                doc.selected = Some(s.layer);
            }
            UndoEntry::Layers { layers, selected, stash } => {
                std::mem::swap(&mut doc.layers, layers);
                std::mem::swap(&mut doc.selected, selected);
                self.sync_layers(&doc.layers, stash);
            }
        }
        true
    }

    /// Undoes the last stroke, mask operation or layer change, and updates `doc` (its layer
    /// stack and selection) to match. Returns false if there was nothing to undo.
    pub fn undo(&mut self, doc: &mut Document) -> bool {
        while let Some(mut e) = self.undo_stack.pop() {
            if self.swap_entry(&mut e, doc) {
                self.redo_stack.push(e);
                return true;
            }
        }
        false
    }

    pub fn redo(&mut self, doc: &mut Document) -> bool {
        while let Some(mut e) = self.redo_stack.pop() {
            if self.swap_entry(&mut e, doc) {
                self.undo_stack.push(e);
                return true;
            }
        }
        false
    }

    pub fn undo_len(&self) -> (usize, usize) {
        (self.undo_stack.len(), self.redo_stack.len())
    }

    // ----------------------------------------------------------------------------------------
    // Compositing

    pub fn composite(&mut self, doc: &Document) {
        let mut enc = self.device.create_command_encoder(&Default::default());
        {
            let _p = begin_pass(
                &mut enc,
                "accum_clear",
                &[
                    color_attachment(&self.accum[0][0].view, Some([0.5, 0.5, 0.5, 1.0])),
                    color_attachment(&self.accum[0][1].view, Some([0.5, 0.0, 0.5, 1.0])),
                ],
                None,
            );
        }
        let mut cur = 0usize;
        for layer in doc.layers.iter().filter(|l| l.visible && l.opacity > 0.0) {
            let Some(gpu) = self.layers.get(&layer.id) else { continue };
            let lu = layer_uniform(layer);
            self.queue.write_buffer(&gpu.uniform, 0, bytemuck::bytes_of(&lu));
            let bg = bind_group(&self.device, &self.layouts.composite, &[
                Res::Buf(&gpu.uniform),
                Res::View(&self.accum[cur][0].view),
                Res::View(&self.accum[cur][1].view),
                Res::View(&gpu.a.view),
                Res::View(&gpu.b.view),
                Res::View(&gpu.h.view),
                Res::View(&gpu.mask.view),
                Res::View(&self.bake0.view),
                Res::View(&self.bake1.view),
            ]);
            let nxt = 1 - cur;
            {
                let mut pass = begin_pass(
                    &mut enc,
                    "composite",
                    &[color_attachment(&self.accum[nxt][0].view, None), color_attachment(&self.accum[nxt][1].view, None)],
                    None,
                );
                pass.set_pipeline(&self.pipes.composite);
                pass.set_bind_group(0, &bg, &[]);
                pass.draw(0..3, 0..1);
            }
            cur = nxt;
        }
        let bg = bind_group(&self.device, &self.layouts.dilate, &[
            Res::View(&self.accum[cur][0].view),
            Res::View(&self.accum[cur][1].view),
            Res::View(&self.nearest.view),
        ]);
        {
            let mut pass = begin_pass(
                &mut enc,
                "dilate",
                &[color_attachment(&self.mat0.view, None), color_attachment(&self.mat1.view, None)],
                None,
            );
            pass.set_pipeline(&self.pipes.dilate);
            pass.set_bind_group(0, &bg, &[]);
            pass.draw(0..3, 0..1);
        }
        self.queue.submit([enc.finish()]);
        self.composite_dirty = false;
    }

    // ----------------------------------------------------------------------------------------
    // Viewport

    /// Rgba8Unorm view of the viewport image, as egui expects for native textures.
    pub fn viewport_view(&self) -> Option<&wgpu::TextureView> {
        self.vp_ui_view.as_ref()
    }

    pub fn render_viewport(&mut self, cam: &OrbitCamera, width: u32, height: u32, settings: &ViewSettings) {
        let (width, height) = (width.max(8), height.max(8));
        let needs_new = self.vp_color.as_ref().map(|t| t.width != width || t.height != height).unwrap_or(true);
        if needs_new {
            // Rendered as sRGB, but egui wants an Rgba8Unorm view holding gamma-encoded values.
            let texture = self.device.create_texture(&wgpu::TextureDescriptor {
                label: Some("viewport_color"),
                size: wgpu::Extent3d { width, height, depth_or_array_layers: 1 },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: FMT_VIEWPORT,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_SRC,
                view_formats: &[wgpu::TextureFormat::Rgba8Unorm],
            });
            let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
            self.vp_ui_view = Some(texture.create_view(&wgpu::TextureViewDescriptor {
                format: Some(wgpu::TextureFormat::Rgba8Unorm),
                ..Default::default()
            }));
            self.vp_color = Some(Tex { texture, view, format: FMT_VIEWPORT, width, height });
            self.vp_depth = Some(create_tex(
                &self.device,
                "viewport_depth",
                width,
                height,
                FMT_DEPTH,
                wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            ));
            self.viewport_generation += 1;
        }
        let aspect = width as f32 / height as f32;
        let vp = cam.view_proj(aspect);
        let eye = cam.eye();
        let u = CameraUniform {
            view_proj: vp.to_cols_array_2d(),
            cam_pos: [eye.x, eye.y, eye.z, settings.env_rotation],
            params: [settings.mode.index() as f32, settings.normal_strength, self.res as f32, settings.exposure],
            viewport: [width as f32, height as f32, 0.0, 0.0],
        };
        self.queue.write_buffer(&self.camera_buf, 0, bytemuck::bytes_of(&u));
        let bg = bind_group(&self.device, &self.layouts.viewport, &[
            Res::Buf(&self.camera_buf),
            Res::Samp(&self.linear_sampler),
            Res::View(&self.mat0.view),
            Res::View(&self.mat1.view),
            Res::View(&self.bake1.view),
        ]);
        let color = self.vp_color.as_ref().unwrap();
        let depth = self.vp_depth.as_ref().unwrap();
        let mut enc = self.device.create_command_encoder(&Default::default());
        {
            let mut pass = begin_pass(
                &mut enc,
                "viewport",
                &[color_attachment(&color.view, Some([0.0, 0.0, 0.0, 1.0]))],
                Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &depth.view,
                    depth_ops: Some(wgpu::Operations { load: wgpu::LoadOp::Clear(1.0), store: wgpu::StoreOp::Store }),
                    stencil_ops: None,
                }),
            );
            pass.set_bind_group(0, &bg, &[]);
            pass.set_pipeline(&self.pipes.vp_background);
            pass.draw(0..3, 0..1);
            pass.set_pipeline(&self.pipes.vp_mesh);
            pass.set_vertex_buffer(0, self.mesh_gpu.vbuf.slice(..));
            pass.set_index_buffer(self.mesh_gpu.ibuf.slice(..), wgpu::IndexFormat::Uint32);
            pass.draw_indexed(0..self.mesh_gpu.index_count, 0, 0..1);
        }
        self.queue.submit([enc.finish()]);
        // Painting must not use a camera that changed mid-stroke.
        if self.stroke.is_none() || self.paint_view.is_none() {
            self.paint_view = Some(PaintView { view_proj: vp, eye, width, height, near: cam.near(), far: cam.far() });
        }
    }

    pub fn read_viewport(&self) -> Option<(u32, u32, Vec<u8>)> {
        let t = self.vp_color.as_ref()?;
        Some((t.width, t.height, self.read_texture(t)))
    }

    // ----------------------------------------------------------------------------------------
    // Resolution

    fn blit_pipeline(&mut self, format: wgpu::TextureFormat, entry: &'static str) -> &wgpu::RenderPipeline {
        if !self.pipes.blit_cache.contains_key(&(format, entry)) {
            let p = make_pipeline(&self.device, PipeDesc {
                label: "blit",
                layout: &self.pipes.blit_layout,
                module: &self.pipes.blit_module,
                vs: "vs_fullscreen",
                fs: entry,
                mesh: false,
                targets: &[target(format)],
                depth: None,
            });
            self.pipes.blit_cache.insert((format, entry), p);
        }
        &self.pipes.blit_cache[&(format, entry)]
    }

    /// Samples `src` into `dst` (any size). Records into `enc`; uniform is written immediately,
    /// so only one blit per submission.
    fn blit(&self, enc: &mut wgpu::CommandEncoder, src: &Tex, dst: &Tex, entry: &'static str) {
        let pipe = self.pipes.blit_cache.get(&(dst.format, entry)).expect("blit pipeline not prepared");
        let u = BlitUniform { dst_size: [dst.width as f32, dst.height as f32, 0.0, 0.0] };
        self.queue.write_buffer(&self.blit_buf, 0, bytemuck::bytes_of(&u));
        let bg = bind_group(&self.device, &self.layouts.blit, &[
            Res::Buf(&self.blit_buf),
            Res::View(&src.view),
            Res::Samp(&self.linear_sampler),
        ]);
        let mut pass = begin_pass(enc, "blit", &[color_attachment(&dst.view, None)], None);
        pass.set_pipeline(pipe);
        pass.set_bind_group(0, &bg, &[]);
        pass.draw(0..3, 0..1);
    }

    pub fn prepare_blit_pipelines(&mut self) {
        for f in [FMT_A, FMT_H, FMT_MASK] {
            self.blit_pipeline(f, "fs_resample");
        }
        self.blit_pipeline(FMT_MASK, "fs_invert");
    }

    /// Changes texture resolution, resampling every layer.
    pub fn set_resolution(&mut self, res: u32) {
        if res == self.res {
            return;
        }
        self.prepare_blit_pipelines();
        let ids: Vec<LayerId> = self.layers.keys().copied().collect();
        for id in ids {
            let mut fresh = Vec::new();
            {
                let l = &self.layers[&id];
                let paint = l.a.width > 1;
                let srcs: Vec<&Tex> = if paint { vec![&l.a, &l.b, &l.h, &l.mask] } else { vec![&l.mask] };
                for s in srcs {
                    let t = create_tex(&self.device, "resampled", res, res, s.format, LAYER_USAGE);
                    let mut enc = self.device.create_command_encoder(&Default::default());
                    self.blit(&mut enc, s, &t, "fs_resample");
                    self.queue.submit([enc.finish()]);
                    fresh.push(t);
                }
            }
            let l = self.layers.get_mut(&id).unwrap();
            let mut it = fresh.into_iter();
            if l.a.width > 1 {
                l.a = it.next().unwrap();
                l.b = it.next().unwrap();
                l.h = it.next().unwrap();
            }
            l.mask = it.next().unwrap();
        }
        self.res = res;
        let rt = Self::create_res_targets(&self.device, res);
        self.bake0 = rt.0;
        self.bake1 = rt.1;
        self.nearest = rt.2;
        self.accum = rt.3;
        self.mat0 = rt.4;
        self.mat1 = rt.5;
        self.stroke_mask = rt.6;
        self.undo_stack.clear();
        self.redo_stack.clear();
        self.bake();
    }

    // ----------------------------------------------------------------------------------------
    // Readback / upload

    pub fn read_texture(&self, tex: &Tex) -> Vec<u8> {
        let bpp = tex.format.block_copy_size(None).unwrap_or(4);
        let unpadded = tex.width * bpp;
        let align = wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
        let padded = unpadded.div_ceil(align) * align;
        let buf = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("readback"),
            size: (padded * tex.height) as u64,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut enc = self.device.create_command_encoder(&Default::default());
        enc.copy_texture_to_buffer(
            tex.texture.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &buf,
                layout: wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(padded), rows_per_image: None },
            },
            wgpu::Extent3d { width: tex.width, height: tex.height, depth_or_array_layers: 1 },
        );
        self.queue.submit([enc.finish()]);
        let slice = buf.slice(..);
        slice.map_async(wgpu::MapMode::Read, |r| r.expect("map failed"));
        self.device.poll(wgpu::PollType::wait_indefinitely()).expect("poll failed");
        let data = slice.get_mapped_range().expect("mapped range");
        let mut out = Vec::with_capacity((unpadded * tex.height) as usize);
        for row in 0..tex.height {
            let s = (row * padded) as usize;
            out.extend_from_slice(&data[s..s + unpadded as usize]);
        }
        drop(data);
        buf.unmap();
        out
    }

    fn write_tex(&self, tex: &Tex, data: &[u8]) {
        let bpp = tex.format.block_copy_size(None).unwrap_or(4);
        self.queue.write_texture(
            tex.texture.as_image_copy(),
            data,
            wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(tex.width * bpp), rows_per_image: None },
            wgpu::Extent3d { width: tex.width, height: tex.height, depth_or_array_layers: 1 },
        );
    }

    /// Final (dilated) material: (base color rgba f16, rough/metal/height f16).
    pub fn read_material(&self) -> (Vec<half::f16>, Vec<half::f16>) {
        let a = self.read_texture(&self.mat0);
        let b = self.read_texture(&self.mat1);
        (bytemuck::cast_slice(&a).to_vec(), bytemuck::cast_slice(&b).to_vec())
    }

    pub fn read_layer(&self, id: LayerId) -> Option<LayerPixels> {
        let l = self.layers.get(&id)?;
        let paint = l.a.width > 1;
        Some(LayerPixels {
            size: self.res,
            a: if paint { self.read_texture(&l.a) } else { Vec::new() },
            b: if paint { self.read_texture(&l.b) } else { Vec::new() },
            h: if paint { self.read_texture(&l.h) } else { Vec::new() },
            mask: self.read_texture(&l.mask),
        })
    }

    /// Uploads pixels into an existing layer (sizes must match the current resolution).
    pub fn write_layer(&mut self, id: LayerId, px: &LayerPixels) {
        let Some(l) = self.layers.get(&id) else { return };
        if px.size != self.res {
            return;
        }
        if l.a.width > 1 && !px.a.is_empty() {
            self.write_tex(&l.a, &px.a);
            self.write_tex(&l.b, &px.b);
            self.write_tex(&l.h, &px.h);
        }
        if !px.mask.is_empty() {
            self.write_tex(&l.mask, &px.mask);
        }
        self.composite_dirty = true;
    }
}

fn layer_uniform(layer: &Layer) -> LayerUniform {
    let f = &layer.fill;
    let en = |b: bool| if b { 1.0 } else { 0.0 };
    let g = &layer.generator;
    LayerUniform {
        fill_color: [f.color[0], f.color[1], f.color[2], en(f.enabled[0])],
        fill_vals: [f.roughness, f.metallic, f.height, 0.0],
        fill_en: [en(f.enabled[1]), en(f.enabled[2]), en(f.enabled[3]), 0.0],
        params: [
            if layer.kind == LayerKind::Paint { 0.0 } else { 1.0 },
            layer.blend.index() as f32,
            layer.opacity,
            en(layer.height_add),
        ],
        gen: [g.mode.index() as f32, g.level, g.contrast, en(g.invert)],
        gen2: [g.noise_scale, g.noise_amount, 0.0, 0.0],
    }
}

/// For every texel, the (x, y) of the nearest covered texel within `radius` steps
/// (8-connected BFS); texels outside that band point to themselves.
fn nearest_covered_map(coverage: &[bool], n: usize, radius: u8) -> Vec<[u16; 2]> {
    let mut src = vec![u32::MAX; n * n];
    let mut dist = vec![0u8; n * n];
    let mut queue = VecDeque::new();
    for i in 0..n * n {
        if coverage[i] {
            src[i] = i as u32;
            queue.push_back(i as u32);
        }
    }
    while let Some(i) = queue.pop_front() {
        let i = i as usize;
        if dist[i] >= radius {
            continue;
        }
        let (x, y) = ((i % n) as i32, (i / n) as i32);
        for (dx, dy) in [(-1, 0), (1, 0), (0, -1), (0, 1), (-1, -1), (1, -1), (-1, 1), (1, 1)] {
            let (nx, ny) = (x + dx, y + dy);
            if nx < 0 || ny < 0 || nx >= n as i32 || ny >= n as i32 {
                continue;
            }
            let j = ny as usize * n + nx as usize;
            if src[j] == u32::MAX {
                src[j] = src[i];
                dist[j] = dist[i] + 1;
                queue.push_back(j as u32);
            }
        }
    }
    src.iter()
        .enumerate()
        .map(|(i, &s)| {
            let s = if s == u32::MAX { i as u32 } else { s } as usize;
            [(s % n) as u16, (s / n) as u16]
        })
        .collect()
}
