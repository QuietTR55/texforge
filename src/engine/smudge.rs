//! Smudge and blur brushes. Unlike paint and erase, which combine the pre-stroke snapshot
//! with the stroke mask, these read the layer's *current* content, so a stroke feeds on
//! its own result.
//!
//! Per batch of dabs: the dabs are rendered into a scratch coverage map (the same dab pass as
//! painting, so depth, falloff, symmetry and alpha apply), the layer is copied to scratch
//! textures, and one full-texture pass writes `mix(current, filtered, coverage)`. The normal
//! apply pass never runs, and `end_stroke` pushes the pre-stroke snapshot as usual, so a
//! stroke is still one undo step.

use super::*;

const SHADER_SMUDGE: &str = include_str!("../shaders/smudge.wgsl");

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct SmudgeUniform {
    view_proj: [[f32; 4]; 4],
    /// 2D view: offset x, y, scale, uv mode (1 = 2D view).
    vparams: [f32; 4],
    /// 3D view: width, height.
    viewport: [f32; 4],
    /// Brush motion of this batch (screen px) x, y; smudge (1) or blur (0); gain.
    motion: [f32; 4],
    /// Blur radius (texels), texture size (texels), _, _.
    blur: [f32; 4],
    /// Enabled channels: color, roughness, metallic, height.
    channels: [f32; 4],
}

/// Textures sized like the layer: copies of the content and the batch coverage map.
struct Scratch {
    size: u32,
    a: Tex,
    b: Tex,
    h: Tex,
    e: Tex,
    o: Tex,
    n: Tex,
    m: Tex,
    batch: Tex,
}

struct SmudgeGpu {
    content_pipe: wgpu::RenderPipeline,
    /// The normal channel of the content write (`fs_content_n`), a pass of its own.
    content_normal_pipe: wgpu::RenderPipeline,
    mask_pipe: wgpu::RenderPipeline,
    layout: wgpu::BindGroupLayout,
    buf: wgpu::Buffer,
    sampler: wgpu::Sampler,
    scratch: Option<Scratch>,
}

/// State added by this module. `Engine` holds one of these.
#[derive(Default)]
pub struct SmudgeState {
    gpu: Option<SmudgeGpu>,
    /// Brush position at the end of the previous batch (screen px) of the current stroke.
    last: Option<[f32; 2]>,
}

impl SmudgeState {
    /// Forgets the previous batch's position; called when a stroke starts.
    pub(super) fn reset(&mut self) {
        self.last = None;
    }
}

