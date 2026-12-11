//! Smart masks: a reusable mask setup (the primary generator, its mask stack and the generator
//! parameters, color selection included) stored as a `.tfmask` JSON file and applied to the
//! selected layer in one click. Anchors reference other layers of one project, so they are
//! dropped on save. Files live in the same library folder as smart materials.

use crate::document::{ColorSelectParams, Document, GeneratorParams, Layer, LayerId, LayerKind, MaskEffect, MaskGenerator, MaskOp, WorldGenParams, MASK_STACK_MAX};
use crate::engine::Engine;
use crate::smart_material::library_dir;
use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

pub const EXTENSION: &str = "tfmask";
pub const SMART_MASK_VERSION: u32 = 1;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SmartMask {
    pub version: u32,
    pub name: String,
    #[serde(default)]
    pub description: String,
    /// The primary generator and its parameters.
    pub generator: GeneratorParams,
    #[serde(default)]
    pub world: WorldGenParams,
    #[serde(default)]
    pub color_select: ColorSelectParams,
    /// Extra generators combined with the primary one (at most `MASK_STACK_MAX`).
    #[serde(default)]
    pub mask_stack: Vec<MaskEffect>,
}

/// A `.tfmask` file in the library folder.
#[derive(Clone, Debug)]
pub struct LibraryMask {
    pub path: PathBuf,
    pub name: String,
    pub description: String,
}

impl SmartMask {
    /// The mask setup of `layer` (its primary generator and mask stack), anchors removed.
    /// Fails if the layer has no generator at all.
    pub fn from_layer(layer: &Layer, name: &str) -> Result<SmartMask> {
        if layer.generator.mode == MaskGenerator::None && layer.mask_stack.is_empty() {
            bail!("'{}' has no mask generator to save", layer.name);
        }
        let mut world = layer.world;
        world.anchor_layer = None;
        let mut mask_stack = layer.mask_stack.clone();
        mask_stack.truncate(MASK_STACK_MAX);
        for e in mask_stack.iter_mut() {
            e.world.anchor_layer = None;
        }
        Ok(SmartMask {
            version: SMART_MASK_VERSION,
            name: name.trim().to_string(),
            description: String::new(),
            generator: layer.generator,
            world,
            color_select: layer.color_select.clone(),
            mask_stack,
        })
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        std::fs::write(path, serde_json::to_string_pretty(self)?).with_context(|| format!("writing {}", path.display()))
    }

    pub fn load(path: &Path) -> Result<SmartMask> {
        let text = std::fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
        let sm: SmartMask = serde_json::from_str(&text).with_context(|| format!("{} is not a smart mask", path.display()))?;
        if sm.version > SMART_MASK_VERSION {
            bail!("this smart mask was saved by a newer TexForge (format {}, this build reads up to {SMART_MASK_VERSION})", sm.version);
        }
        Ok(sm)
    }

    /// Saves into the library folder as `<name>.tfmask` (replacing a file of the same name).
    pub fn save_to_library(&self) -> Result<PathBuf> {
        let dir = library_dir().context("no home folder to keep the library in")?;
        let stem: String = self
            .name
            .chars()
            .map(|c| if c.is_alphanumeric() || c == '-' || c == '_' || c == ' ' { c } else { '_' })
            .collect::<String>()
            .trim()
            .to_string();
        let stem = if stem.is_empty() { "smart mask".to_string() } else { stem };
        let path = dir.join(format!("{stem}.{EXTENSION}"));
        self.save(&path)?;
        Ok(path)
    }

    /// Replaces the generator, generator parameters and mask stack of layer `id` with this
    /// mask's, as one undo step. Refuses paint layers (they don't evaluate generators) and
    /// locked layers. Commit any pending layer edit before calling.
    pub fn apply(&self, engine: &mut Engine, doc: &mut Document, id: LayerId) -> Result<()> {
        let layer = doc.layer(id).context("no layer selected")?;
        if layer.kind == LayerKind::Paint {
            bail!("'{}' is a paint layer: paint layers don't take generators. Use a fill, adjustment, filter or folder layer.", layer.name);
        }
        if engine.is_locked(id) {
            bail!("'{}' is locked", layer.name);
        }
        let before = doc.layers.clone();
        let selected = doc.selected;
        if let Some(l) = doc.layer_mut(id) {
            l.generator = self.generator;
            l.world = self.world;
            l.world.anchor_layer = None;
            l.color_select = self.color_select.clone();
            l.mask_stack = self.mask_stack.iter().take(MASK_STACK_MAX).copied().map(|mut e| {
                e.world.anchor_layer = None;
                e
            }).collect();
        }
        engine.record_layers_named(doc, before, selected, "Apply smart mask");
        Ok(())
    }
}

