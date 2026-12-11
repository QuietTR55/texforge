//! CPU-side document model: layer stack, brush settings. GPU resources live in `engine`.

use serde::{Deserialize, Serialize};
use std::collections::HashSet;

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
    /// Blurs or sharpens the composite of everything below it, shaped by its mask and an
    /// optional generator.
    Filter,
    /// Groups the layers whose `parent` is this layer. The group composites together, then
    /// blends into the stack with this layer's blend mode, opacity and mask.
    Folder,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum FilterKind {
    Blur,
    Sharpen,
    /// Per-texel grain added to the enabled channels.
    Noise,
    /// Displaces the lookup of the layers below by a smooth noise vector field.
    Warp,
    /// Blur along one angle only.
    DirectionalBlur,
}

impl FilterKind {
    pub const ALL: [FilterKind; 5] = [FilterKind::Blur, FilterKind::Sharpen, FilterKind::Noise, FilterKind::Warp, FilterKind::DirectionalBlur];
    pub fn label(self) -> &'static str {
        match self {
            FilterKind::Blur => "Blur",
            FilterKind::Sharpen => "Sharpen",
            FilterKind::Noise => "Noise",
            FilterKind::Warp => "Warp",
            FilterKind::DirectionalBlur => "Directional blur",
        }
    }
}

/// Settings of a filter layer. Which channels it touches comes from the layer's
/// `fill.enabled` flags (color, roughness, metallic, height).
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct FilterSettings {
    pub kind: FilterKind,
    /// Blur radius in texels, at a 1024 texture (it scales with the resolution).
    pub radius: f32,
    /// Sharpen amount, and the noise amount (0..1) for Noise.
    pub strength: f32,
    /// Noise: one grain value shared by the channels (true) or one per channel.
    pub monochrome: bool,
    /// Directional blur: direction in degrees (0 = along +U, 90 = along +V).
    pub angle: f32,
    /// Noise: grain size in texels at a 1024 texture.
    pub noise_scale: f32,
    /// Warp: size of the noise features in texels at a 1024 texture.
    pub warp_scale: f32,
}

// Blur and Warp / Directional blur take their extent from `radius` (texels at 1024: the blur
// radius, the warp displacement, the directional blur length). See `layer_uniform_for`.
impl Default for FilterSettings {
    fn default() -> Self {
        FilterSettings { kind: FilterKind::Blur, radius: 6.0, strength: 1.0, monochrome: true, angle: 0.0, noise_scale: 2.0, warp_scale: 96.0 }
    }
}

/// Color blend modes. The first five keep their indices (projects store them by index); the
/// rest are appended. Formulas: `blend_color` in `shaders/composite.wgsl`, which blends the
/// stored sRGB values directly (no linearization), as the first five always did.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum BlendMode {
    Normal,
    Multiply,
    Screen,
    Overlay,
    Add,
    Darken,
    Lighten,
    ColorDodge,
    ColorBurn,
    LinearBurn,
    SoftLight,
    HardLight,
    VividLight,
    LinearLight,
    Difference,
    Exclusion,
    Subtract,
    Divide,
    Hue,
    Saturation,
    Color,
    Luminosity,
}

impl BlendMode {
    pub const ALL: [BlendMode; 22] = [
        BlendMode::Normal,
        BlendMode::Multiply,
        BlendMode::Screen,
        BlendMode::Overlay,
        BlendMode::Add,
        BlendMode::Darken,
        BlendMode::Lighten,
        BlendMode::ColorDodge,
        BlendMode::ColorBurn,
        BlendMode::LinearBurn,
        BlendMode::SoftLight,
        BlendMode::HardLight,
        BlendMode::VividLight,
        BlendMode::LinearLight,
        BlendMode::Difference,
        BlendMode::Exclusion,
        BlendMode::Subtract,
        BlendMode::Divide,
        BlendMode::Hue,
        BlendMode::Saturation,
        BlendMode::Color,
        BlendMode::Luminosity,
    ];
    /// The blend combo's groups, in menu order. Each group is listed after a separator.
    pub const GROUPS: [&'static [BlendMode]; 6] = [
        &[BlendMode::Normal],
        &[BlendMode::Darken, BlendMode::Multiply, BlendMode::ColorBurn, BlendMode::LinearBurn],
        &[BlendMode::Lighten, BlendMode::Screen, BlendMode::ColorDodge, BlendMode::Add],
        &[BlendMode::Overlay, BlendMode::SoftLight, BlendMode::HardLight, BlendMode::VividLight, BlendMode::LinearLight],
        &[BlendMode::Difference, BlendMode::Exclusion, BlendMode::Subtract, BlendMode::Divide],
        &[BlendMode::Hue, BlendMode::Saturation, BlendMode::Color, BlendMode::Luminosity],
    ];
    pub fn label(self) -> &'static str {
        match self {
            BlendMode::Normal => "Normal",
            BlendMode::Multiply => "Multiply",
            BlendMode::Screen => "Screen",
            BlendMode::Overlay => "Overlay",
            BlendMode::Add => "Add",
            BlendMode::Darken => "Darken",
            BlendMode::Lighten => "Lighten",
            BlendMode::ColorDodge => "Color Dodge",
            BlendMode::ColorBurn => "Color Burn",
            BlendMode::LinearBurn => "Linear Burn",
            BlendMode::SoftLight => "Soft Light",
            BlendMode::HardLight => "Hard Light",
            BlendMode::VividLight => "Vivid Light",
            BlendMode::LinearLight => "Linear Light",
            BlendMode::Difference => "Difference",
            BlendMode::Exclusion => "Exclusion",
            BlendMode::Subtract => "Subtract",
            BlendMode::Divide => "Divide",
            BlendMode::Hue => "Hue",
            BlendMode::Saturation => "Saturation",
            BlendMode::Color => "Color",
            BlendMode::Luminosity => "Luminosity",
        }
    }
    pub fn index(self) -> u32 {
        Self::ALL.iter().position(|b| *b == self).unwrap() as u32
    }
}

