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

pub mod brush;
pub mod geomask;
pub mod screenproj;
mod smudge;
mod texset;
mod compcache;
mod io;
pub use io::Padding;
pub mod bake;
pub mod layerops;
pub mod hpbake;

pub const FMT_A: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm; // color rgb + alpha
pub const FMT_B: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm; // rough, metal, rough_a, metal_a
pub const FMT_H: wgpu::TextureFormat = wgpu::TextureFormat::Rg16Float; // height, height_a
pub const FMT_MASK: wgpu::TextureFormat = wgpu::TextureFormat::R8Unorm;
const FMT_STROKE: wgpu::TextureFormat = wgpu::TextureFormat::R16Float;
pub const FMT_MAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;
// Emissive and opacity channels (paint layers, and resolved fills). E: rgb emissive, a
// coverage; RGBA8, so emissive is limited to 0..1. O: r opacity, g coverage; RG8 suffices for
// a scalar. Composited into `mat2` (RGBA16F: rgb emissive, a opacity).
pub const FMT_E: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;
pub const FMT_O: wgpu::TextureFormat = wgpu::TextureFormat::Rg8Unorm;
// Normal (paint layers and resolved fills): rg = tangent-space normal xy encoded 0..1 (OpenGL
// convention, +Y up), a = coverage. b unused.
pub const FMT_N: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;
// Composited normal (`mat3`): the decoded xy in -1..1, Rg16F. Four bytes per sample keep the
// composite's color attachments within the 32-byte default budget (3 x RGBA16F + this).
const FMT_NRM: wgpu::TextureFormat = wgpu::TextureFormat::Rg16Float;
const FMT_BAKE: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;
const FMT_NEAREST: wgpu::TextureFormat = wgpu::TextureFormat::Rg16Uint;
pub const FMT_VIEWPORT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8UnormSrgb;
const FMT_DEPTH: wgpu::TextureFormat = wgpu::TextureFormat::Depth32Float;

pub const MAX_DABS: usize = 128;
const MAX_UNDO: usize = 64;
/// Default cap on GPU memory held by undo history.
pub const DEFAULT_UNDO_BUDGET: u64 = 1536 << 20;
const DILATE_RADIUS: u8 = 12;

mod fill;
mod memguard;

const SHADER_COMMON: &str = include_str!("shaders/common.wgsl");

mod uvview;
pub use uvview::{UvMode, UvView, UvViewOptions};
mod materials;
/// Textured brush materials: resolved brush sources read by the apply pass (`brushmat.rs`).
mod brushmat;
pub use materials::ImageEntry;
mod layers;
use layers::Accum;
pub use layers::{MAX_FOLDER_DEPTH, THUMB_SIZE};
pub mod idmask;
mod uvtools;
pub mod maskfx;
mod viewport;
mod symmetry;
mod jitter;
mod dabjit;
pub use viewport::{BackgroundMode, EnvPreset, ToneMap, ViewportFx};

// --------------------------------------------------------------------------------------------
// Uniforms

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct PaintUniform {
    view_proj: [[f32; 4]; 4],
    cam_pos: [f32; 4],
    viewport: [f32; 4],
    params: [f32; 4],
    /// x: 1 if a brush alpha is set, y: its size in texels
    alpha: [f32; 4],
    dabs: [[f32; 4]; MAX_DABS],
    /// Per dab: x = rotation in radians
    dabs2: [[f32; 4]; MAX_DABS],
    /// Stencil in the pixels of the panel being painted (3D viewport or 2D view), see
    /// `brush::StencilParams`.
    stencil: [[f32; 4]; 3],
    /// [symmetry center xyz, radial copies (1 = off)], [radial axis (0 X, 1 Y, 2 Z), UV mirror U,
    /// UV mirror V, UV wrap] (the last three only in the 2D view). See `engine::symmetry`.
    sym: [[f32; 4]; 2],
    /// Per dab color / material offsets (`engine/dabjit.rs`, the jitter pass only): x, y, z =
    /// hue, saturation, value, w = roughness. `jit2` x = metallic.
    jit: [[f32; 4]; MAX_DABS],
    jit2: [[f32; 4]; MAX_DABS],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct BrushUniform {
    color: [f32; 4],
    values: [f32; 4],
    channels: [f32; 4],
    mode: [f32; 4],
    /// Emissive: rgb, w = enabled.
    emissive: [f32; 4],
    /// Opacity: x = value, y = enabled.
    opacity: [f32; 4],
    /// Normal: x = enabled, y, z = constant tilt (encoded xy), w = textured brush normal.
    normal: [f32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable, Default)]
struct LayerUniform {
    fill_color: [f32; 4],
    fill_vals: [f32; 4],
    fill_en: [f32; 4],
    params: [f32; 4],
    gen: [f32; 4],
    gen2: [f32; 4],
    adj: [f32; 4],
    adj2: [f32; 4],
    /// Levels: input black, input white, 1 / gamma, target (see `LevelsTarget::index`).
    levels: [f32; 4],
    /// Levels: output black, output white.
    levels_out: [f32; 4],
    /// Gradient map: stop positions (8, packed two per vec4; sorted).
    grad_pos: [[f32; 4]; 2],
    /// Gradient map: stop colors (sRGB rgb, w unused).
    grad_col: [[f32; 4]; 8],
    /// Gradient map: x = stop count, y = mix (0 when off), z, w unused.
    grad_info: [f32; 4],
    /// Color balance: rgb shifts for the shadows, midtones and highlights (w unused).
    balance: [[f32; 4]; 3],
    /// x = posterize levels (0 off), y = threshold on (0/1), z = threshold level.
    post: [f32; 4],
    /// Inversion flags: color, roughness, metallic, height (1 = invert).
    invert: [f32; 4],
    /// Filters: x = noise grain (texels), y = warp feature size (texels), z = monochrome noise,
    /// w = directional blur angle (radians).
    fx: [f32; 4],
    /// `ScalarBlend` index of roughness, metallic and height (x, y, z); w unused.
    channel: [f32; 4],
    /// Fill layer emissive: rgb (linear), w = emissive enabled (`Material::enabled_ext[0]`).
    ext: [f32; 4],
    /// Fill layer opacity: x = opacity, y = opacity enabled (`Material::enabled_ext[1]`).
    ext2: [f32; 4],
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

/// A square texture with a full mip chain. Its `view` covers every level (for sampling).
fn create_mip_tex(device: &wgpu::Device, label: &str, size: u32, format: wgpu::TextureFormat, usage: wgpu::TextureUsages) -> Tex {
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some(label),
        size: wgpu::Extent3d { width: size, height: size, depth_or_array_layers: 1 },
        mip_level_count: size.ilog2() + 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage,
        view_formats: &[],
    });
    let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
    Tex { texture, view, format, width: size, height: size }
}

/// One view per mip level, for rendering into each level.
fn mip_views(tex: &Tex) -> Vec<wgpu::TextureView> {
    (0..tex.texture.mip_level_count())
        .map(|level| {
            tex.texture.create_view(&wgpu::TextureViewDescriptor {
                base_mip_level: level,
                mip_level_count: Some(1),
                ..Default::default()
            })
        })
        .collect()
}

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
    /// Emissive (`FMT_E`).
    pub e: Tex,
    /// Opacity (`FMT_O`).
    pub o: Tex,
    pub mask: Tex,
    /// Normal (`FMT_N`).
    pub n: Tex,
    uniform: wgpu::Buffer,
    /// Generator parameters of `gen_group` (`GenUniform`), rewritten on every use.
    gen_uniform: wgpu::Buffer,
}

impl Tex {
    /// GPU memory of the top level.
    pub fn bytes(&self) -> u64 {
        self.width as u64 * self.height as u64 * self.format.block_copy_size(None).unwrap_or(4) as u64
    }
}

impl LayerGpu {
    pub fn bytes(&self) -> u64 {
        self.a.bytes() + self.b.bytes() + self.h.bytes() + self.e.bytes() + self.o.bytes() + self.mask.bytes() + self.n.bytes()
    }
}

/// Raw pixels of one layer, used for saving/loading projects.
#[derive(Clone, Default)]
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
    /// Rgba8 emissive (rgb, coverage); empty when the layer has none (older projects).
    pub e: Vec<u8>,
    /// Rg8 opacity (opacity, coverage); empty when the layer has none.
    pub o: Vec<u8>,
    /// Rgba8 normal (rg encoded xy, b unused, a coverage); empty when the layer has none.
    pub n: Vec<u8>,
}

struct Snapshot {
    layer: LayerId,
    target: PaintTarget,
    textures: Vec<Tex>,
}

impl UndoEntry {
    /// GPU memory this step keeps alive.
    fn bytes(&self) -> u64 {
        match self {
            UndoEntry::Pixels(s) => s.textures.iter().map(Tex::bytes).sum(),
            UndoEntry::Layers { stash, .. } => stash.values().map(LayerGpu::bytes).sum(),
            UndoEntry::Group(steps) => steps.iter().map(UndoEntry::bytes).sum(),
        }
    }
}

