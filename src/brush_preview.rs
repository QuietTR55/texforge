//! Stroke previews for the brush panel. A `BrushPreview` owns one small offscreen `Engine` on
//! the shared device (like `thumbs.rs`): it paints an S-shaped stroke with a brush onto a flat
//! quad in the 2D UV view and reads back the composited base color. The engine is separate from
//! the painting engine, so it never touches its history or views.

use crate::alpha::{BrushAlpha, Rng};
use crate::document::{Brush, Document, LayerKind, PaintTarget, Tool};
use crate::engine::{Dab, Engine};
use crate::engine::UvView;
use crate::mesh::{Mesh, Vertex};
use anyhow::{Context, Result};

/// Edge length of a preview in pixels.
pub const PREVIEW_SIZE: u32 = 256;

pub struct BrushPreview {
    engine: Engine,
}

/// A flat quad covering UV 0..1, facing +Z.
fn quad() -> Mesh {
    let corner = |x: f32, y: f32| Vertex {
        pos: [x * 2.0 - 1.0, y * 2.0 - 1.0, 0.0],
        normal: [0.0, 0.0, 1.0],
        uv: [x, y],
        tangent: [1.0, 0.0, 0.0, 1.0],
        ..Default::default()
    };
    Mesh::new("Preview quad", vec![corner(0.0, 0.0), corner(1.0, 0.0), corner(1.0, 1.0), corner(0.0, 1.0)], vec![0, 1, 2, 0, 2, 3])
}

/// Points of the S-shaped stroke, in preview pixels.
fn s_curve() -> Vec<[f32; 2]> {
    let n = 400;
    let p = PREVIEW_SIZE as f32;
    (0..=n)
        .map(|i| {
            let t = i as f32 / n as f32;
            [p * 0.12 + p * 0.76 * t, p * 0.5 + p * 0.22 * (t * std::f32::consts::TAU).sin()]
        })
        .collect()
}

/// Dabs along the S curve, spaced by the brush's own spacing and jitter (`Brush::make_dab`).
fn stroke_dabs(brush: &Brush) -> Vec<Dab> {
    let path = s_curve();
    let mut rng = Rng((0x5EED_0000 ^ brush.jitter_seed as u64) | 1);
    let mut dabs = Vec::new();
    let mut next = 0.0f32; // arc length of the next dab
    let mut walked = 0.0f32;
    for w in path.windows(2) {
        let (a, b) = (w[0], w[1]);
        let seg = ((b[0] - a[0]).powi(2) + (b[1] - a[1]).powi(2)).sqrt();
        let dir = [(b[0] - a[0]) / seg.max(1e-6), (b[1] - a[1]) / seg.max(1e-6)];
        while next <= walked + seg {
            let t = (next - walked) / seg.max(1e-6);
            let pos = [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t];
            let (dab, gap) = brush.make_dab(&mut rng, pos, brush.radius, dir, 1.0);
            dabs.push(dab);
            next += gap;
        }
        walked += seg;
    }
    dabs
}

impl BrushPreview {
    pub fn new(device: crate::wgpu::Device, queue: crate::wgpu::Queue) -> BrushPreview {
        BrushPreview { engine: Engine::new(device, queue, quad(), PREVIEW_SIZE) }
    }

    /// Paints the S stroke with `brush` (and its alpha stamp) and returns the composited base
    /// color as RGBA8. Pixels the stroke never reached have alpha 0. Each call starts clean, so
    /// the result depends only on the arguments.
    pub fn render(&mut self, brush: &Brush, alpha: Option<&BrushAlpha>) -> Result<image::RgbaImage> {
        self.engine.clear_all_layers();
        let mut doc = Document::default();
        let layer = doc.new_layer(LayerKind::Paint);
        let id = layer.id;
        self.engine.add_layer(&layer);
        doc.layers.push(layer);
        doc.selected = Some(id);
        self.engine.set_brush_alpha(alpha);
        let view = UvView { offset: [0.0, 0.0], scale: PREVIEW_SIZE as f32, width: PREVIEW_SIZE, height: PREVIEW_SIZE };
        let dabs = stroke_dabs(brush);
        if !self.engine.begin_stroke_uv(id, PaintTarget::Content, &view) {
            self.engine.clear_all_layers();
            anyhow::bail!("the preview stroke could not start");
        }
        self.engine.stroke_dabs(&dabs, brush, Tool::Paint);
        self.engine.end_stroke();
        self.engine.composite(&doc);
        // The composited material is opaque everywhere, so coverage comes from the painted layer.
        let (base, _) = self.engine.read_material();
        let coverage = self.engine.read_layer(id).context("preview layer")?.a;
        self.engine.set_brush_alpha(None);
        self.engine.clear_all_layers();
        let px = base.chunks(4).zip(coverage.chunks(4)).flat_map(|(c, a)| {
            let v = |x: half::f16| (x.to_f32().clamp(0.0, 1.0) * 255.0).round() as u8;
            [v(c[0]), v(c[1]), v(c[2]), a[3]]
        });
        image::RgbaImage::from_raw(PREVIEW_SIZE, PREVIEW_SIZE, px.collect()).context("preview size")
    }
}
