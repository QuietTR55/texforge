//! Smart materials: a reusable stack of fill and adjustment layers (with their generators,
//! adjustments and images), stored as a `.tfmat` file and applied to any project.
//!
//! A `.tfmat` file is JSON. It holds fill, adjustment and paint layers. Paint layers and
//! hand-painted layer masks are stored as PNG pixels in `pixels` (base64 inside the JSON), tied
//! to the layer by index. Their pixels belong to one mesh's UV layout: on apply they are
//! resampled to the project resolution, but they only line up on a mesh with the same UVs.
//! Masks that were never painted are not saved (applied layers start with white masks and
//! shape themselves through their generators). Images used by fill layers are embedded (base64
//! of the original file) so the file is self-contained. Files from before paint support have no
//! `pixels` and load as before.

use crate::document::{
    ChannelSource, Document, GeneratorParams, ImageId, Layer, LayerId, LayerKind, MaskGenerator, Material, ProceduralKind, WorldGenParams,
    SourceKind,
};
use crate::engine::{Engine, LayerPixels};
use anyhow::{bail, Context, Result};
use half::f16;
use image::{DynamicImage, ImageFormat, RgbaImage};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

pub const EXTENSION: &str = "tfmat";
pub const SMART_MATERIAL_VERSION: u32 = 1;

/// One texture of a layer's pixels, PNG encoded and base64 wrapped. `name` is one of
/// `a`, `b`, `h`, `e`, `o`, `n` (paint layers) or `mask` (a painted layer mask).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SmartTexture {
    pub name: String,
    pub data: String,
}

/// The saved pixels of the layer at index `layer` of `SmartMaterial::layers`, `size` texels square.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SmartPixels {
    pub layer: usize,
    pub size: u32,
    pub textures: Vec<SmartTexture>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SmartImage {
    /// Id the layers' sources refer to (only meaningful inside this file).
    pub id: ImageId,
    pub name: String,
    /// The image file, base64 encoded.
    pub data: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SmartMaterial {
    pub version: u32,
    pub name: String,
    #[serde(default)]
    pub description: String,
    /// sRGB color shown in the browser.
    #[serde(default)]
    pub swatch: [f32; 3],
    /// Bottom to top: fill, adjustment and paint layers.
    pub layers: Vec<Layer>,
    #[serde(default)]
    pub images: Vec<SmartImage>,
    /// Painted pixels of paint layers and painted masks (empty for mask-only materials).
    #[serde(default)]
    pub pixels: Vec<SmartPixels>,
}

/// Which layers of the document a new smart material is built from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scope {
    /// Only the selected layer.
    Selected,
    /// The selected layer and this many layers below it.
    SelectedAndBelow(usize),
    /// Every fill and adjustment layer in the document.
    AllEffects,
}

/// The layers of `doc` a smart material would be built from (paint layers included).
pub fn pick_layers(doc: &Document, scope: Scope) -> Vec<Layer> {
    let sel = doc.selected.and_then(|id| doc.index_of(id));
    match scope {
        Scope::Selected => sel.map(|i| vec![doc.layers[i].clone()]).unwrap_or_default(),
        Scope::SelectedAndBelow(n) => sel.map(|i| doc.layers[i.saturating_sub(n)..=i].to_vec()).unwrap_or_default(),
        Scope::AllEffects => doc.layers.iter().filter(|l| l.is_mask_only()).cloned().collect(),
    }
}

impl SmartMaterial {
    /// Builds a smart material from layers, embedding the images the fill layers use and the
    /// pixels of paint layers and painted masks. Fails if no layer is given.
    pub fn from_layers(engine: &Engine, name: &str, layers: &[Layer]) -> Result<SmartMaterial> {
        Self::build(engine, name, layers, true)
    }

    /// Like `from_layers` but without reading back painted pixels: for previews, which would
    /// otherwise read and encode every layer whenever a property changes.
    pub fn from_layers_preview(engine: &Engine, name: &str, layers: &[Layer]) -> Result<SmartMaterial> {
        Self::build(engine, name, layers, false)
    }

    fn build(engine: &Engine, name: &str, layers: &[Layer], with_pixels: bool) -> Result<SmartMaterial> {
        // Anchors read other paint layers, which may not be in the material: their references
        // are dropped here so they don't dangle when the material is applied elsewhere.
        let layers: Vec<Layer> = layers.iter().cloned().map(strip_anchors).collect();
        if layers.is_empty() {
            bail!("nothing to save: no layers selected");
        }
        let mut pixels = Vec::new();
        for (i, l) in layers.iter().enumerate().filter(|_| with_pixels) {
            let Some(px) = engine.read_layer(l.id) else { continue };
            let paint = !l.is_mask_only();
            let painted_mask = px.mask.iter().any(|&v| v != 255);
            if !paint && !painted_mask {
                continue;
            }
            let textures = encode_pixels(&px, paint, painted_mask)?;
            pixels.push(SmartPixels { layer: i, size: px.size, textures });
        }
        let mut ids: Vec<ImageId> = layers.iter().flat_map(|l| l.sources.image_ids()).collect();
        ids.sort_unstable();
        ids.dedup();
        let images = ids
            .into_iter()
            .filter_map(|id| engine.image(id).map(|e| SmartImage { id, name: e.name.clone(), data: base64_encode(&e.bytes) }))
            .collect();
        let swatch = default_swatch(&layers);
        Ok(SmartMaterial {
            version: SMART_MATERIAL_VERSION,
            name: name.trim().to_string(),
            description: String::new(),
            swatch,
            layers,
            images,
            pixels,
        })
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        std::fs::write(path, serde_json::to_string_pretty(self)?).with_context(|| format!("writing {}", path.display()))
    }

