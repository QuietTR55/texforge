//! Application preferences (Edit → Preferences…). Plain serde data, stored by the editor under
//! one eframe storage key. Missing fields take their defaults, so `{}` is a valid file.

use crate::document::Brush;
use crate::export::Preset;
use crate::palette::{Palette, Rgb8, RECENT_CAP};
use serde::{Deserialize, Serialize};

/// Texture sizes offered for new projects.
pub const RESOLUTIONS: [u32; 4] = [512, 1024, 2048, 4096];

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum ThemeChoice {
    /// Follows the operating system, as egui does by default.
    #[default]
    System,
    Dark,
    Light,
}

/// Export presets selectable as the default (mirrors `export::Preset`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum ExportChoice {
    #[default]
    AllMaps,
    Unreal,
    Unity,
    Godot,
    Gltf,
}

impl ExportChoice {
    pub const ALL: [ExportChoice; 5] = [ExportChoice::AllMaps, ExportChoice::Unreal, ExportChoice::Unity, ExportChoice::Godot, ExportChoice::Gltf];

    pub fn preset(self) -> Preset {
        match self {
            ExportChoice::AllMaps => Preset::AllMaps,
            ExportChoice::Unreal => Preset::Unreal,
            ExportChoice::Unity => Preset::Unity,
            ExportChoice::Godot => Preset::Godot,
            ExportChoice::Gltf => Preset::Gltf,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AppPrefs {
    /// Zoom factor of the whole interface (0.75 to 2.0).
    pub ui_scale: f32,
    pub theme: ThemeChoice,
    /// Minutes between autosaves of unsaved work; 0 turns autosave off.
    pub autosave_minutes: u32,
    /// How many recently opened projects the menu keeps.
    pub recent_count: usize,
    /// Export preset a new project starts with.
    pub default_export: ExportChoice,
    /// Texture size of a new project, one of `RESOLUTIONS`.
    pub default_resolution: u32,
    /// Pen pressure defaults for new projects (see `Brush`).
    pub pen_size: bool,
    pub pen_flow: bool,
    pub pen_min: f32,
    pub pen_curve: f32,
    /// Base colors painted with lately, most recent first (see `palette::push_recent`).
    pub recent_colors: Vec<Rgb8>,
    /// User palettes. The built-in PBR reference palette is not stored here.
    pub palettes: Vec<Palette>,
}

impl Default for AppPrefs {
    fn default() -> Self {
        let b = Brush::default();
        AppPrefs {
            ui_scale: 1.0,
            theme: ThemeChoice::System,
            autosave_minutes: 3,
            recent_count: 8,
            default_export: ExportChoice::AllMaps,
            default_resolution: 2048,
            pen_size: b.pressure_size,
            pen_flow: b.pressure_flow,
            pen_min: b.pressure_min,
            pen_curve: b.pressure_curve,
            recent_colors: Vec::new(),
            palettes: Vec::new(),
        }
    }
}

impl AppPrefs {
    /// Clamps values loaded from storage into the ranges the editor supports.
    pub fn sanitized(mut self) -> Self {
        self.ui_scale = if self.ui_scale.is_finite() { self.ui_scale.clamp(0.75, 2.0) } else { 1.0 };
        self.autosave_minutes = self.autosave_minutes.min(240);
        self.recent_count = self.recent_count.clamp(1, 20);
        self.default_resolution = *RESOLUTIONS.iter().min_by_key(|r| r.abs_diff(self.default_resolution)).unwrap_or(&2048);
        self.pen_min = if self.pen_min.is_finite() { self.pen_min.clamp(0.0, 1.0) } else { 0.1 };
        self.pen_curve = if self.pen_curve.is_finite() { self.pen_curve.clamp(0.3, 3.0) } else { 1.0 };
        self.recent_colors.truncate(RECENT_CAP);
        self
    }

    /// Copies the pen pressure defaults into a brush.
    pub fn apply_pen_defaults(&self, brush: &mut Brush) {
        brush.pressure_size = self.pen_size;
        brush.pressure_flow = self.pen_flow;
        brush.pressure_min = self.pen_min;
        brush.pressure_curve = self.pen_curve;
    }
}
