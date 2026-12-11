//! Layer-stack features of the engine: folders, filter layers, merge down, flatten, layer
//! locks and thumbnails. Everything is a render pass over the composite bind group layout,
//! with the passes in `shaders/layers.wgsl` (compiled together with `composite.wgsl`).

use super::*;

/// Edge length of a layer thumbnail. Matches `THUMB` in `layers.wgsl`.
pub const THUMB_SIZE: u32 = 48;

/// Folders nest this deep at most. A folder at this depth composites flat: its members join
/// the folder's level without its own blend mode, opacity or mask.
pub const MAX_FOLDER_DEPTH: usize = 8;

struct LayerPipes {
    group_begin: wgpu::RenderPipeline,
    group_end: wgpu::RenderPipeline,
    blur_h: wgpu::RenderPipeline,
    blur_v: wgpu::RenderPipeline,
    noise: wgpu::RenderPipeline,
    warp: wgpu::RenderPipeline,
    dir_blur: wgpu::RenderPipeline,
    merge_ab: wgpu::RenderPipeline,
    merge_eo: wgpu::RenderPipeline,
    merge_h: wgpu::RenderPipeline,
    merge_n: wgpu::RenderPipeline,
    flatten: wgpu::RenderPipeline,
    /// The normal channel of a flatten (`fs_flatten_n`), a pass of its own.
    flatten_n: wgpu::RenderPipeline,
    thumb_color: wgpu::RenderPipeline,
    thumb_mask: wgpu::RenderPipeline,
}

struct Thumb {
    color: Tex,
    mask: Tex,
}

/// State owned by this module (one field on `Engine`).
pub(super) struct LayerState {
    pipes: LayerPipes,
    /// Scratch pairs for the members of folders, one level per folder depth (`group[d]` holds
    /// the members of the folders at depth `d`), each pair with its 4 accumulators (see
    /// `Engine::accum`). Allocated as deep as the document needs.
    group: Vec<[[Tex; 4]; 2]>,
    /// Intermediate of the separable blur (Blur and Sharpen), allocated with the first filter layer.
    scratch: Option<[Tex; 2]>,
    locked: HashSet<LayerId>,
    thumbs: HashMap<LayerId, Thumb>,
    /// Content changed since the thumbnails were drawn.
    thumbs_stale: bool,
}

impl LayerState {
    pub(super) fn new(device: &wgpu::Device, comp_layout: &wgpu::BindGroupLayout, bake_layout: &wgpu::BindGroupLayout) -> LayerState {
        let src = format!("{}\n{}", include_str!("../shaders/composite.wgsl"), include_str!("../shaders/layers.wgsl"));
        let module = shader(device, "layers", &src);
        // Group 1 holds the baked maps that `generator()` in composite.wgsl reads.
        let l = layout2(device, comp_layout, bake_layout);
        let pipe = |label: &str, fs: &str, targets: &[Option<wgpu::ColorTargetState>]| {
            make_pipeline(device, PipeDesc { label, layout: &l, module: &module, vs: "vs_fullscreen", fs, mesh: false, targets, depth: None })
        };
        let mat3 = [target(FMT_MAT), target(FMT_MAT), target(FMT_MAT), target(FMT_NRM)];
        let pipes = LayerPipes {
            group_begin: pipe("group_begin", "fs_group_begin", &mat3),
            group_end: pipe("group_end", "fs_group_end", &mat3),
            blur_h: pipe("blur_h", "fs_blur_h", &[target(FMT_MAT), target(FMT_MAT)]),
            blur_v: pipe("blur_v", "fs_blur_v", &mat3),
            noise: pipe("noise", "fs_noise", &mat3),
            warp: pipe("warp", "fs_warp", &mat3),
            dir_blur: pipe("dir_blur", "fs_dir_blur", &mat3),
            merge_ab: pipe("merge_ab", "fs_merge_ab", &[target(FMT_A), target(FMT_B)]),
            merge_eo: pipe("merge_eo", "fs_merge_eo", &[target(FMT_E), target(FMT_O)]),
            merge_h: pipe("merge_h", "fs_merge_h", &[target(FMT_H)]),
            merge_n: pipe("merge_n", "fs_merge_n", &[target(FMT_N)]),
            flatten: pipe("flatten", "fs_flatten", &[target(FMT_A), target(FMT_B), target(FMT_H), target(FMT_E), target(FMT_O)]),
            flatten_n: pipe("flatten_n", "fs_flatten_n", &[target(FMT_N)]),
            thumb_color: pipe("thumb_color", "fs_thumb_color", &[target(FMT_A)]),
            thumb_mask: pipe("thumb_mask", "fs_thumb_mask", &[target(FMT_A)]),
        };
        LayerState { pipes, group: Vec::new(), scratch: None, locked: HashSet::new(), thumbs: HashMap::new(), thumbs_stale: true }
    }

