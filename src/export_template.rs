//! Export templates: which channels end up in which output file.
//!
//! A template is a list of `OutputFile`s. Each one packs up to four channels (R, G, B, A),
//! and each of those can come from any material channel (base color, roughness, metallic,
//! height, the normal vector, ...) with an optional invert. The file name comes from a pattern
//! with `$project`, `$mesh`, `$map`, `$convention` and `$size` tokens. The built-in engine
//! presets are templates too (`Preset::template`); user templates live as JSON files in the
//! config folder.

use crate::export::{ExportSettings, MapKind};
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// One source value of the material.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Channel {
    BaseR,
    BaseG,
    BaseB,
    BaseA,
    Roughness,
    Metallic,
    Height,
    /// Tangent-space normal components, remapped from [-1, 1] to [0, 1].
    NormalX,
    NormalY,
    NormalZ,
    /// Baked ambient occlusion (Texture → Bake mesh maps); white (1) until AO is baked.
    Ao,
    Zero,
    One,
    /// Emissive light (linear, clamped to 0..1 on export); 0 where the material has none.
    EmissiveR,
    EmissiveG,
    EmissiveB,
    /// Opacity (coverage); 1 where nothing covers.
    Opacity,
}

impl Channel {
    pub const ALL: [Channel; 17] = [
        Channel::BaseR,
        Channel::BaseG,
        Channel::BaseB,
        Channel::BaseA,
        Channel::Roughness,
        Channel::Metallic,
        Channel::Height,
        Channel::NormalX,
        Channel::NormalY,
        Channel::NormalZ,
        Channel::Ao,
        Channel::Zero,
        Channel::One,
        Channel::EmissiveR,
        Channel::EmissiveG,
        Channel::EmissiveB,
        Channel::Opacity,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Channel::BaseR => "Base color R",
            Channel::BaseG => "Base color G",
            Channel::BaseB => "Base color B",
            Channel::BaseA => "Base color A",
            Channel::Roughness => "Roughness",
            Channel::Metallic => "Metallic",
            Channel::Height => "Height",
            Channel::NormalX => "Normal X",
            Channel::NormalY => "Normal Y",
            Channel::NormalZ => "Normal Z",
            Channel::Ao => "Ambient occlusion (baked)",
            Channel::Zero => "Constant 0",
            Channel::One => "Constant 1",
            Channel::EmissiveR => "Emissive R",
            Channel::EmissiveG => "Emissive G",
            Channel::EmissiveB => "Emissive B",
            Channel::Opacity => "Opacity",
        }
    }

    pub fn uses_normal(self) -> bool {
        matches!(self, Channel::NormalX | Channel::NormalY | Channel::NormalZ)
    }

    /// Emissive or opacity: read from the material's extra accumulator.
    pub fn uses_ext(self) -> bool {
        matches!(self, Channel::EmissiveR | Channel::EmissiveG | Channel::EmissiveB | Channel::Opacity)
    }
}

/// A channel plus an optional inversion (`1 - v`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChannelSource {
    pub channel: Channel,
    #[serde(default)]
    pub invert: bool,
}

impl ChannelSource {
    pub const fn new(channel: Channel) -> Self {
        ChannelSource { channel, invert: false }
    }
    pub const fn inverted(channel: Channel) -> Self {
        ChannelSource { channel, invert: true }
    }
}

/// How many channels a file has.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Layout {
    /// One channel (the R source).
    Gray,
    #[default]
    Rgb,
    Rgba,
}

impl Layout {
    pub const ALL: [Layout; 3] = [Layout::Gray, Layout::Rgb, Layout::Rgba];
    pub fn label(self) -> &'static str {
        match self {
            Layout::Gray => "Gray",
            Layout::Rgb => "RGB",
            Layout::Rgba => "RGBA",
        }
    }
    pub fn channels(self) -> usize {
        match self {
            Layout::Gray => 1,
            Layout::Rgb => 3,
            Layout::Rgba => 4,
        }
    }
}

