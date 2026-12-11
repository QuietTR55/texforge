//! Brush behavior beyond the basic round dab: dab shaping (pen pressure, flow jitter,
//! spacing relative to the jittered size), screen-space stencils and the clone tool.
//!
//! `Dab` itself stays a plain position/size/strength/angle record. Pressure and jitter are
//! folded into its `radius` and `strength` by `Brush::make_dab`, so existing callers keep
//! working and the shaders need no per-dab pressure field.

use super::*;
use crate::alpha::Rng;
use anyhow::{Context, Result};
use std::path::Path;

// --------------------------------------------------------------------------------------------
// Dab shaping

impl Brush {
    /// Maps raw pen pressure (0..1) through the brush's response curve to a 0..1 factor.
    /// Pressure 1 (what a mouse reports) always gives exactly 1.
    pub fn pressure_factor(&self, pressure: f32) -> f32 {
        let p = pressure.clamp(0.0, 1.0).powf(self.pressure_curve.max(0.05));
        let min = self.pressure_min.clamp(0.0, 1.0);
        1.0 - (1.0 - p) * (1.0 - min)
    }

    /// Builds one dab at `pos` (viewport pixels) for a brush of `radius_px`, moving along
    /// `dir`. Applies the brush's rotation, size / angle / flow jitter, scatter and pen
    /// pressure. Returns the dab and the distance (pixels) to the next dab, which follows
    /// the dab's own jittered size, so small dabs are packed closer together.
    pub fn make_dab(&self, rng: &mut Rng, pos: [f32; 2], radius_px: f32, dir: [f32; 2], pressure: f32) -> (Dab, f32) {
        let mut angle = self.angle.to_radians();
        if self.follow_stroke {
            angle += dir[1].atan2(dir[0]);
        }
        angle += rng.signed() * self.angle_jitter * std::f32::consts::PI;
        let k = self.pressure_factor(pressure);
        let mut radius = radius_px * (1.0 - self.size_jitter * rng.unit());
        if self.pressure_size {
            radius *= k;
        }
        let radius = radius.max(0.5);
        let (ox, oy) = (rng.signed() * self.scatter * radius, rng.signed() * self.scatter * radius);
        let mut strength = self.flow * (1.0 - self.flow_jitter * rng.unit());
        if self.pressure_flow {
            strength *= k;
        }
        let dab = Dab { x: pos[0] + ox, y: pos[1] + oy, radius, strength, angle };
        (dab, (radius * self.spacing).max(1.0))
    }
}

// --------------------------------------------------------------------------------------------
// Stencil

/// A grayscale image that multiplies the brush strength by its value at the dab's screen
/// position. White passes paint, black blocks it.
#[derive(Clone, Debug, PartialEq)]
pub struct StencilImage {
    pub name: String,
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u8>,
}

/// Longest side kept after loading.
const MAX_STENCIL_SIDE: u32 = 2048;

impl StencilImage {
    /// Loads any image the `image` crate reads. The value is luminance times alpha, so
    /// transparent areas block paint. Large images are scaled down.
    pub fn load(path: &Path) -> Result<StencilImage> {
        let img = image::open(path).with_context(|| format!("reading {}", path.display()))?;
        let longest = img.width().max(img.height());
        let img = if longest > MAX_STENCIL_SIDE {
            let k = MAX_STENCIL_SIDE as f32 / longest as f32;
            img.resize_exact(
                ((img.width() as f32 * k) as u32).max(1),
                ((img.height() as f32 * k) as u32).max(1),
                image::imageops::FilterType::Triangle,
            )
        } else {
            img
        };
        let la = img.to_luma_alpha8();
        let pixels = la.pixels().map(|p| ((p.0[0] as u32 * p.0[1] as u32 + 127) / 255) as u8).collect();
        let name = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| "Stencil".into());
        Ok(StencilImage { name, width: la.width(), height: la.height(), pixels })
    }

    pub fn from_pixels(name: &str, width: u32, height: u32, pixels: Vec<u8>) -> StencilImage {
        assert_eq!(pixels.len(), (width * height) as usize, "stencil pixel count");
        StencilImage { name: name.into(), width, height, pixels }
    }

    pub fn aspect(&self) -> f32 {
        self.width as f32 / self.height.max(1) as f32
    }
}

