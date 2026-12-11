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

/// Coverage (255 inside) of a closed outline in viewport pixels, even-odd. Each pixel is
/// supersampled 4x4 at sub-pixel centres, so edge pixels get intermediate values (the count
/// of covered samples out of 16). Used by the pixel-accurate lasso.
pub fn rasterize_outline(width: u32, height: u32, outline: &[[f32; 2]]) -> Vec<u8> {
    const SS: u32 = 4;
    let mut out = vec![0u8; (width as usize) * (height as usize)];
    let n = outline.len();
    if n < 3 {
        return out;
    }
    let mut counts = vec![0u16; out.len()];
    let mut xs: Vec<f32> = Vec::new();
    for py in 0..height {
        for sy in 0..SS {
            let y = py as f32 + (sy as f32 + 0.5) / SS as f32;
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
                // Sub-sample k of a row sits at x = (k + 0.5) / SS; it is inside when l <= x < r.
                let s0 = (l * SS as f32 - 0.5).ceil().max(0.0) as u32;
                let s1 = ((r * SS as f32 - 0.5).ceil().max(0.0) as u32).min(width * SS);
                for sx in s0..s1 {
                    counts[row + (sx / SS) as usize] += 1;
                }
            }
        }
    }
    let total = SS * SS;
    for (o, &c) in out.iter_mut().zip(&counts) {
        *o = ((c as u32 * 255 + total / 2) / total).min(255) as u8;
    }
    out
}

/// Places an RGBA image over the viewport: `center` and `size` (width, height) in viewport
/// pixels and `angle` in radians (clockwise on screen). Samples are bilinear in premultiplied
/// alpha, so edges don't fringe. When the image is scaled down, each pixel averages a grid of
/// samples across its footprint (a box filter, up to 8x8), so fine detail doesn't alias.
/// Pixels outside the image are transparent; the image edge is antialiased by the same grid.
#[allow(clippy::too_many_arguments)]
pub fn place_decal(width: u32, height: u32, image: &[u8], image_w: u32, image_h: u32, center: [f32; 2], size: [f32; 2], angle: f32) -> Option<ScreenMask> {
    if image_w == 0 || image_h == 0 || image.len() != (image_w as usize) * (image_h as usize) * 4 || size[0] <= 0.0 || size[1] <= 0.0 {
        return None;
    }
    // Premultiplied texels: rgb scaled by alpha (0..255 units), and alpha.
    let pm: Vec<[f32; 4]> = image
        .chunks(4)
        .map(|p| {
            let a = p[3] as f32 / 255.0;
            [p[0] as f32 * a, p[1] as f32 * a, p[2] as f32 * a, p[3] as f32]
        })
        .collect();
    let (iw, ih) = (image_w as i32, image_h as i32);
    let sample = |u: f32, v: f32| -> [f32; 4] {
        let fx = u * image_w as f32 - 0.5;
        let fy = v * image_h as f32 - 0.5;
        let (x0, y0) = (fx.floor(), fy.floor());
        let (tx, ty) = (fx - x0, fy - y0);
        let fetch = |x: f32, y: f32| pm[(y.clamp(0.0, (ih - 1) as f32) as i32 * iw + x.clamp(0.0, (iw - 1) as f32) as i32) as usize];
        let (a, b) = (fetch(x0, y0), fetch(x0 + 1.0, y0));
        let (c, d) = (fetch(x0, y0 + 1.0), fetch(x0 + 1.0, y0 + 1.0));
        let mut o = [0.0f32; 4];
        for k in 0..4 {
            let top = a[k] + (b[k] - a[k]) * tx;
            let bot = c[k] + (d[k] - c[k]) * tx;
            o[k] = top + (bot - top) * ty;
        }
        o
    };
    // Samples per pixel along each axis: one per source texel of the footprint when scaled down.
    let (fxs, fys) = (image_w as f32 / size[0], image_h as f32 / size[1]);
    let n = (fxs.max(fys).ceil() as u32).clamp(1, 8);
    let total = (n * n) as f32;
    let (s, c) = angle.sin_cos();
    let mut out = vec![0u8; (width as usize) * (height as usize) * 4];
    for py in 0..height {
        for px in 0..width {
            let mut acc = [0.0f32; 4];
            for j in 0..n {
                for i in 0..n {
                    let ox = (i as f32 + 0.5) / n as f32 - 0.5;
                    let oy = (j as f32 + 0.5) / n as f32 - 0.5;
                    let dx = px as f32 + 0.5 + ox - center[0];
                    let dy = py as f32 + 0.5 + oy - center[1];
                    let lx = c * dx + s * dy;
                    let ly = -s * dx + c * dy;
                    let u = lx / size[0] + 0.5;
                    let v = ly / size[1] + 0.5;
                    if !(0.0..1.0).contains(&u) || !(0.0..1.0).contains(&v) {
                        continue;
                    }
                    let t = sample(u, v);
                    for k in 0..4 {
                        acc[k] += t[k];
                    }
                }
            }
            let alpha = acc[3] / total;
            if alpha <= 0.0 {
                continue;
            }
            let dst = ((py * width + px) * 4) as usize;
            for k in 0..3 {
                out[dst + k] = (acc[k] / total / (alpha / 255.0)).round().clamp(0.0, 255.0) as u8;
            }
            out[dst + 3] = alpha.round().clamp(0.0, 255.0) as u8;
        }
    }
    ScreenMask::from_rgba(width, height, out)
}