/// One step of undo history. Applying an entry swaps its contents with the live state, so
/// the same entry then serves as the redo (or undo) step.
enum UndoEntry {
    /// One layer's pixels from the other side of a stroke or mask operation.
    Pixels(Snapshot),
    /// The layer stack and selection from the other side of a structural or property change.
    /// GPU layers that exist on only one side wait in `stash` while the other side is live.
    Layers { layers: Vec<Layer>, selected: Option<LayerId>, stash: HashMap<LayerId, LayerGpu> },
    /// Several steps that undo and redo together, applied in order.
    Group(Vec<UndoEntry>),
}

/// One undo step as the History panel shows it: the entry plus a short name ("Paint stroke",
/// "Merge down", ...).
struct HistoryStep {
    entry: UndoEntry,
    label: &'static str,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Dab {
    /// Viewport pixel coordinates.
    pub x: f32,
    pub y: f32,
    pub radius: f32,
    pub strength: f32,
    /// Rotation of the brush alpha, in radians (no effect without an alpha).
    pub angle: f32,
}

/// How the viewport treats the opacity channel (`viewport.wgsl`, `fs_mesh`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum OpacityMode {
    /// Texels below half opacity are cut out (the background shows through).
    #[default]
    Cutout,
    /// Surfaces are alpha-blended over what is behind them.
    Blend,
    /// The opacity channel is ignored.
    Ignore,
}

impl OpacityMode {
    pub const ALL: [OpacityMode; 3] = [OpacityMode::Cutout, OpacityMode::Blend, OpacityMode::Ignore];