/// Where the stencil sits on the screen. Everything is in viewport pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct StencilParams {
    /// Center of the image.
    pub center: [f32; 2],
    /// Size of one copy of the image.
    pub size: [f32; 2],
    /// Clockwise rotation in radians.
    pub rotation: f32,
    /// Repeat the image over the whole screen instead of masking everything outside it.
    pub tile: bool,
    /// Paint where the image is black.
    pub invert: bool,
    /// 0..1: how strongly the stencil blocks paint (1 = fully).
    pub strength: f32,
}

impl Default for StencilParams {
    fn default() -> Self {
        StencilParams { center: [0.0; 2], size: [256.0; 2], rotation: 0.0, tile: false, invert: false, strength: 1.0 }
    }
}

// --------------------------------------------------------------------------------------------
// Clone

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct CloneUniform {
    view_proj: [[f32; 4]; 4],
    /// width, height, source offset x, y
    viewport: [f32; 4],
    /// stroke opacity
    params: [f32; 4],
    channels: [f32; 4],
    /// 2D view only: uv offset x, y (source = uv + offset), 1 = UV mode, _
    uv: [f32; 4],
    /// Emissive enabled, opacity enabled, _, _: which of E / O the clone copies.
    ext: [f32; 4],
}

struct CloneGpu {
    uvmap_pipe: wgpu::RenderPipeline,
    apply_pipe: wgpu::RenderPipeline,
    /// The 2D view's apply: the source is a UV offset, so no screen-to-UV map is needed.
    apply_pipe_uv: wgpu::RenderPipeline,
    /// The normal channel of a clone stroke (`fs_clone_n` / `fs_clone_uv_n`), a pass of its own.
    apply_normal: wgpu::RenderPipeline,
    apply_normal_uv: wgpu::RenderPipeline,
    uvmap_layout: wgpu::BindGroupLayout,
    apply_layout: wgpu::BindGroupLayout,
    buf: wgpu::Buffer,
    sampler: wgpu::Sampler,
    /// Viewport-sized screen-to-UV lookup and the depth buffer it renders with.
    targets: Option<(Tex, Tex)>,
}

/// State added by this module. `Engine` holds one of these.
#[derive(Default)]
pub struct BrushExt {
    stencil: Option<Tex>,
    stencil_params: Option<StencilParams>,
    clone_offset: Option<[f32; 2]>,
    clone: Option<CloneGpu>,
    /// The 2D view's stencil placement, in 2D-view pixels (independent of `stencil_params`).
    stencil_params_uv: Option<StencilParams>,
    /// The 2D view's clone source: UV offset from the painted texel to its source.
    clone_offset_uv: Option<[f32; 2]>,
}

impl Engine {
    /// Uploads the stencil image, or removes it with `None`. Placement is set separately
    /// with `set_stencil_params`.
    pub fn set_stencil(&mut self, image: Option<&StencilImage>) {
        self.ext.stencil = image.map(|img| {
            let tex = create_tex(&self.device, "stencil", img.width, img.height, FMT_MASK, LAYER_USAGE);
            self.write_tex(&tex, &img.pixels);
            tex
        });
        if image.is_none() {
            self.ext.stencil_params = None;
            self.ext.stencil_params_uv = None;
        }
    }

    /// Places the stencil in the 3D viewport, or switches it off there with `None`. Has no
    /// effect without an image. Takes effect on the next `stroke_dabs`.
    pub fn set_stencil_params(&mut self, params: Option<StencilParams>) {
        self.ext.stencil_params = params;
    }

    /// Places the stencil in the 2D view, in the view's pixels (the same units as
    /// `UvView`: a texel's pixel is `UvView::uv_to_px`). Independent of the 3D placement.
    pub fn set_stencil_params_uv(&mut self, params: Option<StencilParams>) {
        self.ext.stencil_params_uv = params;
    }

    /// The placement for the 3D view (`uv = false`) or the 2D view (`uv = true`).
    pub fn stencil_params(&self, uv: bool) -> Option<StencilParams> {
        if uv { self.ext.stencil_params_uv } else { self.ext.stencil_params }
    }

    pub fn has_stencil(&self) -> bool {
        self.ext.stencil.is_some()
    }

