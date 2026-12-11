//! Screen-space projection: one undo step that paints every texel whose projection through the
//! last viewport render lands inside an image in viewport pixels. Pixel-accurate lasso fills
//! use it with a rasterized outline (`rasterize_outline`); decals use it with an RGBA image
//! (`place_decal`), whose rgb is written into the layer color and whose alpha is the coverage.
//!
//! The pass reuses the dab layout and the dab mesh rasterization (`fs_screen` in `dab.wgsl`):
//! the screen image takes the stencil slot, and the depth test, facing fade and geometry mask
//! are the dab ones. Coverage goes through the usual apply pass; decals then rebuild the color
//! channel from the pre-stroke color (`decal.wgsl`).

use super::*;

const SHADER_DECAL: &str = include_str!("../shaders/decal.wgsl");

/// An image in viewport pixels, RGBA8. Its alpha is the coverage. `has_color` marks a decal:
/// its rgb is painted as the layer color; otherwise only the coverage is used.
#[derive(Clone, Debug, PartialEq)]
pub struct ScreenMask {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
    pub has_color: bool,
}

impl ScreenMask {
    /// A coverage mask from one byte per pixel (255 = fully painted).
    pub fn from_coverage(width: u32, height: u32, coverage: &[u8]) -> Option<ScreenMask> {
        if coverage.len() != (width as usize) * (height as usize) {
            return None;
        }
        let rgba = coverage.iter().flat_map(|&v| [0, 0, 0, v]).collect();
        Some(ScreenMask { width, height, rgba, has_color: false })
    }

    /// A decal: rgb is the color, alpha the coverage.
    pub fn from_rgba(width: u32, height: u32, rgba: Vec<u8>) -> Option<ScreenMask> {
        if rgba.len() != (width as usize) * (height as usize) * 4 {
            return None;
        }
        Some(ScreenMask { width, height, rgba, has_color: true })
    }

    fn valid(&self) -> bool {
        self.width > 0 && self.height > 0 && self.rgba.len() == (self.width as usize) * (self.height as usize) * 4
    }
}

/// Coverage (255 inside) of a closed outline in viewport pixels, even-odd, sampled at pixel
/// centres. Used by the pixel-accurate lasso.
pub fn rasterize_outline(width: u32, height: u32, outline: &[[f32; 2]]) -> Vec<u8> {
    let mut out = vec![0u8; (width as usize) * (height as usize)];
    let n = outline.len();
    if n < 3 {
        return out;
    }
    let mut xs: Vec<f32> = Vec::new();
    for py in 0..height {
        let y = py as f32 + 0.5;
        xs.clear();
        for k in 0..n {
            let a = outline[k];
            let b = outline[(k + 1) % n];
            if (a[1] <= y && b[1] > y) || (b[1] <= y && a[1] > y) {
                xs.push(a[0] + (y - a[1]) * (b[0] - a[0]) / (b[1] - a[1]));
            }
        }
        xs.sort_by(|p, q| p.partial_cmp(q).unwrap_or(std::cmp::Ordering::Equal));
        let row = py as usize * width as usize;
        for (l, r) in xs.iter().step_by(2).zip(xs.iter().skip(1).step_by(2)) {
            // Pixel centres x + 0.5 inside [l, r).
            let x0 = ((l - 0.5).ceil().max(0.0) as u32).min(width);
            let x1 = ((r - 0.5).ceil().max(0.0) as u32).min(width);
            for x in x0..x1 {
                out[row + x as usize] = 255;
            }
        }
    }
    out
}

