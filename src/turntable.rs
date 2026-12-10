//! Turntable renders: the camera and environment for each frame, and frame file names. The
//! pixels come from `Engine::render_viewport_image`; this module is plain CPU code.

use crate::camera::OrbitCamera;
use crate::engine::ViewSettings;
use std::f32::consts::TAU;

/// Camera for frame `frame` of `frames`: the base view orbited by `frame / frames` of a turn.
/// Frame 0 is the base view itself.
pub fn turntable_camera(base: &OrbitCamera, frame: u32, frames: u32) -> OrbitCamera {
    OrbitCamera { yaw: base.yaw + TAU * frame as f32 / frames.max(1) as f32, ..*base }
}

/// Display settings for frame `frame`. With `rotate_env`, the environment turns with the
/// same fraction of a turn, so the lighting moves relative to the mesh as well.
pub fn turntable_settings(base: &ViewSettings, frame: u32, frames: u32, rotate_env: bool) -> ViewSettings {
    let mut s = *base;
    if rotate_env {
        s.env_rotation += TAU * frame as f32 / frames.max(1) as f32;
    }
    s
}

/// `turntable_0001.png`, `turntable_0002.png`, ...
pub fn frame_file_name(frame: u32) -> String {
    format!("turntable_{:04}.png", frame + 1)
}
