//! Which anchor sources an `Anchor` mask generator may read. The engine binds one anchor
//! texture per layer (the height or the color), so every `Anchor` generator of a layer must
//! read the same kind as the first one (`engine/bake.rs` `anchor_reads_height`). These are the
//! pure rules the mask editor uses to hide conflicting sources and to explain them.

use crate::document::{AnchorSource, Layer};

/// Where an `Anchor` generator sits: the layer's primary generator or a mask-stack entry.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AnchorSlot {
    Primary,
    Stack(usize),
}

/// Where an `Anchor` generator sits and which generator leads its layer's anchor kind.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AnchorCtx {
    pub slot: AnchorSlot,
    pub lead: Option<(AnchorSlot, AnchorSource)>,
}

/// The first `Anchor` generator of `layer` that names its anchor layer (primary, then the
/// stack, the same order the engine uses), with the source it reads. None when the layer has
/// no anchor layer.
pub fn leading_anchor(layer: &Layer) -> Option<(AnchorSlot, AnchorSource)> {
    use crate::document::MaskGenerator;
    let target = layer.anchor_target()?;
    let primary = std::iter::once((AnchorSlot::Primary, &layer.generator, &layer.world));
    let stack = layer.mask_stack.iter().enumerate().map(|(i, e)| (AnchorSlot::Stack(i), &e.generator, &e.world));
    primary
        .chain(stack)
        .find(|(_, g, w)| g.mode == MaskGenerator::Anchor && w.anchor_layer == Some(target))
        .map(|(slot, _, w)| (slot, w.anchor_source))
}

/// Whether a source reads the height channel (as opposed to the color's alpha or luminance).
fn is_height(s: AnchorSource) -> bool {
    s == AnchorSource::Height
}

/// The sources an `Anchor` entry in `slot` may pick. The leading entry (or no leader at all)
/// offers every source; other entries only the kind the leader reads.
pub fn allowed_anchor_sources(lead: Option<(AnchorSlot, AnchorSource)>, slot: AnchorSlot) -> Vec<AnchorSource> {
    match lead {
        Some((lead_slot, lead_src)) if lead_slot != slot => {
            AnchorSource::ALL.into_iter().filter(|s| is_height(*s) == is_height(lead_src)).collect()
        }
        _ => AnchorSource::ALL.to_vec(),
    }
}

/// Warning for an `Anchor` entry in `slot` reading `own`, when the leader reads the other kind.
pub fn anchor_mismatch(lead: Option<(AnchorSlot, AnchorSource)>, slot: AnchorSlot, own: AnchorSource) -> Option<String> {
    let (lead_slot, lead_src) = lead?;
    if lead_slot == slot || is_height(lead_src) == is_height(own) {
        return None;
    }
    let kind = if is_height(lead_src) { "height" } else { "alpha or luminance" };
    Some(format!("reads nothing: the first Anchor reads {kind}"))
}
