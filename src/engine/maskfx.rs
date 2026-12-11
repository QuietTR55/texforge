//! Destructive effects on a layer's mask: blur, levels, grow / shrink, sharpen and a linear
//! gradient fill (`shaders/maskfx.wgsl`). Each call is one undo step ("Mask blur", ...) and
//! refuses locked layers. The effects read the mask as it is (no UV-island awareness: the
//! filters sample neighbouring texels in the mask's own grid, so a blur or grow can bleed
//! across a seam between islands by up to the filter radius).
//!
//! Separable filters (blur, grow / shrink) run as two passes through one scratch R8 texture:
//! horizontal, then vertical. Every pass reads from a snapshot or the scratch and writes to the
//! scratch or the mask, so no texture is read and written in the same pass.

use super::*;

const SHADER_MASKFX: &str = include_str!("../shaders/maskfx.wgsl");

/// Largest grow / shrink distance and blur radius, in texels.
const MAX_GROW: i32 = 32;
const MAX_BLUR: f32 = 64.0;

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct MaskFxUniform {
    dir: [f32; 4],
    p: [f32; 4],
    q: [f32; 4],
}

/// Which fragment entry point a pass runs.
#[derive(Clone, Copy)]
enum FxKind {
    Blur,
    Morph,
    Sharpen,
    Levels,
    Gradient,
}

/// One pass of an effect: its kind and uniform.
type FxPass = (FxKind, MaskFxUniform);

/// Mask-effect pipelines, one field on `Engine`.
pub(super) struct MaskFxState {
    layout: wgpu::BindGroupLayout,
    buf: wgpu::Buffer,
    blur: wgpu::RenderPipeline,
    morph: wgpu::RenderPipeline,
    sharpen: wgpu::RenderPipeline,
    levels: wgpu::RenderPipeline,
    gradient: wgpu::RenderPipeline,
}

impl MaskFxState {
    pub(super) fn new(device: &wgpu::Device) -> MaskFxState {
        let module = shader(device, "maskfx", SHADER_MASKFX);
        let bgl_layout = bgl(device, "maskfx", &[Bind::Uniform, Bind::TexLoad]);
        let pl = layout(device, &bgl_layout);
        let pipe = |label: &str, fs: &str| {
            make_pipeline(device, PipeDesc { label, layout: &pl, module: &module, vs: "vs_fullscreen", fs, mesh: false, targets: &[target(FMT_MASK)], depth: None })
        };
        let buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("maskfx"),
            size: std::mem::size_of::<MaskFxUniform>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        MaskFxState {
            blur: pipe("mask_blur", "fs_blur"),
            morph: pipe("mask_morph", "fs_morph"),
            sharpen: pipe("mask_sharpen", "fs_sharpen"),
            levels: pipe("mask_levels", "fs_levels"),
            gradient: pipe("mask_gradient", "fs_gradient"),
            layout: bgl_layout,
            buf,
        }
    }

    fn pipe(&self, kind: FxKind) -> &wgpu::RenderPipeline {
        match kind {
            FxKind::Blur => &self.blur,
            FxKind::Morph => &self.morph,
            FxKind::Sharpen => &self.sharpen,
            FxKind::Levels => &self.levels,
            FxKind::Gradient => &self.gradient,
        }
    }
}

impl Engine {
    /// Whether a mask effect may write layer `id`.
    fn mask_fx_writable(&self, doc: &Document, id: LayerId) -> bool {
        doc.layer(id).is_some_and(|l| !l.locked) && !self.is_locked(id) && self.layers.contains_key(&id)
    }

    /// Runs `passes` over the mask of layer `id` (the first reads a snapshot of the mask, the
    /// last writes the mask, any pass in between goes through a scratch texture), then pushes
    /// one undo step. Returns false when the layer can't be written.
    fn mask_fx_run(&mut self, doc: &Document, id: LayerId, label: &'static str, passes: &[FxPass]) -> bool {
        if passes.is_empty() || !self.mask_fx_writable(doc, id) {
            return false;
        }
        let Some(gpu) = self.layers.get(&id) else { return false };
        let (w, h) = (gpu.mask.width, gpu.mask.height);
        let mut enc = self.device.create_command_encoder(&Default::default());
        let snap = self.snapshot_textures(&mut enc, gpu, PaintTarget::Mask);
        self.queue.submit([enc.finish()]);
        let scratch = create_tex(&self.device, "mask_fx_tmp", w, h, FMT_MASK, LAYER_USAGE);
        let state = &self.maskfx;
        let n = passes.len();
        for (i, (kind, u)) in passes.iter().enumerate() {
            let src = if i == 0 { &snap[0] } else { &scratch };
            let dst = if i + 1 == n { &gpu.mask } else { &scratch };
            let uniform = MaskFxUniform { dir: [u.dir[0], u.dir[1], w as f32, h as f32], ..*u };
            self.queue.write_buffer(&state.buf, 0, bytemuck::bytes_of(&uniform));
            let bg = bind_group(&self.device, &state.layout, &[Res::Buf(&state.buf), Res::View(&src.view)]);
            let mut enc = self.device.create_command_encoder(&Default::default());
            {
                let mut p = begin_pass(&mut enc, "mask_fx", &[color_attachment(&dst.view, None)], None);
                p.set_pipeline(state.pipe(*kind));
                p.set_bind_group(0, &bg, &[]);
                p.draw(0..3, 0..1);
            }
            self.queue.submit([enc.finish()]);
        }
        self.push_undo(UndoEntry::Pixels(Snapshot { layer: id, target: PaintTarget::Mask, textures: snap }), label);
        self.composite_dirty = true;
        true
    }

