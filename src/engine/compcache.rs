//! Prefix cache for compositing during a stroke. While a stroke is active only the painted
//! layer changes, so the accumulator state just below that layer's top-level item (the items
//! `composite` walks, folders as one item) is kept in three textures and reused by the later
//! composites of the same stroke. `cc_plan` builds a signature of everything the prefix reads;
//! any difference rebuilds the cache, so a changed lower layer, bake, ID map or image is
//! never shown stale. The cache is dropped at `begin_stroke` and `end_stroke`.

use super::*;
use std::fmt::Write;

#[derive(Default)]
pub(super) struct CompCache {
    /// Color, rough/metal/height, emissive/opacity and normal of the accumulator before the item.
    tex: Option<[Tex; 4]>,
    /// The signature of the prefix `tex` holds.
    sig: Option<String>,
    /// Off: `composite` never builds or uses the cache.
    disabled: bool,
    builds: u64,
    hits: u64,
}

impl CompCache {
    pub(super) fn clear(&mut self) {
        self.tex = None;
        self.sig = None;
    }
}

impl Engine {
    /// Turns the composite prefix cache on (the default) or off. Turning it off drops it.
    pub fn set_composite_cache(&mut self, on: bool) {
        self.cc.disabled = !on;
        if !on {
            self.cc.clear();
        }
    }

    /// (builds, hits) of the composite prefix cache since the engine was created.
    pub fn composite_cache_stats(&self) -> (u64, u64) {
        (self.cc.builds, self.cc.hits)
    }

    /// Clears the accumulator pair 0 to the bottom of the stack (no emissive, opacity 1).
    pub(super) fn clear_accum(&self, enc: &mut wgpu::CommandEncoder) {
        let _p = begin_pass(
            enc,
            "accum_clear",
            &[
                color_attachment(&self.accum[0][0].view, Some([0.5, 0.5, 0.5, 1.0])),
                color_attachment(&self.accum[0][1].view, Some([0.5, 0.0, 0.5, 1.0])),
                color_attachment(&self.accum[0][2].view, Some([0.0, 0.0, 0.0, 1.0])),
                color_attachment(&self.accum[0][3].view, Some([0.0, 0.0, 0.0, 1.0])),
            ],
            None,
        );
    }

    pub(super) fn cc_drop(&mut self) {
        self.cc.clear();
    }

    /// For a composite during a stroke: the index `k` of the top-level item holding the
    /// painted layer, and the signature of the items below it. None when there is no stroke,
    /// nothing below the item, or a layer below reads a layer that is not below it (an anchor
    /// above the stroke), since that content changes while painting.
    pub(super) fn cc_plan(&self, doc: &Document, items: &[&Layer]) -> Option<(usize, String)> {
        // A mask preview changes one layer's composite without changing its signature.
        if self.cc.disabled || self.maskfx.preview.is_some() {
            return None;
        }
        let stroke = self.stroke.as_ref()?;
        let top_of = |id: LayerId| doc.ancestors(id).last().copied().unwrap_or(id);
        let top = top_of(stroke.layer);
        let k = items.iter().position(|l| l.id == top)?;
        if k == 0 {
            return None;
        }
        let below = &items[..k];
        let in_below = |id: LayerId| {
            let t = top_of(id);
            below.iter().any(|i| i.id == t)
        };
        let prefix: Vec<&Layer> = doc.layers.iter().filter(|l| in_below(l.id)).collect();
        if prefix.iter().any(|l| l.anchor_target().is_some_and(|a| !in_below(a))) {
            return None;
        }
        let mut sig = String::new();
        let _ = write!(
            sig,
            "k{k} top{top} rev{} res{} gen{} bake{:?} ids{:?}/{:?} imgs{:?}",
            self.revision,
            self.res,
            self.materials.bake_gen,
            self.bake_status(),
            self.id_source(),
            self.id_image().map(|(w, h, _)| (w, h)),
            self.images(),
        );
        for l in &prefix {
            sig.push('|');
            sig.push_str(&serde_json::to_string(l).ok()?);
        }
        Some((k, sig))
    }

    /// True (and counted) when the cache holds exactly the prefix `sig` describes.
    pub(super) fn cc_hit(&mut self, sig: &str) -> bool {
        let hit = self.cc.tex.is_some() && self.cc.sig.as_deref() == Some(sig);
        if hit {
            self.cc.hits += 1;
        }
        hit
    }

    /// Copies the cached prefix into accumulator 0.
    pub(super) fn cc_restore(&self, enc: &mut wgpu::CommandEncoder) {
        let Some(tex) = self.cc.tex.as_ref() else { return };
        for (src, dst) in tex.iter().zip(self.accum[0].iter()) {
            copy_tex(enc, src, dst);
        }
    }

    /// Copies accumulator `from` (the prefix just composited) into the cache, allocating the
    /// cache at the current resolution on first use.
    pub(super) fn cc_store(&mut self, enc: &mut wgpu::CommandEncoder, from: usize, sig: String) {
        let res = self.res;
        if self.cc.tex.as_ref().is_none_or(|t| t[0].width != res) {
            let usage = wgpu::TextureUsages::COPY_SRC | wgpu::TextureUsages::COPY_DST;
            self.cc.tex = Some(std::array::from_fn(|i| create_tex(&self.device, "composite_cache", res, res, self.accum[0][i].format, usage)));
        }
        let tex = self.cc.tex.as_ref().expect("cache allocated above");
        for (src, dst) in self.accum[from].iter().zip(tex.iter()) {
            copy_tex(enc, src, dst);
        }
        self.cc.sig = Some(sig);
        self.cc.builds += 1;
    }
}
