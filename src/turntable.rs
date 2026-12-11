//! Turntable renders: the camera and environment for each frame, and frame file names. The
//! pixels come from `Engine::render_viewport_image`; this module is plain CPU code.

use crate::camera::OrbitCamera;
use crate::engine::ViewSettings;
use std::f32::consts::TAU;

/// Camera for frame `frame` of `frames`: the base view orbited by `frame / frames` of a turn.
/// Frame 0 is the base view itself.
pub fn turntable_camera(base: &OrbitCamera, frame: u32, frames: u32) -> OrbitCamera {
    OrbitCamera { yaw: base.yaw + TAU * frame as f32 / frames.max(1) as f32, ..*base }
}

/// Display settings for frame `frame`. With `rotate_env`, the environment turns with the
/// same fraction of a turn, so the lighting moves relative to the mesh as well.
pub fn turntable_settings(base: &ViewSettings, frame: u32, frames: u32, rotate_env: bool) -> ViewSettings {
    let mut s = *base;
    if rotate_env {
        s.env_rotation += TAU * frame as f32 / frames.max(1) as f32;
    }
    s
}

/// `turntable_0001.png`, `turntable_0002.png`, ...
pub fn frame_file_name(frame: u32) -> String {
    format!("turntable_{:04}.png", frame + 1)
}

/// Turntable output file format.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TurntableFormat {
    /// One PNG per frame in a folder.
    #[default]
    Png,
    /// One animated GIF file. Alpha is 1-bit: pixels below half opacity become transparent.
    Gif,
}

/// GIF size above which the UI warns before rendering.
pub const GIF_WARN_BYTES: u64 = 100 << 20;

/// Frame delay in milliseconds for `fps` frames per second (GIF stores centiseconds, so the
/// delay is rounded to 10 ms steps; at least one step).
pub fn gif_delay_ms(fps: u32) -> u32 {
    let cs = (100.0 / fps.max(1) as f32).round().max(1.0) as u32;
    cs * 10
}

/// Upper-bound size estimate of a GIF: one palette index per pixel per frame. LZW usually
/// compresses rendered frames well below this, so the warning is conservative.
pub fn gif_estimate_bytes(width: u32, height: u32, frames: u32) -> u64 {
    width as u64 * height as u64 * frames as u64
}

/// Streams frames into an animated GIF as they are rendered, so memory stays at one frame.
pub struct GifWriter {
    enc: image::codecs::gif::GifEncoder<std::io::BufWriter<std::fs::File>>,
    delay_ms: u32,
    dither: bool,
}

impl GifWriter {
    /// Creates `path` and writes the GIF header (infinite loop).
    pub fn create(path: &std::path::Path, fps: u32, dither: bool) -> image::ImageResult<Self> {
        let file = std::io::BufWriter::new(std::fs::File::create(path)?);
        let mut enc = image::codecs::gif::GifEncoder::new_with_speed(file, 10);
        enc.set_repeat(image::codecs::gif::Repeat::Infinite)?;
        Ok(Self { enc, delay_ms: gif_delay_ms(fps), dither })
    }

    /// Appends one frame. With `dither`, an ordered 4×4 Bayer pattern is added to the colors
    /// before the palette is chosen, which reduces banding in smooth gradients. Pixels with
    /// alpha below 128 become transparent.
    pub fn push(&mut self, frame: &image::RgbaImage) -> image::ImageResult<()> {
        let mut out = frame.clone();
        for (x, y, px) in out.enumerate_pixels_mut() {
            if self.dither {
                let t = BAYER4[(y as usize % 4) * 4 + x as usize % 4] as f32 / 16.0 - 0.5;
                for c in px.0[..3].iter_mut() {
                    *c = (*c as f32 + t * 8.0).round().clamp(0.0, 255.0) as u8;
                }
            }
            px.0[3] = if px.0[3] < 128 { 0 } else { 255 };
        }
        let delay = image::Delay::from_numer_denom_ms(self.delay_ms, 1);
        self.enc.encode_frame(image::Frame::from_parts(out, 0, 0, delay))
    }

    /// Writes the trailer and closes the file.
    pub fn finish(self) -> image::ImageResult<()> {
        drop(self.enc);
        Ok(())
    }
}

const BAYER4: [u8; 16] = [0, 8, 2, 10, 12, 4, 14, 6, 3, 11, 1, 9, 15, 7, 13, 5];
