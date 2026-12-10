// UV seam overlay: the mesh's seam edges as lines over the viewport. Pulled towards the camera
// (like the wireframe) so they win the depth test against the surface they lie on.

struct SeamUniform {
    view_proj: mat4x4<f32>,
    color: vec4<f32>,
};

@group(0) @binding(0) var<uniform> seam: SeamUniform;

@vertex
fn vs_seam(v: MeshIn) -> @builtin(position) vec4<f32> {
    var clip = seam.view_proj * vec4<f32>(v.pos, 1.0);
    clip.z = clip.z - 0.0006 * clip.w;
    return clip;
}

@fragment
fn fs_seam() -> @location(0) vec4<f32> {
    return seam.color;
}
