//! The 2D texture (UV) view: renders the composited material as a flat image and lets the
//! normal stroke path paint in UV space.
//!
//! Painting reuses the whole stroke pipeline (dab, apply, undo, dilation). The only
//! difference is the dab pass's projection: instead of the camera of the last 3D render,
//! a texel's UV is mapped through the 2D view (`offset + uv * scale`), with no depth test,
//! no back-face fade and no symmetry.

use super::*;

const SHADER_UV: &str = include_str!("../shaders/uvview.wgsl");

/// Which channel the 2D view shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum UvMode {
    #[default]
    BaseColor,
    Roughness,
    Metallic,
    Height,
    Normal,
    Curvature,
    /// The mask of the selected layer (`UvViewOptions::layer`).
    LayerMask,
    Emissive,
    Opacity,
}

impl UvMode {
    pub const ALL: [UvMode; 9] = [
        UvMode::BaseColor,
        UvMode::Roughness,
        UvMode::Metallic,
        UvMode::Height,
        UvMode::Normal,
        UvMode::Curvature,
        UvMode::LayerMask,
        UvMode::Emissive,
        UvMode::Opacity,
    ];
    pub fn label(self) -> &'static str {
        match self {
            UvMode::BaseColor => "Base color",
            UvMode::Roughness => "Roughness",
            UvMode::Metallic => "Metallic",
            UvMode::Height => "Height",
            UvMode::Normal => "Normal",
            UvMode::Curvature => "Curvature",
            UvMode::LayerMask => "Layer mask",
            UvMode::Emissive => "Emissive",
            UvMode::Opacity => "Opacity",
        }
    }
    pub fn index(self) -> u32 {
        Self::ALL.iter().position(|m| *m == self).unwrap() as u32
    }
}

#[derive(Clone, Copy, Debug)]
pub struct UvViewOptions {
    pub mode: UvMode,
    /// Draw the UV edges over the texture.
    pub wireframe: bool,
    /// Checker (instead of flat dark) behind texels outside the UV islands.
    pub checker: bool,
    pub normal_strength: f32,
    /// Layer whose mask `UvMode::LayerMask` shows.
    pub layer: Option<LayerId>,
}

impl Default for UvViewOptions {
    fn default() -> Self {
        UvViewOptions { mode: UvMode::BaseColor, wireframe: false, checker: true, normal_strength: 1.0, layer: None }
    }
}

/// Pan and zoom of the 2D view, in pixels of its render target. UV (0,0) is the texture's
/// top-left corner, and V grows downwards (image convention, like the mesh UVs).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct UvView {
    /// Target pixel of UV (0, 0).
    pub offset: [f32; 2],
    /// Target pixels per UV unit (the whole texture is `scale` pixels wide).
    pub scale: f32,
    pub width: u32,
    pub height: u32,
}

impl UvView {
    /// The whole texture, centered, with a small margin.
    pub fn fit(width: u32, height: u32) -> UvView {
        let scale = (width.min(height) as f32 * 0.92).max(16.0);
        UvView { offset: [(width as f32 - scale) * 0.5, (height as f32 - scale) * 0.5], scale, width, height }
    }

    pub fn uv_to_px(&self, uv: [f32; 2]) -> [f32; 2] {
        [self.offset[0] + uv[0] * self.scale, self.offset[1] + uv[1] * self.scale]
    }

    pub fn px_to_uv(&self, px: [f32; 2]) -> [f32; 2] {
        [(px[0] - self.offset[0]) / self.scale, (px[1] - self.offset[1]) / self.scale]
    }

    /// Whether the pixel is over the texture.
    pub fn contains_px(&self, px: [f32; 2]) -> bool {
        let uv = self.px_to_uv(px);
        (0.0..1.0).contains(&uv[0]) && (0.0..1.0).contains(&uv[1])
    }

    /// Size of one texel of a `res`² texture, in target pixels.
    pub fn texel_px(&self, res: u32) -> f32 {
        self.scale / res as f32
    }

    pub fn pan(&mut self, dx: f32, dy: f32) {
        self.offset[0] += dx;
        self.offset[1] += dy;
    }

