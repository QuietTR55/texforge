//! Engine code for export: reading the composited material back with a chosen UV padding.

use super::Engine;
use half::f16;
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;

/// How far the colors of the UV islands are extended into the empty space around them.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Padding {
    /// Extend by this many pixels (0 = none, the background stays empty).
    Pixels(u32),
    /// Fill all of the empty space with the nearest island texel.
    Infinite,
}

impl Padding {
    /// What the engine itself bakes into the composited material (`DILATE_RADIUS`).
    pub const ENGINE: Padding = Padding::Pixels(super::DILATE_RADIUS as u32);

    /// Menu text for the padding choice. The default is marked from `ENGINE`, so the label
    /// follows `DILATE_RADIUS` when it changes.
    pub fn label(self) -> String {
        match self {
            Padding::Pixels(0) => "None".into(),
            p if p == Padding::ENGINE => format!("{} px (default)", super::DILATE_RADIUS),
            Padding::Pixels(n) => format!("{n} px"),
            Padding::Infinite => "Infinite".into(),
        }
    }
}

impl Default for Padding {
    fn default() -> Self {
        Padding::ENGINE
    }
}

impl Engine {
    /// Per texel: is it covered by a UV island?
    pub fn coverage_mask(&self) -> Vec<bool> {
        let raw = self.read_texture(&self.bake0);
        let n = (self.res * self.res) as usize;
        (0..n).map(|i| f16::from_le_bytes([raw[i * 8 + 6], raw[i * 8 + 7]]).to_f32() > 0.5).collect()
    }

    /// Like `read_material`, but the islands are extended by `padding` instead of the fixed
    /// engine radius. Texels beyond the padding are all zero.
    pub fn read_material_padded(&self, padding: Padding) -> (Vec<f16>, Vec<f16>) {
        let (m0, m1) = self.read_material();
        if padding == Padding::ENGINE {
            return (m0, m1);
        }
        (self.pad_texels(&m0, padding, [f16::ZERO; 4]), self.pad_texels(&m1, padding, [f16::ZERO; 4]))
    }

    /// The composited normal (`read_material_normal`) as rgba f16 per texel (x, y, 0, 0), padded
    /// by `padding`. Texels with no normal content are zero, which leaves the base normal alone.
    pub fn read_material_normal_padded(&self, padding: Padding) -> Vec<f16> {
        let m: Vec<f16> = self.read_material_normal().chunks(2).flat_map(|c| [c[0], c[1], f16::ZERO, f16::ZERO]).collect();
        if padding == Padding::ENGINE {
            return m;
        }
        self.pad_texels(&m, padding, [f16::ZERO; 4])
    }

    /// Like `read_material_ext`, padded by `padding` (see `read_material_padded`). Texels no
    /// island reaches are fully opaque with no emission, like an unpainted surface.
    pub fn read_material_ext_padded(&self, padding: Padding) -> Vec<f16> {
        let m = self.read_material_ext();
        if padding == Padding::ENGINE {
            return m;
        }
        self.pad_texels(&m, padding, [f16::ZERO, f16::ZERO, f16::ZERO, f16::ONE])
    }

    /// Extends the covered texels of a 4-channel f16 texture by `padding`. Texels out of reach
    /// get `unreached`.
    fn pad_texels(&self, m: &[f16], padding: Padding, unreached: [f16; 4]) -> Vec<f16> {
        let n = self.res as usize;
        let radius = match padding {
            Padding::Pixels(p) => p,
            Padding::Infinite => u32::MAX,
        };
        let src = nearest_source(&self.coverage_mask(), n, radius);
        let mut out: Vec<f16> = unreached.iter().copied().cycle().take(m.len()).collect();
        for (i, &s) in src.iter().enumerate() {
            if s != u32::MAX {
                let s = s as usize;
                out[i * 4..i * 4 + 4].copy_from_slice(&m[s * 4..s * 4 + 4]);
            }
        }
        out
    }
}

/// For every texel, the index of the nearest covered texel within `radius` steps (8-connected
/// breadth-first search; covered texels map to themselves), or `u32::MAX` when none is in reach.
fn nearest_source(coverage: &[bool], n: usize, radius: u32) -> Vec<u32> {
    let mut src = vec![u32::MAX; n * n];
    let mut dist = vec![0u32; n * n];
    let mut queue = VecDeque::new();
    for i in 0..n * n {
        if coverage[i] {
            src[i] = i as u32;
            queue.push_back(i as u32);
        }
    }
    while let Some(i) = queue.pop_front() {
        let i = i as usize;
        if dist[i] >= radius {
            continue;
        }
        let (x, y) = ((i % n) as i32, (i / n) as i32);
        for (dx, dy) in [(-1, 0), (1, 0), (0, -1), (0, 1), (-1, -1), (1, -1), (-1, 1), (1, 1)] {
            let (nx, ny) = (x + dx, y + dy);
            if nx < 0 || ny < 0 || nx >= n as i32 || ny >= n as i32 {
                continue;
            }
            let j = ny as usize * n + nx as usize;
            if src[j] == u32::MAX {
                src[j] = src[i];
                dist[j] = dist[i] + 1;
                queue.push_back(j as u32);
            }
        }
    }
    src
}
