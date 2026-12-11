//! Display settings that persist across restarts: environment, lighting, background, tone
//! mapping, shadows, SSAO and the ground plane. Plain serde data; the editor converts it to
//! and from `ViewSettings` and stores it in eframe's storage.

use crate::engine::{BackgroundMode, EnvPreset, ToneMap, ViewSettings};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// Missing fields take their defaults, so older or hand-edited storage still loads.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct DisplayPrefs {
    pub env: EnvPreset,
    /// The HDRI file behind `EnvPreset::Custom`, reloaded at startup.
    pub hdri_path: Option<PathBuf>,
    pub env_rotation: f32,
    pub exposure: f32,
    pub env_intensity: f32,
    pub background: BackgroundMode,
    pub bg_color: [f32; 3],
    pub bg_blur: f32,
    pub bg_opacity: f32,
    pub tone_map: ToneMap,
    pub shadows: bool,
    pub shadow_strength: f32,
    pub shadow_softness: f32,
    pub light_auto: bool,
    pub light_yaw: f32,
    pub light_pitch: f32,
    pub ssao: bool,
    pub ssao_radius: f32,
    pub ssao_strength: f32,
    pub ground: bool,
    pub ground_shadow_opacity: f32,
    pub ground_grid: bool,
    pub bloom: bool,
    pub bloom_threshold: f32,
    pub bloom_intensity: f32,
    pub bloom_radius: f32,
    pub vignette: f32,
    pub vignette_softness: f32,
    pub grade_contrast: f32,
    pub grade_saturation: f32,
    pub grade_temperature: f32,
    pub grade_tint: f32,
    pub emissive_intensity: f32,
}

impl Default for DisplayPrefs {
    fn default() -> Self {
        Self::from_view(&ViewSettings::default(), None)
    }
}

impl DisplayPrefs {
    /// Captures the persisted fields of `v`; `hdri_path` is the file behind the custom environment.
    pub fn from_view(v: &ViewSettings, hdri_path: Option<PathBuf>) -> Self {
        DisplayPrefs {
            env: v.env,
            hdri_path,
            env_rotation: v.env_rotation,
            exposure: v.exposure,
            env_intensity: v.env_intensity,
            background: v.background,
            bg_color: v.bg_color,
            bg_blur: v.bg_blur,
            bg_opacity: v.bg_opacity,
            tone_map: v.tone_map,
            shadows: v.shadows,
            shadow_strength: v.shadow_strength,
            shadow_softness: v.shadow_softness,
            light_auto: v.light_auto,
            light_yaw: v.light_yaw,
            light_pitch: v.light_pitch,
            ssao: v.ssao,
            ssao_radius: v.ssao_radius,
            ssao_strength: v.ssao_strength,
            ground: v.ground,
            ground_shadow_opacity: v.ground_shadow_opacity,
            ground_grid: v.ground_grid,
            bloom: v.bloom,
            bloom_threshold: v.bloom_threshold,
            bloom_intensity: v.bloom_intensity,
            bloom_radius: v.bloom_radius,
            vignette: v.vignette,
            vignette_softness: v.vignette_softness,
            grade_contrast: v.grade_contrast,
            grade_saturation: v.grade_saturation,
            grade_temperature: v.grade_temperature,
            grade_tint: v.grade_tint,
            emissive_intensity: v.emissive_intensity,
        }
    }

    /// The view settings these preferences describe (everything else at its default). The
    /// caller decides whether `EnvPreset::Custom` can be used, since it needs the loaded image.
    pub fn to_view(&self) -> ViewSettings {
        ViewSettings {
            env: self.env,
            env_rotation: self.env_rotation,
            exposure: self.exposure,
            env_intensity: self.env_intensity,
            background: self.background,
            bg_color: self.bg_color,
            bg_blur: self.bg_blur,
            bg_opacity: self.bg_opacity,
            tone_map: self.tone_map,
            shadows: self.shadows,
            shadow_strength: self.shadow_strength,
            shadow_softness: self.shadow_softness,
            light_auto: self.light_auto,
            light_yaw: self.light_yaw,
            light_pitch: self.light_pitch,
            ssao: self.ssao,
            ssao_radius: self.ssao_radius,
            ssao_strength: self.ssao_strength,
            ground: self.ground,
            ground_shadow_opacity: self.ground_shadow_opacity,
            ground_grid: self.ground_grid,
            bloom: self.bloom,
            bloom_threshold: self.bloom_threshold,
            bloom_intensity: self.bloom_intensity,
            bloom_radius: self.bloom_radius,
            vignette: self.vignette,
            vignette_softness: self.vignette_softness,
            grade_contrast: self.grade_contrast,
            grade_saturation: self.grade_saturation,
            grade_temperature: self.grade_temperature,
            grade_tint: self.grade_tint,
            emissive_intensity: self.emissive_intensity,
            ..ViewSettings::default()
        }
    }
}