    /// Zooms by `factor`, keeping the UV under `px` fixed. The zoom stays between a thumbnail
    /// and 64 target pixels per texel of a `res`² texture.
    pub fn zoom_at(&mut self, px: [f32; 2], factor: f32, res: u32) {
        let new_scale = (self.scale * factor).clamp(32.0, res as f32 * 64.0);
        let k = new_scale / self.scale;
        self.offset[0] = px[0] - (px[0] - self.offset[0]) * k;
        self.offset[1] = px[1] - (px[1] - self.offset[1]) * k;
        self.scale = new_scale;
    }
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct UvUniform {
    view: [f32; 4],
    size: [f32; 4],
    extra: [f32; 4],
    wire: [f32; 4],
}

/// Everything the 2D view adds to the engine.
pub(super) struct UvState {
    /// Strokes started with `begin_stroke_uv` project through `paint_view`.
    pub stroke_uv: bool,
    pub paint_view: Option<PaintView>,
    /// Stand-in for the scene depth the dab pass binds; the 2D path never reads it.
    pub dummy_depth: Tex,
    layout: wgpu::BindGroupLayout,
    pipe_view: wgpu::RenderPipeline,
    pipe_wire: wgpu::RenderPipeline,
    buf: wgpu::Buffer,
    color: Option<Tex>,
    ui_view: Option<wgpu::TextureView>,
    generation: u64,
}

impl UvState {
    pub fn new(device: &wgpu::Device) -> UvState {
        let layout = bgl(
            device,
            "uv_view",
            &[Bind::Uniform, Bind::Sampler, Bind::TexFilter, Bind::TexFilter, Bind::TexLoad, Bind::TexLoad, Bind::TexLoad, Bind::TexFilter],
        );
        let pl = self::layout(device, &layout);
        let module = shader(device, "uv_view", SHADER_UV);
        let pipe_view = make_pipeline(device, PipeDesc {
            label: "uv_view",
            layout: &pl,
            module: &module,
            vs: "vs_fullscreen",
            fs: "fs_uv_view",
            mesh: false,
            targets: &[target(FMT_VIEWPORT)],
            depth: None,
        });
        let pipe_wire = make_pipeline_with(
            device,
            PipeDesc {
                label: "uv_wire",
                layout: &pl,
                module: &module,
                vs: "vs_uv_wire",
                fs: "fs_uv_wire",
                mesh: true,
                targets: &[Some(wgpu::ColorTargetState {
                    format: FMT_VIEWPORT,
                    blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
                depth: None,
            },
            wgpu::PrimitiveTopology::LineList,
        );
        UvState {
            stroke_uv: false,
            paint_view: None,
            dummy_depth: create_tex(
                device,
                "uv_dummy_depth",
                1,
                1,
                FMT_DEPTH,
                wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            ),
            layout,
            pipe_view,
            pipe_wire,
            buf: device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("uv_view"),
                size: std::mem::size_of::<UvUniform>() as u64,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }),
            color: None,
            ui_view: None,
            generation: 0,
        }
    }
}

impl Engine {
    /// Renders the 2D view into its own target (`view.width` × `view.height`). Composite
    /// first if `composite_dirty`.
    pub fn render_uv_view(&mut self, view: &UvView, opts: &UvViewOptions) {
        let (w, h) = (view.width.max(8), view.height.max(8));
        if self.uv.color.as_ref().map(|t| (t.width, t.height)) != Some((w, h)) {
            // Same trick as the 3D viewport: rendered as sRGB, shown as Rgba8Unorm.
            let texture = self.device.create_texture(&wgpu::TextureDescriptor {
                label: Some("uv_view_color"),
                size: wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: FMT_VIEWPORT,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_SRC,
                view_formats: &[wgpu::TextureFormat::Rgba8Unorm],
            });
            let tview = texture.create_view(&wgpu::TextureViewDescriptor::default());
            self.uv.ui_view = Some(texture.create_view(&wgpu::TextureViewDescriptor {
                format: Some(wgpu::TextureFormat::Rgba8Unorm),
                ..Default::default()
            }));
            self.uv.color = Some(Tex { texture, view: tview, format: FMT_VIEWPORT, width: w, height: h });
            self.uv.generation += 1;
        }
        let u = UvUniform {
            view: [view.offset[0], view.offset[1], view.scale, self.res as f32],
            size: [w as f32, h as f32, opts.mode.index() as f32, opts.checker as u32 as f32],
            extra: [opts.normal_strength, 0.0, 0.0, 0.0],
            wire: [0.02, 0.02, 0.02, 0.75],
        };
        self.queue.write_buffer(&self.uv.buf, 0, bytemuck::bytes_of(&u));
        let mask = opts.layer.and_then(|id| self.layers.get(&id)).map(|l| &l.mask.view).unwrap_or(&self.dummy[0].view);
        let bg = bind_group(&self.device, &self.uv.layout, &[
            Res::Buf(&self.uv.buf),
            Res::Samp(&self.mip_sampler),
            Res::View(&self.mat0.view),
            Res::View(&self.mat1.view),
            Res::View(&self.bake0.view),
            Res::View(&self.bake1.view),
            Res::View(mask),
            Res::View(&self.mat2.view),
        ]);
        let color = self.uv.color.as_ref().unwrap();
        let mut enc = self.device.create_command_encoder(&Default::default());
        {
            let mut pass = begin_pass(&mut enc, "uv_view", &[color_attachment(&color.view, Some([0.0, 0.0, 0.0, 1.0]))], None);
            pass.set_bind_group(0, &bg, &[]);
            pass.set_pipeline(&self.uv.pipe_view);
            pass.draw(0..3, 0..1);
            if opts.wireframe && self.mesh_gpu.edge_count > 0 {
                pass.set_pipeline(&self.uv.pipe_wire);
                pass.set_vertex_buffer(0, self.mesh_gpu.vbuf.slice(..));
                pass.set_index_buffer(self.mesh_gpu.edge_buf.slice(..), wgpu::IndexFormat::Uint32);
                pass.draw_indexed(0..self.mesh_gpu.edge_count, 0, 0..1);
            }
        }
        self.queue.submit([enc.finish()]);
    }

