//! Textured brush materials: a brush whose `sources` are images or patterns paints those
//! values instead of its flat `material`.
//!
//! The sources are resolved with the same pass fill layers use (`materials::record_resolve`)
//! into three textures shaped like a paint layer's content. They are re-resolved only when
//! the brush material or sources, the image registry, the mesh or the resolution change
//! (`sources_stamp`). The apply pass reads them through `brush_mat_views` when a stroke or
//! polygon fill runs with a textured brush (`brush_material_prepare` sets that up).

use super::*;

#[derive(Default)]
pub struct BrushMatState {
    /// A, B and H textures of the resolved brush material, at the layer resolution.
    tex: Option<[Tex; 3]>,
    /// `sources_stamp` the textures were resolved with.
    stamp: Option<u64>,
    /// Whether the current stroke / fill reads the textures (false = flat brush).
    active: bool,
    /// How many times the brush material was resolved (for tests).
    resolves: u64,
}

impl Engine {
    /// How many times the textured brush material has been resolved so far.
    pub fn brush_material_resolves(&self) -> u64 {
        self.brushmat.resolves
    }

    /// Makes the brush material ready for the apply pass. Returns true when the brush has
    /// image or procedural sources, in which case the apply pass reads the resolved textures.
    /// Missing images resolve to their constants.
    pub(super) fn brush_material_prepare(&mut self, brush: &Brush) -> bool {
        if !brush.sources.is_textured() {
            self.brushmat.active = false;
            return false;
        }
        let stamp = self.sources_stamp(&brush.material, &brush.sources);
        if self.brushmat.stamp != Some(stamp) || self.brushmat.tex.is_none() {
            self.ensure_resolve_gpu();
            let res = self.res;
            let out = match self.brushmat.tex.take().filter(|t| t[0].width == res) {
                Some(t) => t,
                None => [
                    create_tex(&self.device, "brush_a", res, res, FMT_A, LAYER_USAGE),
                    create_tex(&self.device, "brush_b", res, res, FMT_B, LAYER_USAGE),
                    create_tex(&self.device, "brush_h", res, res, FMT_H, LAYER_USAGE),
                ],
            };
            let mut enc = self.device.create_command_encoder(&Default::default());
            self.record_resolve(&mut enc, &brush.material, &brush.sources, [&out[0], &out[1], &out[2]]);
            self.queue.submit([enc.finish()]);
            self.brushmat.tex = Some(out);
            self.brushmat.stamp = Some(stamp);
            self.brushmat.resolves += 1;
        }
        self.brushmat.active = true;
        true
    }

    /// The A, B and H views the apply pass binds for the brush material: the resolved
    /// textures while a textured brush is active, otherwise a placeholder the shader never reads.
    pub(super) fn brush_mat_views(&self) -> [&wgpu::TextureView; 3] {
        match (&self.brushmat.tex, self.brushmat.active) {
            (Some(t), true) => [&t[0].view, &t[1].view, &t[2].view],
            _ => [&self.dummy[0].view; 3],
        }
    }
}