/// How a scalar channel (roughness, metallic, height) combines with the layers below. Indices
/// are the `ScalarBlend` order in `shaders/composite.wgsl` (`scalar_blend`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum ScalarBlend {
    #[default]
    Normal,
    Multiply,
    /// Roughness and metallic: a + b. Height: a + (b - 0.5), so a neutral 0.5 changes nothing.
    Add,
    /// Roughness and metallic: a - b. Height: a - (b - 0.5).
    Subtract,
    Min,
    Max,
    Screen,
    Overlay,
}

impl ScalarBlend {
    pub const ALL: [ScalarBlend; 8] = [
        ScalarBlend::Normal,
        ScalarBlend::Multiply,
        ScalarBlend::Add,
        ScalarBlend::Subtract,
        ScalarBlend::Min,
        ScalarBlend::Max,
        ScalarBlend::Screen,
        ScalarBlend::Overlay,
    ];
    pub fn label(self) -> &'static str {
        match self {
            ScalarBlend::Normal => "Normal",
            ScalarBlend::Multiply => "Multiply",
            ScalarBlend::Add => "Add",
            ScalarBlend::Subtract => "Subtract",
            ScalarBlend::Min => "Min",
            ScalarBlend::Max => "Max",
            ScalarBlend::Screen => "Screen",
            ScalarBlend::Overlay => "Overlay",
        }
    }
    pub fn index(self) -> u32 {
        Self::ALL.iter().position(|b| *b == self).unwrap() as u32
    }
}

/// How a layer's normal map combines with the normals below.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum NormalBlend {
    /// Plain interpolation towards the layer's normal by its coverage.
    #[default]
    Normal,
    /// Detail-oriented (whiteout) combine: the layer's tilt is added to the tilt below.
    Combine,
}

impl NormalBlend {
    pub const ALL: [NormalBlend; 2] = [NormalBlend::Normal, NormalBlend::Combine];
    pub fn label(self) -> &'static str {
        match self {
            NormalBlend::Normal => "Normal",
            NormalBlend::Combine => "Combine",
        }
    }
    /// Index in `ALL`; `composite.wgsl` reads it as `channel.w`.
    pub fn index(self) -> u32 {
        Self::ALL.iter().position(|b| *b == self).unwrap() as u32
    }
}

/// Per-channel blend modes of a layer's roughness, metallic and height, and its normal.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ChannelBlend {
    pub rough: ScalarBlend,
    pub metal: ScalarBlend,
    pub height: ScalarBlend,
    /// The normal channel (appended later; older files load as Normal).
    pub normal: NormalBlend,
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
    /// Texels whose color id is one of the selected colors (needs an ID map, see
    /// `engine::idmask`). Parameters in `Layer::color_select`.
    ColorSelect,
    /// The painted content of an anchor layer (`Layer::anchor`), read from the source in
    /// `WorldGenParams::anchor_source`. Parameters in the entry's `world`.
    Anchor,
    /// A procedural pattern (`ProceduralKind`, the fill sources' patterns) used as a mask.
    /// Parameters in the generator's `WorldGenParams` (`pattern`, `pattern_scale`,
    /// `pattern_uv`).
    Pattern,
    /// Height blend (Substance's "height blend"): the layer shows where its own height plus
    /// the height offset (`GeneratorParams::level`, mapped to -1..1) rises above the height of
    /// the stack below it, with `contrast` as the sharpness of the transition. In a folder the
    /// stack below is the folder's own scratch accumulator. Invert shows where the layer is
    /// below. Uses no parameters beyond the generator's own level / contrast / invert.
    HeightBlend,
}

impl MaskGenerator {
    pub const ALL: [MaskGenerator; 15] = [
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
        MaskGenerator::ColorSelect,
        MaskGenerator::Anchor,
        MaskGenerator::Pattern,
        MaskGenerator::HeightBlend,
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
            MaskGenerator::ColorSelect => "Color selection (ID)",
            MaskGenerator::Anchor => "Anchor (paint layer)",
            MaskGenerator::Pattern => "Pattern (procedural)",
            MaskGenerator::HeightBlend => "Height blend (stack below)",
        }
    }
    pub fn index(self) -> u32 {
        Self::ALL.iter().position(|b| *b == self).unwrap() as u32
    }
}

/// Which channel of an anchor layer an `Anchor` generator reads.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum AnchorSource {
    /// The anchor's painted coverage (its alpha).
    #[default]
    Alpha,
    /// The anchor's height channel.
    Height,
    /// The luminance of the anchor's color.
    Luminance,
}

impl AnchorSource {
    pub const ALL: [AnchorSource; 3] = [AnchorSource::Alpha, AnchorSource::Height, AnchorSource::Luminance];
    pub fn label(self) -> &'static str {
        match self {
            AnchorSource::Alpha => "Alpha (painted)",
            AnchorSource::Height => "Height",
            AnchorSource::Luminance => "Luminance",
        }
    }
    /// 0 alpha, 1 height, 2 luminance (as read by `composite.wgsl`).
    pub fn index(self) -> u32 {
        Self::ALL.iter().position(|b| *b == self).unwrap() as u32
    }
}

