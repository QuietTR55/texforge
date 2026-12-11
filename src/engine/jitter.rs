//! Per-stroke color and material variation (`Brush::color_jitter`, `Brush::material_jitter`).
//!
//! One random offset is drawn when a stroke first paints and applied to every dab of that
//! stroke, so a stroke is uniform in color while two strokes differ. The offsets come from
//! `alpha::Rng`, seeded by `Brush::jitter_seed` and the stroke's serial number, so the same
//! project and seed reproduce the same strokes.

use super::*;
use crate::alpha::Rng;

/// Offsets for one stroke: hue (fraction of a turn), saturation, value, roughness, metallic.
pub type StrokeJitter = [f32; 5];

/// Seed of the random sequence for stroke number `serial` (never 0: xorshift would stick).
fn stroke_seed(seed: u32, serial: u64) -> u64 {
    let x = (((seed as u64) << 32) ^ serial).wrapping_add(0x9E37_79B9_7F4A_7C15).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    (x ^ (x >> 31)) | 1
}

/// Draws the offsets of one stroke. All five values are always drawn, so enabling one kind of
/// jitter doesn't change the others.
pub fn draw_stroke_jitter(brush: &Brush, serial: u64) -> StrokeJitter {
    let mut rng = Rng(stroke_seed(brush.jitter_seed, serial));
    let [h, s, v] = brush.color_jitter;
    let [r, m] = brush.material_jitter;
    [rng.signed() * h * 0.5, rng.signed() * s, rng.signed() * v, rng.signed() * r, rng.signed() * m]
}

/// True when the brush varies color or material at all (zero ranges draw no offsets).
pub fn has_jitter(brush: &Brush) -> bool {
    brush.color_jitter != [0.0; 3] || brush.material_jitter != [0.0; 2]
}

/// Offsets of one dab in a stroke (`Brush::jitter_per_dab`): drawn from the same seed as the
/// stroke, offset by the dab's index, so every dab of every stroke gets its own values.
pub fn draw_dab_jitter(brush: &Brush, serial: u64, index: u64) -> StrokeJitter {
    draw_stroke_jitter(brush, serial.wrapping_add(index.wrapping_mul(0x9E37_79B9_7F4A_7C15)))
}

/// The brush with a stroke's offsets applied to its color, roughness and metallic. A brush
/// with no jitter comes back untouched, so zero jitter changes no output bit.
pub fn jittered(brush: &Brush, d: StrokeJitter) -> Brush {
    if brush.color_jitter == [0.0; 3] && brush.material_jitter == [0.0; 2] {
        return *brush;
    }
    let mut b = *brush;
    let [mut h, mut s, mut v] = rgb_to_hsv(brush.material.color);
    h = (h + d[0]).rem_euclid(1.0);
    s = (s + d[1]).clamp(0.0, 1.0);
    v = (v + d[2]).clamp(0.0, 1.0);
    b.material.color = hsv_to_rgb([h, s, v]);
    b.material.roughness = (brush.material.roughness + d[3]).clamp(0.0, 1.0);
    b.material.metallic = (brush.material.metallic + d[4]).clamp(0.0, 1.0);
    b
}

fn rgb_to_hsv(c: [f32; 3]) -> [f32; 3] {
    let (r, g, b) = (c[0].clamp(0.0, 1.0), c[1].clamp(0.0, 1.0), c[2].clamp(0.0, 1.0));
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let delta = max - min;
    let s = if max > 0.0 { delta / max } else { 0.0 };
    let h = if delta <= 0.0 {
        0.0
    } else if max == r {
        ((g - b) / delta).rem_euclid(6.0) / 6.0
    } else if max == g {
        ((b - r) / delta + 2.0) / 6.0
    } else {
        ((r - g) / delta + 4.0) / 6.0
    };
    [h, s, max]
}

fn hsv_to_rgb(c: [f32; 3]) -> [f32; 3] {
    let [h, s, v] = c;
    let i = (h * 6.0).floor();
    let f = h * 6.0 - i;
    let (p, q, t) = (v * (1.0 - s), v * (1.0 - s * f), v * (1.0 - s * (1.0 - f)));
    match (i as i32).rem_euclid(6) {
        0 => [v, t, p],
        1 => [q, v, p],
        2 => [p, v, t],
        3 => [p, q, v],
        4 => [t, p, v],
        _ => [v, p, q],
    }
}

impl Engine {
    /// Draws the current stroke's offsets on its first paint. Later calls reuse them.
    pub(super) fn ensure_stroke_jitter(&mut self, brush: &Brush) {
        if self.stroke_jit.is_none() {
            self.stroke_jit = Some(draw_stroke_jitter(brush, self.stroke_serial));
        }
    }
}
