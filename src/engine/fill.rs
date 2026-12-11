//! Polygon fill: paints a chosen set of mesh faces with the brush material in one undoable
//! step, plus the viewport overlay that previews the faces a click would fill.
//!
//! The faces are rasterized in UV space into the stroke mask, which then goes through the
//! same apply pass as a brush stroke (so it respects the paint channels, opacity, erase and
//! mask targets). It needs no camera, so it also works before the first viewport render.

use super::*;

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct HighlightUniform {
    view_proj: [[f32; 4]; 4],
    color: [f32; 4],
}

struct FillPipes {
    fill: wgpu::RenderPipeline,
    highlight: wgpu::RenderPipeline,
    highlight_layout: wgpu::BindGroupLayout,
    highlight_buf: wgpu::Buffer,
}

struct Highlight {
    ibuf: wgpu::Buffer,
    count: u32,
}

/// Fill-tool GPU state, created on first use.
#[derive(Default)]
pub(super) struct FillState {
    pipes: Option<FillPipes>,
    highlight: Option<Highlight>,
}

impl Engine {
    fn ensure_fill_pipes(&mut self) {
        if self.fill.pipes.is_some() {
            return;
        }
        let device = &self.device;
        let module = shader(device, "fill", include_str!("../shaders/fill.wgsl"));
        let l_empty = layout(device, &self.layouts.empty);
        let highlight_layout = bgl(device, "highlight", &[Bind::Uniform]);
        let l_hl = layout(device, &highlight_layout);
        let fill = make_pipeline(device, PipeDesc {
            label: "fill",
            layout: &l_empty,
            module: &module,
            vs: "vs_fill",
            fs: "fs_fill",
            mesh: true,
            targets: &[target(FMT_STROKE)],
            depth: None,
        });
        let highlight = make_pipeline(device, PipeDesc {
            label: "highlight",
            layout: &l_hl,
            module: &module,
            vs: "vs_highlight",
            fs: "fs_highlight",
            mesh: true,
            targets: &[Some(wgpu::ColorTargetState {
                format: FMT_VIEWPORT,
                blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                write_mask: wgpu::ColorWrites::ALL,
            })],
            depth: Some(wgpu::DepthStencilState {
                format: FMT_DEPTH,
                depth_write_enabled: Some(false),
                depth_compare: Some(wgpu::CompareFunction::LessEqual),
                stencil: Default::default(),
                bias: Default::default(),
            }),
        });
        let highlight_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("highlight"),
            size: std::mem::size_of::<HighlightUniform>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        self.fill.pipes = Some(FillPipes { fill, highlight, highlight_layout, highlight_buf });
    }

