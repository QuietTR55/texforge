//! Image-based and procedural fill layers.
//!
//! The engine keeps a registry of images (`ImageId` → GPU texture with mips, plus the original
//! file bytes so a project can be saved self-contained). A fill layer whose channels come from
//! images or patterns is *resolved* before compositing: one render pass evaluates the
//! projection (UV or triplanar) and writes the layer's color, roughness, metallic and height
//! into textures laid out like a paint layer's. `composite` then binds those instead of the
//! 1×1 placeholders, and the composite shader reads them like painted pixels.

use super::*;
use crate::document::{FillSources, ImageId, Material, SourceKind};
use anyhow::{anyhow, Context, Result};
use std::collections::BTreeMap;
use std::hash::{Hash, Hasher};
use std::path::Path;

/// Largest image side kept on the GPU (bigger images are scaled down).
const MAX_IMAGE_SIZE: u32 = 8192;
const FMT_IMAGE: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;

/// A registered image.
pub struct ImageEntry {
    pub name: String,
    /// The original encoded file, kept to save with the project or a smart material.
    pub bytes: Vec<u8>,
    pub width: u32,
    pub height: u32,
    hash: u64,
    tex: Tex,
}

/// A fill layer's resolved channels, with a fingerprint of what they were made from.
struct FillGpu {
    a: Tex,
    b: Tex,
    h: Tex,
    e: Tex,
    o: Tex,
    n: Tex,
    stamp: u64,
}

pub(super) struct ResolveGpu {
    pipe: wgpu::RenderPipeline,
    /// The normal channel (`fs_resolve_n`), a pass of its own.
    pipe_n: wgpu::RenderPipeline,
    layout: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    mip_pipe: wgpu::RenderPipeline,
    mip_layout: wgpu::BindGroupLayout,
    mip_sampler: wgpu::Sampler,
    dummy: Tex,
}

#[derive(Default)]
pub struct MaterialState {
    pub(super) images: BTreeMap<ImageId, ImageEntry>,
    next_image: ImageId,
    fills: HashMap<LayerId, FillGpu>,
    /// Bumped whenever the bake is redone (mesh or resolution change); triplanar fills depend on it.
    pub(super) bake_gen: u64,
    gpu: Option<ResolveGpu>,
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub(super) struct FillUniform {
    color: [f32; 4],
    vals: [f32; 4],
    en: [f32; 4],
    xform: [f32; 4],
    xform2: [f32; 4],
    kinds: [f32; 4],
    chan: [[f32; 4]; 4],
    /// Constant emissive rgb, w = enabled (`Material::enabled_ext[0]`).
    ext: [f32; 4],
    /// Constant opacity x, y = enabled (`Material::enabled_ext[1]`).
    ext2: [f32; 4],
    /// Object-space projections: rows of the rotation matrix (Z·Y·X), xyz used.
    pxf: [[f32; 4]; 3],
    /// Object-space projections: center, xyz used.
    pcenter: [f32; 4],
    /// Object-space projections: per-axis stretch, xyz used (applied after the rotation).
    pstretch: [f32; 4],
    /// Kinds of the emissive and opacity sources (x, y); z = normal strength; w = the normal map is enabled.
    kinds2: [f32; 4],
    /// Procedural kind, scale, contrast, invert of the emissive and opacity sources.
    chan2: [[f32; 4]; 2],
    /// Image channel select per source (color, roughness, metallic, height, emissive,
    /// opacity), 0 = luminance, 1..4 = R, G, B, A. Six used, packed in two vec4s.
    chsel: [[f32; 4]; 2],
}

/// Rotation matrix for Euler angles in degrees, applied as Z·Y·X to column vectors.
fn euler_matrix(deg: [f32; 3]) -> [[f32; 3]; 3] {
    let (sx, cx) = deg[0].to_radians().sin_cos();
    let (sy, cy) = deg[1].to_radians().sin_cos();
    let (sz, cz) = deg[2].to_radians().sin_cos();
    let rx = [[1.0, 0.0, 0.0], [0.0, cx, -sx], [0.0, sx, cx]];
    let ry = [[cy, 0.0, sy], [0.0, 1.0, 0.0], [-sy, 0.0, cy]];
    let rz = [[cz, -sz, 0.0], [sz, cz, 0.0], [0.0, 0.0, 1.0]];
    let mul = |a: [[f32; 3]; 3], b: [[f32; 3]; 3]| {
        let mut m = [[0.0; 3]; 3];
        for (i, row) in m.iter_mut().enumerate() {
            for (j, v) in row.iter_mut().enumerate() {
                *v = (0..3).map(|k| a[i][k] * b[k][j]).sum();
            }
        }
        m
    };
    mul(rz, mul(ry, rx))
}

fn hash_bytes(bytes: &[u8]) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    bytes.hash(&mut h);
    h.finish()
}