    /// Rgba8Unorm view of the 2D view image, as egui expects for native textures.
    pub fn uv_view_texture(&self) -> Option<&wgpu::TextureView> {
        self.uv.ui_view.as_ref()
    }

    /// Bumped whenever the 2D view's texture is recreated (UI must re-register it).
    pub fn uv_view_generation(&self) -> u64 {
        self.uv.generation
    }

    /// The last rendered 2D view as sRGB-encoded RGBA8: (width, height, pixels).
    pub fn read_uv_view(&self) -> Option<(u32, u32, Vec<u8>)> {
        let t = self.uv.color.as_ref()?;
        Some((t.width, t.height, self.read_texture(t)))
    }

    /// Starts a stroke whose dabs are given in the 2D view's pixels (see `UvView`). Dabs are
    /// then stamped with `stroke_dabs` and the stroke is finished with `end_stroke`, exactly
    /// like a 3D stroke. The view is frozen for the stroke. Dab radii are in view pixels
    /// (texels times `UvView::texel_px`). Symmetry and depth occlusion don't apply.
    pub fn begin_stroke_uv(&mut self, id: LayerId, target: PaintTarget, view: &UvView) -> bool {
        if self.stroke.is_some() {
            return false;
        }
        self.uv.paint_view = Some(PaintView {
            view_proj: Mat4::IDENTITY,
            // The dab shader reads the view transform from `cam_pos`: offset x, y and scale.
            eye: glam::Vec3::new(view.offset[0], view.offset[1], view.scale),
            width: view.width,
            height: view.height,
            near: 0.1,
            far: 10.0,
            // Must stay false: a perspective view keeps `cam_pos.w` = 1, so `eye` reaches the shader as is.
            ortho: false,
            view_dir: glam::Vec3::Z,
        });
        self.uv.stroke_uv = true;
        let ok = self.begin_stroke(id, target);
        if !ok {
            self.uv.stroke_uv = false;
        }
        ok
    }

    /// Names the undo step of the stroke in progress ("Smudge", "Clone stroke", ...); 2D
    /// strokes start as "Paint stroke".
    pub fn set_stroke_label(&mut self, label: &'static str) {
        if self.stroke.is_some() {
            self.stroke_label = label;
        }
    }

    /// Whether the stroke in progress was started in the 2D view.
    pub fn is_uv_stroke(&self) -> bool {
        self.stroke.is_some() && self.uv.stroke_uv
    }
}
