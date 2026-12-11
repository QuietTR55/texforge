//! Per-dab color / material variation (`Brush::jitter_per_dab`).
//!
//! With the flag on, every dab draws its own offsets (`jitter::draw_dab_jitter`), instead of
//! the one offset per stroke of `jitter.rs`. Painting then runs in three steps:
//! 1. `dabjit_batch` draws each batch of dabs into two offset maps at layer resolution, one
//!    RGBA8 (hue, saturation, value, roughness) and one R8 (metallic). A later dab replaces an
//!    earlier one wherever it covers a texel (`fs_jit` in `dab.wgsl`, no blending). The maps
//!    are cleared at the first batch of a stroke.
//! 2. The normal apply pass runs with the unshifted brush.
//! 3. `dabjit_recolor` rebuilds color, roughness and metallic of the painted texels from the
//!    pre-stroke snapshot with each texel's shifted brush value (`dabjit.wgsl`, the same "over"
//!    as the apply pass, so zero offsets give the same texels as the plain stroke). Like the
//!    decal, it reads the snapshot and never the layer it writes, so the stroke stays one undo
//!    step.
//!
//! Erase, smudge, clone, textured brushes and mask strokes don't vary per dab.

use super::*;
use super::jitter;
use std::cell::Cell;

const SHADER_DAB: &str = include_str!("../shaders/dab.wgsl");
const SHADER_RECOLOR: &str = include_str!("../shaders/dabjit.wgsl");

#[derive(Default)]
pub(super) struct DabJitState {
    /// `fs_jit` in dab.wgsl: writes the hue/sat/value/rough map (color 0) and the metallic map (color 1).
    pipe: Option<wgpu::RenderPipeline>,
    recolor_pipe: Option<wgpu::RenderPipeline>,
    recolor_layout: Option<wgpu::BindGroupLayout>,
    recolor_buf: Option<wgpu::Buffer>,
    /// Offset maps of the current stroke, at the stroke mask's size.
    hsvr: Option<Tex>,
    metal: Option<Tex>,
    /// The stroke the maps belong to, and how many dabs have been recorded in it.
    serial: u64,
    done: Cell<usize>,
}

impl Engine {
    /// Whether this paint call draws its variation per dab.
    pub(super) fn dab_jitter_on(&self, brush: &Brush, tool: Tool, textured: bool) -> bool {
        brush.jitter_per_dab
            && jitter::has_jitter(brush)
            && tool == Tool::Paint
            && !textured
            && matches!(self.stroke.as_ref().map(|s| s.target), Some(PaintTarget::Content))
    }