/// Decodes an image file held in memory. TGA has no magic number, so it is tried last.
fn decode_image(bytes: &[u8]) -> Result<image::RgbaImage> {
    let img = match image::load_from_memory(bytes) {
        Ok(i) => i,
        Err(e) => image::load_from_memory_with_format(bytes, image::ImageFormat::Tga).map_err(|_| e)?,
    };
    Ok(img.to_rgba8())
}

impl Engine {
    // ----------------------------------------------------------------------------------------
    // Image registry

    /// Loads an image file into the registry (an image with the same content is reused).
    pub fn import_image_file(&mut self, path: &Path) -> Result<ImageId> {
        let bytes = std::fs::read(path).with_context(|| format!("reading {}", path.display()))?;
        let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "image".into());
        self.import_image_bytes(&name, bytes)
    }

    /// Adds an encoded image (PNG, JPEG or TGA) to the registry. An image with the same
    /// content is reused, so the same file loaded twice is one texture.
    pub fn import_image_bytes(&mut self, name: &str, bytes: Vec<u8>) -> Result<ImageId> {
        let hash = hash_bytes(&bytes);
        if let Some((id, _)) = self.materials.images.iter().find(|(_, e)| e.hash == hash && e.bytes.len() == bytes.len()) {
            return Ok(*id);
        }
        let id = self.materials.next_image.max(1);
        self.register_image(id, name, bytes)?;
        Ok(id)
    }

    /// Registers an image under a given id (used when opening a project). Replaces any image
    /// already registered under that id.
    pub fn register_image(&mut self, id: ImageId, name: &str, bytes: Vec<u8>) -> Result<()> {
        crate::robust::check_image_bytes(&bytes).with_context(|| format!("image '{name}'"))?;
        let mut rgba = decode_image(&bytes).with_context(|| format!("decoding image '{name}'"))?;
        let (mut w, mut h) = rgba.dimensions();
        if w == 0 || h == 0 {
            return Err(anyhow!("image '{name}' is empty"));
        }
        if w.max(h) > MAX_IMAGE_SIZE {
            let k = MAX_IMAGE_SIZE as f32 / w.max(h) as f32;
            (w, h) = (((w as f32 * k) as u32).max(1), ((h as f32 * k) as u32).max(1));
            rgba = image::imageops::resize(&rgba, w, h, image::imageops::FilterType::Triangle);
        }
        self.ensure_resolve_gpu();
        let tex = self.upload_image(&rgba);
        let hash = hash_bytes(&bytes);
        self.materials.images.insert(id, ImageEntry { name: name.to_string(), bytes, width: w, height: h, hash, tex });
        self.materials.next_image = self.materials.next_image.max(id + 1);
        self.composite_dirty = true;
        Ok(())
    }

    /// Registered images as (id, name, width, height).
    pub fn images(&self) -> Vec<(ImageId, String, u32, u32)> {
        self.materials.images.iter().map(|(id, e)| (*id, e.name.clone(), e.width, e.height)).collect()
    }

    pub fn image(&self, id: ImageId) -> Option<&ImageEntry> {
        self.materials.images.get(&id)
    }

    /// Forgets every image and resolved fill (a new or opened project starts clean).
    pub fn clear_images(&mut self) {
        self.materials.images.clear();
        self.materials.fills.clear();
        self.materials.next_image = 0;
        self.composite_dirty = true;
    }

    fn upload_image(&self, rgba: &image::RgbaImage) -> Tex {
        let (w, h) = rgba.dimensions();
        let levels = w.max(h).ilog2() + 1;
        let texture = self.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("fill_image"),
            size: wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
            mip_level_count: levels,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: FMT_IMAGE,
            usage: wgpu::TextureUsages::TEXTURE_BINDING
                | wgpu::TextureUsages::RENDER_ATTACHMENT
                | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        self.queue.write_texture(
            texture.as_image_copy(),
            rgba.as_raw(),
            wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(w * 4), rows_per_image: None },
            wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
        );
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        let tex = Tex { texture, view, format: FMT_IMAGE, width: w, height: h };
        let gpu = self.materials.gpu.as_ref().expect("resolve pipelines exist");
        let views = mip_views(&tex);
        let mut enc = self.device.create_command_encoder(&Default::default());
        for pair in views.windows(2) {
            let bg = bind_group(&self.device, &gpu.mip_layout, &[Res::View(&pair[0]), Res::Samp(&gpu.mip_sampler)]);
            let mut pass = begin_pass(&mut enc, "image_mip", &[color_attachment(&pair[1], None)], None);
            pass.set_pipeline(&gpu.mip_pipe);
            pass.set_bind_group(0, &bg, &[]);
            pass.draw(0..3, 0..1);
        }
        self.queue.submit([enc.finish()]);
        tex
    }

    // ----------------------------------------------------------------------------------------
    // Resolving fill layers

    pub(super) fn ensure_resolve_gpu(&mut self) {
        if self.materials.gpu.is_some() {
            return;
        }
        let d = &self.device;
        let layout_bgl = bgl(
            d,
            "fill_resolve",
            &[
                Bind::Uniform,
                Bind::TexLoad,
                Bind::TexLoad,
                Bind::TexFilter,
                Bind::TexFilter,
                Bind::TexFilter,
                Bind::TexFilter,
                Bind::Sampler,
                Bind::TexFilter,
                Bind::TexFilter,
                Bind::TexFilter,
            ],
        );
        let mip_layout = bgl(d, "image_mip", &[Bind::TexFilter, Bind::Sampler]);
        let m_res = shader(d, "fill_resolve", include_str!("../shaders/fill_resolve.wgsl"));
        let m_mip = shader(d, "image_mip", include_str!("../shaders/image_mip.wgsl"));
        let pipe = make_pipeline(d, PipeDesc {
            label: "fill_resolve",
            layout: &layout(d, &layout_bgl),
            module: &m_res,
            vs: "vs_fullscreen",
            fs: "fs_resolve",
            mesh: false,
            targets: &[target(FMT_A), target(FMT_B), target(FMT_H), target(FMT_E), target(FMT_O)],
            depth: None,
        });
        let pipe_n = make_pipeline(d, PipeDesc {
            label: "fill_resolve_normal",
            layout: &layout(d, &layout_bgl),
            module: &m_res,
            vs: "vs_fullscreen",
            fs: "fs_resolve_n",
            mesh: false,
            targets: &[target(FMT_N)],
            depth: None,
        });
        let mip_pipe = make_pipeline(d, PipeDesc {
            label: "image_mip",
            layout: &layout(d, &mip_layout),
            module: &m_mip,
            vs: "vs_fullscreen",
            fs: "fs_image_mip",
            mesh: false,
            targets: &[target(FMT_IMAGE)],
            depth: None,
        });
        let sampler = d.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("fill_image"),
            address_mode_u: wgpu::AddressMode::Repeat,
            address_mode_v: wgpu::AddressMode::Repeat,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            anisotropy_clamp: 8,
            ..Default::default()
        });
        let mip_sampler = d.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("image_mip"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        let dummy = create_tex(d, "fill_dummy", 1, 1, FMT_IMAGE, LAYER_USAGE);
        self.clear_tex(&dummy, 0.5);
        self.materials.gpu = Some(ResolveGpu { pipe, pipe_n, layout: layout_bgl, sampler, mip_pipe, mip_layout, mip_sampler, dummy });
    }

    /// Fingerprint of everything a resolved fill depends on.
    pub(super) fn sources_stamp(&self, mat: &Material, src: &FillSources) -> u64 {
        let mut h = std::collections::hash_map::DefaultHasher::new();
        format!("{:?}|{:?}", mat, src).hash(&mut h);
        self.res.hash(&mut h);
        self.materials.bake_gen.hash(&mut h);
        for id in src.image_ids() {
            self.materials.images.get(&id).map(|e| e.hash).hash(&mut h);
        }
        h.finish()
    }

    /// Records one resolve pass that evaluates `mat` / `src` into the six textures `out`
    /// (A, B, H, E, O, N, sized like the layer resolution). Needs `ensure_resolve_gpu` first.
    pub(super) fn record_resolve(&self, enc: &mut wgpu::CommandEncoder, mat: &Material, src: &FillSources, out: [&Tex; 6]) {
        let gpu = self.materials.gpu.as_ref().expect("resolve pipelines exist");
        let uniform = self.device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("fill_uniform"),
            contents: bytemuck::bytes_of(&fill_uniform(mat, src, &self.materials.images)),
            usage: wgpu::BufferUsages::UNIFORM,
        });
        let img_view = |c: usize| -> &wgpu::TextureView {
            let ch = src.channel(c);
            match ch.image.and_then(|id| self.materials.images.get(&id)) {
                Some(e) if ch.kind == SourceKind::Image => &e.tex.view,
                _ => &gpu.dummy.view,
            }
        };
        let bg = bind_group(&self.device, &gpu.layout, &[
            Res::Buf(&uniform),
            Res::View(&self.bake0.view),
            Res::View(&self.bake1.view),
            Res::View(img_view(0)),
            Res::View(img_view(1)),
            Res::View(img_view(2)),
            Res::View(img_view(3)),
            Res::Samp(&gpu.sampler),
            Res::View(img_view(4)),
            Res::View(img_view(5)),
            Res::View(img_view(6)),
        ]);
        let mut pass = begin_pass(
            enc,
            "fill_resolve",
            &[
                color_attachment(&out[0].view, None),
                color_attachment(&out[1].view, None),
                color_attachment(&out[2].view, None),
                color_attachment(&out[3].view, None),
                color_attachment(&out[4].view, None),
            ],
            None,
        );
        pass.set_pipeline(&gpu.pipe);
        pass.set_bind_group(0, &bg, &[]);
        pass.draw(0..3, 0..1);
        drop(pass);
        let mut pass = begin_pass(enc, "fill_resolve_normal", &[color_attachment(&out[5].view, None)], None);
        pass.set_pipeline(&gpu.pipe_n);
        pass.set_bind_group(0, &bg, &[]);
        pass.draw(0..3, 0..1);
    }

    /// Re-evaluates the image / procedural fill layers whose settings, images, mesh or
    /// resolution changed since they were last resolved. Called at the start of `composite`.
    pub(super) fn resolve_fills(&mut self, doc: &Document) {
        let textured = |l: &&Layer| l.kind == LayerKind::Fill && l.sources.is_textured();
        let live: HashSet<LayerId> = doc.layers.iter().filter(textured).map(|l| l.id).collect();
        self.materials.fills.retain(|id, _| live.contains(id));
        let mut todo = Vec::new();
        for layer in doc.layers.iter().filter(textured).filter(|l| l.visible && l.opacity > 0.0) {
            let stamp = self.sources_stamp(&layer.fill, &layer.sources);
            if self.materials.fills.get(&layer.id).is_none_or(|f| f.stamp != stamp) {
                todo.push((layer, stamp));
            }
        }
        if todo.is_empty() {
            return;
        }
        self.ensure_resolve_gpu();
        let res = self.res;
        let mut enc = self.device.create_command_encoder(&Default::default());
        for (layer, stamp) in todo {
            let reuse = self.materials.fills.remove(&layer.id).filter(|f| f.a.width == res);
            let (a, b, h, e, o, n) = match reuse {
                Some(f) => (f.a, f.b, f.h, f.e, f.o, f.n),
                None => (
                    create_tex(&self.device, "fill_a", res, res, FMT_A, LAYER_USAGE),
                    create_tex(&self.device, "fill_b", res, res, FMT_B, LAYER_USAGE),
                    create_tex(&self.device, "fill_h", res, res, FMT_H, LAYER_USAGE),
                    create_tex(&self.device, "fill_e", res, res, FMT_E, LAYER_USAGE),
                    create_tex(&self.device, "fill_o", res, res, FMT_O, LAYER_USAGE),
                    create_tex(&self.device, "fill_n", res, res, FMT_N, LAYER_USAGE),
                ),
            };
            self.record_resolve(&mut enc, &layer.fill, &layer.sources, [&a, &b, &h, &e, &o, &n]);
            self.materials.fills.insert(layer.id, FillGpu { a, b, h, e, o, n, stamp });
        }
        self.queue.submit([enc.finish()]);
    }

    /// The textures `composite` should read as a layer's A / B / H / E / O channels: the
    /// resolved fill for image / procedural fills, the layer's own textures otherwise.
    pub(super) fn content_views<'a>(&'a self, id: LayerId, gpu: &'a LayerGpu) -> [&'a wgpu::TextureView; 6] {
        match self.materials.fills.get(&id) {
            Some(f) => [&f.a.view, &f.b.view, &f.h.view, &f.e.view, &f.o.view, &f.n.view],
            None => [&gpu.a.view, &gpu.b.view, &gpu.h.view, &gpu.e.view, &gpu.o.view, &gpu.n.view],
        }
    }

    /// GPU memory of resolved fills and registered images, for diagnostics.
    pub fn material_bytes(&self) -> u64 {
        let fills: u64 = self.materials.fills.values().map(|f| f.a.bytes() + f.b.bytes() + f.h.bytes() + f.e.bytes() + f.o.bytes() + f.n.bytes()).sum();
        let images: u64 = self.materials.images.values().map(|e| e.tex.bytes() * 4 / 3).sum();
        fills + images
    }
}

