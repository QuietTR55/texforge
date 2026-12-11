//! Matching of texture-set files by name (Substance, Megascans, Poly Haven, CC0 Textures and
//! packed ORM / ARM / MRA maps) and the plan of fill-layer sources for a set. Pure functions:
//! no image is read here.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// What one texture file holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Role {
    Color,
    Roughness,
    /// Glossiness (or smoothness): roughness is its inverse.
    Gloss,
    Metallic,
    Normal,
    Height,
    Ao,
    Emissive,
    Opacity,
    /// Specular level or color: a specular-workflow map, not used.
    Specular,
    /// Packed occlusion (R), roughness (G), metallic (B).
    Orm,
    /// Packed metallic (R), roughness (G), occlusion (B).
    Mra,
}

impl Role {
    pub fn label(self) -> &'static str {
        match self {
            Role::Color => "color",
            Role::Roughness => "roughness",
            Role::Gloss => "gloss",
            Role::Metallic => "metallic",
            Role::Normal => "normal",
            Role::Height => "height",
            Role::Ao => "ambient occlusion",
            Role::Emissive => "emissive",
            Role::Opacity => "opacity",
            Role::Specular => "specular",
            Role::Orm => "ORM (packed)",
            Role::Mra => "MRA (packed)",
        }
    }
}

/// Name suffixes, compared without separators and in lower case. Longest matches win.
const ALIASES: &[(&str, Role)] = &[
    ("basecolor", Role::Color),
    ("basecol", Role::Color),
    ("color", Role::Color),
    ("colour", Role::Color),
    ("col", Role::Color),
    ("albedo", Role::Color),
    ("alb", Role::Color),
    ("diffuse", Role::Color),
    ("diffusecolor", Role::Color),
    ("diff", Role::Color),
    ("roughness", Role::Roughness),
    ("rough", Role::Roughness),
    ("rgh", Role::Roughness),
    ("gloss", Role::Gloss),
    ("glossiness", Role::Gloss),
    ("smoothness", Role::Gloss),
    ("metallic", Role::Metallic),
    ("metalness", Role::Metallic),
    ("metal", Role::Metallic),
    ("mtl", Role::Metallic),
    ("normal", Role::Normal),
    ("normalgl", Role::Normal),
    ("normaldx", Role::Normal),
    ("normalmap", Role::Normal),
    ("norgl", Role::Normal),
    ("nordx", Role::Normal),
    ("nor", Role::Normal),
    ("nrm", Role::Normal),
    ("height", Role::Height),
    ("heightmap", Role::Height),
    ("displacement", Role::Height),
    ("displace", Role::Height),
    ("disp", Role::Height),
    ("bump", Role::Height),
    ("ambientocclusion", Role::Ao),
    ("occlusion", Role::Ao),
    ("ao", Role::Ao),
    ("emissive", Role::Emissive),
    ("emission", Role::Emissive),
    ("emit", Role::Emissive),
    ("opacity", Role::Opacity),
    ("transparency", Role::Opacity),
    ("alpha", Role::Opacity),
    ("specularlevel", Role::Specular),
    ("specular", Role::Specular),
    ("spec", Role::Specular),
    ("orm", Role::Orm),
    ("arm", Role::Orm),
    ("mra", Role::Mra),
];

/// Image extensions a texture set can use.
pub const IMAGE_EXTENSIONS: &[&str] = &["png", "jpg", "jpeg", "tga"];

pub fn is_image_path(path: &Path) -> bool {
    path.extension().and_then(|e| e.to_str()).is_some_and(|e| IMAGE_EXTENSIONS.contains(&e.to_ascii_lowercase().as_str()))
}

fn is_separator(c: char) -> bool {
    matches!(c, '_' | '-' | ' ' | '.')
}

/// Splits a file stem into tokens at the separators. Empty tokens are dropped.
fn tokens(stem: &str) -> Vec<&str> {
    stem.split(is_separator).filter(|t| !t.is_empty()).collect()
}

/// A trailing resolution token such as `2k`, `4K`, `1024` or `2048x2048`.
fn is_resolution(token: &str) -> bool {
    let t = token.to_ascii_lowercase();
    let digits = |s: &str| !s.is_empty() && s.chars().all(|c| c.is_ascii_digit());
    if let Some(n) = t.strip_suffix('k') {
        return digits(n);
    }
    if let Some((w, h)) = t.split_once('x') {
        return digits(w) && digits(h);
    }
    digits(&t)
}

/// Splits a texture file name into its set name and the role of its map. The set name keeps
/// the file's own spelling and is empty when the name is only a map name (`BaseColor.png`).
/// Returns None for names that match no map, such as `rust_mesh.obj` or `rust_1001.png`.
pub fn classify(file_name: &str) -> Option<(String, Role)> {
    let stem = match file_name.rfind('.') {
        Some(i) if i > 0 => &file_name[..i],
        _ => file_name,
    };
    let mut toks = tokens(stem);
    // A resolution token after the map name (`rust_diff_2k`) is dropped first.
    if toks.len() > 1 && is_resolution(toks[toks.len() - 1]) {
        toks.pop();
    }
    // Try the longest run of trailing tokens first, joined without separators.
    for take in (1..=toks.len().min(3)).rev() {
        let tail: String = toks[toks.len() - take..].concat().to_ascii_lowercase();
        if let Some((_, role)) = ALIASES.iter().find(|(alias, _)| *alias == tail) {
            let head = &toks[..toks.len() - take];
            return Some((head.join("_"), *role));
        }
    }
    None
}

/// Image files of one texture set, by role. A role that occurs twice in a set keeps its first
/// file; the others are listed in `extra`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TextureSet {
    /// Set name (empty when the files carry no prefix).
    pub name: String,
    pub maps: BTreeMap<Role, PathBuf>,
    /// Files that match a role already in the set, or that were not used.
    pub extra: Vec<PathBuf>,
}