/// What a decal writes besides the color. Off means the layer keeps what it had there.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DecalChannels {
    /// Color from the image (false keeps the layer's color; the coverage still applies).
    pub color: bool,
    /// Roughness from the brush material's value.
    pub roughness: bool,
    /// Metallic from the brush material's value.
    pub metallic: bool,
    pub height: DecalHeight,
    /// Emissive from the image color times this intensity; None = off.
    pub emissive: Option<f32>,
}

/// Height source of a decal.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum DecalHeight {
    Off,
    /// The brush material's height value.
    Brush,
    /// The image's luminance, mixed with 0.5 by `amount` (0..1); `invert` flips the luminance.
    Luminance { amount: f32, invert: bool },
}

impl Default for DecalChannels {
    /// The color and the brush's roughness and metallic, like a plain projection.
    fn default() -> Self {
        DecalChannels { color: true, roughness: true, metallic: true, height: DecalHeight::Off, emissive: None }
    }
}

#[derive(Default)]
pub(super) struct ScreenState {
    /// Screen projection: writes the coverage (color 0) and the image rgb (color 1).
    pipe: Option<wgpu::RenderPipeline>,
    /// Decal color (A) and the height / emissive pass (H, E).
    decal_pipe: Option<wgpu::RenderPipeline>,
    decal_he_pipe: Option<wgpu::RenderPipeline>,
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
        let decal_layout = bgl(&self.device, "decal", &[Bind::Uniform, Bind::TexLoad, Bind::TexLoad, Bind::TexLoad, Bind::TexLoad]);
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
        self.screen.decal_he_pipe = Some(make_pipeline(&self.device, PipeDesc {
            label: "decal_he",
            layout: &l_decal,
            module: &m_decal,
            vs: "vs_fullscreen",
            fs: "fs_decal_he",
            mesh: false,
            targets: &[target(FMT_H), target(FMT_E)],
            depth: None,
        }));
        self.screen.decal_layout = Some(decal_layout);
        self.screen.decal_buf = Some(self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("decal_uniform"),
            size: 48,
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
    pub fn project_screen_named(&mut self, id: LayerId, target: PaintTarget, mask: &ScreenMask, brush: &Brush, erase: bool, label: &'static str) -> bool {
        self.project_screen_inner(id, target, mask, brush, erase, label, None)
    }

    /// A decal (an image with rgb and alpha, see `place_decal`) with per-channel options, as one
    /// undo step. Only the Content target takes the channels; a mask target uses the coverage.
    pub fn project_decal(&mut self, id: LayerId, target: PaintTarget, mask: &ScreenMask, brush: &Brush, channels: &DecalChannels, label: &'static str) -> bool {
        self.project_screen_inner(id, target, mask, brush, false, label, Some(*channels))
    }

    #[allow(clippy::too_many_arguments)]
    fn project_screen_inner(&mut self, id: LayerId, target: PaintTarget, mask: &ScreenMask, brush: &Brush, erase: bool, label: &'static str, channels: Option<DecalChannels>) -> bool {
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
        // A decal with channel options: the apply pass takes only the color, roughness, metallic
        // and (optionally) height flags; the decal passes below handle emissive and luminance.
        let decal = mask.has_color && matches!(target, PaintTarget::Content);
        let channels = if decal { channels } else { None };
        let mut brush = *brush;
        if let Some(c) = channels {
            brush.material.enabled = [c.color, c.roughness, c.metallic, c.height == DecalHeight::Brush];
            brush.material.enabled_ext = [false, false];
        }
        let brush = &brush;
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

        self.apply_stroke(brush, tool, view, textured);
        if decal {
            let c = channels.unwrap_or_default();
            self.decal_color_apply(&color, brush.opacity, c.color);
            let luma = matches!(c.height, DecalHeight::Luminance { .. });
            if luma || c.emissive.is_some() {
                self.decal_he_apply(&color, brush.opacity, &c);
            }
        }
        self.composite_dirty = true;
        self.end_stroke();
        true
    }

    /// Writes the decal uniform: `p` = opacity, color on, _, _; `q` = luminance on, amount,
    /// invert, emissive on; `r` = emissive intensity, _, _, _.
    fn write_decal_uniform(&self, p: [f32; 4], q: [f32; 4], r: [f32; 4]) -> Option<&wgpu::Buffer> {
        let buf = self.screen.decal_buf.as_ref()?;
        let mut data = [0.0f32; 12];
        data[0..4].copy_from_slice(&p);
        data[4..8].copy_from_slice(&q);
        data[8..12].copy_from_slice(&r);
        self.queue.write_buffer(buf, 0, bytemuck::cast_slice(&data));
        Some(buf)
    }

    /// Rebuilds the layer's color from the pre-stroke color and the decal's rgb, mixed by the
    /// stroke coverage (alpha always follows the coverage). Runs after `apply_stroke` within the
    /// same stroke. With `color` off the rgb keeps the pre-stroke color.
    fn decal_color_apply(&self, color: &Tex, opacity: f32, color_on: bool) {
        let (Some(snap), Some(pipe), Some(layout)) = (self.stroke.as_ref(), self.screen.decal_pipe.as_ref(), self.screen.decal_layout.as_ref()) else {
            return;
        };
        let Some(layer) = self.layers.get(&snap.layer) else { return };
        let Some(buf) = self.write_decal_uniform([opacity, color_on as u32 as f32, 0.0, 0.0], [0.0; 4], [0.0; 4]) else { return };
        let bg = bind_group(&self.device, layout, &[
            Res::Buf(buf),
            Res::View(&self.stroke_mask.view),
            Res::View(&snap.textures[0].view),
            Res::View(&color.view),
            Res::View(&snap.textures[3].view),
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

    /// Writes the height from the image luminance and/or the emissive from the image color, mixed
    /// by the stroke coverage into the pre-stroke H and E. Off channels keep their pre-stroke value.
    fn decal_he_apply(&self, color: &Tex, opacity: f32, c: &DecalChannels) {
        let (Some(snap), Some(pipe), Some(layout)) = (self.stroke.as_ref(), self.screen.decal_he_pipe.as_ref(), self.screen.decal_layout.as_ref()) else {
            return;
        };
        let Some(layer) = self.layers.get(&snap.layer) else { return };
        let (luma, amount, invert) = match c.height {
            DecalHeight::Luminance { amount, invert } => (1.0, amount.clamp(0.0, 1.0), invert as u32 as f32),
            _ => (0.0, 0.0, 0.0),
        };
        let (emis, intensity) = match c.emissive {
            Some(k) => (1.0, k.max(0.0)),
            None => (0.0, 0.0),
        };
        let Some(buf) = self.write_decal_uniform([opacity, 0.0, 0.0, 0.0], [luma, amount, invert, emis], [intensity, 0.0, 0.0, 0.0]) else { return };
        let bg = bind_group(&self.device, layout, &[
            Res::Buf(buf),
            Res::View(&self.stroke_mask.view),
            Res::View(&snap.textures[2].view),
            Res::View(&color.view),
            Res::View(&snap.textures[3].view),
        ]);
        let mut enc = self.device.create_command_encoder(&Default::default());
        {
            let mut pass = begin_pass(&mut enc, "decal_he", &[color_attachment(&layer.h.view, None), color_attachment(&layer.e.view, None)], None);
            pass.set_pipeline(pipe);
            pass.set_bind_group(0, &bg, &[]);
            pass.draw(0..3, 0..1);
        }
        self.queue.submit([enc.finish()]);
    }
}