/// The `.tfmask` files in the library folder, by name. Unreadable files are skipped; a
/// missing folder (or one with no `.tfmask` files) gives an empty list.
pub fn list_library() -> Vec<LibraryMask> {
    let Some(dir) = library_dir() else { return Vec::new() };
    let Ok(rd) = std::fs::read_dir(dir) else { return Vec::new() };
    let mut out: Vec<LibraryMask> = rd
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case(EXTENSION)))
        .filter_map(|p| SmartMask::load(&p).ok().map(|sm| LibraryMask { path: p, name: sm.name, description: sm.description }))
        .collect();
    out.sort_by_key(|e| e.name.to_lowercase());
    out
}

fn gen(mode: MaskGenerator, level: f32, contrast: f32, noise_scale: f32, noise_amount: f32) -> GeneratorParams {
    GeneratorParams { mode, level, contrast, noise_scale, noise_amount, invert: false }
}

fn effect(mode: MaskGenerator, level: f32, contrast: f32, noise_scale: f32, op: MaskOp, opacity: f32) -> MaskEffect {
    MaskEffect { generator: gen(mode, level, contrast, noise_scale, 0.0), op, opacity, ..MaskEffect::default() }
}

fn mask(name: &str, description: &str, generator: GeneratorParams, mask_stack: Vec<MaskEffect>) -> SmartMask {
    SmartMask {
        version: SMART_MASK_VERSION,
        name: name.into(),
        description: description.into(),
        generator,
        world: WorldGenParams::default(),
        color_select: ColorSelectParams::default(),
        mask_stack,
    }
}

/// The smart masks that ship with TexForge. Cavity dirt needs the AO bake (Bake > Ambient
/// occlusion) for its cavity part; the others need no bake.
pub fn builtin() -> Vec<SmartMask> {
    use MaskGenerator::*;
    let noise_breakup = |scale: f32, amount: f32| effect(Noise, 0.5, 0.8, scale, MaskOp::Multiply, amount);
    let mut ground = gen(Gradient, 0.5, 0.6, 6.0, 0.0);
    ground.invert = true;
    vec![
        mask("Edge wear (soft)", "Soft wear on convex edges, no breakup.", gen(Edges, 0.5, 0.5, 6.0, 0.0), Vec::new()),
        mask(
            "Edge wear (chipped)",
            "Worn edges broken up with noise, so the wear looks chipped.",
            gen(Edges, 0.55, 0.65, 14.0, 0.4),
            vec![noise_breakup(10.0, 0.35)],
        ),
        mask(
            "Cavity dirt",
            "Grime in occluded, concave areas (needs the AO bake), plus sparse noise patches for dirt on open surfaces.",
            gen(AoDirt, 0.1, 0.8, 10.0, 0.3),
            vec![effect(Noise, 0.3, 0.9, 10.0, MaskOp::Max, 1.0)],
        ),
        mask(
            "Dust on top",
            "Dust on up-facing surfaces, broken up with noise.",
            gen(Top, 0.5, 0.5, 9.0, 0.45),
            Vec::new(),
        ),
        mask(
            "Leaks from top",
            "Streaks from the top: a height gradient (strongest at the top) times noise.",
            gen(Gradient, 0.5, 0.6, 6.0, 0.0),
            vec![noise_breakup(8.0, 0.6)],
        ),
        mask(
            "Ground dirt",
            "Dirt on the lower part of the object (a bottom gradient), broken up with noise.",
            ground,
            vec![noise_breakup(8.0, 0.5)],
        ),
        mask(
            "Scratches on edges",
            "Convex edges with fine noise streaks, for scuffed paint. Uses noise because there is no pattern generator.",
            gen(Edges, 0.6, 0.7, 30.0, 0.5),
            vec![effect(Noise, 0.5, 0.9, 40.0, MaskOp::Multiply, 0.8)],
        ),
        mask(
            "Sun-bleached",
            "Surfaces facing a light, broken up with noise, for faded paint.",
            gen(Light, 0.5, 0.5, 6.0, 0.0),
            vec![noise_breakup(6.0, 0.4)],
        ),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builtins_are_named_and_described() {
        let b = builtin();
        assert!(b.len() >= 8);
        for sm in &b {
            assert!(!sm.name.is_empty() && !sm.description.is_empty(), "{}", sm.name);
            assert!(sm.mask_stack.len() <= MASK_STACK_MAX);
        }
    }
}