    /// Index buffer holding only the given faces of the mesh (out-of-range faces skipped).
    fn face_index_buffer(&self, faces: &[u32]) -> (wgpu::Buffer, u32) {
        let mut idx: Vec<u32> = Vec::with_capacity(faces.len() * 3);
        for &f in faces {
            let f = f as usize * 3;
            if let Some(t) = self.mesh.indices.get(f..f + 3) {
                idx.extend_from_slice(t);
            }
        }
        let buf = self.device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("fill_faces"),
            contents: bytemuck::cast_slice(&idx),
            usage: wgpu::BufferUsages::INDEX,
        });
        (buf, idx.len() as u32)
    }

    /// Fills `faces` of the mesh on layer `id` with the brush material, as one undo step.
    /// `target` picks the layer content or its mask; `erase` clears instead of fills (black
    /// on a mask). Honors the brush opacity and enabled channels. Returns false when nothing
    /// was done (unknown or locked layer, no faces, or a stroke in progress).
    pub fn fill_faces(&mut self, id: LayerId, target: PaintTarget, faces: &[u32], brush: &Brush, erase: bool) -> bool {
        // Fill and adjustment layers have only a mask (their content textures are 1x1).
        let content_ok = self.layers.get(&id).is_some_and(|l| target == PaintTarget::Mask || l.a.width == self.res);
        if self.stroke.is_some() || faces.is_empty() || !content_ok || self.is_locked(id) {
            return false;
        }
        self.ensure_fill_pipes();
        let faces = self.geo_allowed_faces(faces);
        let faces = faces.as_slice();
        let (ibuf, index_count) = self.face_index_buffer(faces);
        if index_count == 0 {
            return false;
        }
        let textured = self.brush_material_prepare(brush);
        let layer = &self.layers[&id];
        let mut enc = self.device.create_command_encoder(&Default::default());
        let textures = self.snapshot_textures(&mut enc, layer, target);
        {
            let mut pass = begin_pass(&mut enc, "fill_mask", &[color_attachment(&self.stroke_mask.view, Some([0.0; 4]))], None);
            pass.set_pipeline(&self.fill.pipes.as_ref().unwrap().fill);
            pass.set_vertex_buffer(0, self.mesh_gpu.vbuf.slice(..));
            pass.set_index_buffer(ibuf.slice(..), wgpu::IndexFormat::Uint32);
            pass.draw_indexed(0..index_count, 0, 0..1);
        }

        let m = &brush.material;
        let en = |b: bool| if b { 1.0 } else { 0.0 };
        let bm = self.brush_mat_views();
        let bu = BrushUniform {
            color: [m.color[0], m.color[1], m.color[2], brush.opacity],
            values: [m.roughness, m.metallic, m.height, 0.0],
            channels: [en(m.enabled[0]), en(m.enabled[1]), en(m.enabled[2]), en(m.enabled[3])],
            mode: [en(erase), en(textured), 0.0, 0.0],
            emissive: [m.emissive[0], m.emissive[1], m.emissive[2], en(m.enabled_ext[0])],
            opacity: [m.opacity, en(m.enabled_ext[1]), 0.0, 0.0],
            normal: self.brush_normal_uniform(brush),
        };
        self.queue.write_buffer(&self.brush_buf, 0, bytemuck::bytes_of(&bu));
        match target {
            PaintTarget::Content => {
                let bg = bind_group(&self.device, &self.layouts.apply, &[
                    Res::Buf(&self.brush_buf),
                    Res::View(&self.stroke_mask.view),
                    Res::View(&textures[0].view),
                    Res::View(&textures[1].view),
                    Res::View(&textures[2].view),
                    Res::View(bm[0]),
                    Res::View(bm[1]),
                    Res::View(bm[2]),
                    Res::View(&textures[3].view),
                    Res::View(&textures[4].view),
                    Res::View(bm[3]),
                    Res::View(bm[4]),
                    Res::View(&textures[5].view),
                    Res::View(bm[5]),
                ]);
                let mut pass = begin_pass(
                    &mut enc,
                    "fill_apply_content",
                    &[
                        color_attachment(&layer.a.view, None),
                        color_attachment(&layer.b.view, None),
                        color_attachment(&layer.h.view, None),
                        color_attachment(&layer.e.view, None),
                        color_attachment(&layer.o.view, None),
                    ],
                    None,
                );
                pass.set_pipeline(&self.pipes.apply_content);
                pass.set_bind_group(0, &bg, &[]);
                pass.draw(0..3, 0..1);
                drop(pass);
                let mut pass = begin_pass(&mut enc, "fill_apply_normal", &[color_attachment(&layer.n.view, None)], None);
                pass.set_pipeline(&self.pipes.apply_normal);
                pass.set_bind_group(0, &bg, &[]);
                pass.draw(0..3, 0..1);
            }
            PaintTarget::Mask => {
                let bg = bind_group(&self.device, &self.layouts.apply, &[
                    Res::Buf(&self.brush_buf),
                    Res::View(&self.stroke_mask.view),
                    Res::View(&textures[0].view),
                    Res::View(&self.dummy[0].view),
                    Res::View(&self.dummy[0].view),
                    Res::View(bm[0]),
                    Res::View(bm[1]),
                    Res::View(bm[2]),
                    Res::View(&self.dummy[3].view),
                    Res::View(&self.dummy[4].view),
                    Res::View(bm[3]),
                    Res::View(bm[4]),
                    Res::View(&self.dummy[5].view),
                    Res::View(bm[5]),
                ]);
                let mut pass = begin_pass(&mut enc, "fill_apply_mask", &[color_attachment(&layer.mask.view, None)], None);
                pass.set_pipeline(&self.pipes.apply_mask);
                pass.set_bind_group(0, &bg, &[]);
                pass.draw(0..3, 0..1);
            }
        }
        self.queue.submit([enc.finish()]);
        let label = if erase { "Polygon erase" } else { "Polygon fill" };
        self.push_undo(UndoEntry::Pixels(Snapshot { layer: id, target, textures }), label);
        self.composite_dirty = true;
        true
    }

    /// Sets the faces that `draw_highlight` tints in the viewport (None or empty clears).
    pub fn set_highlight(&mut self, faces: Option<&[u32]>) {
        self.fill.highlight = match faces {
            Some(f) if !f.is_empty() => {
                let (ibuf, count) = self.face_index_buffer(f);
                (count > 0).then_some(Highlight { ibuf, count })
            }
            _ => None,
        };
    }

    pub fn has_highlight(&self) -> bool {
        self.fill.highlight.is_some()
    }

    /// Tints the highlighted faces (linear RGBA, alpha-blended) on the viewport texture of
    /// the last `render_viewport` call, behind anything in front of them. Call it after
    /// `render_viewport`, every frame, since that call redraws the viewport from scratch.
    pub fn draw_highlight(&mut self, color: [f32; 4]) {
        if self.fill.highlight.is_none() {
            return;
        }
        self.ensure_fill_pipes();
        let (Some(view), Some(vp_color), Some(vp_depth), Some(hl), Some(pipes)) =
            (self.paint_view, &self.vp_color, &self.vp_depth, &self.fill.highlight, &self.fill.pipes)
        else {
            return;
        };
        let u = HighlightUniform { view_proj: view.view_proj.to_cols_array_2d(), color };
        self.queue.write_buffer(&pipes.highlight_buf, 0, bytemuck::bytes_of(&u));
        let bg = bind_group(&self.device, &pipes.highlight_layout, &[Res::Buf(&pipes.highlight_buf)]);
        let mut enc = self.device.create_command_encoder(&Default::default());
        {
            let mut pass = begin_pass(
                &mut enc,
                "highlight",
                &[color_attachment(&vp_color.view, None)],
                Some(wgpu::RenderPassDepthStencilAttachment { view: &vp_depth.view, depth_ops: None, stencil_ops: None }),
            );
            pass.set_pipeline(&pipes.highlight);
            pass.set_bind_group(0, &bg, &[]);
            pass.set_vertex_buffer(0, self.mesh_gpu.vbuf.slice(..));
            pass.set_index_buffer(hl.ibuf.slice(..), wgpu::IndexFormat::Uint32);
            pass.draw_indexed(0..hl.count, 0, 0..1);
        }
        self.queue.submit([enc.finish()]);
    }
}
