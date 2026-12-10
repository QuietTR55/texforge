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
    cam_pos: vec4<f32>,    // w = 1: camera position; w = 0 (orthographic): unit direction towards the camera
    viewport: vec4<f32>,   // width, height, near, far
    params: vec4<f32>,     // hardness, angle_fade, symmetry axes (bits), uv mode (1 = 2D view)
    alpha: vec4<f32>,      // brush alpha enabled, alpha size (texels), orthographic (1/0), _
    dabs: array<vec4<f32>, 128>,  // x, y (pixels), radius (pixels), strength
    dabs2: array<vec4<f32>, 128>, // rotation (radians), _, _, _
    stencil: array<vec4<f32>, 3>, // [center x, y, size x, y (px)], [cos, sin, enabled, flags (1 tile, 2 invert)], [strength, _, _, _]; in pixels of the panel being painted
};

@group(0) @binding(0) var<uniform> pu: PaintUniform;
@group(0) @binding(1) var scene_depth: texture_depth_2d;
@group(0) @binding(2) var brush_alpha: texture_2d<f32>;
@group(0) @binding(3) var alpha_samp: sampler;
@group(0) @binding(4) var stencil_tex: texture_2d<f32>;

struct DabOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) world: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) @interpolate(flat) dab: u32,
    @location(3) uv: vec2<f32>,
};

@vertex
fn vs_dab(v: MeshIn, @builtin(instance_index) inst: u32) -> DabOut {
    var o: DabOut;
    o.clip = uv_to_clip(v.uv);
    o.world = v.pos;
    o.normal = v.normal;
    o.dab = min(inst, MAX_DABS - 1u);
    o.uv = v.uv;
    return o;
}

fn linear_depth(d: f32, n: f32, f: f32) -> f32 {
    if (pu.alpha.z > 0.5) {
        return n + d * (f - n); // orthographic: depth is linear already
    }
    return n * f / (f - d * (f - n));
}

// Stencil: how much paint passes at a pixel of the panel being painted (1 when no stencil is set).
// `sp` is a 3D viewport pixel, or a 2D view pixel in UV mode; each view has its own placement.
fn stencil_at(sp: vec2<f32>) -> f32 {
    if (pu.stencil[1].z < 0.5) {
        return 1.0;
    }
    let c = pu.stencil[1].x;
    let s = pu.stencil[1].y;
    let d = sp - pu.stencil[0].xy;
    let local = vec2<f32>(c * d.x + s * d.y, -s * d.x + c * d.y) / pu.stencil[0].zw + vec2<f32>(0.5, 0.5);
    let flags = u32(pu.stencil[1].w + 0.5);
    var v = 0.0;
    if ((flags & 1u) != 0u) {
        v = textureSampleLevel(stencil_tex, alpha_samp, fract(local), 0.0).r;
    } else if (all(local >= vec2<f32>(0.0, 0.0)) && all(local < vec2<f32>(1.0, 1.0))) {
        v = textureSampleLevel(stencil_tex, alpha_samp, local, 0.0).r;
    }
    if ((flags & 2u) != 0u) {
        v = 1.0 - v;
    }
    return mix(1.0, v, pu.stencil[2].x);
}

// Brush coverage of one surface point (0 when outside the brush, hidden or back-facing).
fn coverage(world: vec3<f32>, normal: vec3<f32>, uv: vec2<f32>, dab: vec4<f32>, angle: f32) -> f32 {
    // 2D view: the texel's "screen" position is its UV mapped through the 2D view
    // (cam_pos = offset x, offset y, pixels per UV unit); no depth test, no facing.
    let uv_mode = pu.params.w > 0.5;
    var sp = uv * pu.cam_pos.z + pu.cam_pos.xy;
    var ndc = vec3<f32>(0.0);
    if (!uv_mode) {
        let clip = pu.view_proj * vec4<f32>(world, 1.0);
        if (clip.w <= 0.0) { // behind a perspective camera
            return 0.0;
        }
        ndc = clip.xyz / clip.w;
        if (abs(ndc.x) > 1.0 || abs(ndc.y) > 1.0) {
            return 0.0;
        }
        sp = vec2<f32>((ndc.x * 0.5 + 0.5) * pu.viewport.x, (0.5 - ndc.y * 0.5) * pu.viewport.y);
    }
    let radius = max(dab.z, 0.5);
    let dist = distance(sp, dab.xy) / radius;
    let use_alpha = pu.alpha.x > 0.5;
    // With an alpha the stamp is a rotated square (its image corners reach past the
    // circle); without one it's the round brush.
    var shape = 1.0;
    if (use_alpha) {
        let d = (sp - dab.xy) / radius;
        let c = cos(angle);
        let s = sin(angle);
        let local = vec2<f32>(c * d.x + s * d.y, -s * d.x + c * d.y);
        if (abs(local.x) >= 1.0 || abs(local.y) >= 1.0) {
            return 0.0;
        }
        // One stamp texel per screen pixel picks the mip level.
        let lod = max(log2(pu.alpha.y / (2.0 * radius)), 0.0);
        shape = textureSampleLevel(brush_alpha, alpha_samp, local * 0.5 + 0.5, lod).r;
        if (shape <= 0.0) {
            return 0.0;
        }
    } else if (dist >= 1.0) {
        return 0.0;
    }
    var fade = 1.0;
    if (!uv_mode) {
    // Visibility: compare with what the camera actually sees.
    let max_px = vec2<i32>(pu.viewport.xy) - vec2<i32>(1, 1);
    let px = clamp(vec2<i32>(sp), vec2<i32>(0, 0), max_px);
    let sd = textureLoad(scene_depth, px, 0);
    let lin_scene = linear_depth(sd, pu.viewport.z, pu.viewport.w);
    let lin_frag = linear_depth(ndc.z, pu.viewport.z, pu.viewport.w);
    if (lin_frag > lin_scene * 1.01 + 0.002) {
        return 0.0;
    }
    var view_dir = pu.cam_pos.xyz;
    if (pu.cam_pos.w > 0.5) {
        view_dir = normalize(pu.cam_pos.xyz - world);
    }
    let facing = dot(normalize(normal), view_dir);
    if (facing <= 0.0) {
        return 0.0;
    }
    fade = smoothstep(0.0, max(pu.params.y, 0.001), facing);
    }
    let h = clamp(pu.params.x, 0.0, 0.999);
    var falloff = 1.0 - smoothstep(h, 1.0, dist);
    if (use_alpha) {
        falloff = shape;
    }
    let stencil = stencil_at(sp);
    return clamp(falloff * dab.w * fade * stencil, 0.0, 1.0);
}

@fragment
fn fs_dab(i: DabOut) -> @location(0) vec4<f32> {
    let dab = pu.dabs[i.dab];
    let angle = pu.dabs2[i.dab].x;
    // Symmetry: params.z holds a bit per mirrored axis (1 = X, 2 = Y, 4 = Z). A texel is
    // painted when any of its mirror images is under the brush, so the stroke appears on
    // every side of the object's symmetry planes.
    let axes = u32(pu.params.z + 0.5);
    var a = 0.0;
    for (var m = 0u; m < 8u; m = m + 1u) {
        if ((m & axes) != m) {
            continue;
        }
        let s = vec3<f32>(
            select(1.0, -1.0, (m & 1u) != 0u),
            select(1.0, -1.0, (m & 2u) != 0u),
            select(1.0, -1.0, (m & 4u) != 0u),
        );
        a = max(a, coverage(i.world * s, i.normal * s, i.uv, dab, angle));
    }
    if (a <= 0.0) {
        discard;
    }
    return vec4<f32>(a, a, a, a);
}