    pub fn load(path: &Path) -> Result<SmartMaterial> {
        let text = std::fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
        let sm: SmartMaterial = serde_json::from_str(&text).with_context(|| format!("{} is not a smart material", path.display()))?;
        if sm.version > SMART_MATERIAL_VERSION {
            bail!(
                "this smart material was saved by a newer TexForge (format {}, this build reads up to {SMART_MATERIAL_VERSION})",
                sm.version
            );
        }
        Ok(sm)
    }

    /// Inserts the layers above the selected layer (or on top), as one undo step, and selects
    /// the top one. Images are registered with the engine (reusing identical ones). Returns
    /// the new layers' ids, bottom to top. Commit any pending layer edit before calling.
    /// The material of this smart material's first fill layer (its flat fill and image /
    /// pattern sources), with images registered with the engine, for the brush to paint with.
    pub fn brush_material(&self, engine: &mut Engine) -> Result<(crate::document::Material, crate::document::FillSources)> {
        let src = self.layers.iter().find(|l| l.kind == LayerKind::Fill).with_context(|| format!("'{}' has no fill layer", self.name))?;
        let mut remap: HashMap<ImageId, ImageId> = HashMap::new();
        for img in &self.images {
            let bytes = base64_decode(&img.data).with_context(|| format!("image '{}'", img.name))?;
            remap.insert(img.id, engine.import_image_bytes(&img.name, bytes)?);
        }
        let mut sources = src.sources;
        for c in sources.channels.iter_mut() {
            c.image = c.image.and_then(|id| remap.get(&id).copied());
            if c.kind == SourceKind::Image && c.image.is_none() {
                c.kind = SourceKind::Constant;
            }
        }
        Ok((src.fill, sources))
    }

    pub fn apply(&self, engine: &mut Engine, doc: &mut Document) -> Result<Vec<LayerId>> {
        if self.layers.is_empty() {
            bail!("'{}' has no layers", self.name);
        }
        // Do everything that can fail before touching the document.
        let mut remap: HashMap<ImageId, ImageId> = HashMap::new();
        for img in &self.images {
            let bytes = base64_decode(&img.data).with_context(|| format!("image '{}'", img.name))?;
            let id = engine.import_image_bytes(&img.name, bytes)?;
            remap.insert(img.id, id);
        }
        let res = engine.res;
        let mut painted: Vec<Option<LayerPixels>> = vec![None; self.layers.len()];
        for sp in &self.pixels {
            if let Some(slot) = painted.get_mut(sp.layer) {
                let px = decode_pixels(sp, res).with_context(|| format!("pixels of layer {}", sp.layer + 1))?;
                *slot = Some(px);
            }
        }
        let before = doc.layers.clone();
        let selected = doc.selected;
        let first = doc.selected.and_then(|id| doc.index_of(id)).map(|i| i + 1).unwrap_or(doc.layers.len());
        let mut ids = Vec::new();
        for (at, (i, src)) in (first..).zip(self.layers.iter().enumerate()) {
            let mut layer = doc.new_layer(src.kind);
            layer.name = src.name.clone();
            layer.visible = src.visible;
            layer.opacity = src.opacity;
            layer.blend = src.blend;
            layer.height_add = src.height_add;
            layer.fill = src.fill;
            layer.generator = src.generator;
            layer.world = src.world;
            layer.color_select = src.color_select.clone();
            layer.mask_stack = src.mask_stack.clone();
            layer.adjust = src.adjust;
            layer.sources = src.sources;
            for c in layer.sources.channels.iter_mut() {
                c.image = c.image.and_then(|id| remap.get(&id).copied());
                if c.kind == SourceKind::Image && c.image.is_none() {
                    c.kind = SourceKind::Constant;
                }
            }
            engine.add_layer(&layer);
            if let Some(px) = painted[i].take() {
                engine.write_layer(layer.id, &px);
            }
            ids.push(layer.id);
            doc.layers.insert(at, layer);
        }
        doc.selected = ids.last().copied();
        engine.record_layers_named(doc, before, selected, "Apply smart material");
        Ok(ids)
    }
}