/// Groups image files by their set name (case-insensitive). Files that match no map are
/// left out. Sets are returned sorted by name.
pub fn group_sets(paths: &[PathBuf]) -> Vec<TextureSet> {
    let mut sets: BTreeMap<String, TextureSet> = BTreeMap::new();
    for path in paths {
        if !is_image_path(path) {
            continue;
        }
        let Some(file_name) = path.file_name().map(|n| n.to_string_lossy().into_owned()) else { continue };
        let Some((name, role)) = classify(&file_name) else { continue };
        let set = sets.entry(name.to_ascii_lowercase()).or_insert_with(|| TextureSet { name: name.clone(), ..Default::default() });
        // Keep the spelling of the first file seen for the display name.
        if set.maps.is_empty() && set.extra.is_empty() {
            set.name = name;
        }
        match set.maps.entry(role) {
            std::collections::btree_map::Entry::Occupied(_) => set.extra.push(path.clone()),
            std::collections::btree_map::Entry::Vacant(v) => {
                v.insert(path.clone());
            }
        }
    }
    sets.into_values().collect()
}

/// One image channel feeding a fill-layer source.
#[derive(Clone, Debug, PartialEq)]
pub struct MapRef {
    pub path: PathBuf,
    /// 0 = luminance, 1..4 = R, G, B, A (see `ChannelSource::channel`).
    pub channel: u8,
    pub invert: bool,
}

/// How a texture set maps onto a fill layer's sources. Ambient occlusion is not applied; it
/// is listed in `notes`. A normal map's `invert` means a DirectX map (green flipped).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ImportPlan {
    pub color: Option<MapRef>,
    pub roughness: Option<MapRef>,
    pub metallic: Option<MapRef>,
    pub height: Option<MapRef>,
    pub emissive: Option<MapRef>,
    pub opacity: Option<MapRef>,
    pub notes: Vec<String>,
    pub normal: Option<MapRef>,
}

impl ImportPlan {
    /// The roles the plan uses, in a fixed order, for the status line.
    pub fn used_labels(&self) -> Vec<&'static str> {
        let mut v = Vec::new();
        for (m, label) in [
            (&self.color, "color"),
            (&self.roughness, "roughness"),
            (&self.metallic, "metallic"),
            (&self.height, "height"),
            (&self.emissive, "emissive"),
            (&self.opacity, "opacity"),
            (&self.normal, "normal"),
        ] {
            if m.is_some() {
                v.push(label);
            }
        }
        v
    }
}

/// Whether a normal map's file name marks it as DirectX (+Y down): `NormalDX`, `nor_dx`,
/// `normal-dx`, `_dx.` and the like. Everything else is taken as OpenGL.
fn is_directx_normal(path: &Path) -> bool {
    let stem = path.file_stem().map(|s| s.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
    stem.split(|c: char| !c.is_ascii_alphanumeric()).any(|w| w == "dx" || w == "directx" || w.ends_with("normaldx") || w == "nordx")
}

/// Builds the source plan for a set. Standalone maps win over packed ones; gloss is inverted
/// into roughness only when no roughness map exists.
pub fn plan(set: &TextureSet) -> ImportPlan {
    let mut p = ImportPlan::default();
    let map = |path: &PathBuf, channel: u8, invert: bool| MapRef { path: path.clone(), channel, invert };
    if let Some(path) = set.maps.get(&Role::Color) {
        p.color = Some(map(path, 0, false));
    }
    // Packed maps, as (path, roughness channel, metallic channel) with 1 = R, 2 = G, 3 = B:
    // ORM is (occlusion, roughness, metallic) and MRA is (metallic, roughness, occlusion).
    let packed = set.maps.get(&Role::Orm).map(|path| (path, 2u8, 3u8)).or_else(|| set.maps.get(&Role::Mra).map(|path| (path, 2u8, 1u8)));
    if let Some(path) = set.maps.get(&Role::Roughness) {
        p.roughness = Some(map(path, 0, false));
    } else if let Some(path) = set.maps.get(&Role::Gloss) {
        p.roughness = Some(map(path, 0, true));
    } else if let Some((path, rough, _)) = packed {
        p.roughness = Some(map(path, rough, false));
    }
    if let Some(path) = set.maps.get(&Role::Metallic) {
        p.metallic = Some(map(path, 0, false));
    } else if let Some((path, _, metal)) = packed {
        p.metallic = Some(map(path, metal, false));
    }
    if let Some(path) = set.maps.get(&Role::Height) {
        p.height = Some(map(path, 0, false));
    }
    if let Some(path) = set.maps.get(&Role::Emissive) {
        p.emissive = Some(map(path, 0, false));
    }
    if let Some(path) = set.maps.get(&Role::Opacity) {
        p.opacity = Some(map(path, 0, false));
    }
    if let Some(path) = set.maps.get(&Role::Normal) {
        p.normal = Some(map(path, 0, is_directx_normal(path)));
    }
    if set.maps.contains_key(&Role::Ao) || set.maps.get(&Role::Orm).or(set.maps.get(&Role::Mra)).is_some() {
        p.notes.push("ambient occlusion skipped (not applied yet)".into());
    }
    if set.maps.contains_key(&Role::Specular) {
        p.notes.push("specular map skipped (specular workflow is not supported)".into());
    }
    if set.maps.contains_key(&Role::Gloss) && set.maps.contains_key(&Role::Roughness) {
        p.notes.push("gloss map skipped (roughness map used)".into());
    }
    if !set.extra.is_empty() {
        p.notes.push(format!("{} extra file(s) ignored", set.extra.len()));
    }
    p
}
