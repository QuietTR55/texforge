//! CPU-side document model: layer stack, brush settings. GPU resources live in `engine`.

use serde::{Deserialize, Serialize};

pub type LayerId = u64;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum LayerKind {
    /// Holds painted pixels for every channel.
    Paint,
    /// Uniform material, shaped by its mask and an optional generator.
    Fill,
    /// Adjusts the layers below (hue, saturation, brightness, contrast, roughness,
    /// metallic), shaped by its mask and an optional generator.
    Adjustment,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum BlendMode {
    Normal,
    Multiply,
    Screen,
    Overlay,
    Add,
}

impl BlendMode {
    pub const ALL: [BlendMode; 5] =
        [BlendMode::Normal, BlendMode::Multiply, BlendMode::Screen, BlendMode::Overlay, BlendMode::Add];
    pub fn label(self) -> &'static str {
        match self {
            BlendMode::Normal => "Normal",
            BlendMode::Multiply => "Multiply",
            BlendMode::Screen => "Screen",
            BlendMode::Overlay => "Overlay",
            BlendMode::Add => "Add",
        }
    }
    pub fn index(self) -> u32 {
        Self::ALL.iter().position(|b| *b == self).unwrap() as u32
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum MaskGenerator {
    None,
    /// Convex edges, for wear and chipped paint.
    Edges,
    /// Concave areas, for dirt and grime.
    Cavity,
    /// Up-facing surfaces, for dust and snow.
    Top,
    /// 3D noise in object space.
    Noise,
    /// Object height, bottom to top, for fades and dust gradients.
    Gradient,
    /// Baked ambient occlusion: occluded areas, for dirt (needs the AO bake).
    AoDirt,
    /// Baked thickness (needs the thickness bake).
    Thickness,
    /// Gradient along a world-space axis with an offset and a range.
    WorldGradient,
    /// Edge wear whose width is set in world units (curvature, weighted by baked AO).
    EdgeWear,
    /// Surfaces facing a world-space directional light.
    Light,
}

impl MaskGenerator {
    pub const ALL: [MaskGenerator; 11] = [
        MaskGenerator::None,
        MaskGenerator::Edges,
        MaskGenerator::Cavity,
        MaskGenerator::Top,
        MaskGenerator::Noise,
        MaskGenerator::Gradient,
        MaskGenerator::AoDirt,
        MaskGenerator::Thickness,
        MaskGenerator::WorldGradient,
        MaskGenerator::EdgeWear,
        MaskGenerator::Light,
    ];
    pub fn label(self) -> &'static str {
        match self {
            MaskGenerator::None => "None",
            MaskGenerator::Edges => "Edges (wear)",
            MaskGenerator::Cavity => "Cavity (dirt)",
            MaskGenerator::Top => "Top (dust)",
            MaskGenerator::Noise => "Noise",
            MaskGenerator::Gradient => "Gradient (height)",
            MaskGenerator::AoDirt => "AO dirt (baked)",
            MaskGenerator::Thickness => "Thickness (baked)",
            MaskGenerator::WorldGradient => "World gradient",
            MaskGenerator::EdgeWear => "Edge wear (world width)",
            MaskGenerator::Light => "Light (directional)",
        }
    }
    pub fn index(self) -> u32 {
        Self::ALL.iter().position(|b| *b == self).unwrap() as u32
    }
}

/// Values for the four material channels plus per-channel enable flags.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Material {
    /// sRGB-encoded base color
    pub color: [f32; 3],
    pub roughness: f32,
    pub metallic: f32,
    pub height: f32,
    /// color, roughness, metallic, height
    pub enabled: [bool; 4],
}

impl Default for Material {
    fn default() -> Self {
        Material { color: [0.8, 0.8, 0.8], roughness: 0.5, metallic: 0.0, height: 0.5, enabled: [true, true, true, false] }
    }
}

/// Settings of the generators that work in world space or use baked mesh maps. Older
/// project files don't have them.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct WorldGenParams {
    /// World gradient: axis the gradient runs along (normalized by the shader).
    pub axis: [f32; 3],
    /// World gradient: distance from the offset to either end of the ramp, in world units
    /// (the mesh has unit radius, so 1 spans a hemisphere).
    pub axis_range: f32,
    /// World gradient: position along the axis where the ramp is centered.
    pub axis_offset: f32,
    /// Light generator: direction towards the light.
    pub light_dir: [f32; 3],
    /// Light generator: wrap-around lighting, 0 = strict N·L.
    pub light_wrap: f32,
    /// Edge wear: width of the worn edge in world units.
    pub edge_width: f32,
    /// Edge wear: how much baked AO keeps occluded edges from wearing, 0..1.
    pub ao_influence: f32,
}