    /// The `stencil` block of `PaintUniform`, for the 3D view or the 2D view.
    pub(super) fn stencil_uniform(&self, uv: bool) -> [[f32; 4]; 3] {
        let (Some(_), Some(p)) = (&self.ext.stencil, self.stencil_params(uv)) else {
            return [[0.0; 4]; 3];
        };
        let size = [p.size[0].max(1.0), p.size[1].max(1.0)];
        let flags = p.tile as u32 | (p.invert as u32) << 1;
        [
            [p.center[0], p.center[1], size[0], size[1]],
            [p.rotation.cos(), p.rotation.sin(), 1.0, flags as f32],
            [p.strength.clamp(0.0, 1.0), 0.0, 0.0, 0.0],
        ]
    }

    /// The view bound to the dab pass's stencil slot (a placeholder when there is no image).
    pub(super) fn stencil_view(&self) -> &wgpu::TextureView {
        self.ext.stencil.as_ref().map(|t| &t.view).unwrap_or(&self.dummy[0].view)
    }

    // ----------------------------------------------------------------------------------------
    // Clone

    /// Sets where the clone tool reads from, as a screen-space offset in viewport pixels
    /// from the painted point to the source point (source = destination + offset). `None`
    /// disables cloning: `stroke_dabs` with `Tool::Clone` then does nothing.
    pub fn set_clone_offset(&mut self, offset: Option<[f32; 2]>) {
        self.ext.clone_offset = offset;
    }

    pub fn clone_offset(&self) -> Option<[f32; 2]> {
        self.ext.clone_offset
    }

    /// Sets the 2D view's clone source as a UV offset: the source of texel `uv` is
    /// `uv + offset`. `None` disables cloning in the 2D view. Independent of the 3D source.
    pub fn set_clone_offset_uv(&mut self, offset: Option<[f32; 2]>) {
        self.ext.clone_offset_uv = offset;
    }

    pub fn clone_offset_uv(&self) -> Option<[f32; 2]> {
        self.ext.clone_offset_uv
    }