    fn ensure_dabjit_pipes(&mut self) {
        if self.dabjit.pipe.is_some() {
            return;
        }
        let m_dab = shader(&self.device, "dab_jitter", SHADER_DAB);
        let l_dab = layout(&self.device, &self.layouts.dab);
        self.dabjit.pipe = Some(make_pipeline(&self.device, PipeDesc {
            label: "dab_jitter",
            layout: &l_dab,
            module: &m_dab,
            vs: "vs_dab",
            fs: "fs_jit",
            mesh: true,
            targets: &[target(wgpu::TextureFormat::Rgba8Unorm), target(wgpu::TextureFormat::R8Unorm)],
            depth: None,
        }));
        let recolor_layout = bgl(&self.device, "dabjit_recolor", &[Bind::Uniform, Bind::TexLoad, Bind::TexLoad, Bind::TexLoad, Bind::TexLoad, Bind::TexLoad]);
        let m_recolor = shader(&self.device, "dabjit_recolor", SHADER_RECOLOR);
        let l_recolor = layout(&self.device, &recolor_layout);
        self.dabjit.recolor_pipe = Some(make_pipeline(&self.device, PipeDesc {
            label: "dabjit_recolor",
            layout: &l_recolor,
            module: &m_recolor,
            vs: "vs_fullscreen",
            fs: "fs_recolor",
            mesh: false,
            targets: &[target(FMT_A), target(FMT_B)],
            depth: None,
        }));
        self.dabjit.recolor_layout = Some(recolor_layout);
        self.dabjit.recolor_buf = Some(self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("dabjit_recolor_uniform"),
            size: 48,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        }));
    }

    /// Prepares the offset maps of the current stroke before its first batch: pipelines, maps
    /// at the stroke mask's size, and the dab count reset for a new stroke.
    pub(super) fn dabjit_begin(&mut self) {
        self.ensure_dabjit_pipes();
        let (w, h) = (self.stroke_mask.width, self.stroke_mask.height);
        if self.dabjit.serial != self.stroke_serial {
            self.dabjit.serial = self.stroke_serial;
            self.dabjit.done.set(0);
        }
        if self.dabjit.hsvr.as_ref().is_none_or(|t| t.width != w || t.height != h) {
            self.dabjit.hsvr = Some(create_tex(&self.device, "dabjit_hsvr", w, h, wgpu::TextureFormat::Rgba8Unorm, LAYER_USAGE));
            self.dabjit.metal = Some(create_tex(&self.device, "dabjit_metal", w, h, wgpu::TextureFormat::R8Unorm, LAYER_USAGE));
        }
    }

    /// Draws the offsets of one batch of dabs into the stroke's offset maps (see the module doc).
    /// `dabjit_begin` must have run for this stroke.
    pub(super) fn dabjit_batch(&self, chunk: &[Dab], brush: &Brush, view: &PaintView, uv_mode: bool, vp_depth: &Tex) {
        let done = self.dabjit.done.get();
        let first = done == 0;
        let mut u = self.dab_uniform(chunk, brush, view, uv_mode);
        for k in 0..chunk.len() {
            let o = jitter::draw_dab_jitter(brush, self.stroke_serial, (done + k) as u64);
            u.jit[k] = [o[0], o[1], o[2], o[3]];
            u.jit2[k] = [o[4], 0.0, 0.0, 0.0];
        }
        self.dabjit.done.set(done + chunk.len());
        self.queue.write_buffer(&self.paint_buf, 0, bytemuck::bytes_of(&u));
        let st = &self.dabjit;
        let (Some(hsvr), Some(metal), Some(pipe)) = (st.hsvr.as_ref(), st.metal.as_ref(), st.pipe.as_ref()) else { return };
        let bg = bind_group(&self.device, &self.layouts.dab, &[
            Res::Buf(&self.paint_buf),
            Res::View(&vp_depth.view),
            Res::View(&self.brush_alpha.view),
            Res::Samp(&self.mip_sampler),
            Res::View(self.stencil_view()),
            Res::View(self.paint_mask_view()),
        ]);
        let clear = first.then_some([0.0; 4]);
        let mut enc = self.device.create_command_encoder(&Default::default());
        {
            let mut pass = begin_pass(&mut enc, "dabjit", &[color_attachment(&hsvr.view, clear), color_attachment(&metal.view, clear)], None);
            pass.set_pipeline(pipe);
            pass.set_bind_group(0, &bg, &[]);
            pass.set_vertex_buffer(0, self.mesh_gpu.vbuf.slice(..));
            pass.set_index_buffer(self.mesh_gpu.ibuf.slice(..), wgpu::IndexFormat::Uint32);
            pass.draw_indexed(0..self.mesh_gpu.index_count, 0, 0..chunk.len() as u32);
        }
        self.queue.submit([enc.finish()]);
    }

    /// Rebuilds the stroke's painted texels with their per-dab offsets. Runs after `apply_stroke`.
    pub(super) fn dabjit_recolor(&self, brush: &Brush) {
        let (Some(snap), Some(pipe), Some(layout), Some(buf)) =
            (self.stroke.as_ref(), self.dabjit.recolor_pipe.as_ref(), self.dabjit.recolor_layout.as_ref(), self.dabjit.recolor_buf.as_ref())
        else {
            return;
        };
        let (Some(hsvr), Some(metal)) = (self.dabjit.hsvr.as_ref(), self.dabjit.metal.as_ref()) else { return };
        let Some(layer) = self.layers.get(&snap.layer) else { return };
        let m = &brush.material;
        let en = |b: bool| if b { 1.0 } else { 0.0 };
        let ru = [
            m.color[0], m.color[1], m.color[2], brush.opacity, //
            m.roughness, m.metallic, 0.0, 0.0, //
            en(m.enabled[0]), en(m.enabled[1]), en(m.enabled[2]), 0.0,
        ];
        self.queue.write_buffer(buf, 0, bytemuck::cast_slice(&ru));
        let bg = bind_group(&self.device, layout, &[
            Res::Buf(buf),
            Res::View(&self.stroke_mask.view),
            Res::View(&snap.textures[0].view),
            Res::View(&snap.textures[1].view),
            Res::View(&hsvr.view),
            Res::View(&metal.view),
        ]);
        let mut enc = self.device.create_command_encoder(&Default::default());
        {
            let mut pass = begin_pass(&mut enc, "dabjit_recolor", &[color_attachment(&layer.a.view, None), color_attachment(&layer.b.view, None)], None);
            pass.set_pipeline(pipe);
            pass.set_bind_group(0, &bg, &[]);
            pass.draw(0..3, 0..1);
        }
        self.queue.submit([enc.finish()]);
    }
}