/// Values for the four material channels plus per-channel enable flags. Emissive and
/// opacity are optional channels; older files don't have them.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Material {
    /// sRGB-encoded base color
    pub color: [f32; 3],
    pub roughness: f32,
    pub metallic: f32,
    pub height: f32,
    /// color, roughness, metallic, height
    pub enabled: [bool; 4],
    /// Linear emitted light added to the shaded color.
    pub emissive: [f32; 3],
    /// 0..1 coverage (1 = opaque).
    pub opacity: f32,
    /// Emissive, opacity: whether each is written.
    pub enabled_ext: [bool; 2],
}

impl Material {
    /// The six channel switches in source order: color, roughness, metallic, height, emissive,
    /// opacity (see `FillSources::channels`).
    pub fn enabled_all(&self) -> [bool; 6] {
        [self.enabled[0], self.enabled[1], self.enabled[2], self.enabled[3], self.enabled_ext[0], self.enabled_ext[1]]
    }
}

impl Default for Material {
    fn default() -> Self {
        Material {
            color: [0.8, 0.8, 0.8],
            roughness: 0.5,
            metallic: 0.0,
            height: 0.5,
            enabled: [true, true, true, false],
            emissive: [0.0; 3],
            opacity: 1.0,
            enabled_ext: [false, false],
        }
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
    /// Anchor generator: the anchor paint layer whose content is read.
    pub anchor_layer: Option<LayerId>,
    /// Anchor generator: which channel of the anchor is read.
    pub anchor_source: AnchorSource,
    /// Pattern generator: the procedural pattern used as the mask.
    pub pattern: ProceduralKind,
    /// Pattern generator: repeats per world unit (triplanar) or per UV unit.
    pub pattern_scale: f32,
    /// Pattern generator: true projects through the UVs, false (default) through object space.
    pub pattern_uv: bool,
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
            anchor_layer: None,
            anchor_source: AnchorSource::Alpha,
            pattern: ProceduralKind::Checker,
            pattern_scale: 4.0,
            pattern_uv: false,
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

/// Which material channel a Levels adjustment works on. The color target applies the
/// levels to each RGB channel; the others to that scalar channel.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum LevelsTarget {
    #[default]
    Color,
    Roughness,
    Metallic,
    Height,
}

impl LevelsTarget {
    pub const ALL: [LevelsTarget; 4] = [LevelsTarget::Color, LevelsTarget::Roughness, LevelsTarget::Metallic, LevelsTarget::Height];
    pub fn label(self) -> &'static str {
        match self {
            LevelsTarget::Color => "Color",
            LevelsTarget::Roughness => "Roughness",
            LevelsTarget::Metallic => "Metallic",
            LevelsTarget::Height => "Height",
        }
    }
    /// 0 color, 1 roughness, 2 metallic, 3 height (as read by `composite.wgsl`).
    pub fn index(self) -> u32 {
        Self::ALL.iter().position(|b| *b == self).unwrap() as u32
    }
}

/// The most extra effects a layer's mask stack can hold (on top of its primary generator).
pub const MASK_STACK_MAX: usize = 3;

/// How a mask-stack effect combines with the value accumulated so far.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum MaskOp {
    #[default]
    Multiply,
    Add,
    Subtract,
    Max,
    Min,
    Replace,
}

impl MaskOp {
    pub const ALL: [MaskOp; 6] = [MaskOp::Multiply, MaskOp::Add, MaskOp::Subtract, MaskOp::Max, MaskOp::Min, MaskOp::Replace];
    pub fn label(self) -> &'static str {
        match self {
            MaskOp::Multiply => "Multiply",
            MaskOp::Add => "Add",
            MaskOp::Subtract => "Subtract",
            MaskOp::Max => "Max",
            MaskOp::Min => "Min",
            MaskOp::Replace => "Replace",
        }
    }
    /// Index as read by `composite.wgsl`.
    pub fn index(self) -> u32 {
        Self::ALL.iter().position(|b| *b == self).unwrap() as u32
    }
}

/// One extra generator of a layer's mask stack. The stack is evaluated after the layer's
/// primary generator: `m = combine(m, value, op)`, mixed by `opacity`.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct MaskEffect {
    pub generator: GeneratorParams,
    pub world: WorldGenParams,
    pub op: MaskOp,
    pub opacity: f32,
    pub enabled: bool,
}

impl Default for MaskEffect {
    fn default() -> Self {
        MaskEffect {
            generator: GeneratorParams { mode: MaskGenerator::Noise, ..GeneratorParams::default() },
            world: WorldGenParams::default(),
            op: MaskOp::Multiply,
            opacity: 1.0,
            enabled: true,
        }
    }
}

/// Parameters of the color selection generator. Older project files don't have them.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ColorSelectParams {
    /// Selected id colors (sRGB 0..1). At most `COLOR_SELECT_MAX` are used.
    pub colors: Vec<[f32; 3]>,
    /// Distance in color space that still counts as a match (0..1 per channel).
    pub tolerance: f32,
    /// Width of the falloff past the tolerance, for soft edges.
    pub soft: f32,
}

/// The most colors a color selection can hold (the composite shader's fixed array).
pub const COLOR_SELECT_MAX: usize = 8;

