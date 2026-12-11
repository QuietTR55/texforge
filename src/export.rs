//! Texture export: Base Color, Roughness, Metallic, Height, Normal and packed maps, with
//! presets for common engines.

use crate::engine::Engine;
pub use crate::engine::Padding;
pub use crate::export_template::{BitDepth, Channel, ChannelSource, ExportTemplate, Layout, OutputFile};
use crate::export_template::{expand_pattern, ext_output_files, sanitize_file_name};
use anyhow::{bail, Context, Result};
use half::f16;
use image::{DynamicImage, ImageBuffer, Luma, Rgb, Rgba};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// One output texture.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum MapKind {
    BaseColor,
    Roughness,
    Metallic,
    /// R = occlusion (white), G = roughness, B = metallic. Unreal, Godot and glTF read this.
    Orm,
    /// Unity: RGB = metallic, A = smoothness (1 − roughness).
    MetallicSmoothness,
    Height,
    Normal,
}

impl MapKind {
    pub const ALL: [MapKind; 7] = [
        MapKind::BaseColor,
        MapKind::Roughness,
        MapKind::Metallic,
        MapKind::Orm,
        MapKind::MetallicSmoothness,
        MapKind::Height,
        MapKind::Normal,
    ];

    pub fn label(self) -> &'static str {
        match self {
            MapKind::BaseColor => "Base color",
            MapKind::Roughness => "Roughness",
            MapKind::Metallic => "Metallic",
            MapKind::Orm => "ORM (occlusion, roughness, metallic)",
            MapKind::MetallicSmoothness => "Metallic + smoothness (Unity)",
            MapKind::Height => "Height",
            MapKind::Normal => "Normal",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum FileFormat {
    Png,
    Tga,
    Exr,
}

impl FileFormat {
    pub const ALL: [FileFormat; 3] = [FileFormat::Png, FileFormat::Tga, FileFormat::Exr];
    pub fn label(self) -> &'static str {
        match self {
            FileFormat::Png => "PNG",
            FileFormat::Tga => "TGA (8-bit)",
            FileFormat::Exr => "EXR",
        }
    }
    pub fn ext(self) -> &'static str {
        match self {
            FileFormat::Png => "png",
            FileFormat::Tga => "tga",
            FileFormat::Exr => "exr",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Preset {
    AllMaps,
    Unreal,
    Unity,
    Godot,
    Gltf,
}

impl Preset {
    pub const ALL: [Preset; 5] = [Preset::AllMaps, Preset::Unreal, Preset::Unity, Preset::Godot, Preset::Gltf];
    pub fn label(self) -> &'static str {
        match self {
            Preset::AllMaps => "All maps",
            Preset::Unreal => "Unreal Engine",
            Preset::Unity => "Unity (URP / HDRP)",
            Preset::Godot => "Godot",
            Preset::Gltf => "glTF / Blender",
        }
    }

    /// The maps and normal-map convention each engine expects.
    pub fn apply(self, s: &mut ExportSettings) {
        use MapKind::*;
        let (maps, dx): (&[MapKind], bool) = match self {
            Preset::AllMaps => (&[BaseColor, Roughness, Metallic, Orm, Height, Normal], s.directx_normal),
            Preset::Unreal => (&[BaseColor, Orm, Normal, Height], true),
            Preset::Unity => (&[BaseColor, MetallicSmoothness, Normal, Height], false),
            Preset::Godot => (&[BaseColor, Orm, Normal, Height], false),
            Preset::Gltf => (&[BaseColor, Orm, Normal], false),
        };
        s.maps = maps.to_vec();
        s.directx_normal = dx;
        s.template = None;
    }

    /// The preset as a built-in export template.
    pub fn template(self) -> ExportTemplate {
        let mut s = ExportSettings::default();
        self.apply(&mut s);
        ExportTemplate::from_maps(self.label(), &s.maps, s.directx_normal, &[])
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ExportSettings {
    pub normal_strength: f32,
    /// DirectX convention (green down), e.g. Unreal. Off = OpenGL (Godot, Blender, Unity).
    pub directx_normal: bool,
    pub maps: Vec<MapKind>,
    pub format: FileFormat,
    /// Output size in pixels; None = the project's texture resolution.
    pub size: Option<u32>,
    /// Bit depth per built-in map (maps not listed use their default).
    pub depths: Vec<(MapKind, BitDepth)>,
    /// How far the islands are extended into the empty space.
    pub padding: Padding,
    /// File name pattern for the `maps` list (see `ExportTemplate::pattern`).
    pub pattern: String,
    /// A custom template. When set it replaces `maps`, `depths` and `pattern`.
    pub template: Option<ExportTemplate>,
    /// Write the composited opacity into the alpha of a base color file that is RGB or RGBA
    /// (Opacity channel). Off keeps the base color file as it was.
    pub opacity_in_base_alpha: bool,
    /// Multiplier on the emissive light, 0..=16. EXR Emissive files keep the scaled values;
    /// 8-bit files clamp to 0..1 after scaling. The glTF export writes it as
    /// KHR_materials_emissive_strength.
    pub emissive_intensity: f32,
    /// glTF: positions in the units of the source file (on) or the normalized mesh (off).
    pub gltf_original_scale: bool,
}

impl Default for ExportSettings {
    fn default() -> Self {
        let mut s = ExportSettings {
            normal_strength: 1.0,
            directx_normal: false,
            maps: Vec::new(),
            format: FileFormat::Png,
            size: None,
            depths: Vec::new(),
            padding: Padding::ENGINE,
            pattern: "$project_$map".into(),
            template: None,
            opacity_in_base_alpha: false,
            emissive_intensity: 1.0,
            gltf_original_scale: true,
        };
        Preset::AllMaps.apply(&mut s);
        s
    }
}

impl ExportSettings {
    /// The template that will be exported: the custom one, or one built from `maps`.
    pub fn active_template(&self) -> ExportTemplate {
        let mut t = match &self.template {
            Some(t) => t.clone(),
            None => {
                let mut t = ExportTemplate::from_maps("Maps", &self.maps, self.directx_normal, &self.depths);
                t.pattern = self.pattern.clone();
                t
            }
        };
        if self.opacity_in_base_alpha {
            // A base color file (RGB or RGBA) takes the opacity as its alpha. Gray files and
            // files of other channels are left alone.
            for f in t.files.iter_mut().filter(|f| f.layout != Layout::Gray) {
                if f.r.channel == Channel::BaseR && f.g.channel == Channel::BaseG && f.b.channel == Channel::BaseB {
                    f.layout = Layout::Rgba;
                    f.a = ChannelSource::new(Channel::Opacity);
                }
            }
        }
        t
    }

    /// Depth of a built-in map (`Auto` when not overridden).
    pub fn depth_of(&self, m: MapKind) -> BitDepth {
        self.depths.iter().find(|(k, _)| *k == m).map(|(_, d)| *d).unwrap_or(m.output_file().depth)
    }

    pub fn set_depth(&mut self, m: MapKind, d: BitDepth) {
        self.depths.retain(|(k, _)| *k != m);
        if d != m.output_file().depth {
            self.depths.push((m, d));
        }
    }
}

fn u8c(v: f32) -> u8 {
    (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u8
}

fn u16c(v: f32) -> u16 {
    (v.clamp(0.0, 1.0) * 65535.0 + 0.5) as u16
}

/// What a file is stored as, after the format has limited the requested depth.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Bits {
    U8,
    U16,
    F16,
    F32,
}

fn resolve_bits(format: FileFormat, depth: BitDepth) -> Bits {
    match (format, depth) {
        (FileFormat::Tga, _) => Bits::U8,
        (FileFormat::Png, BitDepth::Auto | BitDepth::Eight) => Bits::U8,
        (FileFormat::Png, _) => Bits::U16,
        (FileFormat::Exr, BitDepth::Float) => Bits::F32,
        (FileFormat::Exr, _) => Bits::F16,
    }
}

/// The composited material, ready to be sampled by channel.
struct Material {
    n: usize,
    m0: Vec<f16>,
    m1: Vec<f16>,
    /// Tangent-space normal, remapped to [0, 1]; only built when a file needs it.
    normal: Option<Vec<[f32; 3]>>,
    /// Baked ambient occlusion per texel, when a file needs it and AO has been baked.
    ao: Option<Vec<f32>>,
    /// Emissive rgb and opacity per texel (4 values), when a file or the material needs them.
    ext: Option<Vec<f16>>,
    /// Multiplier on the emissive rgb (`ExportSettings::emissive_intensity`).
    emissive_scale: f32,
    /// The file being packed is floating point (EXR): emissive is not clamped to 1.
    emissive_hdr: bool,
}

impl Material {
    /// `hp`: the high-poly baked normal (encoded 0..1), blended into the height normal.
    /// `layer`: the composited layer normal (rgba f16, x and y decoded -1..1; see
    /// `Engine::read_material_normal_padded`), whiteout-combined onto the base normal where it is
    /// non-zero. None, or zero texels, leave the base normal as it was.
    #[allow(clippy::too_many_arguments)]
    fn new(n: usize, m0: Vec<f16>, m1: Vec<f16>, directx: bool, strength: f32, need_normal: bool, hp: Option<&[[f32; 3]]>, layer: Option<&[f16]>) -> Self {
        let mut m = Material { n, m0, m1, normal: None, ao: None, ext: None, emissive_scale: 1.0, emissive_hdr: false };
        if need_normal {
            let h = |x: i64, y: i64| -> f32 {
                let x = x.clamp(0, n as i64 - 1) as usize;
                let y = y.clamp(0, n as i64 - 1) as usize;
                m.m1[(y * n + x) * 4 + 2].to_f32()
            };
            let k = strength * n as f32 / 20.0;
            let normal = (0..n * n)
                .map(|i| {
                    let (xi, yi) = ((i % n) as i64, (i / n) as i64);
                    let dhdu = (h(xi + 1, yi) - h(xi - 1, yi)) * 0.5;
                    let dhdv = (h(xi, yi + 1) - h(xi, yi - 1)) * 0.5;
                    // OpenGL tangent space: +Y points to decreasing image-row (up).
                    let mut nv = glam::Vec3::new(-k * dhdu, k * dhdv, 1.0).normalize();
                    if let Some(hp) = hp {
                        // The baked normal is in the viewport frame (y along +V); this map's y points up.
                        let c = hp[i];
                        let a = glam::Vec3::new(c[0] * 2.0 - 1.0, -(c[1] * 2.0 - 1.0), c[2] * 2.0 - 1.0);
                        nv = glam::Vec3::new(a.x + nv.x, a.y + nv.y, a.z * nv.z).normalize();
                    }
                    // Layer normals: detail-oriented (whiteout) combine onto the base, where any
                    // layer has tilted this texel.
                    if let Some(l) = layer {
                        let d = glam::Vec2::new(l[i * 4].to_f32(), l[i * 4 + 1].to_f32());
                        if d != glam::Vec2::ZERO {
                            let d = d.clamp_length_max(1.0);
                            let dz = (1.0 - d.length_squared()).max(0.0).sqrt();
                            nv = glam::Vec3::new(nv.x + d.x, nv.y + d.y, nv.z * dz).normalize();
                        }
                    }
                    if directx {
                        nv.y = -nv.y;
                    }
                    [nv.x * 0.5 + 0.5, nv.y * 0.5 + 0.5, nv.z * 0.5 + 0.5]
                })
                .collect();
            m.normal = Some(normal);
        }
        m
    }

    fn get(&self, s: ChannelSource, i: usize) -> f32 {
        let c0 = |c: usize| self.m0[i * 4 + c].to_f32();
        let c1 = |c: usize| self.m1[i * 4 + c].to_f32();
        let nrm = |c: usize| self.normal.as_ref().map_or(0.5, |v| v[i][c]);
        let v = match s.channel {
            Channel::BaseR => c0(0),
            Channel::BaseG => c0(1),
            Channel::BaseB => c0(2),
            Channel::BaseA => c0(3),
            Channel::Roughness => c1(0),
            Channel::Metallic => c1(1),
            Channel::Height => c1(2),
            Channel::NormalX => nrm(0),
            Channel::NormalY => nrm(1),
            Channel::NormalZ => nrm(2),
            Channel::Ao => self.ao.as_ref().map_or(1.0, |v| v[i]),
            Channel::One => 1.0,
            Channel::Zero => 0.0,
            Channel::EmissiveR | Channel::EmissiveG | Channel::EmissiveB => {
                let c = match s.channel {
                    Channel::EmissiveR => 0,
                    Channel::EmissiveG => 1,
                    _ => 2,
                };
                // The intensity scales the light; 8-bit files clamp, EXR keeps values above 1.
                let max = if self.emissive_hdr { f32::MAX } else { 1.0 };
                self.ext.as_ref().map_or(0.0, |e| (e[i * 4 + c].to_f32() * self.emissive_scale).clamp(0.0, max))
            }
            // Nothing covers: fully opaque.
            Channel::Opacity => self.ext.as_ref().map_or(1.0, |e| e[i * 4 + 3].to_f32()),
        };
        if s.invert {
            1.0 - v
        } else {
            v
        }
    }
}

/// Packs one output file into an image of the material's size.
fn pack(mat: &Material, f: &OutputFile, bits: Bits) -> DynamicImage {
    let n = mat.n as u32;
    let src = f.sources();
    let at = |x: u32, y: u32| (y * n + x) as usize;
    match (bits, f.layout) {
        (Bits::U8, Layout::Gray) => {
            ImageBuffer::<Luma<u8>, _>::from_fn(n, n, |x, y| Luma([u8c(mat.get(src[0], at(x, y)))])).into()
        }
        (Bits::U8, Layout::Rgb) => ImageBuffer::<Rgb<u8>, _>::from_fn(n, n, |x, y| {
            let i = at(x, y);
            Rgb([u8c(mat.get(src[0], i)), u8c(mat.get(src[1], i)), u8c(mat.get(src[2], i))])
        })
        .into(),
        (Bits::U8, Layout::Rgba) => ImageBuffer::<Rgba<u8>, _>::from_fn(n, n, |x, y| {
            let i = at(x, y);
            Rgba([u8c(mat.get(src[0], i)), u8c(mat.get(src[1], i)), u8c(mat.get(src[2], i)), u8c(mat.get(src[3], i))])
        })
        .into(),
        (Bits::U16, Layout::Gray) => {
            ImageBuffer::<Luma<u16>, _>::from_fn(n, n, |x, y| Luma([u16c(mat.get(src[0], at(x, y)))])).into()
        }
        (Bits::U16, Layout::Rgb) => ImageBuffer::<Rgb<u16>, _>::from_fn(n, n, |x, y| {
            let i = at(x, y);
            Rgb([u16c(mat.get(src[0], i)), u16c(mat.get(src[1], i)), u16c(mat.get(src[2], i))])
        })
        .into(),
        (Bits::U16, Layout::Rgba) => ImageBuffer::<Rgba<u16>, _>::from_fn(n, n, |x, y| {
            let i = at(x, y);
            Rgba([u16c(mat.get(src[0], i)), u16c(mat.get(src[1], i)), u16c(mat.get(src[2], i)), u16c(mat.get(src[3], i))])
        })
        .into(),
        // Floating point files are kept as RGBA f32 until they're written.
        (Bits::F16 | Bits::F32, layout) => ImageBuffer::<Rgba<f32>, _>::from_fn(n, n, |x, y| {
            let i = at(x, y);
            match layout {
                Layout::Gray => {
                    let v = mat.get(src[0], i);
                    Rgba([v, v, v, 1.0])
                }
                Layout::Rgb => Rgba([mat.get(src[0], i), mat.get(src[1], i), mat.get(src[2], i), 1.0]),
                Layout::Rgba => Rgba([mat.get(src[0], i), mat.get(src[1], i), mat.get(src[2], i), mat.get(src[3], i)]),
            }
        })
        .into(),
    }
}

fn write_exr(path: &Path, img: &image::Rgba32FImage, alpha: bool, half: bool) -> Result<()> {
    use exr::prelude::{write_rgb_file, write_rgba_file};
    let (w, h) = (img.width() as usize, img.height() as usize);
    let px = |x: usize, y: usize| img.get_pixel(x as u32, y as u32).0;
    // The closures differ in sample type, hence four calls.
    match (alpha, half) {
        (false, false) => write_rgb_file(path, w, h, |x, y| {
            let p = px(x, y);
            (p[0], p[1], p[2])
        }),
        (true, false) => write_rgba_file(path, w, h, |x, y| {
            let p = px(x, y);
            (p[0], p[1], p[2], p[3])
        }),
        (false, true) => write_rgb_file(path, w, h, |x, y| {
            let p = px(x, y);
            (f16::from_f32(p[0]), f16::from_f32(p[1]), f16::from_f32(p[2]))
        }),
        (true, true) => write_rgba_file(path, w, h, |x, y| {
            let p = px(x, y);
            (f16::from_f32(p[0]), f16::from_f32(p[1]), f16::from_f32(p[2]), f16::from_f32(p[3]))
        }),
    }
    .with_context(|| format!("writing {}", path.display()))
}

/// Writes the files of `s.active_template()` (by default the maps listed in `s.maps`) into
/// `dir` and returns the paths. `name` is the `$project` token. Composite the engine first so
/// the material is current.
pub fn export_textures(engine: &Engine, dir: &Path, name: &str, s: &ExportSettings) -> Result<Vec<PathBuf>> {
    export_template(engine, dir, name, &s.active_template(), s)
}

/// Like `export_textures` with an explicit template (the template's own normal convention is
/// used; format, size, padding and normal strength come from `s`).
/// The composited, padded material of `engine` as the template `t` reads it, and the extra
/// Emissive / Opacity files a template that doesn't list them gains when the project uses them.
fn material_for(engine: &Engine, t: &ExportTemplate, s: &ExportSettings) -> (Material, Vec<OutputFile>) {
    let n = engine.res as usize;
    let (m0, m1) = engine.read_material_padded(s.padding);
    let hp = engine.read_baked_normal();
    // The layer normals are read only for a template that writes a normal map.
    let layer_normal = t.uses_normal().then(|| engine.read_material_normal_padded(s.padding));
    let mut mat = Material::new(n, m0, m1, t.directx_normal, s.normal_strength, t.uses_normal(), hp.as_deref(), layer_normal.as_deref());
    mat.emissive_scale = s.emissive_intensity.clamp(0.0, 16.0);
    // The bake resolve already pads AO past the islands, so it needs no extra dilation.
    if t.uses_ao() && engine.bake_status().ao {
        let ao = engine.read_bake_images().ao;
        if ao.len() == n * n {
            mat.ao = Some(ao);
        }
    }
    // Emissive and opacity: read once. Presets gain the Emissive / Opacity files only when the
    // material has such content, so projects that don't use them export exactly as before.
    let ext = engine.read_material_ext_padded(s.padding);
    let emissive_used = ext.chunks(4).any(|c| c[..3].iter().any(|v| v.to_f32() > 0.0));
    let opacity_used = ext.chunks(4).any(|c| c[3].to_f32() < 1.0);
    let extra = if t.uses_ext() { Vec::new() } else { ext_output_files(emissive_used, opacity_used) };
    if t.uses_ext() || emissive_used || opacity_used {
        mat.ext = Some(ext);
    }
    (mat, extra)
}

/// Packs the files of `t` into 8-bit PNG bytes in memory, in template order (the glTF path).
/// Same pixels as `export_template` writes with the PNG format at 8 bits; the size comes from
/// `s.size`. The extra Emissive / Opacity files a preset gains are not included. Composite the
/// engine first.
pub fn template_png_bytes(engine: &Engine, t: &ExportTemplate, s: &ExportSettings) -> Result<Vec<Vec<u8>>> {
    if t.files.is_empty() {
        bail!("the export template '{}' has no files", t.name);
    }
    let nu = engine.res;
    let out_size = s.size.unwrap_or(nu);
    let (mat, _) = material_for(engine, t, s);
    let mut out = Vec::new();
    for f in &t.files {
        let img = pack(&mat, f, Bits::U8);
        let img = if out_size != nu { img.resize_exact(out_size, out_size, image::imageops::FilterType::Lanczos3) } else { img };
        let mut bytes = Vec::new();
        img.write_to(&mut std::io::Cursor::new(&mut bytes), image::ImageFormat::Png).context("encoding PNG")?;
        out.push(bytes);
    }
    Ok(out)
}

pub fn export_template(engine: &Engine, dir: &Path, name: &str, t: &ExportTemplate, s: &ExportSettings) -> Result<Vec<PathBuf>> {
    std::fs::create_dir_all(dir)?;
    if t.files.is_empty() {
        bail!("the export template '{}' has no files", t.name);
    }
    let nu = engine.res;
    let out_size = s.size.unwrap_or(nu);
    let (mut mat, extra) = material_for(engine, t, s);
    let mesh = engine.mesh.name.replace(' ', "_");

    let mut out = Vec::new();
    for f in t.files.iter().chain(extra.iter()) {
        let bits = resolve_bits(s.format, f.depth);
        mat.emissive_hdr = matches!(bits, Bits::F16 | Bits::F32);
        let img = pack(&mat, f, bits);
        let img = if out_size != nu { img.resize_exact(out_size, out_size, image::imageops::FilterType::Lanczos3) } else { img };
        let vars = [
            ("project", sanitize_file_name(name)),
            ("mesh", mesh.clone()),
            ("map", f.map.clone()),
            ("convention", if t.directx_normal { "DirectX" } else { "OpenGL" }.to_string()),
            ("size", out_size.to_string()),
        ];
        let file = format!("{}.{}", expand_pattern(&t.pattern, &vars), s.format.ext());
        let p = dir.join(file);
        match bits {
            Bits::F16 | Bits::F32 => write_exr(&p, &img.to_rgba32f(), f.layout == Layout::Rgba, bits == Bits::F16)?,
            _ => img.save(&p).with_context(|| format!("writing {}", p.display()))?,
        }
        out.push(p);
    }
    Ok(out)
}