/// Places an RGBA image over the viewport: `center` and `size` (width, height) in viewport
/// pixels and `angle` in radians (clockwise on screen). Nearest-neighbour sampling; pixels
/// outside the image are transparent.
#[allow(clippy::too_many_arguments)]
pub fn place_decal(width: u32, height: u32, image: &[u8], image_w: u32, image_h: u32, center: [f32; 2], size: [f32; 2], angle: f32) -> Option<ScreenMask> {
    if image_w == 0 || image_h == 0 || image.len() != (image_w as usize) * (image_h as usize) * 4 || size[0] <= 0.0 || size[1] <= 0.0 {
        return None;
    }
    let (s, c) = angle.sin_cos();
    let mut out = vec![0u8; (width as usize) * (height as usize) * 4];
    for py in 0..height {
        for px in 0..width {
            let dx = px as f32 + 0.5 - center[0];
            let dy = py as f32 + 0.5 - center[1];
            let lx = c * dx + s * dy;
            let ly = -s * dx + c * dy;
            let u = lx / size[0] + 0.5;
            let v = ly / size[1] + 0.5;
            if !(0.0..1.0).contains(&u) || !(0.0..1.0).contains(&v) {
                continue;
            }
            let ix = ((u * image_w as f32) as u32).min(image_w - 1);
            let iy = ((v * image_h as f32) as u32).min(image_h - 1);
            let src = ((iy * image_w + ix) * 4) as usize;
            let dst = ((py * width + px) * 4) as usize;
            out[dst..dst + 4].copy_from_slice(&image[src..src + 4]);
        }
    }
    ScreenMask::from_rgba(width, height, out)
}

#[derive(Default)]
pub(super) struct ScreenState {
    /// Screen projection: writes the coverage (color 0) and the image rgb (color 1).
    pipe: Option<wgpu::RenderPipeline>,
    decal_pipe: Option<wgpu::RenderPipeline>,
    decal_layout: Option<wgpu::BindGroupLayout>,
    decal_buf: Option<wgpu::Buffer>,
}