impl Default for ColorSelectParams {
    fn default() -> Self {
        ColorSelectParams { colors: Vec::new(), tolerance: 0.1, soft: 0.02 }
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
    /// Levels: input black and white points (0..1). Neutral: [0, 1].
    pub levels_in: [f32; 2],
    /// Levels: midtone gamma (values above 1 brighten). Neutral: 1.
    pub levels_gamma: f32,
    /// Levels: output black and white points (0..1). Neutral: [0, 1].
    pub levels_out: [f32; 2],
    /// Levels: the channel the levels apply to.
    pub levels_target: LevelsTarget,
    /// Gradient map is applied (off = no change).
    pub gradient_enabled: bool,
    /// Gradient map: how much of the mapped color replaces the original (0..1).
    pub gradient_mix: f32,
    /// Gradient map: the stops; only the first `gradient_count` are used (2..=8).
    pub gradient: [GradientStop; MAX_GRADIENT_STOPS],
    pub gradient_count: usize,
    /// Color balance: RGB shifts (−1..1, added to 0..1 colors) for the shadows, midtones and
    /// highlights. Zero = neutral.
    pub balance: [[f32; 3]; 3],
    /// Invert per channel: color, roughness, metallic, height.
    pub invert: [bool; 4],
    /// Posterize to this many levels per color channel. 0 = off.
    pub posterize: u32,
    /// Threshold the color to black or white at `threshold` (luminance).
    pub threshold_enabled: bool,
    pub threshold: f32,
}

/// Upper limit of the gradient map's stops (the shader holds this many).
pub const MAX_GRADIENT_STOPS: usize = 8;

/// One stop of a gradient map: a position on the 0..1 luminance axis and a color (sRGB).
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct GradientStop {
    pub pos: f32,
    pub color: [f32; 3],
}

impl Adjustments {
    /// The gradient stops in use, sorted by position.
    pub fn gradient_stops(&self) -> Vec<GradientStop> {
        let n = self.gradient_count.clamp(2, MAX_GRADIENT_STOPS);
        let mut s = self.gradient[..n].to_vec();
        s.sort_by(|a, b| a.pos.total_cmp(&b.pos));
        s
    }

    /// The gradient map at luminance `t` (0..1), piecewise linear between the sorted stops and
    /// clamped to the first and last stop outside them. This is the same evaluation the
    /// composite shader does, so UI previews match the result.
    pub fn gradient_at(&self, t: f32) -> [f32; 3] {
        let s = self.gradient_stops();
        if t <= s[0].pos {
            return s[0].color;
        }
        for w in s.windows(2) {
            if t <= w[1].pos {
                let k = (t - w[0].pos) / (w[1].pos - w[0].pos).max(1e-5);
                return [0, 1, 2].map(|i| w[0].color[i] + (w[1].color[i] - w[0].color[i]) * k);
            }
        }
        s[s.len() - 1].color
    }
}

/// Stops of the default gradient: black at 0, white at 1.
const DEFAULT_GRADIENT: [GradientStop; MAX_GRADIENT_STOPS] = {
    let mut g = [GradientStop { pos: 0.0, color: [0.0; 3] }; MAX_GRADIENT_STOPS];
    g[1] = GradientStop { pos: 1.0, color: [1.0; 3] };
    g
};

impl Default for Adjustments {
    fn default() -> Self {
        Adjustments {
            hue: 0.0,
            saturation: 1.0,
            brightness: 1.0,
            contrast: 1.0,
            roughness: 0.0,
            metallic: 0.0,
            levels_in: [0.0, 1.0],
            levels_gamma: 1.0,
            levels_out: [0.0, 1.0],
            levels_target: LevelsTarget::Color,
            gradient_enabled: false,
            gradient_mix: 1.0,
            gradient: DEFAULT_GRADIENT,
            gradient_count: 2,
            balance: [[0.0; 3]; 3],
            invert: [false; 4],
            posterize: 0,
            threshold_enabled: false,
            threshold: 0.5,
        }
    }
}

/// Key of an image held by the engine's image registry (saved with the project).
pub type ImageId = u64;

/// Where one material channel of a fill layer gets its values.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum SourceKind {
    /// The constant value from the layer's `fill` material.
    #[default]
    Constant,
    /// An image: color for the color channel, luminance for the others.
    Image,
    /// A procedural pattern.
    Procedural,
}

impl SourceKind {
    pub const ALL: [SourceKind; 3] = [SourceKind::Constant, SourceKind::Image, SourceKind::Procedural];
    pub fn label(self) -> &'static str {
        match self {
            SourceKind::Constant => "Constant",
            SourceKind::Image => "Image",
            SourceKind::Procedural => "Procedural",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum ProceduralKind {
    /// Smooth value noise.
    #[default]
    Noise,
    /// Cellular (Worley) pattern.
    Cells,
    /// Layered noise (clouds, grain).
    Fbm,
    /// Thin random scratches.
    Scratches,
    /// Ridged, warped noise with blotches (worn surfaces).
    Grunge,
    /// Running-bond bricks with dark mortar.
    Bricks,
    /// Square tiles with grout.
    Tiles,
    /// Parallel bands.
    Stripes,
    /// Round dots on a grid.
    Dots,
    /// Worley F2 - F1 borders (cracks, crazing).
    CellEdges,
    /// Warped rings running along the grain.
    WoodGrain,
    /// Vertical streaks (rust runs, dirt).
    Leaks,
    /// Checkerboard.
    Checker,
}

impl ProceduralKind {
    /// Order matches the numbers `procedural()` switches on in `common.wgsl`. Append only.
    pub const ALL: [ProceduralKind; 13] = [
        ProceduralKind::Noise,
        ProceduralKind::Cells,
        ProceduralKind::Fbm,
        ProceduralKind::Scratches,
        ProceduralKind::Grunge,
        ProceduralKind::Bricks,
        ProceduralKind::Tiles,
        ProceduralKind::Stripes,
        ProceduralKind::Dots,
        ProceduralKind::CellEdges,
        ProceduralKind::WoodGrain,
        ProceduralKind::Leaks,
        ProceduralKind::Checker,
    ];
    pub fn label(self) -> &'static str {
        match self {
            ProceduralKind::Noise => "Noise",
            ProceduralKind::Cells => "Cells",
            ProceduralKind::Fbm => "Fractal noise",
            ProceduralKind::Scratches => "Scratches",
            ProceduralKind::Grunge => "Grunge",
            ProceduralKind::Bricks => "Bricks",
            ProceduralKind::Tiles => "Tiles",
            ProceduralKind::Stripes => "Stripes",
            ProceduralKind::Dots => "Dots",
            ProceduralKind::CellEdges => "Cell edges",
            ProceduralKind::WoodGrain => "Wood grain",
            ProceduralKind::Leaks => "Leaks / streaks",
            ProceduralKind::Checker => "Checker",
        }
    }
    pub fn index(self) -> u32 {
        Self::ALL.iter().position(|b| *b == self).unwrap() as u32
    }
}

/// How an image or pattern is mapped onto the mesh.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Projection {
    /// Through the mesh's UV coordinates (tiling, offset, rotation).
    #[default]
    Uv,
    /// In object space along the three axes, blended by the surface normal. Seamless across
    /// UV islands.
    Triplanar,
    /// Object space projected along one axis (`FillSources::axis`): the image is laid flat
    /// over the other two.
    Planar,
    /// Wrapped around the axis (`FillSources::axis` is the pole): longitude across the image's
    /// width, latitude down its height.
    Spherical,
    /// Wrapped around the axis (`FillSources::axis`): around the axis across the width, along
    /// it down the height.
    Cylindrical,
}