/// Bits per channel of an output file. What a format can store limits it: TGA is always 8,
/// PNG is 8 or 16, EXR is half (16) or float (32).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum BitDepth {
    /// 8 bit (PNG/TGA), half float (EXR).
    #[default]
    Auto,
    Eight,
    Sixteen,
    /// 32-bit float, EXR only (other formats use 16 bit).
    Float,
}

impl BitDepth {
    pub const ALL: [BitDepth; 4] = [BitDepth::Auto, BitDepth::Eight, BitDepth::Sixteen, BitDepth::Float];
    pub fn label(self) -> &'static str {
        match self {
            BitDepth::Auto => "Auto",
            BitDepth::Eight => "8 bit",
            BitDepth::Sixteen => "16 bit",
            BitDepth::Float => "32 bit float",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct OutputFile {
    /// Value of the `$map` token in the file name pattern. May itself contain tokens, e.g.
    /// `Normal_$convention`.
    pub map: String,
    pub layout: Layout,
    pub r: ChannelSource,
    pub g: ChannelSource,
    pub b: ChannelSource,
    pub a: ChannelSource,
    #[serde(default)]
    pub depth: BitDepth,
}

impl OutputFile {
    /// The sources actually written, in channel order.
    pub fn sources(&self) -> Vec<ChannelSource> {
        [self.r, self.g, self.b, self.a].into_iter().take(self.layout.channels()).collect()
    }

    /// A new gray file from one channel.
    pub fn gray(map: &str, c: Channel) -> Self {
        OutputFile {
            map: map.into(),
            layout: Layout::Gray,
            r: ChannelSource::new(c),
            g: ChannelSource::new(Channel::Zero),
            b: ChannelSource::new(Channel::Zero),
            a: ChannelSource::new(Channel::One),
            depth: BitDepth::Auto,
        }
    }

    /// A new RGB file.
    pub fn rgb(map: &str, r: Channel, g: Channel, b: Channel) -> Self {
        OutputFile {
            map: map.into(),
            layout: Layout::Rgb,
            r: ChannelSource::new(r),
            g: ChannelSource::new(g),
            b: ChannelSource::new(b),
            a: ChannelSource::new(Channel::One),
            depth: BitDepth::Auto,
        }
    }
}

fn default_pattern() -> String {
    "$project_$map".into()
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ExportTemplate {
    pub name: String,
    /// File name without extension. Tokens: `$project`, `$mesh`, `$map`, `$convention`
    /// (OpenGL or DirectX) and `$size`.
    #[serde(default = "default_pattern")]
    pub pattern: String,
    /// Flip the normal's Y channel (DirectX) instead of OpenGL.
    #[serde(default)]
    pub directx_normal: bool,
    pub files: Vec<OutputFile>,
}

impl ExportTemplate {
    pub fn new(name: &str) -> Self {
        ExportTemplate { name: name.into(), pattern: default_pattern(), directx_normal: false, files: Vec::new() }
    }

    /// The template equivalent of a list of built-in maps. This is exactly what the maps export
    /// before templates existed: same channels, same file names, same bit depths.
    pub fn from_maps(name: &str, maps: &[MapKind], directx_normal: bool, depths: &[(MapKind, BitDepth)]) -> Self {
        let mut t = ExportTemplate::new(name);
        t.directx_normal = directx_normal;
        for &m in maps {
            let mut f = m.output_file();
            if let Some((_, d)) = depths.iter().find(|(k, _)| *k == m) {
                f.depth = *d;
            }
            t.files.push(f);
        }
        t
    }

    pub fn uses_normal(&self) -> bool {
        self.files.iter().any(|f| f.sources().iter().any(|s| s.channel.uses_normal()))
    }

    /// Whether any file reads the emissive or opacity channels.
    pub fn uses_ext(&self) -> bool {
        self.files.iter().any(|f| f.sources().iter().any(|s| s.channel.uses_ext()))
    }

    /// Whether any file reads the baked ambient occlusion.
    pub fn uses_ao(&self) -> bool {
        self.files.iter().any(|f| f.sources().iter().any(|s| s.channel == Channel::Ao))
    }
}

/// The optional files a preset gains when the material has emissive light (`emissive`) or
/// cut-out opacity (`opacity`), see `export::export_template`. They are not part of the presets
/// themselves, so a project without them exports exactly as before.
pub fn ext_output_files(emissive: bool, opacity: bool) -> Vec<OutputFile> {
    use Channel::*;
    let mut v = Vec::new();
    if emissive {
        v.push(OutputFile::rgb("Emissive", EmissiveR, EmissiveG, EmissiveB));
    }
    if opacity {
        v.push(OutputFile::gray("Opacity", Opacity));
    }
    v
}

impl MapKind {
    /// How each built-in map is packed.
    pub fn output_file(self) -> OutputFile {
        use Channel::*;
        match self {
            MapKind::BaseColor => OutputFile::rgb("BaseColor", BaseR, BaseG, BaseB),
            MapKind::Roughness => OutputFile::gray("Roughness", Channel::Roughness),
            MapKind::Metallic => OutputFile::gray("Metallic", Channel::Metallic),
            MapKind::Orm => OutputFile::rgb("ORM", Ao, Channel::Roughness, Channel::Metallic),
            MapKind::MetallicSmoothness => OutputFile {
                map: "MetallicSmoothness".into(),
                layout: Layout::Rgba,
                r: ChannelSource::new(Channel::Metallic),
                g: ChannelSource::new(Channel::Metallic),
                b: ChannelSource::new(Channel::Metallic),
                a: ChannelSource::inverted(Channel::Roughness),
                depth: BitDepth::Auto,
            },
            // 16 bit PNG, 8 bit TGA (what the height export always did).
            MapKind::Height => OutputFile { depth: BitDepth::Sixteen, ..OutputFile::gray("Height", Channel::Height) },
            MapKind::Normal => OutputFile::rgb("Normal_$convention", NormalX, NormalY, NormalZ),
        }
    }
}

/// The built-in templates (the engine presets), in menu order.
pub fn builtin_templates() -> Vec<ExportTemplate> {
    crate::export::Preset::ALL.iter().map(|p| p.template()).collect()
}

// ------------------------------------------------------------------------------------------
// File names

/// Expands the tokens of a file name pattern. `vars` maps token names (without `$`) to
/// values; unknown `$words` stay as they are. The `map` value may use the other tokens.
pub fn expand_pattern(pattern: &str, vars: &[(&str, String)]) -> String {
    fn expand(pattern: &str, vars: &[(&str, String)]) -> String {
        let mut names: Vec<&(&str, String)> = vars.iter().collect();
        names.sort_by_key(|(k, _)| std::cmp::Reverse(k.len()));
        let mut out = String::new();
        let mut rest = pattern;
        while let Some(i) = rest.find('$') {
            out.push_str(&rest[..i]);
            rest = &rest[i + 1..];
            match names.iter().find(|(k, _)| rest.starts_with(k)) {
                Some((k, v)) => {
                    out.push_str(v);
                    rest = &rest[k.len()..];
                }
                None => out.push('$'),
            }
        }
        out.push_str(rest);
        out
    }
    // The `map` value can contain tokens itself (`Normal_$convention`).
    let others: Vec<(&str, String)> = vars.iter().filter(|(k, _)| *k != "map").cloned().collect();
    let vars: Vec<(&str, String)> = vars
        .iter()
        .map(|(k, v)| (*k, if *k == "map" { expand(v, &others) } else { v.clone() }))
        .collect();
    sanitize_file_name(&expand(pattern, &vars))
}

/// Replaces characters that are not allowed in file names on common platforms.
pub fn sanitize_file_name(s: &str) -> String {
    let s: String = s.chars().map(|c| if c.is_control() || "/\\:*?\"<>|".contains(c) { '_' } else { c }).collect();
    let s = s.trim().trim_matches('.').to_string();
    if s.is_empty() {
        "texture".into()
    } else {
        s
    }
}

// ------------------------------------------------------------------------------------------
// User config folder

/// TexForge's per-user config folder. `TEXFORGE_CONFIG_DIR` overrides it (for scripts, tests).
pub fn config_dir() -> Option<PathBuf> {
    if let Some(d) = std::env::var_os("TEXFORGE_CONFIG_DIR") {
        return Some(PathBuf::from(d));
    }
    let base = if cfg!(target_os = "windows") {
        std::env::var_os("APPDATA").map(PathBuf::from)
    } else if cfg!(target_os = "macos") {
        std::env::var_os("HOME").map(|h| PathBuf::from(h).join("Library/Application Support"))
    } else {
        std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
            .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))
    };
    base.map(|b| b.join("texforge"))
}

/// Folder of the user's template JSON files.
pub fn user_template_dir() -> Option<PathBuf> {
    config_dir().map(|d| d.join("export_templates"))
}

pub fn save_template_to(dir: &Path, t: &ExportTemplate) -> Result<PathBuf> {
    std::fs::create_dir_all(dir)?;
    let path = dir.join(format!("{}.json", sanitize_file_name(&t.name)));
    std::fs::write(&path, serde_json::to_string_pretty(t)?).with_context(|| format!("writing {}", path.display()))?;
    Ok(path)
}

/// Every readable template JSON in `dir`, sorted by name. Broken files are skipped.
pub fn load_templates_from(dir: &Path) -> Vec<ExportTemplate> {
    let Ok(rd) = std::fs::read_dir(dir) else { return Vec::new() };
    let mut out: Vec<ExportTemplate> = rd
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|e| e == "json"))
        .filter_map(|p| std::fs::read_to_string(p).ok())
        .filter_map(|s| serde_json::from_str(&s).ok())
        .collect();
    out.sort_by_key(|a| a.name.to_lowercase());
    out
}

