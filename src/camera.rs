use glam::{Mat4, Vec3};
use serde::{Deserialize, Serialize};
use std::f32::consts::{PI, TAU};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct OrbitCamera {
    pub yaw: f32,
    pub pitch: f32,
    pub distance: f32,
    pub target: Vec3,
    pub fov_y: f32,
    /// Orthographic projection. The zoom `distance` still sets the scale: the view is as
    /// tall as a perspective view of the target plane would be, so toggling keeps the size.
    pub ortho: bool,
}

/// An orthographic camera sits this far from its target along the view axis. Only the
/// depth range depends on it (nothing in the image changes), so it is a constant.
const ORTHO_EYE_DISTANCE: f32 = 20.0;

impl Default for OrbitCamera {
    fn default() -> Self {
        OrbitCamera { yaw: 0.65, pitch: 0.42, distance: 3.6, target: Vec3::ZERO, fov_y: 40f32.to_radians(), ortho: false }
    }
}

impl OrbitCamera {
    /// Unit vector from the target towards the camera.
    pub fn view_dir(&self) -> Vec3 {
        Vec3::new(
            self.pitch.cos() * self.yaw.sin(),
            self.pitch.sin(),
            self.pitch.cos() * self.yaw.cos(),
        )
    }

    /// Where the camera is. For an orthographic camera this is a fixed distance back along
    /// the view axis; the zoom is the size of the view, not the distance.
    pub fn eye(&self) -> Vec3 {
        let d = if self.ortho { ORTHO_EYE_DISTANCE } else { self.distance };
        self.target + self.view_dir() * d
    }

    pub fn near(&self) -> f32 {
        if self.ortho {
            0.1
        } else {
            (self.distance * 0.02).max(0.001)
        }
    }

    pub fn far(&self) -> f32 {
        if self.ortho {
            ORTHO_EYE_DISTANCE * 3.0
        } else {
            self.distance * 4.0 + 10.0
        }
    }

    /// Half the height of the view at the target, in world units.
    pub fn half_height(&self) -> f32 {
        self.distance * (self.fov_y * 0.5).tan()
    }

    pub fn proj(&self, aspect: f32) -> Mat4 {
        let aspect = aspect.max(1e-3);
        if self.ortho {
            let h = self.half_height();
            glam::camera::rh::proj::directx::orthographic(-h * aspect, h * aspect, -h, h, self.near(), self.far())
        } else {
            glam::camera::rh::proj::directx::perspective(self.fov_y, aspect, self.near(), self.far())
        }
    }

    pub fn view(&self) -> Mat4 {
        glam::camera::rh::view::look_at_mat4(self.eye(), self.target, Vec3::Y)
    }

    pub fn view_proj(&self, aspect: f32) -> Mat4 {
        self.proj(aspect) * self.view()
    }

    /// Unit vectors (right, up, forward) of the camera.
    pub fn basis(&self) -> (Vec3, Vec3, Vec3) {
        let fwd = -self.view_dir();
        let right = fwd.cross(Vec3::Y).normalize_or(Vec3::X);
        (right, right.cross(fwd), fwd)
    }

    /// World-space ray (origin, unit direction) through a viewport pixel.
    pub fn ray(&self, x: f32, y: f32, width: f32, height: f32) -> (Vec3, Vec3) {
        let inv = self.view_proj(width / height.max(1.0)).inverse();
        let ndc_x = x / width * 2.0 - 1.0;
        let ndc_y = 1.0 - y / height * 2.0;
        let near = inv.project_point3(Vec3::new(ndc_x, ndc_y, 0.0));
        let far = inv.project_point3(Vec3::new(ndc_x, ndc_y, 1.0));
        (near, (far - near).normalize())
    }

    pub fn orbit(&mut self, dx: f32, dy: f32) {
        self.yaw -= dx * 0.008;
        self.pitch = (self.pitch + dy * 0.008).clamp(-1.55, 1.55);
    }