/// PNG-encodes the textures of one layer: the paint textures for a paint layer, and the mask
/// when it is painted.
fn encode_pixels(px: &LayerPixels, paint: bool, with_mask: bool) -> Result<Vec<SmartTexture>> {
    let n = px.size;
    let mut out = Vec::new();
    let mut put = |name: &str, img: DynamicImage| -> Result<()> {
        let mut buf = std::io::Cursor::new(Vec::new());
        img.write_to(&mut buf, ImageFormat::Png)?;
        out.push(SmartTexture { name: name.into(), data: base64_encode(&buf.into_inner()) });
        Ok(())
    };
    let rgba = |v: &[u8], what: &str| RgbaImage::from_raw(n, n, v.to_vec()).map(DynamicImage::ImageRgba8).with_context(|| what.to_string());
    if paint {
        put("a", rgba(&px.a, "layer color")?)?;
        put("b", rgba(&px.b, "layer roughness and metallic")?)?;
        let h16: Vec<u16> = bytemuck::cast_slice::<u8, f16>(&px.h).iter().map(|v| (v.to_f32().clamp(0.0, 1.0) * 65535.0 + 0.5) as u16).collect();
        let h = image::ImageBuffer::<image::LumaA<u16>, Vec<u16>>::from_raw(n, n, h16).context("layer height")?;
        put("h", DynamicImage::ImageLumaA16(h))?;
        // Emissive, opacity and normal are optional: layers from before them have none.
        if !px.e.is_empty() {
            put("e", rgba(&px.e, "layer emissive")?)?;
        }
        if !px.o.is_empty() {
            let o = image::ImageBuffer::<image::LumaA<u8>, Vec<u8>>::from_raw(n, n, px.o.clone()).context("layer opacity")?;
            put("o", DynamicImage::ImageLumaA8(o))?;
        }
        if !px.n.is_empty() {
            put("n", rgba(&px.n, "layer normal")?)?;
        }
    }
    if with_mask {
        let m = image::GrayImage::from_raw(n, n, px.mask.clone()).context("layer mask")?;
        put("mask", DynamicImage::ImageLuma8(m))?;
    }
    Ok(out)
}

/// Decodes a saved layer's textures into pixels at `res` texels square (bilinear
/// resampling when the saved size differs). Textures that are missing stay empty.
fn decode_pixels(sp: &SmartPixels, res: u32) -> Result<LayerPixels> {
    let mut px = LayerPixels { size: res, ..Default::default() };
    for t in &sp.textures {
        let bytes = base64_decode(&t.data)?;
        let img = image::load_from_memory_with_format(&bytes, ImageFormat::Png).with_context(|| format!("texture '{}'", t.name))?;
        if img.width() != img.height() {
            bail!("texture '{}' is not square", t.name);
        }
        let from = img.width();
        // (bytes per texel, data) of each texture, in the layout the engine uses.
        // Textures with a coverage or alpha channel are resampled premultiplied (see
        // `resample_f32`); the height is kept as f32 until it is packed back into f16.
        let data = match t.name.as_str() {
            "a" | "e" | "n" => resample_square(&img.to_rgba8().into_raw(), from, res, 4, Some(3)),
            // B holds two values with their own coverage: roughness (r, coverage b) and
            // metallic (g, coverage a), resampled as two pairs.
            "b" => resample_pairs(&img.to_rgba8().into_raw(), from, res),
            "h" => {
                let src: Vec<f32> = img.to_luma_alpha16().into_raw().iter().map(|v| *v as f32 / 65535.0).collect();
                let h = if from == res { src } else { resample_f32(&src, from, res, 2, Some(1)) };
                let h: Vec<f16> = h.iter().map(|v| f16::from_f32(*v)).collect();
                bytemuck::cast_slice::<f16, u8>(&h).to_vec()
            }
            "o" => resample_square(&img.to_luma_alpha8().into_raw(), from, res, 2, Some(1)),
            "mask" => resample_square(&img.to_luma8().into_raw(), from, res, 1, None),
            other => bail!("unknown texture '{other}'"),
        };
        match t.name.as_str() {
            "a" => px.a = data,
            "b" => px.b = data,
            "h" => px.h = data,
            "e" => px.e = data,
            "o" => px.o = data,
            "n" => px.n = data,
            _ => px.mask = data,
        }
    }
    Ok(px)
}