    /// Builds what a clone stroke needs. False if the stroke can't clone (no source offset
    /// for its view, no stroke, or a mask stroke: clone copies layer content). `uv` selects
    /// the 2D view's source; that path needs no camera.
    pub(super) fn prepare_clone(&mut self, uv: bool) -> bool {
        let content = self.stroke.as_ref().is_some_and(|s| s.target == PaintTarget::Content);
        let has_source = if uv { self.ext.clone_offset_uv.is_some() } else { self.ext.clone_offset.is_some() };
        let (true, true) = (content, has_source) else { return false };
        let view = self.paint_view;
        if !uv && view.is_none() {
            return false;
        }
        let device = &self.device;
        let gpu = self.ext.clone.get_or_insert_with(|| {
            let module = shader(device, "clone", include_str!("../shaders/clone.wgsl"));
            let uvmap_layout = bgl(device, "clone_uvmap", &[Bind::Uniform]);
            let apply_layout = bgl(
                device,
                "clone_apply",
                &[
                    Bind::Uniform,
                    Bind::TexLoad,
                    Bind::TexFilter,
                    Bind::TexFilter,
                    Bind::TexFilter,
                    Bind::TexLoad,
                    Bind::TexLoad,
                    Bind::Sampler,
                    Bind::TexFilter,
                    Bind::TexFilter,
                    Bind::TexFilter,
                ],
            );
            let depth = wgpu::DepthStencilState {
                format: FMT_DEPTH,
                depth_write_enabled: Some(true),
                depth_compare: Some(wgpu::CompareFunction::Less),
                stencil: Default::default(),
                bias: Default::default(),
            };
            let uvmap_pipe = make_pipeline(device, PipeDesc {
                label: "clone_uvmap",
                layout: &layout(device, &uvmap_layout),
                module: &module,
                vs: "vs_uvmap",
                fs: "fs_uvmap",
                mesh: true,
                targets: &[target(FMT_UVMAP)],
                depth: Some(depth),
            });
            let apply_pl = layout(device, &apply_layout);
            let apply_pipe = make_pipeline(device, PipeDesc {
                label: "clone_apply",
                layout: &apply_pl,
                module: &module,
                vs: "vs_fullscreen",
                fs: "fs_clone",
                mesh: false,
                targets: &[target(FMT_A), target(FMT_B), target(FMT_H), target(FMT_E), target(FMT_O)],
                depth: None,
            });
            let normal_pipe = |label: &str, fs: &str| make_pipeline(device, PipeDesc {
                label,
                layout: &apply_pl,
                module: &module,
                vs: "vs_fullscreen",
                fs,
                mesh: false,
                targets: &[target(FMT_N)],
                depth: None,
            });
            let apply_normal = normal_pipe("clone_apply_normal", "fs_clone_n");
            let apply_normal_uv = normal_pipe("clone_apply_normal_uv", "fs_clone_uv_n");
            let apply_pipe_uv = make_pipeline(device, PipeDesc {
                label: "clone_apply_uv",
                layout: &apply_pl,
                module: &module,
                vs: "vs_fullscreen",
                fs: "fs_clone_uv",
                mesh: false,
                targets: &[target(FMT_A), target(FMT_B), target(FMT_H), target(FMT_E), target(FMT_O)],
                depth: None,
            });
            let buf = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("clone"),
                size: std::mem::size_of::<CloneUniform>() as u64,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
                label: Some("clone"),
                address_mode_u: wgpu::AddressMode::ClampToEdge,
                address_mode_v: wgpu::AddressMode::ClampToEdge,
                mag_filter: wgpu::FilterMode::Linear,
                min_filter: wgpu::FilterMode::Linear,
                ..Default::default()
            });
            CloneGpu { uvmap_pipe, apply_pipe, apply_pipe_uv, apply_normal, apply_normal_uv, uvmap_layout, apply_layout, buf, sampler, targets: None }
        });
        if let (false, Some(view)) = (uv, view) {
            if gpu.targets.as_ref().is_none_or(|(t, _)| t.width != view.width || t.height != view.height) {
            let uvmap = create_tex(
                device,
                "clone_uvmap",
                view.width,
                view.height,
                FMT_UVMAP,
                wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            );
            let depth = create_tex(device, "clone_depth", view.width, view.height, FMT_DEPTH, wgpu::TextureUsages::RENDER_ATTACHMENT);
            gpu.targets = Some((uvmap, depth));
            }
        }
        true
    }

    /// Re-applies the stroke as a clone: records the screen-to-UV pass and the clone apply
    /// pass into `enc`. Reads only the pre-stroke snapshot, so a stroke never samples its
    /// own paint. Requires `prepare_clone` to have returned true for the same view. In the
    /// 2D view (`stroke_uv`) the source is a UV offset: no screen-to-UV pass.
    pub(super) fn apply_clone(&self, enc: &mut wgpu::CommandEncoder, layer: &LayerGpu, snap: &Snapshot, view: &PaintView, brush: &Brush) {
        let uv = self.uv.stroke_uv;
        let Some(gpu) = &self.ext.clone else { return };
        let m = &brush.material;
        let en = |b: bool| if b { 1.0 } else { 0.0 };
        let (offset, mut u) = if uv {
            let Some(o) = self.ext.clone_offset_uv else { return };
            (o, CloneUniform::zeroed())
        } else {
            let Some(o) = self.ext.clone_offset else { return };
            (o, CloneUniform {
                view_proj: view.view_proj.to_cols_array_2d(),
                viewport: [view.width as f32, view.height as f32, o[0], o[1]],
                ..CloneUniform::zeroed()
            })
        };
        u.params = [brush.opacity, 0.0, 0.0, 0.0];
        u.channels = [en(m.enabled[0]), en(m.enabled[1]), en(m.enabled[2]), en(m.enabled[3])];
        u.uv = [offset[0], offset[1], en(uv), 0.0];
        u.ext = [en(m.enabled_ext[0]), en(m.enabled_ext[1]), en(brush.normal), 0.0];
        self.queue.write_buffer(&gpu.buf, 0, bytemuck::bytes_of(&u));

        let uvmap = match (&gpu.targets, uv) {
            (Some((uvmap, depth)), false) => (uvmap, depth),
            (_, true) => {
                // The screen-to-UV map is unused by the UV apply: bind the stroke's own mask.
                let mut pass = begin_pass(
                    enc,
                    "clone_apply_uv",
                    &clone_targets(layer),
                    None,
                );
                let bg = bind_group(&self.device, &gpu.apply_layout, &[
                    Res::Buf(&gpu.buf),
                    Res::View(&self.stroke_mask.view),
                    Res::View(&snap.textures[0].view),
                    Res::View(&snap.textures[1].view),
                    Res::View(&snap.textures[2].view),
                    Res::View(&self.bake0.view),
                    Res::View(&self.stroke_mask.view),
                    Res::Samp(&gpu.sampler),
                    Res::View(&snap.textures[3].view),
                    Res::View(&snap.textures[4].view),
                    Res::View(&snap.textures[5].view),
                ]);
                pass.set_pipeline(&gpu.apply_pipe_uv);
                pass.set_bind_group(0, &bg, &[]);
                pass.draw(0..3, 0..1);
                drop(pass);
                let mut pass = begin_pass(enc, "clone_apply_normal_uv", &[color_attachment(&layer.n.view, None)], None);
                pass.set_pipeline(&gpu.apply_normal_uv);
                pass.set_bind_group(0, &bg, &[]);
                pass.draw(0..3, 0..1);
                return;
            }
            _ => return,
        };
        let (uvmap, depth) = uvmap;

        let bg = bind_group(&self.device, &gpu.uvmap_layout, &[Res::Buf(&gpu.buf)]);
        {
            let mut pass = begin_pass(
                enc,
                "clone_uvmap",
                &[color_attachment(&uvmap.view, Some([0.0; 4]))],
                Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &depth.view,
                    depth_ops: Some(wgpu::Operations { load: wgpu::LoadOp::Clear(1.0), store: wgpu::StoreOp::Discard }),
                    stencil_ops: None,
                }),
            );
            pass.set_pipeline(&gpu.uvmap_pipe);
            pass.set_bind_group(0, &bg, &[]);
            pass.set_vertex_buffer(0, self.mesh_gpu.vbuf.slice(..));
            pass.set_index_buffer(self.mesh_gpu.ibuf.slice(..), wgpu::IndexFormat::Uint32);
            pass.draw_indexed(0..self.mesh_gpu.index_count, 0, 0..1);
        }
        let bg = bind_group(&self.device, &gpu.apply_layout, &[
            Res::Buf(&gpu.buf),
            Res::View(&self.stroke_mask.view),
            Res::View(&snap.textures[0].view),
            Res::View(&snap.textures[1].view),
            Res::View(&snap.textures[2].view),
            Res::View(&self.bake0.view),
            Res::View(&uvmap.view),
            Res::Samp(&gpu.sampler),
            Res::View(&snap.textures[3].view),
            Res::View(&snap.textures[4].view),
            Res::View(&snap.textures[5].view),
        ]);
        let mut pass = begin_pass(enc, "clone_apply", &clone_targets(layer), None);
        pass.set_pipeline(&gpu.apply_pipe);
        pass.set_bind_group(0, &bg, &[]);
        pass.draw(0..3, 0..1);
        drop(pass);
        let mut pass = begin_pass(enc, "clone_apply_normal", &[color_attachment(&layer.n.view, None)], None);
        pass.set_pipeline(&gpu.apply_normal);
        pass.set_bind_group(0, &bg, &[]);
        pass.draw(0..3, 0..1);
    }
}