    /// Frees the scratch textures (they are allocated again by `prepare_layer_buffers`).
    pub(super) fn free_buffers(&mut self) {
        self.group.clear();
        self.scratch = None;
    }

    /// Remembers which layers are locked (`Engine` consults this when a stroke or mask
    /// operation starts).
    /// A layer counts as locked when it or any folder above it is locked (cycle-safe, as
    /// `Document::ancestors`).
    pub(super) fn sync_locks(&mut self, layers: &[Layer]) {
        let by_id: HashMap<LayerId, &Layer> = layers.iter().map(|l| (l.id, l)).collect();
        self.locked = layers
            .iter()
            .filter(|l| {
                let mut cur = *l;
                let mut seen = HashSet::new();
                loop {
                    if cur.locked {
                        return true;
                    }
                    let Some(p) = cur.parent else { return false };
                    if p == cur.id || !seen.insert(p) {
                        return false;
                    }
                    match by_id.get(&p) {
                        Some(f) if f.kind == LayerKind::Folder => cur = f,
                        _ => return false,
                    }
                }
            })
            .map(|l| l.id)
            .collect();
    }
}

/// What a layer's pass reads, in the order of the composite bind group layout.
pub(super) struct Inputs<'a> {
    /// The accumulators below: color, rough/metal/height, emissive/opacity, normal.
    pub(super) prev: Accum<'a>,
    pub(super) a: &'a wgpu::TextureView,
    pub(super) b: &'a wgpu::TextureView,
    pub(super) h: &'a wgpu::TextureView,
    pub(super) e: &'a wgpu::TextureView,
    pub(super) o: &'a wgpu::TextureView,
    /// The layer's normal texture (or the group's normal accumulator, see `fs_group_end`).
    pub(super) n: &'a wgpu::TextureView,
    pub(super) mask: &'a wgpu::TextureView,
}

/// The four accumulator views of a compositing pair (color, rough/metal/height, emissive/opacity,
/// normal).
pub(super) type Accum<'a> = [&'a wgpu::TextureView; 4];

fn accum_views(pair: &[Tex; 4]) -> Accum<'_> {
    [&pair[0].view, &pair[1].view, &pair[2].view, &pair[3].view]
}

impl Engine {
    // ----------------------------------------------------------------------------------------
    // Locks

    pub fn is_locked(&self, id: LayerId) -> bool {
        self.lx.locked.contains(&id)
    }

    /// Brings the engine's idea of which layers are locked up to date with `doc`. Painting
    /// and mask operations on locked layers are refused. The editor calls this before it
    /// starts a stroke; `composite`, `record_layers` and undo/redo keep it current too.
    pub fn sync_locks(&mut self, doc: &Document) {
        self.lx.sync_locks(&doc.layers);
    }

    // ----------------------------------------------------------------------------------------
    // Compositing of folders and filter layers