/// Bilinear resampling of a square grid of `channels` float values per texel. When `alpha` is
/// given, colour channels are interpolated premultiplied by it and divided back out, so a
/// transparent neighbour's colour can't darken the edge of a painted area.
fn resample_f32(src: &[f32], from: u32, to: u32, channels: usize, alpha: Option<usize>) -> Vec<f32> {
    let (fw, tw) = (from as usize, to as usize);
    let scale = from as f32 / to as f32;
    let mut out = vec![0.0f32; tw * tw * channels];
    // Source position of each destination column/row: (lower index, upper index, weight).
    let taps: Vec<(usize, usize, f32)> = (0..tw)
        .map(|i| {
            let s = ((i as f32 + 0.5) * scale - 0.5).clamp(0.0, (fw - 1) as f32);
            let i0 = s.floor() as usize;
            (i0, (i0 + 1).min(fw - 1), s - i0 as f32)
        })
        .collect();
    let mut acc = vec![0.0f32; channels];
    for (y, &(y0, y1, fy)) in taps.iter().enumerate() {
        for (x, &(x0, x1, fx)) in taps.iter().enumerate() {
            acc.iter_mut().for_each(|v| *v = 0.0);
            let corners = [(y0, x0, (1.0 - fy) * (1.0 - fx)), (y0, x1, (1.0 - fy) * fx), (y1, x0, fy * (1.0 - fx)), (y1, x1, fy * fx)];
            for (sy, sx, w) in corners {
                let i = (sy * fw + sx) * channels;
                let a = alpha.map_or(1.0, |ai| src[i + ai]);
                for c in 0..channels {
                    if Some(c) == alpha {
                        acc[c] += w * a;
                    } else {
                        acc[c] += w * a * src[i + c];
                    }
                }
            }
            let o = (y * tw + x) * channels;
            match alpha {
                Some(ai) => {
                    let a = acc[ai];
                    for c in 0..channels {
                        out[o + c] = if c == ai { a } else if a > 1e-6 { acc[c] / a } else { 0.0 };
                    }
                }
                None => out[o..o + channels].copy_from_slice(&acc),
            }
        }
    }
    out
}

/// Bilinear resampling of a square texel grid of 8-bit channels (see `resample_f32`).
fn resample_square(data: &[u8], from: u32, to: u32, channels: usize, alpha: Option<usize>) -> Vec<u8> {
    if from == to {
        return data.to_vec();
    }
    let src: Vec<f32> = data.iter().map(|&v| v as f32 / 255.0).collect();
    resample_f32(&src, from, to, channels, alpha).iter().map(|v| (v * 255.0 + 0.5).clamp(0.0, 255.0) as u8).collect()
}

/// A copy of `layer` without anchor references (the primary generator's and every stack
/// entry's `anchor_layer`).
fn strip_anchors(mut layer: Layer) -> Layer {
    layer.world.anchor_layer = None;
    for e in layer.mask_stack.iter_mut() {
        e.world.anchor_layer = None;
    }
    layer
}

/// Resamples a B texture (roughness, metallic, roughness coverage, metallic coverage): each
/// value is premultiplied by its own coverage, not by the texel's last channel.
fn resample_pairs(data: &[u8], from: u32, to: u32) -> Vec<u8> {
    if from == to {
        return data.to_vec();
    }
    let pair = |v: usize, a: usize| -> Vec<u8> {
        let two: Vec<u8> = data.as_chunks::<4>().0.iter().flat_map(|t| [t[v], t[a]]).collect();
        resample_square(&two, from, to, 2, Some(1))
    };
    let (rough, metal) = (pair(0, 2), pair(1, 3));
    rough.as_chunks::<2>().0.iter().zip(metal.as_chunks::<2>().0).flat_map(|(r, m)| [r[0], m[0], r[1], m[1]]).collect()
}

/// The color a smart material is shown with: the topmost fill layer that covers everything,
/// or failing that the lowest fill layer.
fn default_swatch(layers: &[Layer]) -> [f32; 3] {
    let fills = || layers.iter().filter(|l| l.kind == LayerKind::Fill);
    fills()
        .rfind(|l| l.generator.mode == MaskGenerator::None && l.fill.enabled[0] && l.sources.channels[0].kind == SourceKind::Constant)
        .or_else(|| fills().next())
        .map(|l| l.fill.color)
        .unwrap_or([0.5, 0.5, 0.5])
}

// --------------------------------------------------------------------------------------------
// User library

/// Folder holding the user's smart materials. `TEXFORGE_MATERIALS` overrides it.
pub fn library_dir() -> Option<PathBuf> {
    if let Some(p) = std::env::var_os("TEXFORGE_MATERIALS") {
        return Some(PathBuf::from(p));
    }
    let var = |k: &str| std::env::var_os(k).map(PathBuf::from).filter(|p| !p.as_os_str().is_empty());
    if cfg!(target_os = "windows") {
        var("APPDATA").map(|p| p.join("TexForge").join("materials"))
    } else if cfg!(target_os = "macos") {
        var("HOME").map(|p| p.join("Library").join("Application Support").join("TexForge").join("materials"))
    } else {
        var("XDG_DATA_HOME").or_else(|| var("HOME").map(|h| h.join(".local").join("share"))).map(|p| p.join("texforge").join("materials"))
    }
}

#[derive(Clone, Debug)]
pub struct LibraryEntry {
    pub path: PathBuf,
    pub name: String,
    pub swatch: [f32; 3],
}