    pub fn label(self) -> &'static str {
        match self {
            OpacityMode::Cutout => "Cutout",
            OpacityMode::Blend => "Blend",
            OpacityMode::Ignore => "Ignore",
        }
    }

    /// The value `viewport.wgsl` reads from `Camera.viewport.z`.
    pub fn index(self) -> u32 {
        match self {
            OpacityMode::Cutout => 0,
            OpacityMode::Blend => 1,
            OpacityMode::Ignore => 2,
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct ViewSettings {
    pub mode: ViewMode,
    pub normal_strength: f32,
    pub exposure: f32,
    pub env_rotation: f32,
    /// Draw mesh edges over the surface.
    pub wireframe: bool,
    /// Lighting environment, and a multiplier on all its light.
    pub env: EnvPreset,
    pub env_intensity: f32,
    pub background: BackgroundMode,
    /// Solid background color (sRGB); also what the environment is faded over.
    pub bg_color: [f32; 3],
    /// 0..1: how blurry the environment background is.
    pub bg_blur: f32,
    /// 0..1: how much of the environment shows over `bg_color`.
    pub bg_opacity: f32,
    pub tone_map: ToneMap,
    /// Multiplier on the emissive light of the model (0..16). Project-wide: texels store 0..1.
    pub emissive_intensity: f32,
    /// Shadows cast by the key light onto the model itself.
    pub shadows: bool,
    pub shadow_strength: f32,
    /// Shadow edge softness, in shadow-map texels.
    pub shadow_softness: f32,
    /// Use the environment's own key light for shadows; otherwise `light_yaw` / `light_pitch`.
    pub light_auto: bool,
    pub light_yaw: f32,
    pub light_pitch: f32,
    /// Screen-space ambient occlusion on the lighting.
    pub ssao: bool,
    /// Occlusion reach in world units (the mesh is normalized to unit radius).
    pub ssao_radius: f32,
    pub ssao_strength: f32,
    /// A shadow-catching ground plane under the mesh (at its lowest point).
    pub ground: bool,
    /// How dark the ground's shadow gets, 0..1.
    pub ground_shadow_opacity: f32,
    /// Faint grid lines on the ground plane.
    pub ground_grid: bool,
    /// How opacity (the O channel) is shown on the mesh.
    pub opacity_mode: OpacityMode,
    /// Bloom: light above `bloom_threshold` and all emissive light glows (`bloom_intensity`),
    /// spread over `bloom_radius`.
    pub bloom: bool,
    pub bloom_threshold: f32,
    pub bloom_intensity: f32,
    pub bloom_radius: f32,
    /// Vignette: darkening towards the corners (amount) over `vignette_softness`.
    pub vignette: f32,
    pub vignette_softness: f32,
    /// Color grading: contrast and saturation (1 = neutral), temperature and tint (0 = neutral).
    pub grade_contrast: f32,
    pub grade_saturation: f32,
    pub grade_temperature: f32,
    pub grade_tint: f32,
}

impl Default for ViewSettings {
    fn default() -> Self {
        ViewSettings {
            mode: ViewMode::Material,
            normal_strength: 1.0,
            exposure: 1.0,
            env_rotation: 0.0,
            wireframe: false,
            env: EnvPreset::Studio,
            env_intensity: 1.0,
            background: BackgroundMode::Gradient,
            bg_color: [0.12, 0.12, 0.13],
            bg_blur: 0.0,
            bg_opacity: 1.0,
            tone_map: ToneMap::Aces,
            emissive_intensity: 1.0,
            shadows: false,
            shadow_strength: 0.85,
            shadow_softness: 2.0,
            light_auto: true,
            light_yaw: 0.8,
            light_pitch: 0.9,
            ssao: false,
            ssao_radius: 0.25,
            ssao_strength: 1.0,
            ground: false,
            ground_shadow_opacity: 0.6,
            ground_grid: false,
            opacity_mode: OpacityMode::Cutout,
            bloom: false,
            bloom_threshold: 0.9,
            bloom_intensity: 0.6,
            bloom_radius: 1.0,
            vignette: 0.0,
            vignette_softness: 0.5,
            grade_contrast: 1.0,
            grade_saturation: 1.0,
            grade_temperature: 0.0,
            grade_tint: 0.0,
        }
    }
}

/// Camera state captured at the last viewport render; painting projects through it.
#[derive(Clone, Copy)]
pub(super) struct PaintView {
    view_proj: Mat4,
    eye: glam::Vec3,
    width: u32,
    height: u32,
    near: f32,
    far: f32,
    /// Orthographic camera: all view rays are parallel, along `-view_dir`.
    ortho: bool,
    /// Unit vector from the target towards the camera.
    view_dir: glam::Vec3,
}

struct MeshGpu {
    vbuf: wgpu::Buffer,
    ibuf: wgpu::Buffer,
    index_count: u32,
    /// Unique triangle edges as a line list, for the wireframe overlay.
    edge_buf: wgpu::Buffer,
    edge_count: u32,
    /// Index buffer without the hidden faces, when some faces are hidden (`engine/geomask.rs`).
    vis: Option<(wgpu::Buffer, u32)>,
    /// Wireframe edges of the visible faces, when some faces are hidden (`engine/geomask.rs`).
    vis_edge: Option<(wgpu::Buffer, u32)>,
}

struct Pipelines {
    bake: wgpu::RenderPipeline,
    dab: wgpu::RenderPipeline,
    apply_content: wgpu::RenderPipeline,
    /// The normal channel of a stroke (`fs_apply_normal`), a pass of its own.
    apply_normal: wgpu::RenderPipeline,
    apply_mask: wgpu::RenderPipeline,
    composite: wgpu::RenderPipeline,
    dilate: wgpu::RenderPipeline,
    mip: wgpu::RenderPipeline,
    mip_n: wgpu::RenderPipeline,
    vp_mesh: wgpu::RenderPipeline,
    /// Blend mode: opaque texels, then the transparent ones (back faces, front faces).
    vp_mesh_opaque: wgpu::RenderPipeline,
    vp_glass_back: wgpu::RenderPipeline,
    vp_glass_front: wgpu::RenderPipeline,
    vp_wire: wgpu::RenderPipeline,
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
    mip: wgpu::BindGroupLayout,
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
    /// Trilinear + anisotropic, for the viewport's material lookups.
    mip_sampler: wgpu::Sampler,

    bake0: Tex,
    bake1: Tex,
    nearest: Tex,
    /// Ping-pong compositing accumulators: `accum[pair][k]`, k = 0 color, 1 rough/metal/height,
    /// 2 emissive rgb + opacity a, 3 normal xy (`mat3`).
    accum: [[Tex; 4]; 2],
    pub mat0: Tex,
    pub mat1: Tex,
    /// Composited emissive (rgb) and opacity (a), RGBA16F with mips like `mat0`.
    pub mat2: Tex,
    /// Composited normal xy (Rg16F) with mips like `mat0`; decoded xy, see `FMT_NRM`.
    pub mat3: Tex,
    /// One single-level view per mip of `mat0` / `mat1` / `mat2` / `mat3`, to render the mip chain into.
    mat_mips: [Vec<wgpu::TextureView>; 4],
    stroke_mask: Tex,
    /// Placeholders: A, B, H, E, O, N (1×1).
    dummy: [Tex; 6],
    /// R8 stamp with mips; 1×1 white when the brush has no alpha.
    brush_alpha: Tex,
    has_brush_alpha: bool,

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
    undo_stack: Vec<HistoryStep>,
    redo_stack: Vec<HistoryStep>,
    /// Name of the stroke in progress, given to its undo step at `end_stroke`.
    stroke_label: &'static str,
    /// Counts the strokes begun so far; seeds each stroke's color jitter (`engine/jitter.rs`).
    stroke_serial: u64,
    /// The current stroke's color / material jitter, drawn on its first paint.
    stroke_jit: Option<jitter::StrokeJitter>,
    /// Per-dab color / material variation (`engine/dabjit.rs`): offset maps and their pipelines.
    dabjit: dabjit::DabJitState,
    pub composite_dirty: bool,
    /// Most GPU memory (bytes) the undo + redo history may hold. The oldest steps are
    /// dropped past it; the newest step is always kept.
    pub undo_budget: u64,
    /// Bumped by every change to the project's content (strokes, layer changes, undo/redo,
    /// mesh or resolution changes). Compare with a saved value to detect unsaved work.
    pub revision: u64,
    /// Polygon fill pipelines and the hover highlight.
    fill: fill::FillState,
    /// Geometry mask (paint restriction and hidden parts, `engine/geomask.rs`).
    geo: geomask::GeomState,
    /// Stencil and clone state (`engine/brush.rs`).
    ext: brush::BrushExt,
    /// The 2D texture view and painting in UV space (`engine/uvview.rs`).
    uv: uvview::UvState,
    /// Image registry and resolved image / procedural fills (see `materials.rs`).
    materials: materials::MaterialState,
    /// Textured brush material (`engine/brushmat.rs`).
    brushmat: brushmat::BrushMatState,
    /// Folders, filters, locks, thumbnails (`engine/layers.rs`).
    lx: layers::LayerState,
    /// Baked mesh maps (ambient occlusion, thickness) and the bake job; see `bake.rs`.
    bakes: bake::Bakes,
    /// Color ID map: GPU texture, CPU copy and source (`engine/idmask.rs`).
    ids: idmask::IdState,
    /// UV inspection: density map, seam overlay, UV statistics (`engine/uvtools.rs`).
    uvt: uvtools::UvToolsState,
    /// Mask effects: blur, levels, grow, sharpen, gradient (`engine/maskfx.rs`).
    maskfx: maskfx::MaskFxState,
    /// High-poly normal bake: the baked normal map and its background job.
    pub hp: hpbake::HpState,
    /// Environment lighting, shadows and SSAO for the viewport (`engine/viewport.rs`).
    fx: ViewportFx,
    /// Smudge and blur brushes: pipelines, scratch textures (`engine/smudge.rs`).
    smudge: smudge::SmudgeState,
    /// Screen-space projection pipelines (`engine/screenproj.rs`).
    screen: screenproj::ScreenState,
    /// Composite prefix cache for strokes (`engine/compcache.rs`).
    cc: compcache::CompCache,
    /// Layer-operation pipelines: mask bake, mask from alpha, rasterize (`engine/layerops.rs`).
    ops: layerops::OpsState,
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

const VERTEX_ATTRS: [wgpu::VertexAttribute; 6] =
    wgpu::vertex_attr_array![0 => Float32x3, 1 => Float32x3, 2 => Float32x2, 3 => Float32x4, 4 => Float32, 5 => Float32x3];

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
    make_pipeline_with(device, d, wgpu::PrimitiveTopology::TriangleList)
}

fn make_pipeline_with(device: &wgpu::Device, d: PipeDesc, topology: wgpu::PrimitiveTopology) -> wgpu::RenderPipeline {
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
            topology,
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

/// Pipeline layout with a second bind group (the baked mesh maps, `@group(1)`).
fn layout2(device: &wgpu::Device, bgl: &wgpu::BindGroupLayout, bake_maps: &wgpu::BindGroupLayout) -> wgpu::PipelineLayout {
    device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: None,
        bind_group_layouts: &[Some(bgl), Some(bake_maps)],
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
            dab: bgl(&device, "dab", &[Bind::Uniform, Bind::TexDepth, Bind::TexFilter, Bind::Sampler, Bind::TexFilter, Bind::TexFilter]),
            // Uniform, stroke mask, snapshot A/B/H, textured brush A/B/H, snapshot E/O, textured brush E/O,
            // snapshot N, textured brush N.
            apply: bgl(&device, "apply", &[Bind::Uniform, Bind::TexLoad, Bind::TexLoad, Bind::TexLoad, Bind::TexLoad, Bind::TexLoad, Bind::TexLoad, Bind::TexLoad, Bind::TexLoad, Bind::TexLoad, Bind::TexLoad, Bind::TexLoad, Bind::TexLoad, Bind::TexLoad]),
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
                    // prev2 (emissive accumulator), layer E, layer O
                    Bind::TexLoad,
                    Bind::TexLoad,
                    Bind::TexLoad,
                    // prev3 (normal accumulator), layer N
                    Bind::TexLoad,
                    Bind::TexLoad,
                ],
            ),
            dilate: bgl(&device, "dilate", &[Bind::TexLoad, Bind::TexLoad, Bind::TexUint, Bind::TexLoad, Bind::TexLoad]),
            mip: bgl(&device, "mip", &[Bind::TexLoad]),
            viewport: bgl(
                &device,
                "viewport",
                &[Bind::Uniform, Bind::Sampler, Bind::TexFilter, Bind::TexFilter, Bind::TexFilter, Bind::TexFilter, Bind::TexFilter],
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
        let m_mip = shader(&device, "mip", include_str!("shaders/mip.wgsl"));

        let l_empty = layout(&device, &layouts.empty);
        let l_dab = layout(&device, &layouts.dab);
        let l_apply = layout(&device, &layouts.apply);
        let hp = hpbake::HpState::new(&device, &queue);
        let bakes = bake::Bakes::new(&device, &queue, res);
        let ids = idmask::IdState::new(&device, res);
        let uvt = uvtools::UvToolsState::new(&device, res);
        let maskfx = maskfx::MaskFxState::new(&device);
        let l_comp = layout2(&device, &layouts.composite, bakes.comp_layout());
        let l_dil = layout(&device, &layouts.dilate);
        let l_mip = layout(&device, &layouts.mip);
        // Viewport pipelines use three groups: camera + material (0), lighting (1, `engine/viewport.rs`),
        // baked mesh maps (2, `engine/bake.rs`).
        let fx = ViewportFx::new(&device, &queue, &m_vp, &layouts.viewport);
        let l_vp = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: None,
            bind_group_layouts: &[Some(&layouts.viewport), Some(fx.layout()), Some(bakes.vp_layout())],
            immediate_size: 0,
        });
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
                targets: &[target(FMT_A), target(FMT_B), target(FMT_H), target(FMT_E), target(FMT_O)],
                depth: None,
            }),
            apply_normal: make_pipeline(&device, PipeDesc {
                label: "apply_normal",
                layout: &l_apply,
                module: &m_apply,
                vs: "vs_fullscreen",
                fs: "fs_apply_normal",
                mesh: false,
                targets: &[target(FMT_N)],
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
                targets: &[target(FMT_MAT), target(FMT_MAT), target(FMT_MAT), target(FMT_NRM)],
                depth: None,
            }),
            dilate: make_pipeline(&device, PipeDesc {
                label: "dilate",
                layout: &l_dil,
                module: &m_dil,
                vs: "vs_fullscreen",
                fs: "fs_dilate",
                mesh: false,
                targets: &[target(FMT_MAT), target(FMT_MAT), target(FMT_MAT), target(FMT_NRM)],
                depth: None,
            }),
            mip: make_pipeline(&device, PipeDesc {
                label: "mip",
                layout: &l_mip,
                module: &m_mip,
                vs: "vs_fullscreen",
                fs: "fs_downsample",
                mesh: false,
                targets: &[target(FMT_MAT)],
                depth: None,
            }),
            mip_n: make_pipeline(&device, PipeDesc {
                label: "mip_n",
                layout: &l_mip,
                module: &m_mip,
                vs: "vs_fullscreen",
                fs: "fs_downsample",
                mesh: false,
                targets: &[target(FMT_NRM)],
                depth: None,
            }),
            vp_mesh: make_pipeline(&device, PipeDesc {
                label: "viewport_mesh",
                layout: &l_vp,
                module: &m_vp,
                vs: "vs_mesh",
                fs: "fs_mesh",
                mesh: true,
                // Opaque surfaces write alpha 1 (plain replace); Blend mode writes its opacity.
                targets: &[Some(wgpu::ColorTargetState {
                    format: FMT_VIEWPORT,
                    blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                }), viewport::glow_target(true)],
                depth: Some(depth_test(true, wgpu::CompareFunction::Less)),
            }),
            vp_mesh_opaque: viewport::mesh_part_pipeline(&device, &l_vp, &m_vp, "fs_mesh_opaque", None, true, true),
            vp_glass_back: viewport::mesh_part_pipeline(&device, &l_vp, &m_vp, "fs_mesh_glass", Some(wgpu::Face::Front), false, false),
            vp_glass_front: viewport::mesh_part_pipeline(&device, &l_vp, &m_vp, "fs_mesh_glass", Some(wgpu::Face::Back), false, false),
            vp_wire: make_pipeline_with(
                &device,
                PipeDesc {
                    label: "viewport_wire",
                    layout: &l_vp,
                    module: &m_vp,
                    vs: "vs_wire",
                    fs: "fs_wire",
                    mesh: true,
                    targets: &[Some(wgpu::ColorTargetState {
                        format: FMT_VIEWPORT,
                        blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                        write_mask: wgpu::ColorWrites::ALL,
                    }), viewport::glow_target(false)],
                    depth: Some(depth_test(false, wgpu::CompareFunction::LessEqual)),
                },
                wgpu::PrimitiveTopology::LineList,
            ),
            vp_background: make_pipeline(&device, PipeDesc {
                label: "viewport_bg",
                layout: &l_vp,
                module: &m_vp,
                vs: "vs_fullscreen",
                fs: "fs_background",
                mesh: false,
                targets: &[target(FMT_VIEWPORT), viewport::glow_target(false)],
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
        let mip_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("trilinear"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            anisotropy_clamp: 8,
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
            create_tex(&device, "dummy_e", 1, 1, FMT_E, LAYER_USAGE),
            create_tex(&device, "dummy_o", 1, 1, FMT_O, LAYER_USAGE),
            create_tex(&device, "dummy_n", 1, 1, FMT_N, LAYER_USAGE),
        ];

        let brush_alpha = create_tex(&device, "brush_alpha", 1, 1, FMT_MASK, LAYER_USAGE);
        queue.write_texture(
            brush_alpha.texture.as_image_copy(),
            &[255],
            wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(1), rows_per_image: None },
            wgpu::Extent3d { width: 1, height: 1, depth_or_array_layers: 1 },
        );
        let mesh_gpu = Self::upload_mesh(&device, &mesh);
        let rt = Self::create_res_targets(&device, res);
        let mat_mips = [mip_views(&rt.4), mip_views(&rt.5), mip_views(&rt.7), mip_views(&rt.8)];

        let uv = uvview::UvState::new(&device);
        let geo = geomask::GeomState::new(&device, &queue);
        let lx = layers::LayerState::new(&device, &layouts.composite, &bakes.comp_layout);
        let mut engine = Engine {
            device,
            queue,
            res,
            mesh,
            mesh_gpu,
            layouts,
            pipes,
            linear_sampler,
            mip_sampler,
            bake0: rt.0,
            bake1: rt.1,
            nearest: rt.2,
            accum: rt.3,
            mat0: rt.4,
            mat1: rt.5,
            mat2: rt.7,
            mat3: rt.8,
            mat_mips,
            stroke_mask: rt.6,
            dummy,
            brush_alpha,
            has_brush_alpha: false,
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
            stroke_label: "Paint stroke",
            stroke_serial: 0,
            stroke_jit: None,
            dabjit: Default::default(),
            composite_dirty: true,
            undo_budget: DEFAULT_UNDO_BUDGET,
            revision: 0,
            fill: Default::default(),
            ext: Default::default(),
            smudge: Default::default(),
            screen: Default::default(),
            cc: Default::default(),
            ops: Default::default(),
            uv,
            geo,
            materials: Default::default(),
            brushmat: Default::default(),
            lx,
            bakes,
            ids,
            uvt,
            maskfx,
            hp,
            fx,
        };
        engine.prepare_blit_pipelines();
        engine.clear_emissive_opacity();
        engine.bake();
        engine.uvtools_rebuild(true);
        engine
    }

    /// Sets `mat2` to the bottom of the stack (no emissive, opacity 1), so a viewport drawn
    /// before the first composite shows the mesh opaque.
    fn clear_emissive_opacity(&self) {
        let mut enc = self.device.create_command_encoder(&Default::default());
        {
            let _p = begin_pass(&mut enc, "clear_ext", &[color_attachment(&self.mat_mips[2][0], Some([0.0, 0.0, 0.0, 1.0]))], None);
        }
        self.queue.submit([enc.finish()]);
    }

    fn upload_mesh(device: &wgpu::Device, mesh: &Mesh) -> MeshGpu {
        let mut seen = HashSet::new();
        let mut edges: Vec<u32> = Vec::new();
        for t in mesh.indices.as_chunks::<3>().0 {
            for (a, b) in [(t[0], t[1]), (t[1], t[2]), (t[2], t[0])] {
                if seen.insert((a.min(b), a.max(b))) {
                    edges.extend([a, b]);
                }
            }
        }
        MeshGpu {
            edge_buf: device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("edges"),
                contents: bytemuck::cast_slice(&edges),
                usage: wgpu::BufferUsages::INDEX,
            }),
            edge_count: edges.len() as u32,
            vis_edge: None,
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
            vis: None,
        }
    }

    #[allow(clippy::type_complexity)]
    fn create_res_targets(device: &wgpu::Device, res: u32) -> (Tex, Tex, Tex, [[Tex; 4]; 2], Tex, Tex, Tex, Tex, Tex) {
        let rt = wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING;
        let rt_rb = rt | wgpu::TextureUsages::COPY_SRC;
        let acc_usage = rt | wgpu::TextureUsages::COPY_SRC | wgpu::TextureUsages::COPY_DST;
        let acc = |l: &str| create_tex(device, l, res, res, FMT_MAT, acc_usage);
        let acc_n = |l: &str| create_tex(device, l, res, res, FMT_NRM, acc_usage);
        (
            create_tex(device, "bake0", res, res, FMT_BAKE, rt_rb),
            create_tex(device, "bake1", res, res, FMT_BAKE, rt_rb | wgpu::TextureUsages::COPY_DST),
            create_tex(device, "nearest", res, res, FMT_NEAREST, wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST),
            [
                [acc("accum_a0"), acc("accum_a1"), acc("accum_a2"), acc_n("accum_a3")],
                [acc("accum_b0"), acc("accum_b1"), acc("accum_b2"), acc_n("accum_b3")],
            ],
            create_mip_tex(device, "mat0", res, FMT_MAT, rt_rb),
            create_mip_tex(device, "mat1", res, FMT_MAT, rt_rb),
            create_tex(device, "stroke", res, res, FMT_STROKE, rt),
            create_mip_tex(device, "mat2", res, FMT_MAT, rt_rb),
            create_mip_tex(device, "mat3", res, FMT_NRM, rt_rb),
        )
    }

    // ----------------------------------------------------------------------------------------
    // Mesh & baking

    /// Replaces the mesh. Layers are kept (their pixels follow the UVs).
    pub fn set_mesh(&mut self, mesh: Mesh) {
        self.mesh_gpu = Self::upload_mesh(&self.device, &mesh);
        self.mesh = mesh;
        self.mask_fx_reset();
        self.set_highlight(None);
        self.uvtools_rebuild(true);
        self.fx.mesh_changed();
        self.bake();
        self.hp_invalidate();
        self.bakes_invalidate();
        self.ids_rebuild();
        self.uvtools_rebuild(false);
        self.geo_reapply();
        self.revision += 1;
    }

    /// Bakes object-space position/normal/curvature into UV space and rebuilds the
    /// dilation lookup.
    fn bake(&mut self) {
        self.materials.bake_gen += 1;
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
        // New textures start zeroed: no emissive, and no opacity coverage.
        let (a, b, h, e, o, n) = match layer.kind {
            LayerKind::Paint => (
                create_tex(d, "layer_a", w, w, FMT_A, LAYER_USAGE),
                create_tex(d, "layer_b", w, w, FMT_B, LAYER_USAGE),
                create_tex(d, "layer_h", w, w, FMT_H, LAYER_USAGE),
                create_tex(d, "layer_e", w, w, FMT_E, LAYER_USAGE),
                create_tex(d, "layer_o", w, w, FMT_O, LAYER_USAGE),
                create_tex(d, "layer_n", w, w, FMT_N, LAYER_USAGE),
            ),
            LayerKind::Fill | LayerKind::Adjustment | LayerKind::Filter | LayerKind::Folder => (
                create_tex(d, "fill_a", 1, 1, FMT_A, LAYER_USAGE),
                create_tex(d, "fill_b", 1, 1, FMT_B, LAYER_USAGE),
                create_tex(d, "fill_h", 1, 1, FMT_H, LAYER_USAGE),
                create_tex(d, "fill_e", 1, 1, FMT_E, LAYER_USAGE),
                create_tex(d, "fill_o", 1, 1, FMT_O, LAYER_USAGE),
                create_tex(d, "fill_n", 1, 1, FMT_N, LAYER_USAGE),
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
        let gen_uniform = d.create_buffer(&wgpu::BufferDescriptor {
            label: Some("layer_gen_uniform"),
            size: std::mem::size_of::<bake::GenUniform>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        self.layers.insert(layer.id, LayerGpu { a, b, h, e, o, mask, n, uniform, gen_uniform });
        self.composite_dirty = true;
    }

    /// Frees a layer's GPU resources and drops its pixel history. This can't be undone: to
    /// delete a layer undoably, remove it from the document and call `record_layers`.
    pub fn remove_layer(&mut self, id: LayerId) {
        self.layers.remove(&id);
        let other_layer = |e: &HistoryStep| !matches!(&e.entry, UndoEntry::Pixels(s) if s.layer == id);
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
        self.record_layers_named(doc, before, selected, "Layer change");
    }

    /// `record_layers` with the step's name in the History panel.
    pub fn record_layers_named(&mut self, doc: &Document, before: Vec<Layer>, selected: Option<LayerId>, label: &'static str) {
        let mut stash = HashMap::new();
        self.sync_layers(&doc.layers, &mut stash);
        self.push_undo(UndoEntry::Layers { layers: before, selected, stash }, label);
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
            if let std::collections::hash_map::Entry::Vacant(e) = self.layers.entry(id) {
                if let Some(gpu) = stash.remove(&id) {
                    e.insert(gpu);
                }
            }
        }
        self.lx.sync_locks(layers);
        self.composite_dirty = true;
    }

    pub fn clear_all_layers(&mut self) {
        self.clear_images();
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
                copy_tex(&mut enc, &s.e, &d.e);
                copy_tex(&mut enc, &s.o, &d.o);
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
            PaintTarget::Content => vec![&layer.a, &layer.b, &layer.h, &layer.e, &layer.o, &layer.n],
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

    fn push_undo(&mut self, entry: UndoEntry, label: &'static str) {
        self.revision += 1;
        self.undo_stack.push(HistoryStep { entry, label });
        self.redo_stack.clear();
        self.trim_history();
    }

    /// Drops the oldest undo steps until the history fits `MAX_UNDO` and `undo_budget`.
    pub fn trim_history(&mut self) {
        let mut total = self.history_bytes();
        let mut drop = 0;
        while self.undo_stack.len() - drop > 1
            && (self.undo_stack.len() - drop > MAX_UNDO || total > self.undo_budget)
        {
            total -= self.undo_stack[drop].entry.bytes();
            drop += 1;
        }
        self.undo_stack.drain(..drop);
    }

    /// GPU memory held by undo and redo history.
    pub fn history_bytes(&self) -> u64 {
        self.undo_stack.iter().chain(&self.redo_stack).map(|s| s.entry.bytes()).sum()
    }

    /// Fills or inverts a layer mask (undoable). `value`: Some(v) fills, None inverts.
    pub fn mask_op(&mut self, id: LayerId, value: Option<f32>) {
        let Some(layer) = self.layers.get(&id).filter(|_| !self.is_locked(id)) else { return };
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
        let label = if value.is_some() { "Mask fill" } else { "Mask invert" };
        self.push_undo(UndoEntry::Pixels(Snapshot { layer: id, target: PaintTarget::Mask, textures: snap }), label);
        self.composite_dirty = true;
    }

    // ----------------------------------------------------------------------------------------
    // Painting

    pub fn can_paint(&self) -> bool {
        self.paint_view.is_some()
    }

    pub fn begin_stroke(&mut self, id: LayerId, target: PaintTarget) -> bool {
        self.begin_stroke_named(id, target, "Paint stroke")
    }

    /// `begin_stroke` with the name of the undo step ("Erase", "Smudge", ...).
    pub fn begin_stroke_named(&mut self, id: LayerId, target: PaintTarget, label: &'static str) -> bool {
        let Some(layer) = self.layers.get(&id).filter(|_| !self.is_locked(id)) else { return false };
        if self.paint_view.is_none() && !self.uv.stroke_uv {
            return false;
        }
        self.stroke_label = label;
        self.stroke_serial += 1;
        self.stroke_jit = None;
        let mut enc = self.device.create_command_encoder(&Default::default());
        let textures = self.snapshot_textures(&mut enc, layer, target);
        {
            let _p = begin_pass(&mut enc, "clear_stroke", &[color_attachment(&self.stroke_mask.view, Some([0.0; 4]))], None);
        }
        self.queue.submit([enc.finish()]);
        self.stroke = Some(Snapshot { layer: id, target, textures });
        self.smudge.reset();
        self.cc_drop();
        true
    }

    /// Sets the stamp that shapes every dab, or goes back to the round brush with `None`.
    pub fn set_brush_alpha(&mut self, alpha: Option<&crate::alpha::BrushAlpha>) {
        let Some(alpha) = alpha else {
            self.has_brush_alpha = false;
            return;
        };
        let mips = alpha.mips();
        let texture = self.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("brush_alpha"),
            size: wgpu::Extent3d { width: alpha.size, height: alpha.size, depth_or_array_layers: 1 },
            mip_level_count: mips.len() as u32,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: FMT_MASK,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        for (level, (size, px)) in mips.iter().enumerate() {
            self.queue.write_texture(
                wgpu::TexelCopyTextureInfo {
                    texture: &texture,
                    mip_level: level as u32,
                    origin: wgpu::Origin3d::ZERO,
                    aspect: wgpu::TextureAspect::All,
                },
                px,
                wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(*size), rows_per_image: None },
                wgpu::Extent3d { width: *size, height: *size, depth_or_array_layers: 1 },
            );
        }
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        self.brush_alpha = Tex { texture, view, format: FMT_MASK, width: alpha.size, height: alpha.size };
        self.has_brush_alpha = true;
    }

    pub fn is_stroking(&self) -> bool {
        self.stroke.is_some()
    }

    /// Stamps dabs into the stroke mask and re-applies the stroke onto the layer.
    pub fn stroke_dabs(&mut self, dabs: &[Dab], brush: &Brush, tool: Tool) {
        if matches!(tool, Tool::Smudge | Tool::Blur) {
            return self.smudge_dabs(dabs, brush, tool);
        }
        let uv_mode = self.uv.stroke_uv;
        if tool == Tool::Clone && !self.prepare_clone(uv_mode) {
            return;
        }
        self.ensure_stroke_jitter(brush);
        let textured = self.brush_material_prepare(brush);
        // Per-dab variation replaces the per-stroke offset (`engine/dabjit.rs`).
        let per_dab = self.dab_jitter_on(brush, tool, textured);
        if per_dab {
            self.dabjit_begin();
        }
        let jb = if per_dab { *brush } else { jitter::jittered(brush, self.stroke_jit.unwrap_or([0.0; 5])) };
        let brush = &jb;
        let (Some(_), Some(view)) = (&self.stroke, if uv_mode { self.uv.paint_view } else { self.paint_view }) else { return };
        // The 2D view paints without depth testing; the shader never reads this.
        let Some(vp_depth) = (if uv_mode { Some(&self.uv.dummy_depth) } else { self.vp_depth.as_ref() }) else { return };

        for chunk in dabs.chunks(MAX_DABS) {
            self.dab_pass(&self.stroke_mask.view, false, chunk, brush, &view, uv_mode, vp_depth);
            if per_dab {
                self.dabjit_batch(chunk, brush, &view, uv_mode, vp_depth);
            }
        }

        self.apply_stroke(brush, tool, view, textured);
        if per_dab {
            self.dabjit_recolor(brush);
        }
        self.composite_dirty = true;
    }

    /// Composes the stroke mask onto the layer (brush channels, then the apply pass) and
    /// submits it. The stroke snapshot must be active; the caller marks the composite dirty.
    pub(super) fn apply_stroke(&self, brush: &Brush, tool: Tool, view: PaintView, textured: bool) {
        let (Some(snap), Some(layer)) = (self.stroke.as_ref(), self.stroke.as_ref().and_then(|s| self.layers.get(&s.layer))) else { return };
        let m = &brush.material;
        let en = |b: bool| if b { 1.0 } else { 0.0 };
        let bm = self.brush_mat_views();
        let bu = BrushUniform {
            color: [m.color[0], m.color[1], m.color[2], brush.opacity],
            values: [m.roughness, m.metallic, m.height, 0.0],
            channels: [en(m.enabled[0]), en(m.enabled[1]), en(m.enabled[2]), en(m.enabled[3])],
            mode: [en(tool == Tool::Erase), en(textured), 0.0, 0.0],
            emissive: [m.emissive[0], m.emissive[1], m.emissive[2], en(m.enabled_ext[0])],
            opacity: [m.opacity, en(m.enabled_ext[1]), 0.0, 0.0],
            normal: self.brush_normal_uniform(brush),
        };
        self.queue.write_buffer(&self.brush_buf, 0, bytemuck::bytes_of(&bu));

        let mut enc = self.device.create_command_encoder(&Default::default());
        match snap.target {
            PaintTarget::Content if tool == Tool::Clone => self.apply_clone(&mut enc, layer, snap, &view, brush),
            PaintTarget::Content => {
                let bg = bind_group(&self.device, &self.layouts.apply, &[
                    Res::Buf(&self.brush_buf),
                    Res::View(&self.stroke_mask.view),
                    Res::View(&snap.textures[0].view),
                    Res::View(&snap.textures[1].view),
                    Res::View(&snap.textures[2].view),
                    Res::View(bm[0]),
                    Res::View(bm[1]),
                    Res::View(bm[2]),
                    Res::View(&snap.textures[3].view),
                    Res::View(&snap.textures[4].view),
                    Res::View(bm[3]),
                    Res::View(bm[4]),
                    Res::View(&snap.textures[5].view),
                    Res::View(bm[5]),
                ]);
                let mut pass = begin_pass(
                    &mut enc,
                    "apply_content",
                    &[
                        color_attachment(&layer.a.view, None),
                        color_attachment(&layer.b.view, None),
                        color_attachment(&layer.h.view, None),
                        color_attachment(&layer.e.view, None),
                        color_attachment(&layer.o.view, None),
                    ],
                    None,
                );
                pass.set_pipeline(&self.pipes.apply_content);
                pass.set_bind_group(0, &bg, &[]);
                pass.draw(0..3, 0..1);
                drop(pass);
                let mut pass = begin_pass(&mut enc, "apply_normal", &[color_attachment(&layer.n.view, None)], None);
                pass.set_pipeline(&self.pipes.apply_normal);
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
                    Res::View(bm[0]),
                    Res::View(bm[1]),
                    Res::View(bm[2]),
                    Res::View(&self.dummy[3].view),
                    Res::View(&self.dummy[4].view),
                    Res::View(bm[3]),
                    Res::View(bm[4]),
                    Res::View(&self.dummy[5].view),
                    Res::View(bm[5]),
                ]);
                let mut pass = begin_pass(&mut enc, "apply_mask", &[color_attachment(&layer.mask.view, None)], None);
                pass.set_pipeline(&self.pipes.apply_mask);
                pass.set_bind_group(0, &bg, &[]);
                pass.draw(0..3, 0..1);
            }
        }
        self.queue.submit([enc.finish()]);
    }

    /// The uniform of one batch of dabs (camera, brush settings, symmetry, stencil, dab list).
    fn dab_uniform(&self, chunk: &[Dab], brush: &Brush, view: &PaintView, uv_mode: bool) -> PaintUniform {
        let mut u = PaintUniform::zeroed();
        u.view_proj = view.view_proj.to_cols_array_2d();
        // A perspective camera is a point (w = 1); an orthographic one is a direction
        // towards the camera (w = 0), and alpha.z tells the shader how depth is encoded.
        // In the 2D view (params.w = 1) cam_pos holds the UV-to-pixel mapping instead.
        u.cam_pos = if view.ortho {
            [view.view_dir.x, view.view_dir.y, view.view_dir.z, 0.0]
        } else {
            [view.eye.x, view.eye.y, view.eye.z, 1.0]
        };
        u.viewport = [view.width as f32, view.height as f32, view.near, view.far];
        u.params = [brush.hardness, brush.angle_fade, symmetry::mirror_bits(brush, uv_mode), uv_mode as u32 as f32];
        u.sym = symmetry::sym_uniform(brush, uv_mode);
        // alpha.z: orthographic camera (depth is linear); see `linear_depth` in dab.wgsl.
        u.alpha = [self.has_brush_alpha as u32 as f32, self.brush_alpha.width as f32, view.ortho as u32 as f32, self.paint_mask_on() as u32 as f32];
        u.stencil = self.stencil_uniform(uv_mode);
        for (i, d) in chunk.iter().enumerate() {
            u.dabs[i] = [d.x, d.y, d.radius, d.strength];
            u.dabs2[i] = [d.angle, 0.0, 0.0, 0.0];
        }
        u
    }

    /// Renders one batch of at most `MAX_DABS` dabs into `target` (an R16F coverage map),
    /// over its current contents unless `clear`. Shared by painting and the smudge tools.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn dab_pass(
        &self,
        target: &wgpu::TextureView,
        clear: bool,
        chunk: &[Dab],
        brush: &Brush,
        view: &PaintView,
        uv_mode: bool,
        vp_depth: &Tex,
    ) {
        let u = self.dab_uniform(chunk, brush, view, uv_mode);
        self.queue.write_buffer(&self.paint_buf, 0, bytemuck::bytes_of(&u));
        let bg = bind_group(&self.device, &self.layouts.dab, &[
            Res::Buf(&self.paint_buf),
            Res::View(&vp_depth.view),
            Res::View(&self.brush_alpha.view),
            Res::Samp(&self.mip_sampler),
            Res::View(self.stencil_view()),
            Res::View(self.paint_mask_view()),
        ]);
        let mut enc = self.device.create_command_encoder(&Default::default());
        {
            let clear = clear.then_some([0.0; 4]);
            let mut pass = begin_pass(&mut enc, "dabs", &[color_attachment(target, clear)], None);
            pass.set_pipeline(&self.pipes.dab);
            pass.set_bind_group(0, &bg, &[]);
            pass.set_vertex_buffer(0, self.mesh_gpu.vbuf.slice(..));
            pass.set_index_buffer(self.mesh_gpu.ibuf.slice(..), wgpu::IndexFormat::Uint32);
            pass.draw_indexed(0..self.mesh_gpu.index_count, 0, 0..chunk.len() as u32);
        }
        self.queue.submit([enc.finish()]);
    }

    pub fn end_stroke(&mut self) {
        self.uv.stroke_uv = false;
        self.cc_drop();
        if let Some(s) = self.stroke.take() {
            self.push_undo(UndoEntry::Pixels(s), self.stroke_label);
        }
    }

    fn swap_snapshot(&mut self, snap: &mut Snapshot) -> bool {
        let Some(layer) = self.layers.get_mut(&snap.layer) else { return false };
        match snap.target {
            PaintTarget::Content => {
                std::mem::swap(&mut layer.a, &mut snap.textures[0]);
                std::mem::swap(&mut layer.b, &mut snap.textures[1]);
                std::mem::swap(&mut layer.h, &mut snap.textures[2]);
                std::mem::swap(&mut layer.e, &mut snap.textures[3]);
                std::mem::swap(&mut layer.o, &mut snap.textures[4]);
                std::mem::swap(&mut layer.n, &mut snap.textures[5]);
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
            UndoEntry::Group(steps) => {
                // Swap the steps last to first, then flip the order, so the next swap (redo
                // after undo, or undo after redo) replays them in the opposite direction.
                for step in steps.iter_mut().rev() {
                    if !self.swap_entry(step, doc) {
                        return false;
                    }
                }
                steps.reverse();
            }
        }
        true
    }

    /// Undoes the last stroke, mask operation or layer change, and updates `doc` (its layer
    /// stack and selection) to match. Returns false if there was nothing to undo.
    pub fn undo(&mut self, doc: &mut Document) -> bool {
        while let Some(mut step) = self.undo_stack.pop() {
            if self.swap_entry(&mut step.entry, doc) {
                self.revision += 1;
                self.redo_stack.push(step);
                return true;
            }
        }
        false
    }

    pub fn redo(&mut self, doc: &mut Document) -> bool {
        while let Some(mut step) = self.redo_stack.pop() {
            if self.swap_entry(&mut step.entry, doc) {
                self.revision += 1;
                self.undo_stack.push(step);
                return true;
            }
        }
        false
    }

    pub fn undo_len(&self) -> (usize, usize) {
        (self.undo_stack.len(), self.redo_stack.len())
    }

    /// Every undo step, oldest first, with its name and whether it is undone (sits on the redo
    /// stack). The first `undo_len().0` steps are applied.
    pub fn history(&self) -> Vec<(String, bool)> {
        let applied = self.undo_stack.iter().map(|s| (s.label.to_string(), false));
        let undone = self.redo_stack.iter().rev().map(|s| (s.label.to_string(), true));
        applied.chain(undone).collect()
    }

    /// Undoes or redoes until exactly `applied` steps are applied (0 is the state before the
    /// first step, `history().len()` the newest). Returns false if a step could not be applied
    /// (its layer is gone); the state then stops at the last step that worked.
    pub fn jump_to(&mut self, doc: &mut Document, applied: usize) -> bool {
        let target = applied.min(self.undo_stack.len() + self.redo_stack.len());
        while self.undo_stack.len() > target {
            if !self.undo(doc) {
                return false;
            }
        }
        while self.undo_stack.len() < target {
            if !self.redo(doc) {
                return false;
            }
        }
        true
    }

    // ----------------------------------------------------------------------------------------
    // Compositing

    pub fn composite(&mut self, doc: &Document) {
        self.resolve_fills(doc);
        self.prepare_layer_buffers(doc);
        let mut enc = self.device.create_command_encoder(&Default::default());
        // Members of a folder are composited by the folder (`composite_item`).
        let items: Vec<&Layer> = doc.layers.iter().filter(|l| l.visible && l.opacity > 0.0 && doc.folder_of(l).is_none()).collect();
        // During a stroke the items below the painted one are reused from the prefix cache.
        let (mut cur, start) = match self.cc_plan(doc, &items) {
            Some((k, sig)) if self.cc_hit(&sig) => {
                self.cc_restore(&mut enc);
                (0, k)
            }
            Some((k, sig)) => {
                self.clear_accum(&mut enc);
                let mut cur = 0usize;
                for layer in &items[..k] {
                    cur = self.composite_item(&mut enc, doc, layer, cur);
                }
                self.cc_store(&mut enc, cur, sig);
                (cur, k)
            }
            None => {
                self.cc.clear();
                self.clear_accum(&mut enc);
                (0, 0)
            }
        };
        for layer in &items[start..] {
            cur = self.composite_item(&mut enc, doc, layer, cur);
        }
        let bg = bind_group(&self.device, &self.layouts.dilate, &[
            Res::View(&self.accum[cur][0].view),
            Res::View(&self.accum[cur][1].view),
            Res::View(&self.nearest.view),
            Res::View(&self.accum[cur][2].view),
            Res::View(&self.accum[cur][3].view),
        ]);
        {
            let mut pass = begin_pass(
                &mut enc,
                "dilate",
                &[
                    color_attachment(&self.mat_mips[0][0], None),
                    color_attachment(&self.mat_mips[1][0], None),
                    color_attachment(&self.mat_mips[2][0], None),
                    color_attachment(&self.mat_mips[3][0], None),
                ],
                None,
            );
            pass.set_pipeline(&self.pipes.dilate);
            pass.set_bind_group(0, &bg, &[]);
            pass.draw(0..3, 0..1);
        }
        for (k, views) in self.mat_mips.iter().enumerate() {
            for pair in views.windows(2) {
                let bg = bind_group(&self.device, &self.layouts.mip, &[Res::View(&pair[0])]);
                let mut pass = begin_pass(&mut enc, "mip", &[color_attachment(&pair[1], None)], None);
                // The normal accumulator is Rg16F: it has its own pipeline (`mip_n`).
                pass.set_pipeline(if k == 3 { &self.pipes.mip_n } else { &self.pipes.mip });
                pass.set_bind_group(0, &bg, &[]);
                pass.draw(0..3, 0..1);
            }
        }
        self.queue.submit([enc.finish()]);
        self.composite_dirty = false;
    }

    /// `@group(1)` of a layer's composite-style passes: its generator parameters and the
    /// anchor layer's color and height, or placeholders when the layer has no anchor.
    pub(super) fn gen_group(&self, layer: &Layer) -> wgpu::BindGroup {
        let anchor = layer.anchor_target().and_then(|id| {
            let gpu = self.layers.get(&id)?;
            let [a, _, h, _, _, _] = self.content_views(id, gpu);
            Some(if bake::anchor_reads_height(layer) { h } else { a })
        });
        let u = bake::GenUniform::new(layer, anchor.is_some());
        // Layers reuse their own generator buffer; a layer without GPU state gets a fresh one.
        let fresh;
        let buf = match self.layers.get(&layer.id) {
            Some(gpu) => {
                self.queue.write_buffer(&gpu.gen_uniform, 0, bytemuck::bytes_of(&u));
                &gpu.gen_uniform
            }
            None => {
                fresh = self.device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: Some("bake_gen"),
                    contents: bytemuck::bytes_of(&u),
                    usage: wgpu::BufferUsages::UNIFORM,
                });
                &fresh
            }
        };
        self.bakes.composite_group(&self.device, buf, &self.ids.tex.view, anchor, &self.dummy[0].view)
    }

    /// One layer's compositing pass: blends it onto `src` (the material accumulated so far)
    /// and writes the result to `dst`.
    fn composite_layer(&self, enc: &mut wgpu::CommandEncoder, layer: &Layer, gpu: &LayerGpu, src: Accum, dst: Accum) {
        let lu = layer_uniform(layer);
        self.queue.write_buffer(&gpu.uniform, 0, bytemuck::bytes_of(&lu));
        // Image / procedural fills read their resolved textures (`engine/materials.rs`).
        let [view_a, view_b, view_h, view_e, view_o, view_n] = self.content_views(layer.id, gpu);
        let bg = bind_group(&self.device, &self.layouts.composite, &[
            Res::Buf(&gpu.uniform),
            Res::View(src[0]),
            Res::View(src[1]),
            Res::View(view_a),
            Res::View(view_b),
            Res::View(view_h),
            Res::View(self.mask_view_of(layer.id, gpu)),
            Res::View(&self.bake0.view),
            Res::View(&self.bake1.view),
            Res::View(src[2]),
            Res::View(view_e),
            Res::View(view_o),
            Res::View(src[3]),
            Res::View(view_n),
        ]);
        let bake_bg = self.gen_group(layer);
        let mut pass = begin_pass(
            enc,
            "composite",
            &[color_attachment(dst[0], None), color_attachment(dst[1], None), color_attachment(dst[2], None), color_attachment(dst[3], None)],
            None,
        );
        pass.set_pipeline(&self.pipes.composite);
        pass.set_bind_group(0, &bg, &[]);
        pass.set_bind_group(1, &bake_bg, &[]);
        pass.draw(0..3, 0..1);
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
            self.fx.resize(&self.device, width, height);
            self.viewport_generation += 1;
        }
        let aspect = width as f32 / height as f32;
        let vp = cam.view_proj(aspect);
        let eye = cam.eye();
        let u = CameraUniform {
            view_proj: vp.to_cols_array_2d(),
            cam_pos: [eye.x, eye.y, eye.z, settings.env_rotation],
            params: [settings.mode.index() as f32, settings.normal_strength, self.res as f32, settings.exposure],
            viewport: [width as f32, height as f32, settings.opacity_mode.index() as f32, 0.0],
        };
        self.queue.write_buffer(&self.camera_buf, 0, bytemuck::bytes_of(&u));
        let bg = bind_group(&self.device, &self.layouts.viewport, &[
            Res::Buf(&self.camera_buf),
            Res::Samp(&self.mip_sampler),
            Res::View(&self.mat0.view),
            Res::View(&self.mat1.view),
            Res::View(&self.bake1.view),
            Res::View(&self.mat2.view),
            Res::View(&self.mat3.view),
        ]);
        self.draw_viewport(cam, settings, &bg);
        // Painting must not use a camera that changed mid-stroke.
        if self.stroke.is_none() || self.paint_view.is_none() {
            self.paint_view = Some(PaintView {
                view_proj: vp,
                eye,
                width,
                height,
                near: cam.near(),
                far: cam.far(),
                ortho: cam.ortho,
                view_dir: cam.view_dir(),
            });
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
        for f in [FMT_A, FMT_H, FMT_MASK, FMT_E, FMT_O] {
            self.blit_pipeline(f, "fs_resample");
        }
        self.blit_pipeline(FMT_MASK, "fs_invert");
    }

    /// A copy of `src` resampled to `res`×`res`. 1×1 textures (fill-layer placeholders) are
    /// returned as plain copies, since they hold no pixels.
    fn resampled(&self, src: &Tex, res: u32) -> Tex {
        let size = if src.width == 1 { 1 } else { res };
        let t = create_tex(&self.device, "resampled", size, size, src.format, LAYER_USAGE);
        let mut enc = self.device.create_command_encoder(&Default::default());
        if size == 1 {
            copy_tex(&mut enc, src, &t);
        } else {
            self.blit(&mut enc, src, &t, "fs_resample");
        }
        self.queue.submit([enc.finish()]);
        t
    }

    fn resample_layer(&self, l: &mut LayerGpu, res: u32) {
        l.a = self.resampled(&l.a, res);
        l.b = self.resampled(&l.b, res);
        l.h = self.resampled(&l.h, res);
        l.e = self.resampled(&l.e, res);
        l.o = self.resampled(&l.o, res);
        l.n = self.resampled(&l.n, res);
        l.mask = self.resampled(&l.mask, res);
    }

    /// Changes texture resolution, resampling every layer and every layer snapshot in the
    /// undo history, so the history survives the change.
    /// Resamples the GPU data of one undo step to `res` (see `set_resolution`).
    fn resample_entry(&self, entry: &mut UndoEntry, res: u32) {
        match entry {
            UndoEntry::Pixels(snap) => {
                for t in snap.textures.iter_mut() {
                    *t = self.resampled(t, res);
                }
            }
            UndoEntry::Layers { stash, .. } => {
                for l in stash.values_mut() {
                    self.resample_layer(l, res);
                }
            }
            UndoEntry::Group(steps) => {
                for step in steps.iter_mut() {
                    self.resample_entry(step, res);
                }
            }
        }
    }

    pub fn set_resolution(&mut self, res: u32) {
        if res == self.res {
            return;
        }
        self.end_stroke();
        self.prepare_blit_pipelines();
        let mut layers = std::mem::take(&mut self.layers);
        for l in layers.values_mut() {
            self.resample_layer(l, res);
        }
        self.layers = layers;
        let mut stacks = [std::mem::take(&mut self.undo_stack), std::mem::take(&mut self.redo_stack)];
        for step in stacks.iter_mut().flatten() {
            self.resample_entry(&mut step.entry, res);
        }
        [self.undo_stack, self.redo_stack] = stacks;
        self.res = res;
        let rt = Self::create_res_targets(&self.device, res);
        self.bake0 = rt.0;
        self.bake1 = rt.1;
        self.nearest = rt.2;
        self.accum = rt.3;
        self.mat0 = rt.4;
        self.mat1 = rt.5;
        self.mat2 = rt.7;
        self.mat3 = rt.8;
        self.mat_mips = [mip_views(&self.mat0), mip_views(&self.mat1), mip_views(&self.mat2), mip_views(&self.mat3)];
        self.clear_emissive_opacity();
        self.stroke_mask = rt.6;
        self.lx.free_buffers();
        self.bake();
        self.hp_invalidate();
        self.bakes_invalidate();
        self.ids_rebuild();
        self.geo_reapply();
        self.mask_fx_reset();
        self.trim_history();
        // The new targets are empty until the next composite.
        self.composite_dirty = true;
        self.revision += 1;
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

    /// One texel of a texture's top mip level, as raw bytes.
    fn read_texel(&self, tex: &Tex, x: u32, y: u32) -> Vec<u8> {
        let bpp = tex.format.block_copy_size(None).unwrap_or(4);
        let row = wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
        let buf = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("texel"),
            size: row as u64,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut enc = self.device.create_command_encoder(&Default::default());
        enc.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo {
                texture: &tex.texture,
                mip_level: 0,
                origin: wgpu::Origin3d { x: x.min(tex.width - 1), y: y.min(tex.height - 1), z: 0 },
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::TexelCopyBufferInfo {
                buffer: &buf,
                layout: wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(row), rows_per_image: None },
            },
            wgpu::Extent3d { width: 1, height: 1, depth_or_array_layers: 1 },
        );
        self.queue.submit([enc.finish()]);
        let slice = buf.slice(..);
        slice.map_async(wgpu::MapMode::Read, |r| r.expect("map failed"));
        self.device.poll(wgpu::PollType::wait_indefinitely()).expect("poll failed");
        let out = slice.get_mapped_range().expect("mapped range")[..bpp as usize].to_vec();
        buf.unmap();
        out
    }

    /// The composited material at a UV coordinate: (sRGB color, roughness, metallic, height).
    /// Composite first if the layers changed.
    pub fn sample_material(&self, uv: [f32; 2]) -> ([f32; 3], f32, f32, f32) {
        let n = self.res as f32;
        let (x, y) = ((uv[0] * n).clamp(0.0, n - 1.0) as u32, (uv[1] * n).clamp(0.0, n - 1.0) as u32);
        let a = self.read_texel(&self.mat0, x, y);
        let b = self.read_texel(&self.mat1, x, y);
        let a: &[half::f16] = bytemuck::cast_slice(&a);
        let b: &[half::f16] = bytemuck::cast_slice(&b);
        ([a[0].to_f32(), a[1].to_f32(), a[2].to_f32()], b[0].to_f32(), b[1].to_f32(), b[2].to_f32())
    }

    /// The composited emissive / opacity at a UV coordinate: (emissive rgb, opacity).
    /// Composite first if the layers changed.
    pub fn sample_material_ext(&self, uv: [f32; 2]) -> ([f32; 3], f32) {
        let n = self.res as f32;
        let (x, y) = ((uv[0] * n).clamp(0.0, n - 1.0) as u32, (uv[1] * n).clamp(0.0, n - 1.0) as u32);
        let c = self.read_texel(&self.mat2, x, y);
        let c: &[half::f16] = bytemuck::cast_slice(&c);
        ([c[0].to_f32(), c[1].to_f32(), c[2].to_f32()], c[3].to_f32())
    }

    /// Final (dilated) material: (base color rgba f16, rough/metal/height f16).
    pub fn read_material(&self) -> (Vec<half::f16>, Vec<half::f16>) {
        let a = self.read_texture(&self.mat0);
        let b = self.read_texture(&self.mat1);
        (bytemuck::cast_slice(&a).to_vec(), bytemuck::cast_slice(&b).to_vec())
    }

    /// Final (dilated) emissive and opacity: rgba f16 per texel (emissive rgb, opacity a).
    pub fn read_material_ext(&self) -> Vec<half::f16> {
        bytemuck::cast_slice(&self.read_texture(&self.mat2)).to_vec()
    }

    /// Final (dilated) normal: rg f16 per texel, the decoded tangent-space xy (-1..1) that the
    /// layers' normal channel composes to. A flat stack reads as zeros.
    pub fn read_material_normal(&self) -> Vec<half::f16> {
        bytemuck::cast_slice(&self.read_texture(&self.mat3)).to_vec()
    }

    /// The composited normal xy (decoded) at a UV coordinate. Composite first if the layers changed.
    pub fn sample_normal(&self, uv: [f32; 2]) -> [f32; 2] {
        let n = self.res as f32;
        let (x, y) = ((uv[0] * n).clamp(0.0, n - 1.0) as u32, (uv[1] * n).clamp(0.0, n - 1.0) as u32);
        let c = self.read_texel(&self.mat3, x, y);
        let c: &[half::f16] = bytemuck::cast_slice(&c);
        [c[0].to_f32(), c[1].to_f32()]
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
            e: if paint { self.read_texture(&l.e) } else { Vec::new() },
            o: if paint { self.read_texture(&l.o) } else { Vec::new() },
            n: if paint { self.read_texture(&l.n) } else { Vec::new() },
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
            // Older projects have no emissive / opacity: those layers keep them cleared.
            if px.e.len() == l.e.bytes() as usize {
                self.write_tex(&l.e, &px.e);
            }
            if px.o.len() == l.o.bytes() as usize {
                self.write_tex(&l.o, &px.o);
            }
            // Older projects have no normal: those layers keep it empty.
            if px.n.len() == l.n.bytes() as usize {
                self.write_tex(&l.n, &px.n);
            }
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
        // w: the layer's channels come from images / patterns and are resolved into textures.
        fill_vals: [f.roughness, f.metallic, f.height, en(layer.kind == LayerKind::Fill && layer.sources.is_textured())],
        fill_en: [en(f.enabled[1]), en(f.enabled[2]), en(f.enabled[3]), 0.0],
        params: [
            match layer.kind {
                LayerKind::Paint => 0.0,
                LayerKind::Fill => 1.0,
                LayerKind::Adjustment => 2.0,
                LayerKind::Filter => 3.0,
                LayerKind::Folder => 4.0,
            },
            layer.blend.index() as f32,
            layer.opacity,
            0.0,
        ],
        gen: [g.mode.index() as f32, g.level, g.contrast, en(g.invert)],
        gen2: [g.noise_scale, g.noise_amount, 0.0, 0.0],
        adj: [layer.adjust.hue, layer.adjust.saturation, layer.adjust.brightness, layer.adjust.contrast],
        adj2: [layer.adjust.roughness, layer.adjust.metallic, 0.0, 0.0],
        levels: [
            layer.adjust.levels_in[0],
            layer.adjust.levels_in[1],
            1.0 / layer.adjust.levels_gamma.max(1e-3),
            layer.adjust.levels_target.index() as f32,
        ],
        levels_out: [layer.adjust.levels_out[0], layer.adjust.levels_out[1], 0.0, 0.0],
        channel: [
            layer.channel_blend.rough.index() as f32,
            layer.channel_blend.metal.index() as f32,
            layer.height_blend().index() as f32,
            layer.channel_blend.normal.index() as f32,
        ],
        ext: [f.emissive[0], f.emissive[1], f.emissive[2], en(f.enabled_ext[0])],
        ext2: [f.opacity, en(f.enabled_ext[1]), 0.0, 0.0],
        ..gradient_uniform(layer)
    }
}