impl Engine {
    fn ensure_screen_pipes(&mut self) {
        if self.screen.pipe.is_some() {
            return;
        }
        let m_dab = shader(&self.device, "screen_dab", include_str!("../shaders/dab.wgsl"));
        let l_dab = layout(&self.device, &self.layouts.dab);
        self.screen.pipe = Some(make_pipeline(&self.device, PipeDesc {
            label: "screen_project",
            layout: &l_dab,
            module: &m_dab,
            vs: "vs_dab",
            fs: "fs_screen",
            mesh: true,
            targets: &[target(FMT_STROKE), target(wgpu::TextureFormat::Rgba8Unorm)],
            depth: None,
        }));
        let decal_layout = bgl(&self.device, "decal", &[Bind::Uniform, Bind::TexLoad, Bind::TexLoad, Bind::TexLoad]);
        let m_decal = shader(&self.device, "decal", SHADER_DECAL);
        let l_decal = layout(&self.device, &decal_layout);
        self.screen.decal_pipe = Some(make_pipeline(&self.device, PipeDesc {
            label: "decal",
            layout: &l_decal,
            module: &m_decal,
            vs: "vs_fullscreen",
            fs: "fs_decal",
            mesh: false,
            targets: &[target(FMT_A)],
            depth: None,
        }));
        self.screen.decal_layout = Some(decal_layout);
        self.screen.decal_buf = Some(self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("decal_uniform"),
            size: 16,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        }));
    }

    /// Paints the texels that project inside `mask` (viewport pixels, same size as the last
    /// `render_viewport`), as one undo step. Refuses locked layers and 2D-view strokes.
    pub fn project_screen_mask(&mut self, id: LayerId, target: PaintTarget, mask: &ScreenMask, brush: &Brush, erase: bool) -> bool {
        self.project_screen_named(id, target, mask, brush, erase, "Projected stroke")
    }

    /// `project_screen_mask` with the name of its undo step.
    pub(super) fn project_screen_named(&mut self, id: LayerId, target: PaintTarget, mask: &ScreenMask, brush: &Brush, erase: bool, label: &'static str) -> bool {
        let Some(view) = self.paint_view else { return false };
        if self.is_stroking() || self.uv.stroke_uv || !mask.valid() || mask.width != view.width || mask.height != view.height {
            return false;
        }
        if self.vp_depth.is_none() || self.is_locked(id) || !self.layers.contains_key(&id) {
            return false;
        }
        self.ensure_screen_pipes();
        if !self.begin_stroke_named(id, target, label) {
            return false;
        }
        let textured = self.brush_material_prepare(brush);
        let tool = if erase { Tool::Erase } else { Tool::Paint };

        let screen = create_tex(&self.device, "screen_mask", mask.width, mask.height, wgpu::TextureFormat::Rgba8Unorm, wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST);
        self.queue.write_texture(
            screen.texture.as_image_copy(),
            &mask.rgba,
            wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(mask.width * 4), rows_per_image: None },
            wgpu::Extent3d { width: mask.width, height: mask.height, depth_or_array_layers: 1 },
        );
        let color = create_tex(&self.device, "screen_color", self.stroke_mask.width, self.stroke_mask.height, wgpu::TextureFormat::Rgba8Unorm, LAYER_USAGE);

        let mut u = PaintUniform::zeroed();
        u.view_proj = view.view_proj.to_cols_array_2d();
        u.cam_pos = if view.ortho { [view.view_dir.x, view.view_dir.y, view.view_dir.z, 0.0] } else { [view.eye.x, view.eye.y, view.eye.z, 1.0] };
        u.viewport = [view.width as f32, view.height as f32, view.near, view.far];
        u.params = [brush.hardness, brush.angle_fade, 0.0, 0.0];
        u.alpha = [0.0, 0.0, view.ortho as u32 as f32, self.paint_mask_on() as u32 as f32];
        self.queue.write_buffer(&self.paint_buf, 0, bytemuck::bytes_of(&u));
        let Some(vp_depth) = self.vp_depth.as_ref() else { return false };
        let bg = bind_group(&self.device, &self.layouts.dab, &[
            Res::Buf(&self.paint_buf),
            Res::View(&vp_depth.view),
            Res::View(&self.brush_alpha.view),
            Res::Samp(&self.mip_sampler),
            Res::View(&screen.view),
            Res::View(self.paint_mask_view()),
        ]);
        let mut enc = self.device.create_command_encoder(&Default::default());
        {
            let mut pass = begin_pass(
                &mut enc,
                "screen_project",
                &[color_attachment(&self.stroke_mask.view, Some([0.0; 4])), color_attachment(&color.view, Some([0.0; 4]))],
                None,
            );
            pass.set_pipeline(self.screen.pipe.as_ref().expect("screen pipeline"));
            pass.set_bind_group(0, &bg, &[]);
            pass.set_vertex_buffer(0, self.mesh_gpu.vbuf.slice(..));
            pass.set_index_buffer(self.mesh_gpu.ibuf.slice(..), wgpu::IndexFormat::Uint32);
            pass.draw_indexed(0..self.mesh_gpu.index_count, 0, 0..1);
        }
        self.queue.submit([enc.finish()]);

        let decal = mask.has_color && matches!(target, PaintTarget::Content);
        self.apply_stroke(brush, tool, view, textured);
        if decal {
            self.decal_color_apply(&color, brush.opacity);
        }
        self.composite_dirty = true;
        self.end_stroke();
        true
    }

    /// Rebuilds the layer's color from the pre-stroke color and the decal's rgb, mixed by the
    /// stroke coverage. Runs after `apply_stroke` within the same stroke.
    fn decal_color_apply(&self, color: &Tex, opacity: f32) {
        let (Some(snap), Some(pipe), Some(layout), Some(buf)) =
            (self.stroke.as_ref(), self.screen.decal_pipe.as_ref(), self.screen.decal_layout.as_ref(), self.screen.decal_buf.as_ref())
        else {
            return;
        };
        let Some(layer) = self.layers.get(&snap.layer) else { return };
        self.queue.write_buffer(buf, 0, bytemuck::bytes_of(&[opacity, 0.0f32, 0.0, 0.0]));
        let bg = bind_group(&self.device, layout, &[
            Res::Buf(buf),
            Res::View(&self.stroke_mask.view),
            Res::View(&snap.textures[0].view),
            Res::View(&color.view),
        ]);
        let mut enc = self.device.create_command_encoder(&Default::default());
        {
            let mut pass = begin_pass(&mut enc, "decal", &[color_attachment(&layer.a.view, None)], None);
            pass.set_pipeline(pipe);
            pass.set_bind_group(0, &bg, &[]);
            pass.draw(0..3, 0..1);
        }
        self.queue.submit([enc.finish()]);
    }
}