pub(super) fn fill_uniform(f: &Material, s: &FillSources, images: &BTreeMap<ImageId, ImageEntry>) -> FillUniform {
    let en = |b: bool| if b { 1.0 } else { 0.0 };
    let rot = s.rotation.to_radians();
    let mut kinds = [0.0; 7];
    let mut chan = [[0.0; 4]; 7];
    // Six image channels can pick a component (the normal map keeps its xy).
    let mut chsel = [0.0; 8];
    for (i, c) in s.channels().enumerate() {
        chsel[i] = c.channel.min(4) as f32;
        // An image channel without a usable image falls back to the constant.
        let usable = match c.kind {
            SourceKind::Constant => false,
            SourceKind::Image => c.image.is_some_and(|id| images.contains_key(&id)),
            SourceKind::Procedural => true,
        };
        kinds[i] = if !usable {
            0.0
        } else if c.kind == SourceKind::Image {
            1.0
        } else {
            2.0
        };
        chan[i] = [c.procedural.index() as f32, c.scale, c.contrast, en(c.invert)];
    }
    FillUniform {
        color: [f.color[0], f.color[1], f.color[2], en(f.enabled[0])],
        vals: [f.roughness, f.metallic, f.height, s.projection.index() as f32],
        en: [en(f.enabled[1]), en(f.enabled[2]), en(f.enabled[3]), s.sharpness.max(0.1)],
        xform: [s.tiling[0], s.tiling[1], s.offset[0], s.offset[1]],
        xform2: [rot.cos(), rot.sin(), s.triplanar_scale, s.axis.index() as f32],
        kinds: [kinds[0], kinds[1], kinds[2], kinds[3]],
        chan: [chan[0], chan[1], chan[2], chan[3]],
        ext: [f.emissive[0], f.emissive[1], f.emissive[2], en(f.enabled_ext[0])],
        ext2: [f.opacity, en(f.enabled_ext[1]), 0.0, 0.0],
        pxf: euler_matrix(s.rotation3).map(|r| [r[0], r[1], r[2], 0.0]),
        pcenter: [s.center[0], s.center[1], s.center[2], 0.0],
        pstretch: [s.stretch[0].max(0.01), s.stretch[1].max(0.01), s.stretch[2].max(0.01), 0.0],
        kinds2: [kinds[4], kinds[5], s.normal.contrast, kinds[6]],
        chan2: [chan[4], chan[5]],
        // Slot 6 is the normal map's green flip (a DirectX map), not a channel pick.
        chsel: [[chsel[0], chsel[1], chsel[2], chsel[3]], [chsel[4], chsel[5], en(s.normal.invert), 0.0]],
    }
}
