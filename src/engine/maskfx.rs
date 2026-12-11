//! Destructive effects on a layer's mask: blur, levels, grow / shrink, sharpen and a linear
//! gradient fill (`shaders/maskfx.wgsl`). Each call is one undo step ("Mask blur", ...) and
//! refuses locked layers.
//!
//! Blur, grow / shrink and sharpen only gather texels of their own UV island: `islands` holds
//! the island of every covered texel (rasterized from the mesh, built on first use and dropped
//! by `set_mesh` / `set_resolution`), so nothing bleeds across a seam. Uncovered texels are left
//! as they are; the composite's dilation fills them.
//!
//! Separable filters (blur, grow / shrink) run as two passes through one scratch R8 texture:
//! horizontal, then vertical. A pass never reads and writes the same texture.
//!
//! `mask_preview` runs an effect into its own texture, which the composite of that one layer
//! reads instead of its mask. Nothing is stored, undone or counted as a change.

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

/// One mask effect with its parameters.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum MaskFx {
    /// Gaussian blur; `radius` is the reach in texels (clamped to 0.5..=64).
    Blur { radius: f32 },
    /// Input window `[black, white]` (0..1), midtone gamma, output window `[black, white]`.
    Levels { input: [f32; 2], gamma: f32, output: [f32; 2] },
    /// Grows (`px` > 0) or shrinks (`px` < 0) by `|px|` texels, at most 32. `px` = 0 does nothing.
    Grow { px: i32 },
    /// Unsharp mask amount (0..8).
    Sharpen { amount: f32 },
    /// 0 at `from`, 1 at `to` (mask UV space). Coincident points do nothing.
    Gradient { from: [f32; 2], to: [f32; 2] },
}

impl MaskFx {
    /// Undo label of the effect.
    pub fn label(self) -> &'static str {
        match self {
            MaskFx::Blur { .. } => "Mask blur",
            MaskFx::Levels { .. } => "Mask levels",
            MaskFx::Grow { px } if px > 0 => "Mask grow",
            MaskFx::Grow { .. } => "Mask shrink",
            MaskFx::Sharpen { .. } => "Mask sharpen",
            MaskFx::Gradient { .. } => "Mask gradient",
        }
    }

    /// The passes of the effect, or None when it does nothing.
    fn passes(self) -> Option<Vec<FxPass>> {
        Some(match self {
            MaskFx::Blur { radius } => {
                let sigma = radius.clamp(0.5, MAX_BLUR) / 3.0;
                separable(FxKind::Blur, [sigma, 0.0, 0.0, 0.0])
            }
            MaskFx::Levels { input, gamma, output } => {
                let in_black = input[0].clamp(0.0, 1.0);
                let in_white = input[1].clamp(in_black + 1e-3, 1.0);
                let u = MaskFxUniform {
                    dir: [0.0; 4],
                    p: [in_black, in_white, gamma.clamp(0.01, 10.0), output[0].clamp(0.0, 1.0)],
                    q: [output[1].clamp(0.0, 1.0), 0.0, 0.0, 0.0],
                };
                vec![(FxKind::Levels, u)]
            }
            MaskFx::Grow { px } => {
                if px == 0 {
                    return None;
                }
                let radius = px.abs().min(MAX_GROW) as f32;
                let dilate = if px > 0 { 1.0 } else { 0.0 };
                separable(FxKind::Morph, [radius, dilate, 0.0, 0.0])
            }
            MaskFx::Sharpen { amount } => {
                let u = MaskFxUniform { dir: [0.0; 4], p: [amount.clamp(0.0, 8.0), 0.0, 0.0, 0.0], q: [0.0; 4] };
                vec![(FxKind::Sharpen, u)]
            }
            MaskFx::Gradient { from, to } => {
                if from == to {
                    return None;
                }
                let u = MaskFxUniform { dir: [0.0; 4], p: [from[0], from[1], to[0], to[1]], q: [0.0; 4] };
                vec![(FxKind::Gradient, u)]
            }
        })
    }
}

/// Two-pass separable filter: horizontal then vertical.
fn separable(kind: FxKind, p: [f32; 4]) -> Vec<FxPass> {
    vec![
        (kind, MaskFxUniform { dir: [1.0, 0.0, 0.0, 0.0], p, q: [0.0; 4] }),
        (kind, MaskFxUniform { dir: [0.0, 1.0, 0.0, 0.0], p, q: [0.0; 4] }),
    ]
}

/// Mask-effect pipelines and state, one field on `Engine`.
pub(super) struct MaskFxState {
    layout: wgpu::BindGroupLayout,
    buf: wgpu::Buffer,
    blur: wgpu::RenderPipeline,
    morph: wgpu::RenderPipeline,
    sharpen: wgpu::RenderPipeline,
    levels: wgpu::RenderPipeline,
    gradient: wgpu::RenderPipeline,
    /// Island of every texel at the layer resolution: R32Float, island + 1 (0 = not covered).
    /// Built on first use (`mask_fx_islands`).
    pub(super) islands: Option<Tex>,
    /// Live preview: the layer and the effect's result, read by its composite instead of its mask.
    pub(super) preview: Option<(LayerId, Tex)>,
}