pub fn load_template_file(path: &Path) -> Result<ExportTemplate> {
    let s = std::fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
    serde_json::from_str(&s).with_context(|| format!("parsing template {}", path.display()))
}

pub fn delete_template_from(dir: &Path, name: &str) {
    let _ = std::fs::remove_file(dir.join(format!("{}.json", sanitize_file_name(name))));
}

pub fn save_user_template(t: &ExportTemplate) -> Result<PathBuf> {
    save_template_to(&user_template_dir().context("no config folder")?, t)
}

pub fn load_user_templates() -> Vec<ExportTemplate> {
    user_template_dir().map(|d| load_templates_from(&d)).unwrap_or_default()
}

/// Finds a template by name (case-insensitive): user templates first, then the built-in ones,
/// then a path to a template JSON file.
pub fn find_template(name: &str, user_dir: Option<&Path>) -> Result<ExportTemplate> {
    let key = name.trim().to_lowercase();
    let user = user_dir.map(load_templates_from).unwrap_or_default();
    if let Some(t) = user.into_iter().find(|t| t.name.to_lowercase() == key) {
        return Ok(t);
    }
    // Short aliases for the built-ins.
    let alias = match key.as_str() {
        "all" | "allmaps" => "all maps",
        "unreal" | "ue" | "ue5" => "unreal engine",
        "unity" => "unity (urp / hdrp)",
        "gltf" | "blender" => "gltf / blender",
        k => k,
    };
    if let Some(t) = builtin_templates().into_iter().find(|t| t.name.to_lowercase() == alias) {
        return Ok(t);
    }
    let p = Path::new(name);
    if p.is_file() {
        return load_template_file(p);
    }
    let known: Vec<String> = builtin_templates().into_iter().map(|t| t.name).collect();
    anyhow::bail!("unknown export template '{name}' (built-in: {})", known.join(", "))
}

/// `last_export.json`: the settings used last, global across projects.
pub fn last_settings_path() -> Option<PathBuf> {
    config_dir().map(|d| d.join("last_export.json"))
}

pub fn load_last_settings() -> Option<ExportSettings> {
    serde_json::from_str(&std::fs::read_to_string(last_settings_path()?).ok()?).ok()
}

pub fn save_last_settings(s: &ExportSettings) {
    if let Some(p) = last_settings_path() {
        if let Some(d) = p.parent() {
            let _ = std::fs::create_dir_all(d);
        }
        if let Ok(j) = serde_json::to_string_pretty(s) {
            let _ = std::fs::write(p, j);
        }
    }
}
