// Directional shadow map: the mesh rendered as depth from the light.

struct ShadowUniform {
    light_vp: mat4x4<f32>,
    // x: 1 when texels with opacity below 0.5 must not cast a shadow (Cutout and Blend), else 0.
    flags: vec4<f32>,
};

@group(0) @binding(0) var<uniform> su: ShadowUniform;
// The composited material (`mat2`, opacity in alpha), read with textureLoad.
@group(0) @binding(1) var mat2: texture_2d<f32>;

struct ShadowOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

@vertex
fn vs_shadow(v: MeshIn) -> ShadowOut {
    var o: ShadowOut;
    o.clip = su.light_vp * vec4<f32>(v.pos, 1.0);
    o.uv = v.uv;
    return o;
}

// Transparent texels let the light through, as in the viewport's cutout rule.
@fragment
fn fs_shadow(i: ShadowOut) {
    if (su.flags.x > 0.5) {
        let d = vec2<i32>(textureDimensions(mat2));
        let t = clamp(vec2<i32>(i.uv * vec2<f32>(d)), vec2<i32>(0), d - vec2<i32>(1));
        if (textureLoad(mat2, t, 0).a < 0.5) {
            discard;
        }
    }
}
