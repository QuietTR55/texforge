// Polygon fill.
//
// vs_fill/fs_fill: rasterizes the chosen triangles in UV space into the stroke mask
//   (coverage 1). The normal apply pass then composes the brush material through it.
// vs_highlight/fs_highlight: draws the same triangles over the viewport as a tinted overlay.

@vertex
fn vs_fill(v: MeshIn) -> @builtin(position) vec4<f32> {
    return uv_to_clip(v.uv);
}

@fragment
fn fs_fill() -> @location(0) vec4<f32> {
    return vec4<f32>(1.0, 1.0, 1.0, 1.0);
}

struct HighlightUniform {
    view_proj: mat4x4<f32>,
    color: vec4<f32>,
};

@group(0) @binding(0) var<uniform> hl: HighlightUniform;

@vertex
fn vs_highlight(v: MeshIn) -> @builtin(position) vec4<f32> {
    var clip = hl.view_proj * vec4<f32>(v.pos, 1.0);
    // Pulled towards the camera so the overlay wins the depth test against its own surface.
    clip.z = clip.z - 0.0006 * clip.w;
    return clip;
}

@fragment
fn fs_highlight() -> @location(0) vec4<f32> {
    return hl.color;
}