impl MaskFxState {
    pub(super) fn new(device: &wgpu::Device) -> MaskFxState {
        let module = shader(device, "maskfx", SHADER_MASKFX);
        // uniform, source mask, island ids (R32Float: unfilterable, read with textureLoad)
        let bgl_layout = bgl(device, "maskfx", &[Bind::Uniform, Bind::TexLoad, Bind::TexLoad]);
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
            islands: None,
            preview: None,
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

/// Calls `put` with the index (`y * n + x`) of every texel whose centre lies in the triangle
/// `p` (texel units, n x n grid).
fn texels_in_triangle(p: [[f32; 2]; 3], n: usize, mut put: impl FnMut(usize)) {
    let area = (p[1][0] - p[0][0]) * (p[2][1] - p[0][1]) - (p[2][0] - p[0][0]) * (p[1][1] - p[0][1]);
    if !area.is_finite() || area.abs() < 1e-12 {
        return;
    }
    let min_x = p.iter().map(|q| q[0]).fold(f32::MAX, f32::min);
    let max_x = p.iter().map(|q| q[0]).fold(f32::MIN, f32::max);
    let min_y = p.iter().map(|q| q[1]).fold(f32::MAX, f32::min);
    let max_y = p.iter().map(|q| q[1]).fold(f32::MIN, f32::max);
    let x0 = min_x.floor().max(0.0) as usize;
    let y0 = min_y.floor().max(0.0) as usize;
    let x1 = (max_x.ceil().max(0.0) as usize).min(n);
    let y1 = (max_y.ceil().max(0.0) as usize).min(n);
    for y in y0..y1 {
        for x in x0..x1 {
            let c = [x as f32 + 0.5, y as f32 + 0.5];
            // Edge functions with the same sign as the triangle area.
            let inside = (0..3).all(|k| {
                let (a, b) = (p[k], p[(k + 1) % 3]);
                let e = (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0]);
                e * area.signum() >= 0.0
            });
            if inside {
                put(y * n + x);
            }
        }
    }
}

/// CPU raster of the island ids (island + 1, 0 = not covered), n x n, row-major.
fn island_raster(mesh: &Mesh, n: usize) -> Vec<f32> {
    let nf = n as f32;
    let mut data = vec![0f32; n * n];
    for f in 0..mesh.indices.len() / 3 {
        let Some(island) = mesh.uv_island_of(f) else { continue };
        let t = &mesh.indices[f * 3..f * 3 + 3];
        let p: [[f32; 2]; 3] = std::array::from_fn(|k| {
            let uv = mesh.vertices[t[k] as usize].uv;
            [uv[0] * nf, uv[1] * nf]
        });
        texels_in_triangle(p, n, |i| data[i] = (island + 1) as f32);
    }
    data
}

impl Engine {
    /// Whether a mask effect may write layer `id`.
    fn mask_fx_writable(&self, doc: &Document, id: LayerId) -> bool {
        doc.layer(id).is_some_and(|l| !l.locked) && !self.is_locked(id) && self.layers.contains_key(&id)
    }

    /// Builds the island texture if it is missing (after `set_mesh` / `set_resolution` it is).
    fn mask_fx_islands(&mut self) {
        if self.maskfx.islands.is_some() {
            return;
        }
        let n = self.res as usize;
        let data = island_raster(&self.mesh, n);
        let tex = create_tex(&self.device, "mask_islands", self.res, self.res, wgpu::TextureFormat::R32Float, wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST);
        self.queue.write_texture(
            tex.texture.as_image_copy(),
            bytemuck::cast_slice(&data),
            wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(4 * self.res), rows_per_image: None },
            wgpu::Extent3d { width: self.res, height: self.res, depth_or_array_layers: 1 },
        );
        self.maskfx.islands = Some(tex);
    }

    /// Runs `passes` from `first` (the input of the first pass) into `last` (the output of the
    /// last pass). Passes in between go through a scratch texture. Needs `mask_fx_islands`.
    fn mask_fx_exec(&self, first: &Tex, last: &Tex, passes: &[FxPass]) {
        let Some(isl) = self.maskfx.islands.as_ref() else { return };
        let (w, h) = (last.width, last.height);
        let scratch = create_tex(&self.device, "mask_fx_tmp", w, h, FMT_MASK, LAYER_USAGE);
        let state = &self.maskfx;
        let n = passes.len();
        for (i, (kind, u)) in passes.iter().enumerate() {
            let src = if i == 0 { first } else { &scratch };
            let dst = if i + 1 == n { last } else { &scratch };
            let uniform = MaskFxUniform { dir: [u.dir[0], u.dir[1], w as f32, h as f32], ..*u };
            self.queue.write_buffer(&state.buf, 0, bytemuck::bytes_of(&uniform));
            let bg = bind_group(&self.device, &state.layout, &[Res::Buf(&state.buf), Res::View(&src.view), Res::View(&isl.view)]);
            let mut enc = self.device.create_command_encoder(&Default::default());
            {
                let mut p = begin_pass(&mut enc, "mask_fx", &[color_attachment(&dst.view, None)], None);
                p.set_pipeline(state.pipe(*kind));
                p.set_bind_group(0, &bg, &[]);
                p.draw(0..3, 0..1);
            }
            self.queue.submit([enc.finish()]);
        }
    }

