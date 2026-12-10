// Directional shadow map: the mesh rendered as depth from the light.

struct ShadowUniform {
    light_vp: mat4x4<f32>,
};

@group(0) @binding(0) var<uniform> su: ShadowUniform;

@vertex
fn vs_shadow(v: MeshIn) -> @builtin(position) vec4<f32> {
    return su.light_vp * vec4<f32>(v.pos, 1.0);
}