/// The `.tfmat` files in the library folder, by name. Files that can't be read are skipped.
pub fn list_library() -> Vec<LibraryEntry> {
    let Some(dir) = library_dir() else { return Vec::new() };
    let Ok(rd) = std::fs::read_dir(dir) else { return Vec::new() };
    let mut out: Vec<LibraryEntry> = rd
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case(EXTENSION)))
        .filter_map(|p| SmartMaterial::load(&p).ok().map(|sm| LibraryEntry { path: p, name: sm.name, swatch: sm.swatch }))
        .collect();
    out.sort_by_key(|e| e.name.to_lowercase());
    out
}

/// Saves into the library folder as `<name>.tfmat` (replacing a file of the same name).
pub fn save_to_library(sm: &SmartMaterial) -> Result<PathBuf> {
    let dir = library_dir().context("no home folder to keep the library in")?;
    let stem: String = sm
        .name
        .chars()
        .map(|c| if c.is_alphanumeric() || c == '-' || c == '_' || c == ' ' { c } else { '_' })
        .collect::<String>()
        .trim()
        .to_string();
    let stem = if stem.is_empty() { "smart material".to_string() } else { stem };
    let path = dir.join(format!("{stem}.{EXTENSION}"));
    sm.save(&path)?;
    Ok(path)
}

// --------------------------------------------------------------------------------------------
// Base64 (standard alphabet, padded)

const B64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

pub fn base64_encode(data: &[u8]) -> String {
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for chunk in data.chunks(3) {
        let n = (chunk[0] as u32) << 16 | (*chunk.get(1).unwrap_or(&0) as u32) << 8 | *chunk.get(2).unwrap_or(&0) as u32;
        out.push(B64[(n >> 18) as usize & 63] as char);
        out.push(B64[(n >> 12) as usize & 63] as char);
        out.push(if chunk.len() > 1 { B64[(n >> 6) as usize & 63] as char } else { '=' });
        out.push(if chunk.len() > 2 { B64[n as usize & 63] as char } else { '=' });
    }
    out
}

pub fn base64_decode(text: &str) -> Result<Vec<u8>> {
    let mut out = Vec::with_capacity(text.len() / 4 * 3);
    let (mut acc, mut bits) = (0u32, 0u32);
    for c in text.bytes() {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            b'=' => break,
            b' ' | b'\n' | b'\r' | b'\t' => continue,
            _ => bail!("invalid base64 data"),
        };
        acc = acc << 6 | v as u32;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
            acc &= (1 << bits) - 1;
        }
    }
    Ok(out)
}

// --------------------------------------------------------------------------------------------
// Built-in smart materials

fn fill(d: &mut Document, name: &str, color: [f32; 3], roughness: f32, metallic: f32) -> Layer {
    let mut l = d.new_layer(LayerKind::Fill);
    l.name = name.into();
    l.fill = Material { color, roughness, metallic, height: 0.5, enabled: [true, true, true, false], ..Default::default() };
    l
}

fn gen(mut l: Layer, mode: MaskGenerator, level: f32, contrast: f32, noise_scale: f32, noise_amount: f32) -> Layer {
    l.generator = GeneratorParams { mode, level, contrast, noise_scale, noise_amount, invert: false };
    l
}

/// A layer whose mask is a procedural pattern (`MaskGenerator::Pattern`): UV or object-space
/// projection at `scale`, optionally inverted.
fn pattern_mask(mut l: Layer, kind: ProceduralKind, scale: f32, uv: bool, contrast: f32, invert: bool) -> Layer {
    l.generator = GeneratorParams { mode: MaskGenerator::Pattern, level: 0.5, contrast, noise_scale: 6.0, noise_amount: 0.0, invert };
    l.world = WorldGenParams { pattern: kind, pattern_scale: scale, pattern_uv: uv, ..Default::default() };
    l
}

fn opacity(mut l: Layer, o: f32) -> Layer {
    l.opacity = o;
    l
}

fn pattern(kind: ProceduralKind, scale: f32, contrast: f32) -> ChannelSource {
    ChannelSource { kind: SourceKind::Procedural, procedural: kind, scale, contrast, ..Default::default() }
}

/// Only the roughness varies, following a pattern.
fn rough_pattern(d: &mut Document, name: &str, base: f32, p: ChannelSource, o: f32) -> Layer {
    let mut l = fill(d, name, [0.5; 3], base, 0.0);
    l.fill.enabled = [false, true, false, false];
    l.sources.channels[1] = p;
    opacity(l, o)
}

/// Height bumps from a pattern, added to the layers below.
fn bump_pattern(d: &mut Document, name: &str, p: ChannelSource, o: f32) -> Layer {
    let mut l = fill(d, name, [0.5; 3], 0.5, 0.0);
    l.fill.enabled = [false, false, false, true];
    l.sources.channels[3] = p;
    l.height_add = true;
    opacity(l, o)
}

fn smart(name: &str, description: &str, swatch: [f32; 3], layers: Vec<Layer>) -> SmartMaterial {
    SmartMaterial {
        version: SMART_MATERIAL_VERSION,
        name: name.into(),
        description: description.into(),
        swatch,
        layers,
        images: Vec::new(),
        pixels: Vec::new(),
    }
}

