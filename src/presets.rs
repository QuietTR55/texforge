//! Brush presets: the complete brush settings (including the alpha choice) saved as JSON
//! files in a user folder, plus a set of built-in presets.

use crate::alpha::BrushAlpha;
use crate::document::{Brush, Tool};
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// Which brush alpha a preset uses. Built-in stamps are stored by name, image alphas by path.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub enum AlphaRef {
    /// The plain round brush.
    #[default]
    None,
    Builtin(String),
    Image(PathBuf),
}

impl AlphaRef {
    /// Loads the alpha. `Ok(None)` for the round brush; an error if an image is missing or
    /// a built-in name is unknown.
    pub fn load(&self) -> Result<Option<BrushAlpha>> {
        match self {
            AlphaRef::None => Ok(None),
            AlphaRef::Builtin(name) => BrushAlpha::builtin(name).map(Some).with_context(|| format!("unknown brush alpha {name:?}")),
            AlphaRef::Image(path) => BrushAlpha::load(path).map(Some),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct BrushPreset {
    pub name: String,
    pub brush: Brush,
    pub alpha: AlphaRef,
    /// Tool to switch to, if any.
    pub tool: Option<Tool>,
    /// Lazy mouse string length in points.
    pub lazy_radius: f32,
    /// Keep the current paint color and values instead of the saved ones (built-in presets
    /// shape the brush and leave the paint alone; saved presets store everything).
    pub keep_material: bool,
    /// Replaces which channels (color, roughness, metallic, height) the brush paints.
    pub channels: Option<[bool; 4]>,
}

impl Default for BrushPreset {
    fn default() -> Self {
        BrushPreset {
            name: "Preset".into(),
            brush: Brush::default(),
            alpha: AlphaRef::None,
            tool: None,
            lazy_radius: 0.0,
            keep_material: false,
            channels: None,
        }
    }
}

impl BrushPreset {
    /// Captures the current brush as a complete preset.
    pub fn capture(name: &str, brush: &Brush, alpha: AlphaRef, tool: Tool, lazy_radius: f32) -> BrushPreset {
        let tool = (tool != Tool::Clone).then_some(tool);
        BrushPreset { name: name.into(), brush: *brush, alpha, tool, lazy_radius, keep_material: false, channels: None }
    }

    /// Applies the preset to `brush`. The caller still has to switch the alpha (`alpha`),
    /// the tool (`tool`) and the lazy mouse (`lazy_radius`).
    pub fn apply_to(&self, brush: &mut Brush) {
        let material = brush.material;
        *brush = self.brush;
        if self.keep_material {
            brush.material = material;
        }
        if let Some(ch) = self.channels {
            brush.material.enabled = ch;
        }
    }
}

/// The presets that ship with TexForge.
pub fn builtin_presets() -> Vec<BrushPreset> {
    let base = Brush::default();
    let preset = |name: &str, alpha: &str, tool: Tool, f: &dyn Fn(&mut Brush)| {
        let mut brush = Brush { radius: base.radius, ..base };
        f(&mut brush);
        BrushPreset {
            name: name.into(),
            brush,
            alpha: if alpha.is_empty() { AlphaRef::None } else { AlphaRef::Builtin(alpha.into()) },
            tool: Some(tool),
            lazy_radius: 0.0,
            keep_material: true,
            channels: None,
        }
    };
    let mut out = vec![
        preset("Hard round", "", Tool::Paint, &|b| {
            b.hardness = 1.0;
            b.flow = 1.0;
            b.spacing = 0.1;
            b.pressure_size = true;
        }),
        preset("Soft airbrush", "", Tool::Paint, &|b| {
            b.hardness = 0.0;
            b.flow = 0.15;
            b.spacing = 0.08;
            b.pressure_flow = true;
        }),
        preset("Grunge dirt", "Grunge", Tool::Paint, &|b| {
            b.radius = 90.0;
            b.hardness = 1.0;
            b.flow = 0.5;
            b.spacing = 0.45;
            b.angle_jitter = 1.0;
            b.size_jitter = 0.3;
            b.scatter = 0.3;
            b.flow_jitter = 0.4;
        }),
        preset("Scratches", "Scratches", Tool::Paint, &|b| {
            b.radius = 70.0;
            b.hardness = 1.0;
            b.flow = 1.0;
            b.spacing = 0.6;
            b.angle_jitter = 1.0;
            b.size_jitter = 0.4;
            b.scatter = 0.4;
        }),
        preset("Spatter", "Spatter", Tool::Paint, &|b| {
            b.radius = 60.0;
            b.hardness = 1.0;
            b.flow = 1.0;
            b.spacing = 0.7;
            b.angle_jitter = 1.0;
            b.size_jitter = 0.6;
            b.scatter = 1.2;
        }),
        preset("Chalk", "Grunge", Tool::Paint, &|b| {
            b.radius = 35.0;
            b.hardness = 0.7;
            b.flow = 0.35;
            b.spacing = 0.12;
            b.angle_jitter = 1.0;
            b.flow_jitter = 0.3;
            b.pressure_flow = true;
        }),
        preset("Height bump", "", Tool::Paint, &|b| {
            b.hardness = 0.3;
            b.flow = 0.3;
            b.spacing = 0.1;
            b.pressure_flow = true;
        }),
        preset("Eraser", "", Tool::Erase, &|b| {
            b.hardness = 0.6;
            b.flow = 1.0;
            b.spacing = 0.1;
            b.pressure_size = true;
        }),
    ];
    // Only the bump brush changes which channels are painted: it sculpts height alone.
    if let Some(p) = out.iter_mut().find(|p| p.name == "Height bump") {
        p.channels = Some([false, false, false, true]);
    }
    out
}

/// Where user presets live: a `brushes` folder in the app's storage directory.
pub fn presets_dir() -> Option<PathBuf> {
    eframe::storage_dir("TexForge").map(|d| d.join("brushes"))
}

fn file_name(name: &str) -> String {
    let stem: String = name.chars().map(|c| if c.is_alphanumeric() || c == '-' || c == '_' { c } else { '_' }).collect();
    format!("{}.json", if stem.trim_matches('_').is_empty() { "preset".into() } else { stem })
}

/// Writes `preset` to `dir/<name>.json` (creating the folder). Same name overwrites.
pub fn save_preset(dir: &Path, preset: &BrushPreset) -> Result<PathBuf> {
    std::fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
    let path = dir.join(file_name(&preset.name));
    std::fs::write(&path, serde_json::to_string_pretty(preset)?).with_context(|| format!("writing {}", path.display()))?;
    Ok(path)
}

/// Every readable preset in `dir`, sorted by name. Unreadable files are skipped.
pub fn load_presets(dir: &Path) -> Vec<BrushPreset> {
    let Ok(entries) = std::fs::read_dir(dir) else { return Vec::new() };
    let mut out: Vec<BrushPreset> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|e| e == "json"))
        .filter_map(|p| serde_json::from_str(&std::fs::read_to_string(p).ok()?).ok())
        .collect();
    out.sort_by_key(|p| p.name.to_lowercase());
    out
}

/// Deletes the preset file written for `name`.
pub fn delete_preset(dir: &Path, name: &str) -> Result<()> {
    let path = dir.join(file_name(name));
    std::fs::remove_file(&path).with_context(|| format!("deleting {}", path.display()))
}
