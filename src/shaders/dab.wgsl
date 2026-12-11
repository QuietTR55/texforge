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
    alpha: vec4<f32>,      // brush alpha enabled, alpha size (texels), orthographic (1/0), geometry mask on (1/0)
    dabs: array<vec4<f32>, 128>,  // x, y (pixels), radius (pixels), strength
    dabs2: array<vec4<f32>, 128>, // rotation (radians), _, _, _
    stencil: array<vec4<f32>, 3>, // [center x, y, size x, y (px)], [cos, sin, enabled, flags (1 tile, 2 invert)], [strength, _, _, _]; in pixels of the panel being painted
    sym: array<vec4<f32>, 2>,     // [center xyz, radial copies (1 = off)], [radial axis (0 X, 1 Y, 2 Z), UV mirror U, UV mirror V, UV wrap]
    jit: array<vec4<f32>, 128>,   // per dab color / material offsets (dabjit pass): h, s, v, roughness
    jit2: array<vec4<f32>, 128>,  // per dab: metallic offset in x
};

@group(0) @binding(0) var<uniform> pu: PaintUniform;
@group(0) @binding(1) var scene_depth: texture_depth_2d;
@group(0) @binding(2) var brush_alpha: texture_2d<f32>;
@group(0) @binding(3) var alpha_samp: sampler;
@group(0) @binding(4) var stencil_tex: texture_2d<f32>;
@group(0) @binding(5) var paint_mask: texture_2d<f32>; // geometry mask: 1 where the texel may be painted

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

// Rotation by `ang` about the axis 0 = X, 1 = Y, 2 = Z (through the origin).
fn rot_axis(v: vec3<f32>, ang: f32, ax: u32) -> vec3<f32> {
    let c = cos(ang);
    let s = sin(ang);
    if (ax == 0u) {
        return vec3<f32>(v.x, c * v.y - s * v.z, s * v.y + c * v.z);
    }
    if (ax == 1u) {
        return vec3<f32>(c * v.x + s * v.z, v.y, -s * v.x + c * v.z);
    }
    return vec3<f32>(c * v.x - s * v.y, s * v.x + c * v.y, v.z);
}

// Geometry mask of the texel itself (the one being painted, not its mirror images).
fn paint_allowed(uv: vec2<f32>) -> bool {
    if (pu.alpha.w < 0.5) {
        return true;
    }
    if (any(uv < vec2<f32>(0.0, 0.0)) || any(uv >= vec2<f32>(1.0, 1.0))) {
        return false;
    }
    let dims = vec2<f32>(textureDimensions(paint_mask, 0));
    let texel = vec2<i32>(clamp(floor(uv * dims), vec2<f32>(0.0, 0.0), dims - vec2<f32>(1.0, 1.0)));
    return textureLoad(paint_mask, texel, 0).r > 0.5;
}

// The brush coverage of dab `i.dab` at this texel, over all mirror and radial images.
fn dab_cover(i: DabOut) -> f32 {
    let dab = pu.dabs[i.dab];
    let angle = pu.dabs2[i.dab].x;
    var a = 0.0;
    if (pu.params.w > 0.5) {
        // 2D view: a texel is painted when one of its images under the UV mirror (U and/or V
        // about 0.5) and the UV wrap (copies one tile away) is under the brush.
        let mirror = u32(pu.sym[1].y + 0.5) | (u32(pu.sym[1].z + 0.5) << 1u);
        let wrap = pu.sym[1].w > 0.5;
        var r = 0;
        if (wrap) {
            r = 1;
        }
        for (var m = 0u; m < 4u; m = m + 1u) {
            if ((m & mirror) != m) {
                continue;
            }
            var uv = i.uv;
            if ((m & 1u) != 0u) { uv.x = 1.0 - uv.x; }
            if ((m & 2u) != 0u) { uv.y = 1.0 - uv.y; }
            for (var dy = -r; dy <= r; dy = dy + 1) {
                for (var dx = -r; dx <= r; dx = dx + 1) {
                    let shifted = uv + vec2<f32>(f32(dx), f32(dy));
                    a = max(a, coverage(i.world, i.normal, shifted, dab, angle));
                }
            }
        }
    } else {
        // 3D: params.z holds a bit per mirrored axis (1 = X, 2 = Y, 4 = Z), mirrored through
        // `sym[0].xyz`; each mirror is then turned `copies` times about the radial axis. A
        // texel is painted when any of its images is under the brush.
        let axes = u32(pu.params.z + 0.5);
        let c = pu.sym[0].xyz;
        let copies = max(u32(pu.sym[0].w + 0.5), 1u);
        let ax = u32(pu.sym[1].x + 0.5);
        for (var m = 0u; m < 8u; m = m + 1u) {
            if ((m & axes) != m) {
                continue;
            }
            let s = vec3<f32>(
                select(1.0, -1.0, (m & 1u) != 0u),
                select(1.0, -1.0, (m & 2u) != 0u),
                select(1.0, -1.0, (m & 4u) != 0u),
            );
            let mw = (i.world - c) * s;
            let mn = i.normal * s;
            for (var k = 0u; k < copies; k = k + 1u) {
                let ang = f32(k) * 6.2831853 / f32(copies);
                let w = c + rot_axis(mw, ang, ax);
                let n = rot_axis(mn, ang, ax);
                a = max(a, coverage(w, n, i.uv, dab, angle));
            }
        }
    }
    return a;
}

