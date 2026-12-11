//! Layer and mask operations: copy / paste of layers, mask baking, mask from alpha or color
//! ID, mask import and export, PNG export of a layer's content, and rasterizing a fill into
//! a paint layer. Every operation that writes a layer refuses locked layers and records one
//! undo step.
//!
//! The clipboard is plain data (`LayerClipboard`) with CPU copies of the pixels, so it can
//! outlive the engine it was copied from (paste it into another project).

use super::*;
use crate::document::MaskGenerator;
use anyhow::{anyhow, Context, Result};
use std::collections::{HashMap, HashSet};
use std::path::Path;

/// One layer on the clipboard, with its pixels read back from the GPU (`None` only if the
/// layer had no GPU state).
#[derive(Clone)]
pub struct ClipLayer {
    pub layer: Layer,
    pub px: Option<LayerPixels>,
}

/// Layers copied with `Engine::copy_layers`, bottom to top.
#[derive(Clone, Default)]
pub struct LayerClipboard {
    pub layers: Vec<ClipLayer>,
}

/// Which shader pass produces the new mask.
#[derive(Clone, Copy, PartialEq, Eq)]
enum MaskPass {
    /// The current mask times the layer's generator (mask stack included).
    Bake,
    /// The coverage of the layer's color.
    Alpha,
}

struct OpsPipes {
    bake: wgpu::RenderPipeline,
    alpha: wgpu::RenderPipeline,
    rasterize: wgpu::RenderPipeline,
    /// The normal channel of a rasterize (`fs_rasterize_n`), a pass of its own.
    rasterize_n: wgpu::RenderPipeline,
}

/// Pipelines of this module, built on first use.
#[derive(Default)]
pub(super) struct OpsState {
    pipes: Option<OpsPipes>,
}

/// Nearest-neighbour resampling of a square texel grid (`bpp` bytes per texel).
fn resample(data: &[u8], from: u32, to: u32, bpp: usize) -> Vec<u8> {
    if data.is_empty() {
        return Vec::new();
    }
    let mut out = Vec::with_capacity((to * to) as usize * bpp);
    for y in 0..to as u64 {
        let sy = (y * from as u64 / to as u64) as usize;
        for x in 0..to as u64 {
            let sx = (x * from as u64 / to as u64) as usize;
            let i = (sy * from as usize + sx) * bpp;
            out.extend_from_slice(&data[i..i + bpp]);
        }
    }
    out
}

impl Engine {
    fn ensure_ops_pipes(&mut self) {
        if self.ops.pipes.is_some() {
            return;
        }
        let d = &self.device;
        let src = format!("{}\n{}", include_str!("../shaders/composite.wgsl"), include_str!("../shaders/layers.wgsl"));
        let module = shader(d, "layerops", &src);
        // Same bind group layout as the composite passes (`engine/layers.rs`).
        let l = layout2(d, &self.layouts.composite, &self.bakes.comp_layout);
        let pipe = |label: &str, fs: &str, targets: &[Option<wgpu::ColorTargetState>]| {
            make_pipeline(d, PipeDesc { label, layout: &l, module: &module, vs: "vs_fullscreen", fs, mesh: false, targets, depth: None })
        };
        self.ops.pipes = Some(OpsPipes {
            bake: pipe("mask_bake", "fs_mask_bake", &[target(FMT_MASK)]),
            alpha: pipe("mask_alpha", "fs_mask_alpha", &[target(FMT_MASK)]),
            rasterize: pipe("rasterize", "fs_rasterize", &[target(FMT_A), target(FMT_B), target(FMT_H), target(FMT_E), target(FMT_O)]),
            rasterize_n: pipe("rasterize_n", "fs_rasterize_n", &[target(FMT_N)]),
        });
    }

    /// Whether the layer may be written: it exists on the GPU and isn't locked.
    fn writable(&self, doc: &Document, id: LayerId) -> bool {
        doc.layer(id).is_some_and(|l| !l.locked) && !self.is_locked(id) && self.layers.contains_key(&id)
    }

    // ----------------------------------------------------------------------------------------
    // Copy / paste

    /// Copies layer `id` and, if it is a folder, all of its descendants, with their pixels.
    /// Reading only: locked layers can be copied.
    pub fn copy_layers(&self, doc: &Document, id: LayerId) -> Option<LayerClipboard> {
        doc.layer(id)?;
        let ids: HashSet<LayerId> = doc.layers.iter().filter(|l| l.id == id || doc.is_descendant(l.id, id)).map(|l| l.id).collect();
        let layers = doc
            .layers
            .iter()
            .filter(|l| ids.contains(&l.id))
            .map(|l| ClipLayer { layer: l.clone(), px: self.read_layer(l.id) })
            .collect();
        Some(LayerClipboard { layers })
    }

