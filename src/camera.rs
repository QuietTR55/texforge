use glam::{Mat4, Vec3};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct OrbitCamera {
    pub yaw: f32,
    pub pitch: f32,
    pub distance: f32,
    pub target: Vec3,
    pub fov_y: f32,
}

impl Default for OrbitCamera {
    fn default() -> Self {
        OrbitCamera { yaw: 0.65, pitch: 0.42, distance: 3.6, target: Vec3::ZERO, fov_y: 40f32.to_radians() }
    }
}

impl OrbitCamera {
    pub fn eye(&self) -> Vec3 {
        let dir = Vec3::new(
            self.pitch.cos() * self.yaw.sin(),
            self.pitch.sin(),
            self.pitch.cos() * self.yaw.cos(),
        );
        self.target + dir * self.distance
    }

    pub fn near(&self) -> f32 {
        (self.distance * 0.02).max(0.001)
    }

    pub fn far(&self) -> f32 {
        self.distance * 4.0 + 10.0
    }

    pub fn view_proj(&self, aspect: f32) -> Mat4 {
        let view = glam::camera::rh::view::look_at_mat4(self.eye(), self.target, Vec3::Y);
        let proj = glam::camera::rh::proj::directx::perspective(self.fov_y, aspect.max(1e-3), self.near(), self.far());
        proj * view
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
        let eye = self.eye();
        let fwd = (self.target - eye).normalize();
        let right = fwd.cross(Vec3::Y).normalize_or(Vec3::X);
        let up = right.cross(fwd);
        let world_per_px = 2.0 * self.distance * (self.fov_y * 0.5).tan() / viewport_height.max(1.0);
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
}