impl Projection {
    pub const ALL: [Projection; 5] = [Projection::Uv, Projection::Triplanar, Projection::Planar, Projection::Spherical, Projection::Cylindrical];
    pub fn label(self) -> &'static str {
        match self {
            Projection::Uv => "UV",
            Projection::Triplanar => "Triplanar",
            Projection::Planar => "Planar",
            Projection::Spherical => "Spherical",
            Projection::Cylindrical => "Cylindrical",
        }
    }
    /// Index in `ALL`; the fill shader switches on it.
    pub fn index(self) -> u32 {
        Self::ALL.iter().position(|b| *b == self).unwrap() as u32
    }
    /// Modes that map through the object-space transform (center, rotation, stretch) rather
    /// than the UV layout.
    pub fn uses_object_space(self) -> bool {
        self != Projection::Uv
    }
}

/// An object-space axis, for the planar, spherical and cylindrical projections.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum ProjAxis {
    X,
    Y,
    #[default]
    Z,
}

impl ProjAxis {
    pub const ALL: [ProjAxis; 3] = [ProjAxis::X, ProjAxis::Y, ProjAxis::Z];
    pub fn label(self) -> &'static str {
        match self {
            ProjAxis::X => "X",
            ProjAxis::Y => "Y",
            ProjAxis::Z => "Z",
        }
    }
    pub fn index(self) -> u32 {
        Self::ALL.iter().position(|b| *b == self).unwrap() as u32
    }
}

/// Source of one channel (color, roughness, metallic or height) of a fill layer.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ChannelSource {
    pub kind: SourceKind,
    pub image: Option<ImageId>,
    pub procedural: ProceduralKind,
    /// Pattern frequency (procedural only).
    pub scale: f32,
    /// Gain around mid-gray for roughness, metallic and height (1 = unchanged).
    pub contrast: f32,
    /// Inverts the image or pattern.
    pub invert: bool,
    /// Image channel for scalar channels: 0 = luminance, 1 = R, 2 = G, 3 = B, 4 = A (packed
    /// maps such as ORM). Ignored for the color channel and for patterns.
    #[serde(default)]
    pub channel: u8,
}

impl Default for ChannelSource {
    fn default() -> Self {
        ChannelSource { kind: SourceKind::Constant, image: None, procedural: ProceduralKind::Noise, scale: 8.0, contrast: 1.0, invert: false, channel: 0 }
    }
}

/// Image and procedural sources of a fill layer's four channels. With every channel
/// `Constant` the fill is the plain uniform material.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct FillSources {
    /// color, roughness, metallic, height
    pub channels: [ChannelSource; 4],
    pub projection: Projection,
    /// UV projection: repeats across the UV square.
    pub tiling: [f32; 2],
    /// UV offset (in tiles).
    pub offset: [f32; 2],
    /// In degrees.
    pub rotation: f32,
    /// Triplanar projection: repeats per object-space unit (the mesh has unit radius).
    pub triplanar_scale: f32,
    /// Triplanar projection: how sharply the three projections blend (higher = sharper).
    pub sharpness: f32,
    /// Planar, spherical and cylindrical: the object-space axis.
    #[serde(default)]
    pub axis: ProjAxis,
    /// Object-space projections: the point the projection is centered on (mesh units).
    #[serde(default)]
    pub center: [f32; 3],
    /// Object-space projections: rotation about X, Y and Z, in degrees (applied Z·Y·X).
    #[serde(default)]
    pub rotation3: [f32; 3],
    /// Object-space projections: stretch along each axis of the projector, applied to the
    /// coordinates (1 = unchanged). Larger values repeat the image more often per unit.
    #[serde(default = "unit_stretch")]
    pub stretch: [f32; 3],
    /// Emissive (0) and opacity (1) sources. Older project files don't have them.
    #[serde(default)]
    pub ext_channels: [ChannelSource; 2],
    /// The tangent-space normal map (image only; `Procedural` is not offered). Older files
    /// don't have it.
    #[serde(default)]
    pub normal: ChannelSource,
}

fn unit_stretch() -> [f32; 3] {
    [1.0; 3]
}