/// The gradient map, color balance, inversion and posterize/threshold fields of
/// `LayerUniform` (the filter fields are set by `Engine::layer_uniform_for`).
fn gradient_uniform(layer: &Layer) -> LayerUniform {
    let a = &layer.adjust;
    let stops = a.gradient_stops();
    let mut grad_pos = [[0.0; 4]; 2];
    let mut grad_col = [[0.0; 4]; 8];
    for (i, s) in stops.iter().enumerate() {
        grad_pos[i / 4][i % 4] = s.pos;
        grad_col[i] = [s.color[0], s.color[1], s.color[2], 0.0];
    }
    let en = |b: bool| if b { 1.0 } else { 0.0 };
    let b = a.balance;
    LayerUniform {
        grad_pos,
        grad_col,
        grad_info: [stops.len() as f32, if a.gradient_enabled { a.gradient_mix.clamp(0.0, 1.0) } else { 0.0 }, 0.0, 0.0],
        balance: [[b[0][0], b[0][1], b[0][2], 0.0], [b[1][0], b[1][1], b[1][2], 0.0], [b[2][0], b[2][1], b[2][2], 0.0]],
        post: [if a.posterize >= 2 { a.posterize as f32 } else { 0.0 }, en(a.threshold_enabled), a.threshold, 0.0],
        invert: a.invert.map(en),
        ..Default::default()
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