@fragment
fn fs_dab(i: DabOut) -> @location(0) vec4<f32> {
    if (!paint_allowed(i.uv)) {
        discard;
    }
    let a = dab_cover(i);
    if (a <= 0.0) {
        discard;
    }
    return vec4<f32>(a, a, a, a);
}

// Per-dab variation map (`engine/dabjit.rs`): each texel takes the offsets of the last dab that
// covers it (no blending; the later draw wins). Offsets are in -1..1, stored as 0..1 unorm.
struct JitOut {
    @location(0) hsvr: vec4<f32>,
    @location(1) m: vec4<f32>,
};

@fragment
fn fs_jit(i: DabOut) -> JitOut {
    if (!paint_allowed(i.uv)) {
        discard;
    }
    let a = dab_cover(i);
    if (a <= 0.0) {
        discard;
    }
    var o: JitOut;
    o.hsvr = pu.jit[i.dab] * 0.5 + vec4<f32>(0.5);
    o.m = vec4<f32>(pu.jit2[i.dab].x * 0.5 + 0.5, 0.0, 0.0, 0.0);
    return o;
}

// Screen projection (`engine/screenproj.rs`): every texel whose projection lands inside the
// screen image (bound in the stencil slot, RGBA8, viewport pixels) is painted. Coverage is the
// image's alpha times the facing fade; color 1 carries the image's rgb (decals).
struct ScreenOut {
    @location(0) mask: vec4<f32>,
    @location(1) color: vec4<f32>,
};

@fragment
fn fs_screen(i: DabOut) -> ScreenOut {
    if (!paint_allowed(i.uv)) {
        discard;
    }
    let clip = pu.view_proj * vec4<f32>(i.world, 1.0);
    if (clip.w <= 0.0) {
        discard;
    }
    let ndc = clip.xyz / clip.w;
    if (abs(ndc.x) > 1.0 || abs(ndc.y) > 1.0) {
        discard;
    }
    let sp = vec2<f32>((ndc.x * 0.5 + 0.5) * pu.viewport.x, (0.5 - ndc.y * 0.5) * pu.viewport.y);
    let max_px = vec2<i32>(pu.viewport.xy) - vec2<i32>(1, 1);
    let px = clamp(vec2<i32>(sp), vec2<i32>(0, 0), max_px);
    let lin_scene = linear_depth(textureLoad(scene_depth, px, 0), pu.viewport.z, pu.viewport.w);
    let lin_frag = linear_depth(ndc.z, pu.viewport.z, pu.viewport.w);
    if (lin_frag > lin_scene * 1.01 + 0.002) {
        discard;
    }
    var view_dir = pu.cam_pos.xyz;
    if (pu.cam_pos.w > 0.5) {
        view_dir = normalize(pu.cam_pos.xyz - i.world);
    }
    let facing = dot(normalize(i.normal), view_dir);
    if (facing <= 0.0) {
        discard;
    }
    let fade = smoothstep(0.0, max(pu.params.y, 0.001), facing);
    let dims = vec2<f32>(textureDimensions(stencil_tex, 0));
    let texel = vec2<i32>(clamp(floor(sp / pu.viewport.xy * dims), vec2<f32>(0.0, 0.0), dims - vec2<f32>(1.0, 1.0)));
    let s = textureLoad(stencil_tex, texel, 0);
    let a = clamp(s.a * fade, 0.0, 1.0);
    if (a <= 0.0) {
        discard;
    }
    var o: ScreenOut;
    o.mask = vec4<f32>(a, a, a, a);
    o.color = vec4<f32>(s.rgb, 1.0);
    return o;
}