impl Default for FillSources {
    fn default() -> Self {
        FillSources {
            channels: [ChannelSource::default(); 4],
            projection: Projection::Uv,
            tiling: [1.0, 1.0],
            offset: [0.0, 0.0],
            rotation: 0.0,
            triplanar_scale: 1.0,
            sharpness: 4.0,
            axis: ProjAxis::Z,
            center: [0.0; 3],
            rotation3: [0.0; 3],
            stretch: [1.0; 3],
            ext_channels: [ChannelSource::default(); 2],
            normal: ChannelSource::default(),
        }
    }
}

impl FillSources {
    /// True if any channel comes from an image or a pattern.
    pub fn is_textured(&self) -> bool {
        self.channels().any(|c| c.kind != SourceKind::Constant)
    }
    /// All six sources in shader order: color, roughness, metallic, height, emissive, opacity.
    pub fn channels(&self) -> impl Iterator<Item = &ChannelSource> {
        self.channels.iter().chain(self.ext_channels.iter()).chain(std::iter::once(&self.normal))
    }
    /// The source of channel `c` (0..7, see `channels`; 6 is the normal map).
    pub fn channel(&self, c: usize) -> &ChannelSource {
        match c {
            0..=3 => &self.channels[c],
            4 | 5 => &self.ext_channels[c - 4],
            _ => &self.normal,
        }
    }
    pub fn channel_mut(&mut self, c: usize) -> &mut ChannelSource {
        match c {
            0..=3 => &mut self.channels[c],
            4 | 5 => &mut self.ext_channels[c - 4],
            _ => &mut self.normal,
        }
    }
    /// Images referenced by the channels that use them.
    pub fn image_ids(&self) -> Vec<ImageId> {
        let mut v: Vec<ImageId> = self.channels().filter(|c| c.kind == SourceKind::Image).filter_map(|c| c.image).collect();
        v.sort_unstable();
        v.dedup();
        v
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
    /// Image / procedural sources of a fill layer. Older project files don't have it.
    #[serde(default)]
    pub sources: FillSources,
    /// Locked layers refuse painting, mask operations and deletion.
    #[serde(default)]
    pub locked: bool,
    /// The folder this layer belongs to. Ignored unless it names a `Folder` layer. Folders
    /// nest to any depth (a folder can be a member of another folder); see
    /// `Document::folder_of`. Position in the flat list only orders layers within one group.
    #[serde(default)]
    pub parent: Option<LayerId>,
    /// Folders only: hide the members in the layer panel.
    #[serde(default)]
    pub collapsed: bool,
    /// Filter layers only.
    #[serde(default)]
    pub filter: FilterSettings,
    /// Extra parameters of the world-space and baked-map mask generators (`generator.mode`).
    #[serde(default)]
    pub world: WorldGenParams,
    /// Parameters of the color selection generator (`MaskGenerator::ColorSelect`).
    #[serde(default)]
    pub color_select: ColorSelectParams,
    /// Extra generators combined with the primary one (at most `MASK_STACK_MAX`).
    #[serde(default)]
    pub mask_stack: Vec<MaskEffect>,
    /// Paint layers only: this layer's content can be referenced by `Anchor` generators.
    #[serde(default)]
    pub anchor: bool,
    /// Blend modes of roughness, metallic and height. The height mode is `Add` when
    /// `height_add` is set and this is `Normal` (what `height_add` meant before); see
    /// `Layer::height_blend`.
    #[serde(default)]
    pub channel_blend: ChannelBlend,
}

impl Layer {
    /// The height blend in effect: `channel_blend.height`, except that the old `height_add`
    /// flag reads as `Add` while the height mode is still `Normal`.
    pub fn height_blend(&self) -> ScalarBlend {
        match self.channel_blend.height {
            ScalarBlend::Normal if self.height_add => ScalarBlend::Add,
            m => m,
        }
    }

    /// Fill and adjustment layers have no pixels of their own, only a mask.
    pub fn is_mask_only(&self) -> bool {
        self.kind != LayerKind::Paint
    }

