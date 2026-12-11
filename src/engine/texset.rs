//! Binds an imported texture set to a fill layer: loads the set's images into the image
//! registry and points the layer's channel sources at them.

use super::*;
use crate::document::{ChannelSource, ImageId, Material, SourceKind};
use anyhow::Context as _;
use crate::texset_import::{ImportPlan, MapRef};

impl Engine {
    /// Loads the images of `plan` and sets `layer`'s fill material and channel sources from
    /// them. The layer is not added to the engine here (the caller does that). Nothing is
    /// changed when an image can't be read.
    pub fn bind_texture_set(&mut self, layer: &mut Layer, plan: &ImportPlan) -> anyhow::Result<()> {
        let mut loaded: Vec<(&MapRef, ImageId)> = Vec::new();
        for m in [&plan.color, &plan.roughness, &plan.metallic, &plan.height, &plan.emissive, &plan.opacity, &plan.normal].into_iter().flatten() {
            let name = m.path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "image".into());
            let bytes = std::fs::read(&m.path).with_context(|| format!("reading {}", m.path.display()))?;
            loaded.push((m, self.import_image_bytes(&name, bytes)?));
        }
        let source = |m: &Option<MapRef>| -> Option<ChannelSource> {
            let m = m.as_ref()?;
            let (_, id) = loaded.iter().find(|(x, _)| *x == m)?;
            Some(ChannelSource { kind: SourceKind::Image, image: Some(*id), channel: m.channel, invert: m.invert, ..Default::default() })
        };
        // Constant fallbacks stay on for the channels the set doesn't carry; height and the
        // extra channels are written only when the set has them.
        layer.fill = Material { enabled: [true, true, true, plan.height.is_some()], enabled_ext: [plan.emissive.is_some(), plan.opacity.is_some()], ..Default::default() };
        let s = &mut layer.sources;
        if let Some(c) = source(&plan.color) {
            s.channels[0] = c;
        }
        if let Some(c) = source(&plan.roughness) {
            s.channels[1] = c;
        }
        if let Some(c) = source(&plan.metallic) {
            s.channels[2] = c;
        }
        if let Some(c) = source(&plan.height) {
            s.channels[3] = c;
        }
        if let Some(c) = source(&plan.emissive) {
            s.ext_channels[0] = c;
        }
        if let Some(c) = source(&plan.opacity) {
            s.ext_channels[1] = c;
        }
        if let Some(c) = source(&plan.normal) {
            s.normal = c;
        }
        Ok(())
    }
}
