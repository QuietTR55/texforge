//! UV inspection on the GPU: the texel density map behind the "Texel density" view, and the
//! seam overlay drawn over the 3D viewport. The measurements are CPU-only (`uv_stats.rs`);
//! this module keeps their results at the mesh's resolution and uploads them.
//!
//! The density map is rasterized on the CPU (like the Color ID map) instead of with a render
//! pass: it is rebuilt only on `set_mesh` / `set_resolution`, and the CPU copy of the
//! raster is also what the tests check. Each texel holds the final sRGB color of its face,
//! so the viewport shader only looks it up.

use super::*;
use crate::uv_stats::{self, UvStats};

const SHADER_UVTOOLS: &str = include_str!("../shaders/uvtools.wgsl");

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct SeamUniform {
    view_proj: [[f32; 4]; 4],
    color: [f32; 4],
}

struct SeamPipe {
    pipe: wgpu::RenderPipeline,
    layout: wgpu::BindGroupLayout,
    buf: wgpu::Buffer,
}

/// UV-inspection state, one field on `Engine`.
pub(super) struct UvToolsState {
    /// `res`² RGBA8 in UV space: the density color per texel, alpha 0 where no face lies.
    pub(super) density: Tex,
    stats: UvStats,
    /// Seam lines as a line list into the mesh vertex buffer, with the index count.
    seams: Option<(wgpu::Buffer, u32)>,
    seam_pipe: Option<SeamPipe>,
}

fn create_density_tex(device: &wgpu::Device, res: u32) -> Tex {
    create_tex(device, "texel_density", res, res, wgpu::TextureFormat::Rgba8Unorm, wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST)
}

impl UvToolsState {
    pub(super) fn new(device: &wgpu::Device, res: u32) -> UvToolsState {
        UvToolsState { density: create_density_tex(device, res), stats: UvStats::default(), seams: None, seam_pipe: None }
    }
}

impl Engine {
    /// Measurements of the mesh's UV layout (see `uv_stats`). Updated on `set_mesh`.
    pub fn uv_stats(&self) -> &UvStats {
        &self.uvt.stats
    }

    /// Rebuilds the density map at the current resolution and, when `mesh_changed`, the seam
    /// lines and the UV statistics too.
    pub(super) fn uvtools_rebuild(&mut self, mesh_changed: bool) {
        let n = self.res;
        if self.uvt.density.width != n {
            self.uvt.density = create_density_tex(&self.device, n);
        }
        let densities = uv_stats::texel_densities(&self.mesh, n);
        let median = uv_stats::median(&densities);
        let mut px = vec![[0u8; 4]; (n * n) as usize];
        for (f, &d) in densities.iter().enumerate() {
            if d <= 0.0 {
                continue;
            }
            let c = uv_stats::density_color(d / median);
            let color = [c[0], c[1], c[2], 255];
            uv_stats::raster_triangle(uv_stats::face_uv(&self.mesh, f), n, |x, y| px[(y * n + x) as usize] = color);
        }
        self.queue.write_texture(
            self.uvt.density.texture.as_image_copy(),
            bytemuck::cast_slice(&px),
            wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(n * 4), rows_per_image: None },
            wgpu::Extent3d { width: n, height: n, depth_or_array_layers: 1 },
        );
        if mesh_changed {
            let idx: Vec<u32> = self.mesh.seam_edges().iter().flatten().copied().collect();
            self.uvt.seams = (!idx.is_empty()).then(|| {
                let buf = self.device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: Some("uv_seams"),
                    contents: bytemuck::cast_slice(&idx),
                    usage: wgpu::BufferUsages::INDEX,
                });
                (buf, idx.len() as u32)
            });
            self.uvt.stats = uv_stats::uv_stats(&self.mesh);
        }
    }

    fn ensure_seam_pipe(&mut self) {
        if self.uvt.seam_pipe.is_some() {
            return;
        }
        let device = &self.device;
        let module = shader(device, "uvtools", SHADER_UVTOOLS);
        let seam_bgl = bgl(device, "uv_seams", &[Bind::Uniform]);
        let pl = layout(device, &seam_bgl);
        let pipe = make_pipeline_with(
            device,
            PipeDesc {
                label: "uv_seams",
                layout: &pl,
                module: &module,
                vs: "vs_seam",
                fs: "fs_seam",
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
            },
            wgpu::PrimitiveTopology::LineList,
        );
        let buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("uv_seams"),
            size: std::mem::size_of::<SeamUniform>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        self.uvt.seam_pipe = Some(SeamPipe { pipe, layout: seam_bgl, buf });
    }

    /// Draws the UV seams as lines over the viewport texture of the last `render_viewport`
    /// call. Depth-tested against the mesh but never written. Call it after `render_viewport`,
    /// every frame, since that call redraws the viewport from scratch.
    pub fn draw_seams(&mut self, color: [f32; 4]) {
        if self.uvt.seams.is_none() {
            return;
        }
        self.ensure_seam_pipe();
        let (Some(view), Some(vp_color), Some(vp_depth), Some((ibuf, count)), Some(sp)) =
            (self.paint_view, &self.vp_color, &self.vp_depth, &self.uvt.seams, &self.uvt.seam_pipe)
        else {
            return;
        };
        let u = SeamUniform { view_proj: view.view_proj.to_cols_array_2d(), color };
        self.queue.write_buffer(&sp.buf, 0, bytemuck::bytes_of(&u));
        let bg = bind_group(&self.device, &sp.layout, &[Res::Buf(&sp.buf)]);
        let mut enc = self.device.create_command_encoder(&Default::default());
        {
            let mut pass = begin_pass(
                &mut enc,
                "uv_seams",
                &[color_attachment(&vp_color.view, None)],
                Some(wgpu::RenderPassDepthStencilAttachment { view: &vp_depth.view, depth_ops: None, stencil_ops: None }),
            );
            pass.set_pipeline(&sp.pipe);
            pass.set_bind_group(0, &bg, &[]);
            pass.set_vertex_buffer(0, self.mesh_gpu.vbuf.slice(..));
            pass.set_index_buffer(ibuf.slice(..), wgpu::IndexFormat::Uint32);
            pass.draw_indexed(0..*count, 0, 0..1);
        }
        self.queue.submit([enc.finish()]);
    }
}