    /// Applies `fx` to the mask of layer `id` as one undo step. Returns false when the effect
    /// does nothing or the layer can't be written.
    pub fn mask_fx_apply(&mut self, doc: &Document, id: LayerId, fx: MaskFx) -> bool {
        let Some(passes) = fx.passes() else { return false };
        if !self.mask_fx_writable(doc, id) {
            return false;
        }
        self.mask_fx_islands();
        let Some(gpu) = self.layers.get(&id) else { return false };
        let mut enc = self.device.create_command_encoder(&Default::default());
        let snap = self.snapshot_textures(&mut enc, gpu, PaintTarget::Mask);
        self.queue.submit([enc.finish()]);
        self.mask_fx_exec(&snap[0], &gpu.mask, &passes);
        self.push_undo(UndoEntry::Pixels(Snapshot { layer: id, target: PaintTarget::Mask, textures: snap }), fx.label());
        self.composite_dirty = true;
        true
    }

    /// Shows `fx` applied to the mask of layer `id` in its composite, without touching the
    /// stored mask or the history. Replaces any earlier preview. False when it can't be shown.
    pub fn mask_preview(&mut self, doc: &Document, id: LayerId, fx: MaskFx) -> bool {
        let Some(passes) = fx.passes() else {
            self.mask_preview_clear();
            return false;
        };
        if !self.mask_fx_writable(doc, id) {
            self.mask_preview_clear();
            return false;
        }
        self.mask_fx_islands();
        let Some(gpu) = self.layers.get(&id) else { return false };
        let out = create_tex(&self.device, "mask_fx_preview", gpu.mask.width, gpu.mask.height, FMT_MASK, LAYER_USAGE);
        self.mask_fx_exec(&gpu.mask, &out, &passes);
        self.maskfx.preview = Some((id, out));
        self.composite_dirty = true;
        true
    }

    /// Drops the live preview (the composite goes back to the stored mask).
    pub fn mask_preview_clear(&mut self) {
        if self.maskfx.preview.take().is_some() {
            self.composite_dirty = true;
        }
    }

    /// The layer whose composite shows a mask preview, if any.
    pub fn mask_preview_layer(&self) -> Option<LayerId> {
        self.maskfx.preview.as_ref().map(|(id, _)| *id)
    }

    /// The mask a layer's composite reads: the preview's result for the previewed layer.
    pub(super) fn mask_view_of<'a>(&'a self, id: LayerId, gpu: &'a LayerGpu) -> &'a wgpu::TextureView {
        match &self.maskfx.preview {
            Some((pid, t)) if *pid == id => &t.view,
            _ => &gpu.mask.view,
        }
    }

    /// Drops the island texture and any preview (the mesh or the resolution changed).
    pub(super) fn mask_fx_reset(&mut self) {
        self.maskfx.islands = None;
        self.maskfx.preview = None;
    }

    /// Levels on the mask: input window, midtone gamma, output window (see `MaskFx::Levels`).
    pub fn mask_levels(&mut self, doc: &Document, id: LayerId, input: [f32; 2], gamma: f32, output: [f32; 2]) -> bool {
        self.mask_fx_apply(doc, id, MaskFx::Levels { input, gamma, output })
    }

    /// Gaussian blur of the mask. `radius` is the reach in texels (see `MaskFx::Blur`).
    pub fn mask_blur(&mut self, doc: &Document, id: LayerId, radius: f32) -> bool {
        self.mask_fx_apply(doc, id, MaskFx::Blur { radius })
    }

    /// Grows (`px` > 0) or shrinks (`px` < 0) the mask (see `MaskFx::Grow`).
    pub fn mask_grow(&mut self, doc: &Document, id: LayerId, px: i32) -> bool {
        self.mask_fx_apply(doc, id, MaskFx::Grow { px })
    }

    /// Unsharp mask on the mask (see `MaskFx::Sharpen`).
    pub fn mask_sharpen(&mut self, doc: &Document, id: LayerId, amount: f32) -> bool {
        self.mask_fx_apply(doc, id, MaskFx::Sharpen { amount })
    }

    /// Linear gradient fill of the mask (see `MaskFx::Gradient`).
    pub fn mask_gradient(&mut self, doc: &Document, id: LayerId, from: [f32; 2], to: [f32; 2]) -> bool {
        self.mask_fx_apply(doc, id, MaskFx::Gradient { from, to })
    }
}