    /// Allocates the scratch textures the layers in `doc` need. Call before `composite_item`.
    pub(super) fn prepare_layer_buffers(&mut self, doc: &Document) {
        self.lx.thumbs_stale = true;
        self.lx.sync_locks(&doc.layers);
        let res = self.res;
        let d = &self.device;
        let usage = wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING;
        let has = |kind: LayerKind| doc.layers.iter().any(|l| l.kind == kind);
        // One group level per folder depth that is in use (folders deeper than the cap are
        // composited flat, so they need none).
        let need = doc
            .layers
            .iter()
            .filter(|l| l.kind == LayerKind::Folder)
            .map(|f| doc.depth(f.id) + 1)
            .filter(|&n| n <= MAX_FOLDER_DEPTH)
            .max()
            .unwrap_or(0);
        if self.lx.group.first().is_some_and(|g| g[0][0].width != res) {
            self.lx.group.clear();
        }
        while self.lx.group.len() < need {
            let k = self.lx.group.len();
            let t = |label: &str| create_tex(d, &format!("{label}{k}"), res, res, FMT_MAT, usage);
            // The fourth accumulator of each pair is the normal xy (FMT_NRM), like `mat3`.
            let n = |label: &str| create_tex(d, &format!("{label}{k}"), res, res, FMT_NRM, usage);
            self.lx.group.push([[t("group_a"), t("group_b"), t("group_e"), n("group_n")], [t("group_c"), t("group_d"), t("group_f"), n("group_k")]]);
        }
        if has(LayerKind::Filter) && self.lx.scratch.as_ref().is_none_or(|s| s[0].width != res) {
            self.lx.scratch = Some([create_tex(d, "blur_0", res, res, FMT_MAT, usage), create_tex(d, "blur_1", res, res, FMT_MAT, usage)]);
        }
    }

    pub(super) fn inputs_bind_group(&self, uniform: &wgpu::Buffer, i: &Inputs) -> wgpu::BindGroup {
        bind_group(&self.device, &self.layouts.composite, &[
            Res::Buf(uniform),
            Res::View(i.prev[0]),
            Res::View(i.prev[1]),
            Res::View(i.a),
            Res::View(i.b),
            Res::View(i.h),
            Res::View(i.mask),
            Res::View(&self.bake0.view),
            Res::View(&self.bake1.view),
            Res::View(i.prev[2]),
            Res::View(i.e),
            Res::View(i.o),
            Res::View(i.prev[3]),
            Res::View(i.n),
        ])
    }

    fn full_pass(
        &self,
        enc: &mut wgpu::CommandEncoder,
        label: &str,
        pipe: &wgpu::RenderPipeline,
        bg: &wgpu::BindGroup,
        layer: &Layer,
        dst: &[&wgpu::TextureView],
    ) {
        let bake_bg = self.gen_group(layer);
        let colors: Vec<_> = dst.iter().map(|v| color_attachment(v, None)).collect();
        let mut pass = begin_pass(enc, label, &colors, None);
        pass.set_pipeline(pipe);
        pass.set_bind_group(0, bg, &[]);
        pass.set_bind_group(1, &bake_bg, &[]);
        pass.draw(0..3, 0..1);
    }

    /// The uniform for `layer` with the per-resolution values filled in.
    fn layer_uniform_for(&self, layer: &Layer) -> LayerUniform {
        let mut lu = layer_uniform(layer);
        if layer.kind == LayerKind::Filter {
            let f = &layer.filter;
            let px = |v: f32| v * self.res as f32 / 1024.0;
            use crate::document::FilterKind;
            let kind = match f.kind {
                FilterKind::Blur => 0.0,
                FilterKind::Sharpen => 1.0,
                FilterKind::Noise => 2.0,
                FilterKind::Warp => 3.0,
                FilterKind::DirectionalBlur => 4.0,
            };
            lu.adj = [kind, px(f.radius), f.strength, 0.0];
            // Grain and warp features are at least a texel.
            lu.fx = [px(f.noise_scale).max(1.0), px(f.warp_scale).max(1.0), f.monochrome as u32 as f32, f.angle.to_radians()];
        }
        lu
    }