/// The smart materials that ship with TexForge, built from the existing generators and
/// procedural fills.
pub fn builtin() -> Vec<SmartMaterial> {
    use MaskGenerator::*;
    let mut d = Document::default();
    let d = &mut d;
    let mut out = Vec::new();

    let layers = vec![
        fill(d, "Bare metal", [0.56, 0.57, 0.58], 0.4, 1.0),
        fill(d, "Paint", [0.6, 0.06, 0.05], 0.38, 0.0),
        rough_pattern(d, "Paint grain", 0.4, pattern(ProceduralKind::Fbm, 60.0, 1.2), 0.3),
        gen(fill(d, "Edge wear", [0.77, 0.78, 0.78], 0.3, 1.0), Edges, 0.55, 0.65, 14.0, 0.4),
        opacity(gen(fill(d, "Cavity grime", [0.06, 0.05, 0.04], 0.85, 0.0), Cavity, 0.5, 0.5, 10.0, 0.3), 0.7),
    ];
    out.push(smart("Painted metal (edge wear)", "Red paint over bare metal, chipped on the edges, grime in the cavities.", [0.6, 0.06, 0.05], layers));

    let rust_mask = |l: Layer| gen(l, Noise, 0.5, 0.75, 7.0, 0.0);
    let mut rust_tint = fill(d, "Rust variation", [0.9, 0.45, 0.2], 0.85, 0.0);
    rust_tint.fill.enabled = [true, false, false, false];
    rust_tint.sources.channels[0] = pattern(ProceduralKind::Fbm, 22.0, 1.0);
    let layers = vec![
        fill(d, "Iron", [0.45, 0.45, 0.46], 0.5, 1.0),
        rust_mask(fill(d, "Rust", [0.42, 0.18, 0.08], 0.85, 0.0)),
        opacity(rust_mask(rust_tint), 0.6),
        rust_mask(opacity(bump_pattern(d, "Rust pitting", pattern(ProceduralKind::Cells, 60.0, 1.6), 1.0), 0.35)),
        opacity(gen(fill(d, "Cavity dirt", [0.09, 0.065, 0.045], 0.9, 0.0), Cavity, 0.55, 0.55, 10.0, 0.3), 0.8),
    ];
    out.push(smart("Rusty iron (cavity dirt)", "Iron with noisy rust patches, pitting, and dirt in the crevices.", [0.42, 0.18, 0.08], layers));

    let layers = vec![
        fill(d, "Plastic", [0.1, 0.32, 0.65], 0.45, 0.0),
        rough_pattern(d, "Micro roughness", 0.45, pattern(ProceduralKind::Fbm, 40.0, 1.3), 0.35),
        gen(fill(d, "Edge scuffs", [0.75, 0.77, 0.8], 0.65, 0.0), Edges, 0.5, 0.5, 20.0, 0.5),
        opacity(gen(fill(d, "Grime", [0.05, 0.05, 0.045], 0.8, 0.0), Cavity, 0.5, 0.5, 10.0, 0.3), 0.5),
    ];
    out.push(smart("Worn plastic", "Blue plastic with scuffed edges and a slightly uneven finish.", [0.1, 0.32, 0.65], layers));

    let layers = vec![
        opacity(gen(fill(d, "Dust", [0.56, 0.51, 0.43], 0.95, 0.0), Top, 0.5, 0.5, 9.0, 0.45), 0.9),
        opacity(gen(fill(d, "Dust in cavities", [0.42, 0.38, 0.31], 0.95, 0.0), Cavity, 0.45, 0.5, 10.0, 0.3), 0.55),
        {
            let mut a = d.new_layer(LayerKind::Adjustment);
            a.name = "Fade".into();
            a.adjust.saturation = 0.85;
            a.adjust.brightness = 0.95;
            opacity(gen(a, Noise, 0.5, 0.4, 5.0, 0.0), 0.6)
        },
    ];
    out.push(smart("Dusty surface", "A layer of dust on up-facing surfaces, settling in cavities.", [0.56, 0.51, 0.43], layers));

    let layers = vec![
        fill(d, "Gold", [1.0, 0.77, 0.34], 0.22, 1.0),
        rough_pattern(d, "Micro scratches", 0.22, pattern(ProceduralKind::Fbm, 50.0, 1.5), 0.3),
        opacity(gen(fill(d, "Cavity patina", [0.3, 0.19, 0.07], 0.55, 1.0), Cavity, 0.5, 0.55, 10.0, 0.3), 0.6),
        opacity(gen(fill(d, "Edge shine", [1.0, 0.85, 0.5], 0.12, 1.0), Edges, 0.5, 0.6, 14.0, 0.2), 0.7),
    ];
    out.push(smart("Gold", "Polished gold with fine scratches, dark patina in recesses and bright edges.", [1.0, 0.77, 0.34], layers));

    let layers = vec![
        fill(d, "Rubber", [0.07, 0.07, 0.07], 0.9, 0.0),
        bump_pattern(d, "Rubber grain", pattern(ProceduralKind::Cells, 90.0, 1.2), 0.15),
        rough_pattern(d, "Roughness variation", 0.9, pattern(ProceduralKind::Fbm, 30.0, 1.0), 0.25),
        opacity(gen(fill(d, "Edge wear", [0.2, 0.2, 0.2], 0.75, 0.0), Edges, 0.5, 0.5, 20.0, 0.4), 0.5),
    ];
    out.push(smart("Rubber", "Matte black rubber with fine grain and lightly worn edges.", [0.07, 0.07, 0.07], layers));

    // The pattern library: bricks, cracked concrete, planks, scratched steel, leaking rust,
    // ceramic tiles. Appended after the originals.
    let inverted = |mut p: ChannelSource| {
        p.invert = true;
        p
    };

    let mut brick_color = fill(d, "Brick color", [0.55, 0.22, 0.14], 0.8, 0.0);
    brick_color.fill.enabled = [true, false, false, false];
    brick_color.sources.channels[0] = pattern(ProceduralKind::Bricks, 12.0, 1.0);
    let mortar = pattern_mask(fill(d, "Mortar color", [0.74, 0.73, 0.7], 0.95, 0.0), ProceduralKind::Bricks, 12.0, true, 0.9, true);
    let layers = vec![
        fill(d, "Mortar", [0.5, 0.48, 0.45], 0.95, 0.0),
        brick_color,
        mortar,
        rough_pattern(d, "Brick roughness", 0.75, pattern(ProceduralKind::Grunge, 5.0, 1.2), 0.4),
        bump_pattern(d, "Brick and mortar relief", pattern(ProceduralKind::Bricks, 12.0, 1.2), 1.0),
        gen(opacity(fill(d, "Edge chips", [0.6, 0.58, 0.55], 0.9, 0.0), 1.0), Edges, 0.6, 0.6, 12.0, 0.4),
        opacity(gen(fill(d, "Cavity soot", [0.08, 0.07, 0.06], 0.95, 0.0), Cavity, 0.5, 0.5, 10.0, 0.3), 0.6),
    ];
    out.push(smart("Old bricks", "Running-bond brick with dark mortar, weathered surfaces and soot in the joints.", [0.55, 0.22, 0.14], layers));

    let layers = vec![
        fill(d, "Concrete", [0.5, 0.5, 0.48], 0.9, 0.0),
        {
            let mut g = fill(d, "Concrete tone", [0.62, 0.6, 0.57], 0.9, 0.0);
            g.fill.enabled = [true, false, false, false];
            g.sources.channels[0] = pattern(ProceduralKind::Grunge, 4.0, 1.0);
            g
        },
        bump_pattern(d, "Surface pits", pattern(ProceduralKind::Cells, 40.0, 1.4), 0.25),
        bump_pattern(d, "Cracks", inverted(pattern(ProceduralKind::CellEdges, 9.0, 2.0)), 0.9),
        opacity(gen(fill(d, "Crack grime", [0.16, 0.15, 0.13], 0.95, 0.0), Cavity, 0.5, 0.6, 10.0, 0.3), 0.7),
    ];
    out.push(smart("Cracked concrete", "Grey concrete with mottled tone, cracks in a cell network and grime in the cracks.", [0.5, 0.5, 0.48], layers));

    let mut plank_color = fill(d, "Plank color", [0.45, 0.28, 0.14], 0.6, 0.0);
    plank_color.fill.enabled = [true, false, false, false];
    plank_color.sources.channels[0] = pattern(ProceduralKind::WoodGrain, 10.0, 1.0);
    let layers = vec![
        plank_color,
        rough_pattern(d, "Plank roughness", 0.65, pattern(ProceduralKind::Fbm, 25.0, 1.2), 0.35),
        bump_pattern(d, "Plank seams", inverted(pattern(ProceduralKind::Stripes, 4.0, 1.5)), 0.9),
        gen(fill(d, "Edge wear", [0.6, 0.45, 0.28], 0.7, 0.0), Edges, 0.55, 0.6, 14.0, 0.4),
        opacity(gen(fill(d, "Dirt in seams", [0.1, 0.07, 0.04], 0.95, 0.0), Cavity, 0.5, 0.5, 10.0, 0.3), 0.5),
    ];
    out.push(smart("Wood planks", "Wood planks with grain, worn edges and dirt in the seams.", [0.45, 0.28, 0.14], layers));

    let layers = vec![
        fill(d, "Steel", [0.62, 0.63, 0.65], 0.35, 1.0),
        rough_pattern(d, "Scratch roughness", 0.3, pattern(ProceduralKind::Scratches, 70.0, 1.6), 0.7),
        bump_pattern(d, "Scratch depth", pattern(ProceduralKind::Scratches, 70.0, 1.0), 0.15),
        gen(fill(d, "Edge polish", [0.8, 0.81, 0.83], 0.2, 1.0), Edges, 0.5, 0.6, 14.0, 0.3),
        opacity(gen(fill(d, "Cavity oil", [0.07, 0.07, 0.08], 0.6, 0.0), Cavity, 0.5, 0.5, 10.0, 0.3), 0.4),
    ];
    out.push(smart("Scratched steel", "Brushed steel with fine random scratches, bright edges and oil in the cavities.", [0.62, 0.63, 0.65], layers));

    // Rust is a mask over clean iron: streaks from the Leaks pattern, flakes from Grunge.
    let rust_runs = pattern_mask(fill(d, "Rust runs", [0.5, 0.2, 0.07], 0.9, 0.0), ProceduralKind::Leaks, 12.0, true, 0.9, false);
    let rust_flakes = pattern_mask(fill(d, "Rust flakes", [0.45, 0.2, 0.09], 0.85, 0.0), ProceduralKind::Grunge, 9.0, true, 0.9, false);
    let layers = vec![
        fill(d, "Iron", [0.4, 0.41, 0.43], 0.55, 1.0),
        opacity(rust_runs, 0.85),
        rust_flakes,
        rough_pattern(d, "Rust roughness", 0.8, pattern(ProceduralKind::Grunge, 6.0, 1.0), 0.5),
        opacity(gen(fill(d, "Grime streaks", [0.08, 0.06, 0.04], 0.95, 0.0), Cavity, 0.5, 0.5, 10.0, 0.3), 0.6),
    ];
    out.push(smart("Leaking rust", "Iron with rust streaks running down from the edges, flaking patches and grime in the cavities.", [0.5, 0.2, 0.07], layers));

    let mut tile_color = fill(d, "Tile glaze", [0.86, 0.9, 0.92], 0.1, 0.0);
    tile_color.fill.enabled = [true, false, false, false];
    tile_color.sources.channels[0] = pattern(ProceduralKind::Tiles, 18.0, 1.0);
    let grout = pattern_mask(fill(d, "Grout color", [0.8, 0.79, 0.76], 0.85, 0.0), ProceduralKind::Tiles, 18.0, true, 0.9, true);
    let layers = vec![
        fill(d, "Grout", [0.72, 0.72, 0.7], 0.85, 0.0),
        tile_color,
        grout,
        rough_pattern(d, "Grout and glaze roughness", 0.1, inverted(pattern(ProceduralKind::Tiles, 18.0, 1.0)), 1.0),
        bump_pattern(d, "Tile edges", pattern(ProceduralKind::Tiles, 18.0, 1.0), 0.6),
        opacity(gen(fill(d, "Grout grime", [0.25, 0.25, 0.24], 0.9, 0.0), Cavity, 0.5, 0.5, 10.0, 0.3), 0.5),
    ];
    out.push(smart("Ceramic tiles", "Glossy square tiles with varied glaze, a rough grout line and grime in the joints.", [0.86, 0.9, 0.92], layers));

    // Height blend: the dirt is a flat fill that shows only where the brick relief below is low,
    // so it settles in the mortar joints and cracks instead of on the raised bricks.
    let mut brick_tone = fill(d, "Brick tone", [0.55, 0.24, 0.16], 0.8, 0.0);
    brick_tone.fill.enabled = [true, false, false, false];
    brick_tone.sources.channels[0] = pattern(ProceduralKind::Bricks, 8.0, 1.0);
    // Dirt sits in the deeper part of the joints (offset -0.1), with a soft edge, broken up by
    // noise so some mortar still shows.
    let mut joint_dirt = fill(d, "Dirt in the joints", [0.24, 0.18, 0.12], 0.95, 0.0);
    joint_dirt.generator = GeneratorParams { mode: HeightBlend, level: 0.45, contrast: 0.45, noise_scale: 6.0, noise_amount: 0.0, invert: false };
    joint_dirt.mask_stack = vec![crate::document::MaskEffect {
        generator: GeneratorParams { mode: Noise, level: 0.45, contrast: 0.5, noise_scale: 9.0, noise_amount: 0.0, invert: false },
        op: crate::document::MaskOp::Multiply,
        opacity: 1.0,
        ..Default::default()
    }];
    let layers = vec![
        fill(d, "Mortar", [0.62, 0.6, 0.56], 0.95, 0.0),
        brick_tone,
        rough_pattern(d, "Brick roughness", 0.7, pattern(ProceduralKind::Grunge, 5.0, 1.2), 0.4),
        bump_pattern(d, "Brick relief", pattern(ProceduralKind::Bricks, 8.0, 1.4), 1.0),
        opacity(joint_dirt, 0.85),
    ];
    out.push(smart("Dirt in the joints", "Bricks with dirt settling into the mortar joints, found by height blending the brick relief below.", [0.5, 0.3, 0.2], layers));

    out
}