    /// The anchor layer that this layer's `Anchor` generators read: the first enabled one
    /// in the order primary, then the stack. Every `Anchor` entry must name the same layer;
    /// entries naming another layer evaluate to 0.
    pub fn anchor_target(&self) -> Option<LayerId> {
        if self.generator.mode == MaskGenerator::Anchor {
            if let Some(id) = self.world.anchor_layer {
                return Some(id);
            }
        }
        self.mask_stack
            .iter()
            .filter(|e| e.enabled && e.generator.mode == MaskGenerator::Anchor)
            .find_map(|e| e.world.anchor_layer)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum PaintTarget {
    Content,
    Mask,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Tool {
    Paint,
    Erase,
    /// Copies the layer's existing content from a source point (Ctrl+click) into the
    /// painted area. See `engine::brush`.
    Clone,
    /// Drags the layer's current content along the stroke (`engine::smudge`).
    Smudge,
    /// Averages the layer's current content under the stroke (`engine::smudge`).
    Blur,
    /// Places points on the model or the 2D view and paints a smooth stroke along them
    /// (`app::pathtool`, `path_curve`).
    Path,
    /// Places an image over the 3D view and projects it once (`app::decal`, `engine::screenproj`).
    Decal,
}

impl Tool {
    /// The name of the undo step a stroke with this tool makes in the History panel.
    pub fn stroke_name(self) -> &'static str {
        match self {
            Tool::Paint => "Paint stroke",
            Tool::Erase => "Erase",
            Tool::Clone => "Clone stroke",
            Tool::Smudge => "Smudge",
            Tool::Blur => "Blur",
            Tool::Path => "Path",
            Tool::Decal => "Decal",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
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
    /// Pen pressure scales the dab size (see `pressure_min` / `pressure_curve`).
    pub pressure_size: bool,
    /// Pen pressure scales the per-dab flow.
    pub pressure_flow: bool,
    /// What pressure 0 maps to (0..1); pressure 1 always maps to 1.
    pub pressure_min: f32,
    /// Response curve exponent: pressure^curve (1 = linear, >1 = harder to press).
    pub pressure_curve: f32,
    /// Random flow per dab, 0..1 (1 = down to zero).
    pub flow_jitter: f32,
    /// Smudge tool: how much of the stroke's motion carries the paint along, 0..1.
    pub smudge_strength: f32,
    /// Blur tool: kernel radius in texels at 1024 px (scaled with the resolution).
    pub blur_radius: f32,
    /// Image / procedural sources of the brush material (see `engine::brushmat`). All
    /// `Constant` (the default) paints the flat `material` above.
    pub sources: FillSources,
    /// Writes the normal channel. Constant strokes use `normal_tilt`; a textured brush uses
    /// its normal source (`sources.normal`). Off by default.
    pub normal: bool,
    /// Constant normal of the brush, encoded like the N texture: xy in 0..1 (0.5 = flat).
    pub normal_tilt: [f32; 2],
    /// Mirror planes and the radial axis pass through this point (object space).
    pub symmetry_center: [f32; 3],
    /// Radial symmetry copies around `radial_axis`: 0 or 1 = off, 2..=32 = copies.
    pub radial: u32,
    /// Radial axis: 0 = X, 1 = Y, 2 = Z.
    pub radial_axis: u8,
    /// 2D view: mirror across U = 0.5 and/or V = 0.5.
    pub uv_mirror: [bool; 2],
    /// 2D view: a dab near a UV border also paints the wrapped copy on the opposite border.
    pub uv_wrap: bool,
    /// Per-stroke color variation: hue (as a fraction of a full turn / 2), saturation and value,
    /// each 0..1. One random offset is drawn at the start of every stroke (see `engine/jitter.rs`).
    #[serde(default)]
    pub color_jitter: [f32; 3],
    /// Per-stroke roughness and metallic variation, each 0..1.
    #[serde(default)]
    pub material_jitter: [f32; 2],
    /// Seed of the per-stroke jitter sequence. Equal seeds give the same sequence of strokes.
    #[serde(default)]
    pub jitter_seed: u32,
    /// Draw the color / material variation for every dab instead of once per stroke
    /// (`engine/dabjit.rs`). Off: each stroke gets one offset.
    #[serde(default)]
    pub jitter_per_dab: bool,
}

/// Most mirror and radial images a 3D stroke may paint per texel (mirror variants times copies).
pub const MAX_SYMMETRY_IMAGES: u32 = 64;

impl Brush {
    /// Symmetry axes as bits: 1 = X, 2 = Y, 4 = Z.
    pub fn symmetry_bits(&self) -> u32 {
        self.symmetry.iter().enumerate().map(|(i, &on)| (on as u32) << i).sum()
    }

    /// Radial copies actually painted (1 = off). Clamped to 2..=32, then reduced so that the
    /// mirror variants times the copies stay within `MAX_SYMMETRY_IMAGES`.
    pub fn radial_copies(&self) -> u32 {
        if self.radial < 2 {
            return 1;
        }
        let variants = 1u32 << self.symmetry_bits().count_ones();
        self.radial.min(32).min(MAX_SYMMETRY_IMAGES / variants).max(1)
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
            material: Material { color: [0.72, 0.12, 0.1], roughness: 0.4, metallic: 0.0, height: 0.6, enabled: [true, true, true, false], ..Material::default() },
            pressure_size: false,
            pressure_flow: false,
            pressure_min: 0.1,
            pressure_curve: 1.0,
            flow_jitter: 0.0,
            smudge_strength: 0.7,
            blur_radius: 6.0,
            sources: FillSources::default(),
            normal: false,
            normal_tilt: [0.5, 0.5],
            symmetry_center: [0.0; 3],
            radial: 0,
            radial_axis: 1,
            uv_mirror: [false; 2],
            uv_wrap: false,
            color_jitter: [0.0; 3],
            material_jitter: [0.0; 2],
            jitter_seed: 0,
            jitter_per_dab: false,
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
    /// The color ID map (see `idmap.rs`).
    Id,
    Emissive,
    Opacity,
    /// Texel density relative to the mesh median: blue (half), green (even), red (double).
    TexelDensity,
    /// The mesh's vertex colors (`Mesh::colors`), interpolated over each triangle.
    VertexColor,
}

impl ViewMode {
    pub const ALL: [ViewMode; 13] = [
        ViewMode::Material,
        ViewMode::BaseColor,
        ViewMode::Roughness,
        ViewMode::Metallic,
        ViewMode::Height,
        ViewMode::Normal,
        ViewMode::Curvature,
        ViewMode::UvCoverage,
        ViewMode::Id,
        ViewMode::Emissive,
        ViewMode::Opacity,
        ViewMode::TexelDensity,
        ViewMode::VertexColor,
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
            ViewMode::Id => "Color ID",
            ViewMode::Emissive => "Emissive",
            ViewMode::Opacity => "Opacity",
            ViewMode::TexelDensity => "Texel density",
            ViewMode::VertexColor => "Vertex color",
        }
    }
    /// The number the viewport shader switches on (`cam.params.x`). Fixed per variant, so
    /// other modes can be appended without renumbering.
    pub fn index(self) -> u32 {
        match self {
            ViewMode::Material => 0,
            ViewMode::BaseColor => 1,
            ViewMode::Roughness => 2,
            ViewMode::Metallic => 3,
            ViewMode::Height => 4,
            ViewMode::Normal => 5,
            ViewMode::Curvature => 6,
            ViewMode::UvCoverage => 7,
            ViewMode::Id => 8,
            ViewMode::Emissive => 9,
            ViewMode::Opacity => 10,
            ViewMode::TexelDensity => 11,
            ViewMode::VertexColor => 12,
        }
    }
}

pub struct Document {
    pub layers: Vec<Layer>,
    pub selected: Option<LayerId>,
    pub next_id: LayerId,
    /// Project-wide restriction of painting to mesh parts, and hidden parts (see `GeometryMask`).
    pub geometry_mask: GeometryMask,
}

impl Default for Document {
    fn default() -> Self {
        Document { layers: Vec::new(), selected: None, next_id: 1, geometry_mask: GeometryMask::default() }
    }
}

/// Which mesh units a geometry mask selects. The units match the polygon fill modes, plus
/// the file materials of OBJ and glTF meshes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum GeomMode {
    /// Mesh parts (connected elements).
    #[default]
    Parts,
    /// UV islands.
    Islands,
    /// File materials (per-face material index).
    Materials,
}

impl GeomMode {
    pub const ALL: [GeomMode; 3] = [GeomMode::Parts, GeomMode::Islands, GeomMode::Materials];

    pub fn label(self) -> &'static str {
        match self {
            GeomMode::Parts => "Mesh parts",
            GeomMode::Islands => "UV islands",
            GeomMode::Materials => "Materials",
        }
    }
}

/// Geometry mask: when `enabled`, every painting path (brush, smudge, clone, polygon fill)
/// only changes texels of the `selected` units. `hidden` units are not drawn in the viewport
/// and take no paint, whether or not the mask is enabled. Both lists hold units of `mode`
/// (sorted, without duplicates). Not part of the undo history.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct GeometryMask {
    pub enabled: bool,
    pub mode: GeomMode,
    pub selected: Vec<u32>,
    pub hidden: Vec<u32>,
}

impl Document {
    pub fn new_layer(&mut self, kind: LayerKind) -> Layer {
        let id = self.next_id;
        self.next_id += 1;
        let n = self.layers.iter().filter(|l| l.kind == kind).count() + 1;
        let mut fill = Material::default();
        if kind == LayerKind::Filter {
            fill.enabled = [true; 4]; // channels the filter touches
        }
        Layer {
            id,
            name: match kind {
                LayerKind::Paint => format!("Paint {n}"),
                LayerKind::Fill => format!("Fill {n}"),
                LayerKind::Adjustment => format!("Adjustment {n}"),
                LayerKind::Filter => format!("Filter {n}"),
                LayerKind::Folder => format!("Folder {n}"),
            },
            kind,
            visible: true,
            opacity: 1.0,
            blend: BlendMode::Normal,
            height_add: false,
            fill,
            generator: GeneratorParams::default(),
            adjust: Adjustments::default(),
            sources: FillSources::default(),
            locked: false,
            parent: None,
            collapsed: false,
            filter: FilterSettings::default(),
            world: WorldGenParams::default(),
            color_select: ColorSelectParams::default(),
            mask_stack: Vec::new(),
            anchor: false,
            channel_blend: ChannelBlend::default(),
        }
    }