    /// Pastes the clipboard above the selected layer (into the selected layer's folder) as
    /// one undo step. Pasted layers get new ids and are unlocked; folder memberships inside
    /// the clipboard are remapped, and a layer whose folder isn't in the clipboard lands in
    /// the selection's folder. Pixels from a different resolution are resampled. Returns the
    /// new ids (the top copy is selected).
    pub fn paste_layers(&mut self, doc: &mut Document, clip: &LayerClipboard) -> Option<Vec<LayerId>> {
        if clip.layers.is_empty() {
            return None;
        }
        let before = doc.layers.clone();
        let selected = doc.selected;
        let at = doc.selected.and_then(|id| doc.index_of(id)).map(|i| i + 1).unwrap_or(doc.layers.len());
        let target_parent = doc.selected_layer().and_then(|l| doc.folder_of(l));
        let mut remap: HashMap<LayerId, LayerId> = HashMap::new();
        for c in &clip.layers {
            remap.insert(c.layer.id, doc.next_id);
            doc.next_id += 1;
        }
        let mut ids = Vec::new();
        for (k, c) in clip.layers.iter().enumerate() {
            let mut l = c.layer.clone();
            l.id = remap[&c.layer.id];
            l.name = format!("{} copy", l.name);
            l.locked = false;
            l.parent = match c.layer.parent.and_then(|p| remap.get(&p)) {
                Some(&new) => Some(new),
                None => target_parent,
            };
            self.add_layer(&l);
            if let Some(px) = &c.px {
                let n = self.res;
                let px = if px.size == n {
                    px.clone()
                } else {
                    LayerPixels {
                        size: n,
                        a: resample(&px.a, px.size, n, 4),
                        b: resample(&px.b, px.size, n, 4),
                        h: resample(&px.h, px.size, n, 4),
                        mask: resample(&px.mask, px.size, n, 1),
                        e: resample(&px.e, px.size, n, 4),
                        o: resample(&px.o, px.size, n, 2),
                        n: resample(&px.n, px.size, n, 4),
                    }
                };
                self.write_layer(l.id, &px);
            }
            ids.push(l.id);
            doc.layers.insert(at + k, l);
        }
        doc.selected = Some(ids[ids.len() - 1]);
        self.record_layers_named(doc, before, selected, "Paste layer");
        Some(ids)
    }

    // ----------------------------------------------------------------------------------------
    // Mask operations

    /// Renders the new mask of layer `id` (judged as `layer`, whose uniform and generator
    /// are used) into a temporary R8 texture and copies it over the mask. Returns the old
    /// mask as an undo snapshot. `white` starts from a white mask instead of the current one.
    fn render_mask(&mut self, id: LayerId, layer: &Layer, pass: MaskPass, white: bool) -> Option<Snapshot> {
        self.ensure_ops_pipes();
        let gpu = self.layers.get(&id)?;
        let res = self.res;
        self.queue.write_buffer(&gpu.uniform, 0, bytemuck::bytes_of(&layer_uniform(layer)));
        let tmp = create_tex(&self.device, "mask_tmp", res, res, FMT_MASK, LAYER_USAGE);
        let [a, b, h, e, o, n] = self.content_views(id, gpu);
        let d = &self.dummy[0].view;
        let inp = super::layers::Inputs { prev: [d, d, d, d], a, b, h, e, o, n, mask: &gpu.mask.view };
        let bg = self.inputs_bind_group(&gpu.uniform, &inp);
        let bake_bg = self.gen_group(layer);
        let ops = self.ops.pipes.as_ref()?;
        let pipe = match pass {
            MaskPass::Bake => &ops.bake,
            MaskPass::Alpha => &ops.alpha,
        };
        let mut enc = self.device.create_command_encoder(&Default::default());
        let snap = self.snapshot_textures(&mut enc, gpu, PaintTarget::Mask);
        if white {
            let _p = begin_pass(&mut enc, "mask_white", &[color_attachment(&gpu.mask.view, Some([1.0; 4]))], None);
        }
        {
            let mut p = begin_pass(&mut enc, "mask_op", &[color_attachment(&tmp.view, None)], None);
            p.set_pipeline(pipe);
            p.set_bind_group(0, &bg, &[]);
            p.set_bind_group(1, &bake_bg, &[]);
            p.draw(0..3, 0..1);
        }
        copy_tex(&mut enc, &tmp, &gpu.mask);
        self.queue.submit([enc.finish()]);
        self.composite_dirty = true;
        Some(Snapshot { layer: id, target: PaintTarget::Mask, textures: snap })
    }

