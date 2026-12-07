// Projection painting.
//
// 1. vs_dab/fs_dab: the mesh is rasterized in UV space once per dab (instanced).
//    Each texel projects its 3D position through the camera used for the last
//    viewport render, tests it against the brush circle and the viewport depth
//    buffer, and accumulates coverage into the stroke mask ("over" blending).
// 2. fs_apply_*: composes "layer before stroke" + stroke mask * opacity into the layer.

const MAX_DABS: u32 = 128u;

struct PaintUniform {
    view_proj: mat4x4<f32>,
    cam_pos: vec4<f32>,
    viewport: vec4<f32>,   // width, height, near, far
    params: vec4<f32>,     // hardness, angle_fade, _, _
    dabs: array<vec4<f32>, 128>, // x, y (pixels), radius (pixels), strength
};

@group(0) @binding(0) var<uniform> pu: PaintUniform;
@group(0) @binding(1) var scene_depth: texture_depth_2d;

struct DabOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) world: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) @interpolate(flat) dab: u32,
};

@vertex
fn vs_dab(v: MeshIn, @builtin(instance_index) inst: u32) -> DabOut {
    var o: DabOut;
    o.clip = uv_to_clip(v.uv);
    o.world = v.pos;
    o.normal = v.normal;
    o.dab = min(inst, MAX_DABS - 1u);
    return o;
}

fn linear_depth(d: f32, n: f32, f: f32) -> f32 {
    return n * f / (f - d * (f - n));
}

@fragment
fn fs_dab(i: DabOut) -> @location(0) vec4<f32> {
    let dab = pu.dabs[i.dab];
    let clip = pu.view_proj * vec4<f32>(i.world, 1.0);
    if (clip.w <= 0.0) {
        discard;
    }
    let ndc = clip.xyz / clip.w;
    if (abs(ndc.x) > 1.0 || abs(ndc.y) > 1.0) {
        discard;
    }
    let sp = vec2<f32>((ndc.x * 0.5 + 0.5) * pu.viewport.x, (0.5 - ndc.y * 0.5) * pu.viewport.y);
    let dist = distance(sp, dab.xy) / max(dab.z, 0.5);
    if (dist >= 1.0) {
        discard;
    }
    // Visibility: compare with what the camera actually sees.
    let max_px = vec2<i32>(pu.viewport.xy) - vec2<i32>(1, 1);
    let px = clamp(vec2<i32>(sp), vec2<i32>(0, 0), max_px);
    let sd = textureLoad(scene_depth, px, 0);
    let lin_scene = linear_depth(sd, pu.viewport.z, pu.viewport.w);
    let lin_frag = linear_depth(ndc.z, pu.viewport.z, pu.viewport.w);
    if (lin_frag > lin_scene * 1.01 + 0.002) {
        discard;
    }
    let view_dir = normalize(pu.cam_pos.xyz - i.world);
    let facing = dot(normalize(i.normal), view_dir);
    if (facing <= 0.0) {
        discard;
    }
    let fade = smoothstep(0.0, max(pu.params.y, 0.001), facing);
    let h = clamp(pu.params.x, 0.0, 0.999);
    let falloff = 1.0 - smoothstep(h, 1.0, dist);
    let a = clamp(falloff * dab.w * fade, 0.0, 1.0);
    return vec4<f32>(a, a, a, a);
}