    /// The folder `l` is a member of: its `parent` names an existing `Folder` layer, and
    /// following parents up from that folder never comes back to `l`. A layer on a parent
    /// cycle has no folder, so the cycle is broken at it and every layer is still listed
    /// once by `display_order`.
    pub fn folder_of(&self, l: &Layer) -> Option<LayerId> {
        let p = l.parent?;
        let f = self.layer(p).filter(|f| f.kind == LayerKind::Folder && f.id != l.id)?;
        let mut seen = HashSet::new();
        let mut cur = f;
        loop {
            if cur.id == l.id {
                return None;
            }
            if !seen.insert(cur.id) {
                break;
            }
            match cur.parent.and_then(|p| self.layer(p)) {
                Some(next) => cur = next,
                None => break,
            }
        }
        Some(f.id)
    }

    /// The folders `id` is inside, nearest first (empty at the top level).
    pub fn ancestors(&self, id: LayerId) -> Vec<LayerId> {
        let mut out = Vec::new();
        let Some(mut l) = self.layer(id) else { return out };
        while let Some(p) = self.folder_of(l) {
            if p == id || out.contains(&p) {
                break;
            }
            out.push(p);
            match self.layer(p) {
                Some(next) => l = next,
                None => break,
            }
        }
        out
    }

    /// How many folders `id` is inside (0 at the top level).
    pub fn depth(&self, id: LayerId) -> usize {
        self.ancestors(id).len()
    }

    /// True if `id` is inside folder `of`, at any depth.
    pub fn is_descendant(&self, id: LayerId, of: LayerId) -> bool {
        id != of && self.ancestors(id).contains(&of)
    }

    /// Indices into `layers` in the order the layer panel lists them, top first. Folders
    /// list their members (recursively) under them, unless collapsed.
    pub fn display_order(&self) -> Vec<usize> {
        let mut out = Vec::new();
        let mut seen = vec![false; self.layers.len()];
        for i in (0..self.layers.len()).rev() {
            if self.folder_of(&self.layers[i]).is_none() {
                self.push_display(i, &mut out, &mut seen);
            }
        }
        out
    }

    fn push_display(&self, i: usize, out: &mut Vec<usize>, seen: &mut [bool]) {
        if std::mem::replace(&mut seen[i], true) {
            return;
        }
        out.push(i);
        let l = &self.layers[i];
        if l.kind == LayerKind::Folder && !l.collapsed {
            for j in (0..self.layers.len()).rev() {
                if self.folder_of(&self.layers[j]) == Some(l.id) {
                    self.push_display(j, out, seen);
                }
            }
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