    /// The three views of ping-pong pair `g` at folder depth `depth`.
    fn group_pair(&self, depth: usize, g: usize) -> Accum<'_> {
        let p = &self.lx.group[depth][g];
        [&p[0].view, &p[1].view, &p[2].view, &p[3].view]
    }

    /// Composites one top-level layer (or folder) from `accum[cur]` into the other pair and
    /// returns the index of the pair that now holds the result.
    pub(super) fn composite_item(&self, enc: &mut wgpu::CommandEncoder, doc: &Document, layer: &Layer, cur: usize) -> usize {
        let Some(gpu) = self.layers.get(&layer.id) else { return cur };
        let nxt = 1 - cur;
        let (src, dst) = (accum_views(&self.accum[cur]), accum_views(&self.accum[nxt]));
        match layer.kind {
            LayerKind::Folder => {
                if self.composite_folder(enc, doc, layer, 0, src, dst) {
                    nxt
                } else {
                    cur
                }
            }
            LayerKind::Filter => {
                self.filter_pass(enc, layer, gpu, src, dst);
                nxt
            }
            _ => {
                self.composite_layer(enc, layer, gpu, src, dst);
                nxt
            }
        }
    }

    /// Composites `folder`, whose group lives at folder depth `depth`, from `below` into
    /// `out`: its visible members go onto a copy of `below` in the group pool, then the
    /// finished group blends into `below` with the folder's mode, opacity and mask. Returns
    /// false, and writes nothing, if the folder has no visible members.
    fn composite_folder(
        &self,
        enc: &mut wgpu::CommandEncoder,
        doc: &Document,
        folder: &Layer,
        depth: usize,
        below: Accum,
        out: Accum,
    ) -> bool {
        let Some(gpu) = self.layers.get(&folder.id) else { return false };
        if depth >= self.lx.group.len() {
            return false;
        }
        let has_members = doc.layers.iter().any(|l| l.visible && l.opacity > 0.0 && doc.folder_of(l) == Some(folder.id));
        if !has_members {
            return false;
        }
        self.queue.write_buffer(&gpu.uniform, 0, bytemuck::bytes_of(&self.layer_uniform_for(folder)));
        let (a, b) = (&self.dummy[0].view, &self.dummy[1].view);
        let (e, o, n) = (&self.dummy[3].view, &self.dummy[4].view, &self.dummy[5].view);
        let none = Inputs { prev: below, a, b, h: a, e, o, n, mask: &gpu.mask.view };
        let bg = self.inputs_bind_group(&gpu.uniform, &none);
        self.full_pass(enc, "group_begin", &self.lx.pipes.group_begin, &bg, folder, &self.group_pair(depth, 0));
        let mut g = 0usize;
        self.composite_members(enc, doc, folder, depth, &mut g);
        let [ga, gb, gc, gn] = self.group_pair(depth, g);
        let end = Inputs { prev: below, a: ga, b: gb, h: a, e: gc, o, n: gn, mask: &gpu.mask.view };
        let bg = self.inputs_bind_group(&gpu.uniform, &end);
        self.full_pass(enc, "group_end", &self.lx.pipes.group_end, &bg, folder, &out);
        true
    }

    /// Composites the visible members of `folder` one after another onto the group pair of
    /// `depth`, whose current result is at index `*g` (updated as it goes).
    fn composite_members(&self, enc: &mut wgpu::CommandEncoder, doc: &Document, folder: &Layer, depth: usize, g: &mut usize) {
        for m in doc.layers.iter().filter(|l| l.visible && l.opacity > 0.0 && doc.folder_of(l) == Some(folder.id)) {
            let Some(mgpu) = self.layers.get(&m.id) else { continue };
            let gs = self.group_pair(depth, *g);
            let gd = self.group_pair(depth, 1 - *g);
            match m.kind {
                LayerKind::Folder if depth + 1 < MAX_FOLDER_DEPTH => {
                    if self.composite_folder(enc, doc, m, depth + 1, gs, gd) {
                        *g = 1 - *g;
                    }
                }
                LayerKind::Folder => {
                    static WARNED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
                    if !WARNED.swap(true, std::sync::atomic::Ordering::Relaxed) {
                        log::warn!("folders nest deeper than {MAX_FOLDER_DEPTH} levels: the deeper ones are composited flat");
                    }
                    self.composite_members(enc, doc, m, depth, g);
                }
                LayerKind::Filter => {
                    self.filter_pass(enc, m, mgpu, gs, gd);
                    *g = 1 - *g;
                }
                _ => {
                    self.composite_layer(enc, m, mgpu, gs, gd);
                    *g = 1 - *g;
                }
            }
        }
    }

    /// Blur / sharpen of `src` into `dst`.
    fn filter_pass(&self, enc: &mut wgpu::CommandEncoder, layer: &Layer, gpu: &LayerGpu, src: Accum, dst: Accum) {
        self.queue.write_buffer(&gpu.uniform, 0, bytemuck::bytes_of(&self.layer_uniform_for(layer)));
        let (d, o) = (&self.dummy[3].view, &self.dummy[4].view);
        let n = &self.dummy[5].view;
        let h = Inputs { prev: src, a: src[0], b: src[1], h: src[0], e: d, o, n, mask: &gpu.mask.view };
        let bg = self.inputs_bind_group(&gpu.uniform, &h);
        // Noise, warp and directional blur read the stack below in one pass.
        let single = match layer.filter.kind {
            crate::document::FilterKind::Noise => Some((&self.lx.pipes.noise, "noise")),
            crate::document::FilterKind::Warp => Some((&self.lx.pipes.warp, "warp")),
            crate::document::FilterKind::DirectionalBlur => Some((&self.lx.pipes.dir_blur, "dir_blur")),
            crate::document::FilterKind::Blur | crate::document::FilterKind::Sharpen => None,
        };
        if let Some((pipe, label)) = single {
            self.full_pass(enc, label, pipe, &bg, layer, &dst);
            return;
        }
        let Some(scratch) = &self.lx.scratch else { return };
        self.full_pass(enc, "blur_h", &self.lx.pipes.blur_h, &bg, layer, &[&scratch[0].view, &scratch[1].view]);
        let v = Inputs { prev: src, a: &scratch[0].view, b: &scratch[1].view, h: src[0], e: d, o, n, mask: &gpu.mask.view };
        let bg = self.inputs_bind_group(&gpu.uniform, &v);
        self.full_pass(enc, "blur_v", &self.lx.pipes.blur_v, &bg, layer, &dst);
    }

    // ----------------------------------------------------------------------------------------
    // Thumbnails

    /// Redraws the layer thumbnails if the content changed since they were last drawn. Cheap
    /// enough to call every frame: it does nothing while nothing changed or a stroke is under
    /// way (they catch up when it ends).
    pub fn update_thumbnails(&mut self, doc: &Document) {
        if !self.lx.thumbs_stale || self.stroke.is_some() {
            return;
        }
        for l in &doc.layers {
            if self.layers.contains_key(&l.id) && !self.lx.thumbs.contains_key(&l.id) {
                let t = |label: &str| create_tex(&self.device, label, THUMB_SIZE, THUMB_SIZE, FMT_A, LAYER_USAGE);
                self.lx.thumbs.insert(l.id, Thumb { color: t("thumb_color"), mask: t("thumb_mask") });
            }
        }
        let mut enc = self.device.create_command_encoder(&Default::default());
        for l in &doc.layers {
            let (Some(gpu), Some(th)) = (self.layers.get(&l.id), self.lx.thumbs.get(&l.id)) else { continue };
            self.queue.write_buffer(&gpu.uniform, 0, bytemuck::bytes_of(&self.layer_uniform_for(l)));
            let d = &self.dummy[0].view;
            let [a, b, h, e, o, n] = self.content_views(l.id, gpu);
            let inp = Inputs { prev: [d, d, d, d], a, b, h, e, o, n, mask: &gpu.mask.view };
            let bg = self.inputs_bind_group(&gpu.uniform, &inp);
            if matches!(l.kind, LayerKind::Paint | LayerKind::Fill) {
                self.full_pass(&mut enc, "thumb_color", &self.lx.pipes.thumb_color, &bg, l, &[&th.color.view]);
            }
            self.full_pass(&mut enc, "thumb_mask", &self.lx.pipes.thumb_mask, &bg, l, &[&th.mask.view]);
        }
        self.queue.submit([enc.finish()]);
        self.lx.thumbs_stale = false;
    }

    /// The color and mask thumbnails of a layer (`THUMB_SIZE` square, Rgba8), once
    /// `update_thumbnails` has drawn them. The textures stay the same for as long as the
    /// layer id is used, so a UI can register them once. Only paint and fill layers have a
    /// meaningful color thumbnail.
    pub fn layer_thumbnail(&self, id: LayerId) -> Option<(&wgpu::TextureView, &wgpu::TextureView)> {
        self.lx.thumbs.get(&id).map(|t| (&t.color.view, &t.mask.view))
    }

    /// The thumbnails of a layer as raw Rgba8 (color, mask), `THUMB_SIZE` square.
    pub fn read_thumbnail(&self, id: LayerId) -> Option<(Vec<u8>, Vec<u8>)> {
        let t = self.lx.thumbs.get(&id)?;
        Some((self.read_texture(&t.color), self.read_texture(&t.mask)))
    }

    // ----------------------------------------------------------------------------------------
    // Merge down and flatten

    /// The layer that `merge_down(id)` would merge into: the next layer below `id` in the
    /// same folder (or the top level).
    fn merge_target(doc: &Document, id: LayerId) -> Option<usize> {
        let idx = doc.index_of(id)?;
        let s = &doc.layers[idx];
        let container = doc.folder_of(s);
        (0..idx).rev().find(|&j| doc.folder_of(&doc.layers[j]) == container)
    }

    /// Whether `merge_down` can merge layer `id` into the one below. The upper layer must be
    /// a paint, fill or adjustment layer, the lower one a paint or fill layer (a fill is
    /// rasterized first), and neither locked.
    pub fn can_merge_down(doc: &Document, id: LayerId) -> bool {
        let Some(idx) = doc.index_of(id) else { return false };
        let Some(j) = Self::merge_target(doc, id) else { return false };
        let (s, b) = (&doc.layers[idx], &doc.layers[j]);
        matches!(s.kind, LayerKind::Paint | LayerKind::Fill | LayerKind::Adjustment)
            && matches!(b.kind, LayerKind::Paint | LayerKind::Fill)
            && !s.locked
            && !b.locked
    }

    /// Merges layer `id` into the layer below it (see `can_merge_down`) as one undo step.
    /// The result is a new paint layer in the lower layer's place, with the lower layer's
    /// name, blend mode and folder; the upper layer's blend mode, opacity and mask, and the
    /// lower layer's opacity and mask, are baked into its pixels. Invisible layers
    /// contribute nothing. Returns the new layer's id (now selected).
    pub fn merge_down(&mut self, doc: &mut Document, id: LayerId) -> Option<LayerId> {
        if !Self::can_merge_down(doc, id) {
            return None;
        }
        let si = doc.index_of(id)?;
        let bi = Self::merge_target(doc, id)?;
        if self.is_locked(id) || self.is_locked(doc.layers[bi].id) {
            return None;
        }
        let before = doc.layers.clone();
        let selected = doc.selected;
        // A fill below is rasterized in place first (same undo step; its GPU layer moves
        // into the step with the rest, since `before` still holds it).
        if doc.layers[bi].kind == LayerKind::Fill {
            self.rasterize_fill_raw(doc, doc.layers[bi].id)?;
        }
        let (s, b) = (doc.layers[si].clone(), doc.layers[bi].clone());

        let mut merged = doc.new_layer(LayerKind::Paint);
        merged.name = b.name.clone();
        merged.blend = b.blend;
        merged.height_add = b.height_add;
        merged.channel_blend = b.channel_blend;
        merged.parent = b.parent;
        merged.visible = b.visible || s.visible;
        self.add_layer(&merged);
        {
            let (sg, bg_, ng) = (self.layers.get(&s.id)?, self.layers.get(&b.id)?, self.layers.get(&merged.id)?);
            let dummy = &self.dummy[0].view;
            let mut su = s.clone();
            su.opacity = if s.visible { s.opacity } else { 0.0 };
            let mut lu = self.layer_uniform_for(&su);
            lu.adj2[2] = if b.visible { b.opacity } else { 0.0 };
            self.queue.write_buffer(&ng.uniform, 0, bytemuck::bytes_of(&lu));
            let mut enc = self.device.create_command_encoder(&Default::default());
            // An image / procedural fill merges its resolved textures (`engine/materials.rs`).
            let [sa, sb, sh, se, so, sn] = self.content_views(s.id, sg);
            let ab = Inputs { prev: [&bg_.a.view, &bg_.b.view, dummy, dummy], a: sa, b: sb, h: &bg_.mask.view, e: se, o: so, n: sn, mask: &sg.mask.view };
            let bind = self.inputs_bind_group(&ng.uniform, &ab);
            self.full_pass(&mut enc, "merge_ab", &self.lx.pipes.merge_ab, &bind, &su, &[&ng.a.view, &ng.b.view]);
            let eo = Inputs { prev: [&bg_.e.view, &bg_.o.view, dummy, dummy], a: sa, b: sb, h: &bg_.mask.view, e: se, o: so, n: sn, mask: &sg.mask.view };
            let bind = self.inputs_bind_group(&ng.uniform, &eo);
            self.full_pass(&mut enc, "merge_eo", &self.lx.pipes.merge_eo, &bind, &su, &[&ng.e.view, &ng.o.view]);
            let h = Inputs { prev: [&bg_.h.view, &bg_.h.view, dummy, dummy], a: sh, b: sh, h: &bg_.mask.view, e: se, o: so, n: sn, mask: &sg.mask.view };
            let bind = self.inputs_bind_group(&ng.uniform, &h);
            self.full_pass(&mut enc, "merge_h", &self.lx.pipes.merge_h, &bind, &su, &[&ng.h.view]);
            let nm = Inputs { prev: [&bg_.n.view, dummy, dummy, dummy], a: sa, b: sb, h: &bg_.mask.view, e: se, o: so, n: sn, mask: &sg.mask.view };
            let bind = self.inputs_bind_group(&ng.uniform, &nm);
            self.full_pass(&mut enc, "merge_n", &self.lx.pipes.merge_n, &bind, &su, &[&ng.n.view]);
            self.queue.submit([enc.finish()]);
        }
        let new_id = merged.id;
        doc.layers.remove(si);
        doc.layers[bi] = merged;
        doc.selected = Some(new_id);
        // The two source layers' GPU data moves into the undo step.
        self.record_layers_named(doc, before, selected, "Merge down");
        Some(new_id)
    }

    /// Whether the stack can be flattened (two or more layers, none locked).
    pub fn can_flatten(doc: &Document) -> bool {
        doc.layers.len() >= 2 && doc.layers.iter().all(|l| !l.locked)
    }

    /// Replaces the whole stack with one opaque paint layer holding what the composite
    /// shows (visibility, opacity, blend modes, masks, folders, adjustments and filters
    /// included), as one undo step. Returns the new layer's id.
    pub fn flatten(&mut self, doc: &mut Document) -> Option<LayerId> {
        if !Self::can_flatten(doc) {
            return None;
        }
        self.composite(doc);
        let before = doc.layers.clone();
        let selected = doc.selected;
        let mut flat = doc.new_layer(LayerKind::Paint);
        flat.name = "Flattened".into();
        self.add_layer(&flat);
        {
            let ng = self.layers.get(&flat.id)?;
            let mut enc = self.device.create_command_encoder(&Default::default());
            // The read-only slots must not alias the render targets, so bind placeholders.
            let d = &self.dummy;
            let inp = Inputs {
                prev: [&self.mat0.view, &self.mat1.view, &self.mat2.view, &self.mat3.view],
                a: &d[0].view,
                b: &d[1].view,
                h: &d[2].view,
                e: &d[3].view,
                o: &d[4].view,
                n: &d[5].view,
                mask: &ng.mask.view,
            };
            let bind = self.inputs_bind_group(&ng.uniform, &inp);
            let outs = [&ng.a.view, &ng.b.view, &ng.h.view, &ng.e.view, &ng.o.view, &ng.n.view];
            self.full_pass(&mut enc, "flatten", &self.lx.pipes.flatten, &bind, &flat, &outs[..5]);
            self.full_pass(&mut enc, "flatten_normal", &self.lx.pipes.flatten_n, &bind, &flat, &outs[5..]);
            self.queue.submit([enc.finish()]);
        }
        let new_id = flat.id;
        doc.layers = vec![flat];
        doc.selected = Some(new_id);
        self.record_layers_named(doc, before, selected, "Flatten");
        Some(new_id)
    }
}