impl Default for WorldGenParams {
    fn default() -> Self {
        WorldGenParams {
            axis: [0.0, 1.0, 0.0],
            axis_range: 1.0,
            axis_offset: 0.0,
            light_dir: [0.5, 0.8, 0.3],
            light_wrap: 0.0,
            edge_width: 0.05,
            ao_influence: 0.5,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct GeneratorParams {
    pub mode: MaskGenerator,
    pub level: f32,
    pub contrast: f32,
    pub noise_scale: f32,
    pub noise_amount: f32,
    pub invert: bool,
}

impl Default for GeneratorParams {
    fn default() -> Self {
        GeneratorParams { mode: MaskGenerator::None, level: 0.5, contrast: 0.6, noise_scale: 6.0, noise_amount: 0.3, invert: false }
    }
}

/// Settings of an adjustment layer. Neutral values leave the layers below unchanged.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Adjustments {
    /// Hue rotation in turns (−0.5..0.5).
    pub hue: f32,
    /// Saturation multiplier (1 = unchanged).
    pub saturation: f32,
    /// Brightness (HSV value) multiplier (1 = unchanged).
    pub brightness: f32,
    /// Contrast around mid-gray (1 = unchanged).
    pub contrast: f32,
    /// Added to roughness.
    pub roughness: f32,
    /// Added to metallic.
    pub metallic: f32,
}

impl Default for Adjustments {
    fn default() -> Self {
        Adjustments { hue: 0.0, saturation: 1.0, brightness: 1.0, contrast: 1.0, roughness: 0.0, metallic: 0.0 }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Layer {
    pub id: LayerId,
    pub name: String,
    pub kind: LayerKind,
    pub visible: bool,
    pub opacity: f32,
    pub blend: BlendMode,
    /// If true, height adds to the layers below instead of replacing them.
    pub height_add: bool,
    pub fill: Material,
    pub generator: GeneratorParams,
    /// Used by adjustment layers. Older project files don't have it.
    #[serde(default)]
    pub adjust: Adjustments,
    /// Extra parameters of the world-space and baked-map mask generators (`generator.mode`).
    #[serde(default)]
    pub world: WorldGenParams,
}

impl Layer {
    /// Fill and adjustment layers have no pixels of their own, only a mask.
    pub fn is_mask_only(&self) -> bool {
        self.kind != LayerKind::Paint
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum PaintTarget {
    Content,
    Mask,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tool {
    Paint,
    Erase,
}

#[derive(Clone, Copy, Debug)]
pub struct Brush {
    /// Radius in screen pixels.
    pub radius: f32,
    pub hardness: f32,
    /// Per-dab strength; builds up within a stroke.
    pub flow: f32,
    /// Hard cap on what one stroke can reach.
    pub opacity: f32,
    /// Dab spacing as a fraction of the radius.
    pub spacing: f32,
    /// Fades the brush on surfaces turned away from the camera.
    pub angle_fade: f32,
    /// Mirror strokes across the object's X, Y and Z symmetry planes.
    pub symmetry: [bool; 3],
    /// Brush alpha rotation, in degrees.
    pub angle: f32,
    /// Turn the alpha along the stroke direction (added to `angle`).
    pub follow_stroke: bool,
    /// Random rotation per dab, 0..1 (1 = any angle).
    pub angle_jitter: f32,
    /// Random size per dab, 0..1 (1 = down to zero).
    pub size_jitter: f32,
    /// Random offset per dab, in brush radii.
    pub scatter: f32,
    pub material: Material,
}

impl Brush {
    /// Symmetry axes as bits: 1 = X, 2 = Y, 4 = Z.
    pub fn symmetry_bits(&self) -> u32 {
        self.symmetry.iter().enumerate().map(|(i, &on)| (on as u32) << i).sum()
    }
}

impl Default for Brush {
    fn default() -> Self {
        Brush {
            radius: 40.0,
            hardness: 0.5,
            flow: 0.6,
            opacity: 1.0,
            spacing: 0.15,
            angle_fade: 0.25,
            symmetry: [false; 3],
            angle: 0.0,
            follow_stroke: false,
            angle_jitter: 0.0,
            size_jitter: 0.0,
            scatter: 0.0,
            material: Material { color: [0.72, 0.12, 0.1], roughness: 0.4, metallic: 0.0, height: 0.6, enabled: [true, true, true, false] },
        }
    }
}

pub struct MaterialPreset {
    pub name: &'static str,
    pub color: [f32; 3],
    pub roughness: f32,
    pub metallic: f32,
}

pub const PRESETS: &[MaterialPreset] = &[
    MaterialPreset { name: "Iron", color: [0.56, 0.57, 0.58], roughness: 0.45, metallic: 1.0 },
    MaterialPreset { name: "Steel (polished)", color: [0.77, 0.78, 0.78], roughness: 0.18, metallic: 1.0 },
    MaterialPreset { name: "Gold", color: [1.0, 0.77, 0.34], roughness: 0.25, metallic: 1.0 },
    MaterialPreset { name: "Copper", color: [0.95, 0.64, 0.54], roughness: 0.3, metallic: 1.0 },
    MaterialPreset { name: "Aluminium", color: [0.91, 0.92, 0.92], roughness: 0.35, metallic: 1.0 },
    MaterialPreset { name: "Rust", color: [0.42, 0.18, 0.08], roughness: 0.85, metallic: 0.0 },
    MaterialPreset { name: "Red paint", color: [0.6, 0.06, 0.05], roughness: 0.4, metallic: 0.0 },
    MaterialPreset { name: "Black plastic", color: [0.05, 0.05, 0.05], roughness: 0.5, metallic: 0.0 },
    MaterialPreset { name: "Rubber", color: [0.09, 0.09, 0.09], roughness: 0.9, metallic: 0.0 },
    MaterialPreset { name: "Bone", color: [0.86, 0.82, 0.7], roughness: 0.65, metallic: 0.0 },
    MaterialPreset { name: "Dirt", color: [0.25, 0.19, 0.13], roughness: 0.95, metallic: 0.0 },
    MaterialPreset { name: "Dried blood", color: [0.28, 0.02, 0.02], roughness: 0.6, metallic: 0.0 },
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ViewMode {
    Material,
    BaseColor,
    Roughness,
    Metallic,
    Height,
    Normal,
    Curvature,
    UvCoverage,
}

impl ViewMode {
    pub const ALL: [ViewMode; 8] = [
        ViewMode::Material,
        ViewMode::BaseColor,
        ViewMode::Roughness,
        ViewMode::Metallic,
        ViewMode::Height,
        ViewMode::Normal,
        ViewMode::Curvature,
        ViewMode::UvCoverage,
    ];
    pub fn label(self) -> &'static str {
        match self {
            ViewMode::Material => "Material",
            ViewMode::BaseColor => "Base color",
            ViewMode::Roughness => "Roughness",
            ViewMode::Metallic => "Metallic",
            ViewMode::Height => "Height",
            ViewMode::Normal => "Normal",
            ViewMode::Curvature => "Curvature",
            ViewMode::UvCoverage => "UV islands",
        }
    }
    pub fn index(self) -> u32 {
        Self::ALL.iter().position(|b| *b == self).unwrap() as u32
    }
}

pub struct Document {
    pub layers: Vec<Layer>,
    pub selected: Option<LayerId>,
    pub next_id: LayerId,
}

impl Default for Document {
    fn default() -> Self {
        Document { layers: Vec::new(), selected: None, next_id: 1 }
    }
}

impl Document {
    pub fn new_layer(&mut self, kind: LayerKind) -> Layer {
        let id = self.next_id;
        self.next_id += 1;
        let n = self.layers.iter().filter(|l| l.kind == kind).count() + 1;
        Layer {
            id,
            name: match kind {
                LayerKind::Paint => format!("Paint {n}"),
                LayerKind::Fill => format!("Fill {n}"),
                LayerKind::Adjustment => format!("Adjustment {n}"),
            },
            kind,
            visible: true,
            opacity: 1.0,
            blend: BlendMode::Normal,
            height_add: false,
            fill: Material::default(),
            generator: GeneratorParams::default(),
            adjust: Adjustments::default(),
            world: WorldGenParams::default(),
        }
    }

    pub fn index_of(&self, id: LayerId) -> Option<usize> {
        self.layers.iter().position(|l| l.id == id)
    }

    pub fn layer(&self, id: LayerId) -> Option<&Layer> {
        self.layers.iter().find(|l| l.id == id)
    }

    pub fn layer_mut(&mut self, id: LayerId) -> Option<&mut Layer> {
        self.layers.iter_mut().find(|l| l.id == id)
    }

    pub fn selected_layer(&self) -> Option<&Layer> {
        self.selected.and_then(|id| self.layer(id))
    }
}