    /// Two-pass separable filter: horizontal then vertical.
    fn separable(kind: FxKind, p: [f32; 4]) -> [FxPass; 2] {
        [
            (kind, MaskFxUniform { dir: [1.0, 0.0, 0.0, 0.0], p, q: [0.0; 4] }),
            (kind, MaskFxUniform { dir: [0.0, 1.0, 0.0, 0.0], p, q: [0.0; 4] }),
        ]
    }

    /// Gaussian blur of the mask. `radius` is the reach in texels (clamped to 0.5..=64): the
    /// kernel extends `radius` texels on each side.
    pub fn mask_blur(&mut self, doc: &Document, id: LayerId, radius: f32) -> bool {
        let radius = radius.clamp(0.5, MAX_BLUR);
        let sigma = radius / 3.0;
        self.mask_fx_run(doc, id, "Mask blur", &Self::separable(FxKind::Blur, [sigma, 0.0, 0.0, 0.0]))
    }

    /// Levels on the mask: the input window `[black, white]` (in 0..1), a midtone gamma
    /// (values above 1 brighten the midtones), and the output window `[black, white]`.
    pub fn mask_levels(&mut self, doc: &Document, id: LayerId, input: [f32; 2], gamma: f32, output: [f32; 2]) -> bool {
        let in_black = input[0].clamp(0.0, 1.0);
        let in_white = input[1].clamp(in_black + 1e-3, 1.0);
        let gamma = gamma.clamp(0.01, 10.0);
        let out_black = output[0].clamp(0.0, 1.0);
        let out_white = output[1].clamp(0.0, 1.0);
        let u = MaskFxUniform {
            dir: [0.0; 4],
            p: [in_black, in_white, gamma, out_black],
            q: [out_white, 0.0, 0.0, 0.0],
        };
        self.mask_fx_run(doc, id, "Mask levels", &[(FxKind::Levels, u)])
    }

    /// Grows the mask (`px` > 0, a max filter) or shrinks it (`px` < 0, a min filter) by
    /// `|px|` texels on every side, at most 32. A square window, so a painted square grows
    /// into a larger square. `px` = 0 does nothing and returns false.
    pub fn mask_grow(&mut self, doc: &Document, id: LayerId, px: i32) -> bool {
        if px == 0 {
            return false;
        }
        let radius = px.abs().min(MAX_GROW) as f32;
        let dilate = if px > 0 { 1.0 } else { 0.0 };
        let label = if px > 0 { "Mask grow" } else { "Mask shrink" };
        self.mask_fx_run(doc, id, label, &Self::separable(FxKind::Morph, [radius, dilate, 0.0, 0.0]))
    }

    /// Unsharp mask on the mask: `v + amount * (v - blur(v))` with a 3x3 blur, clamped to 0..1.
    pub fn mask_sharpen(&mut self, doc: &Document, id: LayerId, amount: f32) -> bool {
        let u = MaskFxUniform { dir: [0.0; 4], p: [amount.clamp(0.0, 8.0), 0.0, 0.0, 0.0], q: [0.0; 4] };
        self.mask_fx_run(doc, id, "Mask sharpen", &[(FxKind::Sharpen, u)])
    }

    /// Fills the mask with a linear gradient: 0 at `from`, 1 at `to`, clamped beyond. Both
    /// points are in the mask's UV space (uv (0,0) is texel (0,0)). `from == to` is refused.
    pub fn mask_gradient(&mut self, doc: &Document, id: LayerId, from: [f32; 2], to: [f32; 2]) -> bool {
        if from == to {
            return false;
        }
        let u = MaskFxUniform { dir: [0.0; 4], p: [from[0], from[1], to[0], to[1]], q: [0.0; 4] };
        self.mask_fx_run(doc, id, "Mask gradient", &[(FxKind::Gradient, u)])
    }
}
