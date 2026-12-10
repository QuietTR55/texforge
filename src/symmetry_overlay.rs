//! Geometry of the symmetry guides: the mirror planes and radial axis of the brush symmetry in
//! the 3D viewport, and the U/V mirror lines of the 2D view. Plain math, so the editor draws
//! what these return (`app/brush.rs`) and the tests check it without a window.

use glam::{Mat4, Vec3};

/// Half the size of a drawn mirror plane or radial axis, in mesh units (the mesh has unit radius).
pub const GUIDE_EXTENT: f32 = 1.5;

/// The unit vector of each axis.
const AXES: [Vec3; 3] = [Vec3::X, Vec3::Y, Vec3::Z];

/// The mirror planes of the axes flagged in `mirror`, through `center`. Each plane's normal is
/// its axis, so the X mirror is the plane x = center.x. Each plane is returned as four corners
/// in order around the square.
pub fn mirror_planes(center: [f32; 3], mirror: [bool; 3], extent: f32) -> Vec<[[f32; 3]; 4]> {
    let c = Vec3::from(center);
    (0..3)
        .filter(|&axis| mirror[axis])
        .map(|axis| {
            let (u, v) = (AXES[(axis + 1) % 3] * extent, AXES[(axis + 2) % 3] * extent);
            [c - u - v, c + u - v, c + u + v, c - u + v].map(|p| p.to_array())
        })
        .collect()
}

/// The radial symmetry axis through `center`, as its two endpoints. None when `axis` is not
/// 0, 1 or 2.
pub fn radial_axis(center: [f32; 3], axis: u8, extent: f32) -> Option<([f32; 3], [f32; 3])> {
    let dir = *AXES.get(axis as usize)? * extent;
    let c = Vec3::from(center);
    Some(((c - dir).to_array(), (c + dir).to_array()))
}

/// Screen position (in the same units as `size`, origin at the top left) of a world point,
/// using the same convention as the mesh's screen picking. None when the point is behind the
/// camera.
pub fn project(view_proj: Mat4, p: [f32; 3], size: [f32; 2]) -> Option<[f32; 2]> {
    let clip = view_proj * Vec3::from(p).extend(1.0);
    if clip.w <= 0.0 {
        return None;
    }
    let ndc = clip.truncate() / clip.w;
    Some([(ndc.x * 0.5 + 0.5) * size[0], (0.5 - ndc.y * 0.5) * size[1]])
}

/// The UV mirror lines of the 2D view as segments in UV space: U = 0.5 (vertical) and V = 0.5
/// (horizontal), for the flags that are on.
pub fn uv_mirror_lines(uv_mirror: [bool; 2]) -> Vec<([f32; 2], [f32; 2])> {
    let mut out = Vec::new();
    if uv_mirror[0] {
        out.push(([0.5, 0.0], [0.5, 1.0]));
    }
    if uv_mirror[1] {
        out.push(([0.0, 0.5], [1.0, 0.5]));
    }
    out
}