    /// Pans by a screen-space delta in pixels.
    pub fn pan(&mut self, dx: f32, dy: f32, viewport_height: f32) {
        let (right, up, _) = self.basis();
        let world_per_px = 2.0 * self.half_height() / viewport_height.max(1.0);
        self.target += (-right * dx + up * dy) * world_per_px;
    }

    pub fn zoom(&mut self, scroll: f32) {
        self.distance = (self.distance * (-scroll * 0.0015).exp()).clamp(0.05, 100.0);
    }

    /// Snaps to an axis view, keeping distance and target. `axis`: 0 = front (+Z),
    /// 1 = right (+X), 2 = top (+Y); `opposite` looks from the other side.
    pub fn axis_view(&mut self, axis: usize, opposite: bool) {
        let flip = if opposite { std::f32::consts::PI } else { 0.0 };
        match axis {
            0 => (self.yaw, self.pitch) = (flip, 0.0),
            1 => (self.yaw, self.pitch) = (std::f32::consts::FRAC_PI_2 + flip, 0.0),
            _ => (self.yaw, self.pitch) = (0.0, if opposite { -1.55 } else { 1.55 }),
        }
    }

    pub fn frame(&mut self) {
        let d = OrbitCamera::default();
        self.target = d.target;
        self.distance = d.distance;
    }

    /// Fits a bounding sphere in the view with a little margin: centers on it and sets the
    /// zoom so that it fits both the width and the height of the viewport.
    pub fn frame_sphere(&mut self, center: Vec3, radius: f32, aspect: f32) {
        let radius = radius.max(1e-3) * 1.08;
        let narrow = aspect.clamp(1e-3, 1.0);
        let half_tan = (self.fov_y * 0.5).tan();
        self.target = center;
        self.distance = if self.ortho {
            radius / (half_tan * narrow)
        } else {
            // The sphere must fit the narrower of the two half-angles.
            radius / (half_tan * narrow).atan().sin()
        }
        .clamp(0.05, 100.0);
    }

    /// Makes `p` the orbit target (the view re-centers on it), keeping orientation and zoom.
    pub fn focus_point(&mut self, p: Vec3) {
        self.target = p;
    }
}

/// A named saved view. Plain numbers, so it serializes without glam's serde feature.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CameraBookmark {
    pub name: String,
    pub target: [f32; 3],
    pub yaw: f32,
    pub pitch: f32,
    pub distance: f32,
    /// Vertical field of view in radians.
    pub fov_y: f32,
    pub ortho: bool,
}

impl CameraBookmark {
    pub fn capture(name: &str, cam: &OrbitCamera) -> Self {
        CameraBookmark {
            name: name.to_owned(),
            target: cam.target.to_array(),
            yaw: cam.yaw,
            pitch: cam.pitch,
            distance: cam.distance,
            fov_y: cam.fov_y,
            ortho: cam.ortho,
        }
    }

    pub fn camera(&self) -> OrbitCamera {
        OrbitCamera {
            yaw: self.yaw,
            pitch: self.pitch,
            distance: self.distance,
            target: Vec3::from_array(self.target),
            fov_y: self.fov_y,
            ortho: self.ortho,
        }
    }
}

/// The view between `a` (t = 0) and `b` (t = 1). Yaw turns the short way round, so 350° to
/// 10° passes 0°. At t = 1 the result is exactly `b`.
pub fn blend(a: &OrbitCamera, b: &OrbitCamera, t: f32) -> OrbitCamera {
    let t = t.clamp(0.0, 1.0);
    if t >= 1.0 {
        return *b;
    }
    let dyaw = (b.yaw - a.yaw + PI).rem_euclid(TAU) - PI;
    OrbitCamera {
        yaw: a.yaw + dyaw * t,
        pitch: a.pitch + (b.pitch - a.pitch) * t,
        distance: a.distance + (b.distance - a.distance) * t,
        target: a.target.lerp(b.target, t),
        fov_y: a.fov_y + (b.fov_y - a.fov_y) * t,
        ortho: if t < 0.5 { a.ortho } else { b.ortho },
    }
}
