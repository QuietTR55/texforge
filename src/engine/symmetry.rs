//! Symmetry parameters for the dab pass. The per-texel work (mirror images, radial copies,
//! UV mirror and wrap) is in `fs_dab` (`dab.wgsl`); this packs the brush settings into
//! `PaintUniform`. Mirror planes and the radial axis pass through `Brush::symmetry_center`.

use crate::document::Brush;

/// `params.z` of `PaintUniform`: mirror axis bits (1 = X, 2 = Y, 4 = Z). Off in the 2D view.
pub(super) fn mirror_bits(brush: &Brush, uv_mode: bool) -> f32 {
    if uv_mode {
        0.0
    } else {
        brush.symmetry_bits() as f32
    }
}

/// `sym` of `PaintUniform`. In 3D: center and radial copies, then the radial axis. In the 2D
/// view: the UV mirror flags and the wrap flag (the copies stay 1).
pub(super) fn sym_uniform(brush: &Brush, uv_mode: bool) -> [[f32; 4]; 2] {
    if uv_mode {
        let [mu, mv] = brush.uv_mirror;
        [
            [0.0, 0.0, 0.0, 1.0],
            [0.0, mu as u32 as f32, mv as u32 as f32, brush.uv_wrap as u32 as f32],
        ]
    } else {
        let c = brush.symmetry_center;
        [
            [c[0], c[1], c[2], brush.radial_copies() as f32],
            [brush.radial_axis.min(2) as f32, 0.0, 0.0, 0.0],
        ]
    }
}