/// The five color attachments of a clone pass: A, B, H, E, O of the layer (the normal is its own pass).
fn clone_targets(layer: &LayerGpu) -> [Option<wgpu::RenderPassColorAttachment<'_>>; 5] {
    [
        color_attachment(&layer.a.view, None),
        color_attachment(&layer.b.view, None),
        color_attachment(&layer.h.view, None),
        color_attachment(&layer.e.view, None),
        color_attachment(&layer.o.view, None),
    ]
}

/// The UV offset (source = texel + offset) a 2D clone stroke uses. `press` is the stroke's
/// first texel, `source` the Ctrl+clicked point. With "Aligned", a stroke continues the
/// `previous` offset of its run; otherwise (or on the first stroke of a run) it is measured
/// again from its own press point.
pub fn clone_offset_uv_for_stroke(source: [f32; 2], press: [f32; 2], previous: Option<[f32; 2]>, aligned: bool) -> [f32; 2] {
    match previous.filter(|_| aligned) {
        Some(o) => o,
        None => [source[0] - press[0], source[1] - press[1]],
    }
}

/// Screen-to-UV lookup for the clone tool. Full float: f16 would be a texel or two off at
/// 2048² and above.
const FMT_UVMAP: wgpu::TextureFormat = wgpu::TextureFormat::Rgba32Float;