    /// Evaluates the generator and mask stack of layer `id` into its mask and resets the
    /// generators to None, as one undo step. The layer looks the same afterwards. Paint
    /// layers ignore generators, so they're refused, as are layers without a generator.
    pub fn bake_generators(&mut self, doc: &mut Document, id: LayerId) -> bool {
        if !self.writable(doc, id) {
            return false;
        }
        let Some(layer) = doc.layer(id).cloned() else { return false };
        if layer.kind == LayerKind::Paint || (layer.generator.mode == MaskGenerator::None && layer.mask_stack.is_empty()) {
            return false;
        }
        let Some(snap) = self.render_mask(id, &layer, MaskPass::Bake, false) else { return false };
        let before = doc.layers.clone();
        let selected = doc.selected;
        if let Some(l) = doc.layer_mut(id) {
            l.generator.mode = MaskGenerator::None;
            l.mask_stack.clear();
        }
        self.push_undo(UndoEntry::Group(vec![
            UndoEntry::Pixels(snap),
            UndoEntry::Layers { layers: before, selected, stash: HashMap::new() },
        ]), "Bake generators");
        true
    }

    /// Writes the layer's color coverage (its alpha) into its mask, as one undo step. Paint
    /// layers and fills only.
    pub fn mask_from_alpha(&mut self, doc: &Document, id: LayerId) -> bool {
        if !self.writable(doc, id) {
            return false;
        }
        let Some(layer) = doc.layer(id).cloned() else { return false };
        if !matches!(layer.kind, LayerKind::Paint | LayerKind::Fill) {
            return false;
        }
        let Some(snap) = self.render_mask(id, &layer, MaskPass::Alpha, false) else { return false };
        self.push_undo(UndoEntry::Pixels(snap), "Mask from alpha");
        true
    }

    /// Sets the mask of layer `id` to the color-ID selection (`ColorSelect` generator with
    /// the layer's selected colors), as one undo step. Needs an ID map and at least one
    /// selected color. The layer's own generators are left alone.
    pub fn mask_from_color_id(&mut self, doc: &Document, id: LayerId) -> bool {
        if !self.writable(doc, id) || !self.has_id_image() {
            return false;
        }
        let Some(mut layer) = doc.layer(id).cloned() else { return false };
        if layer.color_select.colors.is_empty() {
            return false;
        }
        layer.generator.mode = MaskGenerator::ColorSelect;
        layer.generator.invert = false;
        layer.mask_stack.clear();
        let Some(snap) = self.render_mask(id, &layer, MaskPass::Bake, true) else { return false };
        self.push_undo(UndoEntry::Pixels(snap), "Mask from color ID");
        true
    }

    /// Replaces the mask of layer `id` with an image file: its luminance, or its alpha when
    /// `use_alpha`, resized to the resolution. One undo step.
    pub fn import_mask(&mut self, doc: &Document, id: LayerId, path: &Path, use_alpha: bool) -> Result<()> {
        if !self.writable(doc, id) {
            return Err(anyhow!("the layer is locked or missing"));
        }
        let img = image::open(path).with_context(|| format!("reading {}", path.display()))?;
        let n = self.res;
        let img = img.resize_exact(n, n, image::imageops::FilterType::Triangle);
        let mask: Vec<u8> = if use_alpha {
            img.to_rgba8().pixels().map(|p| p[3]).collect()
        } else {
            img.to_luma8().into_raw()
        };
        let gpu = &self.layers[&id];
        let mut enc = self.device.create_command_encoder(&Default::default());
        let snap = self.snapshot_textures(&mut enc, gpu, PaintTarget::Mask);
        self.queue.submit([enc.finish()]);
        self.write_tex(&gpu.mask, &mask);
        self.push_undo(UndoEntry::Pixels(Snapshot { layer: id, target: PaintTarget::Mask, textures: snap }), "Import mask");
        self.composite_dirty = true;
        Ok(())
    }

    /// Writes layer `id`'s mask as an 8-bit grayscale PNG.
    pub fn export_layer_mask(&self, id: LayerId, path: &Path) -> Result<()> {
        let px = self.read_layer(id).ok_or_else(|| anyhow!("no such layer"))?;
        let img = image::GrayImage::from_raw(px.size, px.size, px.mask).ok_or_else(|| anyhow!("bad mask size"))?;
        img.save(path).with_context(|| format!("writing {}", path.display()))
    }

