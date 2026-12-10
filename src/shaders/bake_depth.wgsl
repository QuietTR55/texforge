// Depth-only pass of the mesh map bakes: the mesh seen from one direction through an
// orthographic camera.

struct DepthCam {
    view_proj: mat4x4<f32>,
};
@group(0) @binding(0) var<uniform> dcam: DepthCam;

@vertex
fn vs_depth(v: MeshIn) -> @builtin(position) vec4<f32> {
    return dcam.view_proj * vec4<f32>(v.pos, 1.0);
}