impl Engine {
    /// Builds the pipelines and sizes the scratch textures for `res`. Created on first use.
    fn smudge_prepare(&mut self, res: u32) {
        let device = &self.device;
        let gpu = self.smudge.gpu.get_or_insert_with(|| {
            let module = shader(device, "smudge", SHADER_SMUDGE);
            let bl = bgl(device, "smudge", &[
                Bind::Uniform,
                Bind::TexFilter,
                Bind::TexFilter,
                Bind::TexFilter,
                Bind::TexFilter,
                Bind::TexLoad,
                Bind::TexLoad,
                Bind::Sampler,
                Bind::TexFilter,
                Bind::TexFilter,
                Bind::TexFilter,
            ]);
            let pl = layout(device, &bl);
            let content_pipe = make_pipeline(device, PipeDesc {
                label: "smudge_content",
                layout: &pl,
                module: &module,
                vs: "vs_fullscreen",
                fs: "fs_content",
                mesh: false,
                targets: &[target(FMT_A), target(FMT_B), target(FMT_H), target(FMT_E), target(FMT_O)],
                depth: None,
            });
            let content_normal_pipe = make_pipeline(device, PipeDesc {
                label: "smudge_content_normal",
                layout: &pl,
                module: &module,
                vs: "vs_fullscreen",
                fs: "fs_content_n",
                mesh: false,
                targets: &[target(FMT_N)],
                depth: None,
            });
            let mask_pipe = make_pipeline(device, PipeDesc {
                label: "smudge_mask",
                layout: &pl,
                module: &module,
                vs: "vs_fullscreen",
                fs: "fs_mask",
                mesh: false,
                targets: &[target(FMT_MASK)],
                depth: None,
            });
            let buf = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("smudge"),
                size: std::mem::size_of::<SmudgeUniform>() as u64,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
                label: Some("smudge"),
                address_mode_u: wgpu::AddressMode::ClampToEdge,
                address_mode_v: wgpu::AddressMode::ClampToEdge,
                mag_filter: wgpu::FilterMode::Linear,
                min_filter: wgpu::FilterMode::Linear,
                ..Default::default()
            });
            SmudgeGpu { content_pipe, content_normal_pipe, mask_pipe, layout: bl, buf, sampler, scratch: None }
        });
        if gpu.scratch.as_ref().is_none_or(|s| s.size != res) {
            let mk = |label: &str, fmt: wgpu::TextureFormat| create_tex(device, label, res, res, fmt, LAYER_USAGE);
            gpu.scratch = Some(Scratch {
                size: res,
                a: mk("smudge_a", FMT_A),
                b: mk("smudge_b", FMT_B),
                h: mk("smudge_h", FMT_H),
                e: mk("smudge_e", FMT_E),
                o: mk("smudge_o", FMT_O),
                n: mk("smudge_n", FMT_N),
                m: mk("smudge_m", FMT_MASK),
                batch: mk("smudge_batch", FMT_STROKE),
            });
        }
    }

    /// One batch of smudge or blur dabs (`stroke_dabs` with `Tool::Smudge` / `Tool::Blur`).
    pub(super) fn smudge_dabs(&mut self, dabs: &[Dab], brush: &Brush, tool: Tool) {
        let uv_mode = self.uv.stroke_uv;
        let Some(view) = (if uv_mode { self.uv.paint_view } else { self.paint_view }) else { return };
        let Some(snap) = self.stroke.as_ref() else { return };
        let (id, target) = (snap.layer, snap.target);
        let res = self.stroke_mask.width;
        let Some(layer) = self.layers.get(&id) else { return };
        let fits = layer.mask.width == res && (target == PaintTarget::Mask || layer.a.width == res);
        let (Some(first), Some(last)) = (dabs.first(), dabs.last()) else { return };
        if !fits || self.is_locked(id) {
            return;
        }
        self.smudge_prepare(res);
        let Some(vp_depth) = (if uv_mode { Some(&self.uv.dummy_depth) } else { self.vp_depth.as_ref() }) else { return };

        // Brush motion of this batch, from where the previous batch ended. Clamped to two
        // brush radii so a jump (or a long batch) can't smear the paint across the texture.
        let radius = dabs.iter().map(|d| d.radius).fold(0.0f32, f32::max).max(0.5);
        let end = [last.x, last.y];
        let start = self.smudge.last.unwrap_or([first.x, first.y]);
        let mut mv = [end[0] - start[0], end[1] - start[1]];
        let len = (mv[0] * mv[0] + mv[1] * mv[1]).sqrt();
        if len > 2.0 * radius {
            let k = 2.0 * radius / len;
            mv = [mv[0] * k, mv[1] * k];
        }
        self.smudge.last = Some(end);

        let m = &brush.material;
        let en = |b: bool| if b { 1.0 } else { 0.0 };
        let is_smudge = tool == Tool::Smudge;
        let gain = brush.opacity * if is_smudge { brush.smudge_strength.clamp(0.0, 1.0) } else { 1.0 };
        let u = SmudgeUniform {
            view_proj: view.view_proj.to_cols_array_2d(),
            vparams: [view.eye.x, view.eye.y, view.eye.z, uv_mode as u32 as f32],
            viewport: [view.width as f32, view.height as f32, 0.0, 0.0],
            motion: [mv[0], mv[1], en(is_smudge), gain],
            blur: [brush.blur_radius.max(0.0) * res as f32 / 1024.0, res as f32, 0.0, 0.0],
            channels: [en(m.enabled[0]), en(m.enabled[1]), en(m.enabled[2]), en(m.enabled[3])],
        };

        let Some(gpu) = self.smudge.gpu.as_ref() else { return };
        let Some(scratch) = gpu.scratch.as_ref() else { return };
        self.queue.write_buffer(&gpu.buf, 0, bytemuck::bytes_of(&u));

        // 1. This batch's coverage, rendered like a paint stroke's dabs.
        self.clear_tex(&scratch.batch, 0.0);
        for chunk in dabs.chunks(MAX_DABS) {
            self.dab_pass(&scratch.batch.view, false, chunk, brush, &view, uv_mode, vp_depth);
        }

        // 2. Copy the layer, then write it from the copies.
        let Some(layer) = self.layers.get(&id) else { return };
        let mut enc = self.device.create_command_encoder(&Default::default());
        let (pipe, targets, normal_pipe): (&wgpu::RenderPipeline, Vec<Option<wgpu::RenderPassColorAttachment>>, Option<&wgpu::RenderPipeline>) = match target {
            PaintTarget::Content => {
                copy_tex(&mut enc, &layer.a, &scratch.a);
                copy_tex(&mut enc, &layer.b, &scratch.b);
                copy_tex(&mut enc, &layer.h, &scratch.h);
                copy_tex(&mut enc, &layer.e, &scratch.e);
                copy_tex(&mut enc, &layer.o, &scratch.o);
                copy_tex(&mut enc, &layer.n, &scratch.n);
                (&gpu.content_pipe, vec![
                    color_attachment(&layer.a.view, None),
                    color_attachment(&layer.b.view, None),
                    color_attachment(&layer.h.view, None),
                    color_attachment(&layer.e.view, None),
                    color_attachment(&layer.o.view, None),
                ], Some(&gpu.content_normal_pipe))
            }
            PaintTarget::Mask => {
                copy_tex(&mut enc, &layer.mask, &scratch.m);
                (&gpu.mask_pipe, vec![color_attachment(&layer.mask.view, None)], None)
            }
        };
        let bg = bind_group(&self.device, &gpu.layout, &[
            Res::Buf(&gpu.buf),
            Res::View(&scratch.a.view),
            Res::View(&scratch.b.view),
            Res::View(&scratch.h.view),
            Res::View(&scratch.m.view),
            Res::View(&scratch.batch.view),
            Res::View(&self.bake0.view),
            Res::Samp(&gpu.sampler),
            Res::View(&scratch.e.view),
            Res::View(&scratch.o.view),
            Res::View(&scratch.n.view),
        ]);
        {
            let mut pass = begin_pass(&mut enc, "smudge", &targets, None);
            pass.set_pipeline(pipe);
            pass.set_bind_group(0, &bg, &[]);
            pass.draw(0..3, 0..1);
        }
        if let Some(normal_pipe) = normal_pipe {
            let mut pass = begin_pass(&mut enc, "smudge_normal", &[color_attachment(&layer.n.view, None)], None);
            pass.set_pipeline(normal_pipe);
            pass.set_bind_group(0, &bg, &[]);
            pass.draw(0..3, 0..1);
        }
        self.queue.submit([enc.finish()]);
        self.composite_dirty = true;
    }
}