    /// Writes a paint or fill layer's color and alpha as an RGBA PNG at `path`. With `maps`,
    /// also writes roughness, metallic and height as separate PNGs next to it (`_roughness`,
    /// `_metallic`, `_height`; height is 16-bit). Returns the files written.
    pub fn export_layer_content(&self, id: LayerId, path: &Path, maps: bool) -> Result<Vec<std::path::PathBuf>> {
        let px = self.read_layer(id).ok_or_else(|| anyhow!("no such layer"))?;
        if px.a.is_empty() {
            return Err(anyhow!("this layer has a plain color with no pixels; export its mask or rasterize it first"));
        }
        let n = px.size;
        let mut written = Vec::new();
        let color = image::RgbaImage::from_raw(n, n, px.a.clone()).ok_or_else(|| anyhow!("bad color size"))?;
        color.save(path).with_context(|| format!("writing {}", path.display()))?;
        written.push(path.to_path_buf());
        if maps {
            let stem = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| "layer".into());
            let sibling = |suffix: &str| path.with_file_name(format!("{stem}_{suffix}.png"));
            let channel = |idx: usize| -> Vec<u8> { px.b.as_chunks::<4>().0.iter().map(|c| c[idx]).collect() };
            for (suffix, data) in [("roughness", channel(0)), ("metallic", channel(1))] {
                let out = sibling(suffix);
                let img = image::GrayImage::from_raw(n, n, data).ok_or_else(|| anyhow!("bad map size"))?;
                img.save(&out).with_context(|| format!("writing {}", out.display()))?;
                written.push(out);
            }
            let height: Vec<u16> = px
                .h
                .as_chunks::<4>().0.iter()
                .map(|c| (half::f16::from_le_bytes([c[0], c[1]]).to_f32().clamp(0.0, 1.0) * 65535.0).round() as u16)
                .collect();
            let out = sibling("height");
            let img = image::ImageBuffer::<image::Luma<u16>, Vec<u16>>::from_raw(n, n, height).ok_or_else(|| anyhow!("bad height size"))?;
            img.save(&out).with_context(|| format!("writing {}", out.display()))?;
            written.push(out);
        }
        Ok(written)
    }

    // ----------------------------------------------------------------------------------------
    // Rasterize

    /// Turns fill layer `id` into a paint layer holding what the fill shows (its sources
    /// resolved, its mask and generator applied), in the fill's place and keeping its name,
    /// blend mode, opacity, visibility, folder and height mode. One undo step. Returns the
    /// new layer's id (now selected).
    pub fn rasterize_fill(&mut self, doc: &mut Document, id: LayerId) -> Option<LayerId> {
        let before = doc.layers.clone();
        let selected = doc.selected;
        let new_id = self.rasterize_fill_raw(doc, id)?;
        self.record_layers_named(doc, before, selected, "Rasterize fill");
        Some(new_id)
    }

    /// `rasterize_fill` without the undo record: the caller records the step.
    pub(super) fn rasterize_fill_raw(&mut self, doc: &mut Document, id: LayerId) -> Option<LayerId> {
        if !self.writable(doc, id) {
            return None;
        }
        let fill = doc.layer(id)?.clone();
        if fill.kind != LayerKind::Fill {
            return None;
        }
        self.ensure_ops_pipes();
        self.resolve_fills(doc);
        let idx = doc.index_of(id)?;
        let mut paint = doc.new_layer(LayerKind::Paint);
        paint.name = fill.name.clone();
        paint.visible = fill.visible;
        paint.opacity = fill.opacity;
        paint.blend = fill.blend;
        paint.height_add = fill.height_add;
        paint.parent = fill.parent;
        self.add_layer(&paint);
        {
            let src = self.layers.get(&id)?;
            let dst = self.layers.get(&paint.id)?;
            self.queue.write_buffer(&src.uniform, 0, bytemuck::bytes_of(&layer_uniform(&fill)));
            let [a, b, h, e, o, n] = self.content_views(id, src);
            let d = &self.dummy[0].view;
            let inp = super::layers::Inputs { prev: [d, d, d, d], a, b, h, e, o, n, mask: &src.mask.view };
            let bg = self.inputs_bind_group(&src.uniform, &inp);
            let bake_bg = self.gen_group(&fill);
            let pipe = &self.ops.pipes.as_ref()?.rasterize;
            let mut enc = self.device.create_command_encoder(&Default::default());
            {
                let colors = [
                    color_attachment(&dst.a.view, None),
                    color_attachment(&dst.b.view, None),
                    color_attachment(&dst.h.view, None),
                    color_attachment(&dst.e.view, None),
                    color_attachment(&dst.o.view, None),
                ];
                let mut p = begin_pass(&mut enc, "rasterize", &colors, None);
                p.set_pipeline(pipe);
                p.set_bind_group(0, &bg, &[]);
                p.set_bind_group(1, &bake_bg, &[]);
                p.draw(0..3, 0..1);
            }
            {
                let mut p = begin_pass(&mut enc, "rasterize_normal", &[color_attachment(&dst.n.view, None)], None);
                p.set_pipeline(&self.ops.pipes.as_ref()?.rasterize_n);
                p.set_bind_group(0, &bg, &[]);
                p.set_bind_group(1, &bake_bg, &[]);
                p.draw(0..3, 0..1);
            }
            self.queue.submit([enc.finish()]);
        }
        let new_id = paint.id;
        doc.layers[idx] = paint;
        doc.selected = Some(new_id);
        Some(new_id)
    }
}
