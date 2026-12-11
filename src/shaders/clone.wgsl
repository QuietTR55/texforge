// Clone tool (screen-space source offset).
//
// 1. vs_uvmap/fs_uvmap: renders the visible surface into a viewport-sized map holding the
//    UV coordinate of whatever the camera sees at each screen pixel (z = 1 where covered).
// 2. fs_clone: like fs_apply_content, but the paint is not a color: for every texel under
//    the stroke mask it projects the texel's position to the screen, shifts it by the clone
//    offset, looks up the UV there and copies the layer's *pre-stroke* pixels from that UV.
// 3. fs_clone_uv (2D view): the source is a pure UV offset, so the texel's own UV is shifted
//    by `uv.xy` and the pre-stroke pixels are copied from there. No camera, no uv map.

struct CloneUniform {
    view_proj: mat4x4<f32>,
    viewport: vec4<f32>,   // width, height, offset x, offset y (pixels)
    params: vec4<f32>,     // stroke opacity, _, _, _
    channels: vec4<f32>,   // enabled: color, roughness, metallic, height
    uv: vec4<f32>,         // 2D view: source offset in UV (x, y), _, _ (z = 1 in UV mode)
    ext: vec4<f32>,        // emissive enabled, opacity enabled, normal enabled, _ (cloned with the color)
};

@group(0) @binding(0) var<uniform> cu: CloneUniform;

struct UvOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

@vertex
fn vs_uvmap(v: MeshIn) -> UvOut {
    var o: UvOut;
    o.clip = cu.view_proj * vec4<f32>(v.pos, 1.0);
    o.uv = v.uv;
    return o;
}

@fragment
fn fs_uvmap(i: UvOut) -> @location(0) vec4<f32> {
    return vec4<f32>(i.uv, 1.0, 1.0);
}

@group(0) @binding(1) var stroke: texture_2d<f32>;
@group(0) @binding(2) var base_a: texture_2d<f32>;
@group(0) @binding(3) var base_b: texture_2d<f32>;
@group(0) @binding(4) var base_h: texture_2d<f32>;
@group(0) @binding(5) var bake_pos: texture_2d<f32>;
@group(0) @binding(6) var uvmap: texture_2d<f32>;
@group(0) @binding(7) var samp: sampler;
// Emissive (rgb, coverage) and opacity (opacity, coverage) of the pre-stroke layer.
@group(0) @binding(8) var base_e: texture_2d<f32>;
@group(0) @binding(9) var base_o: texture_2d<f32>;
// Normal (rg encoded, a coverage) of the pre-stroke layer.
@group(0) @binding(10) var base_n: texture_2d<f32>;

// All six channels of a clone texel. The entry points below output one or the other: six color
// targets would exceed the default 32 bytes per sample, so the normal is a pass of its own.
struct CloneAll {
    a: vec4<f32>,
    b: vec4<f32>,
    h: vec4<f32>,
    e: vec4<f32>,
    o: vec4<f32>,
    n: vec4<f32>,
};

struct CloneOut {
    @location(0) a: vec4<f32>,
    @location(1) b: vec4<f32>,
    @location(2) h: vec4<f32>,
    @location(3) e: vec4<f32>,
    @location(4) o: vec4<f32>,
};

// Blends the sampled source texels (SA/SB/SH/SE/SO) into the current texels (A/B/H/E/O) under
// coverage cov. Emissive and opacity come along when the brush's flags are set.
fn clone_blend(A: vec4<f32>, B: vec4<f32>, H: vec4<f32>, E: vec4<f32>, O: vec4<f32>, N: vec4<f32>, SA: vec4<f32>, SB: vec4<f32>, SH: vec4<f32>, SE: vec4<f32>, SO: vec4<f32>, SN: vec4<f32>, cov: f32) -> CloneAll {
    var o: CloneAll;
    o.a = A;
    o.b = B;
    o.h = vec4<f32>(H.rg, 0.0, 1.0);
    o.e = E;
    o.o = O;
    o.n = N;
    if (cu.ext.z > 0.5) {
        o.n = over_color(SN.rgb, cov * SN.a, N.rgb, N.a);
    }
    if (cu.channels.x > 0.5) {
        o.a = over_color(SA.rgb, cov * SA.a, A.rgb, A.a);
    }
    if (cu.channels.y > 0.5) {
        let r = over_scalar(SB.x, cov * SB.z, B.x, B.z);
        o.b.x = r.x;
        o.b.z = r.y;
    }
    if (cu.channels.z > 0.5) {
        let r = over_scalar(SB.y, cov * SB.w, B.y, B.w);
        o.b.y = r.x;
        o.b.w = r.y;
    }
    if (cu.channels.w > 0.5) {
        let r = over_scalar(SH.x, cov * SH.y, H.x, H.y);
        o.h.x = r.x;
        o.h.y = r.y;
    }
    if (cu.ext.x > 0.5) {
        o.e = over_color(SE.rgb, cov * SE.a, E.rgb, E.a);
    }
    if (cu.ext.y > 0.5) {
        let r = over_scalar(SO.x, cov * SO.y, O.x, O.y);
        o.o = vec4<f32>(r.x, r.y, 0.0, 0.0);
    }
    return o;
}

fn fs_clone_at(frag: vec4<f32>) -> CloneAll {
    let p = vec2<i32>(frag.xy);
    let A = textureLoad(base_a, p, 0);
    let B = textureLoad(base_b, p, 0);
    let H = textureLoad(base_h, p, 0);
    let E = textureLoad(base_e, p, 0);
    let O = textureLoad(base_o, p, 0);
    let N = textureLoad(base_n, p, 0);
    var o: CloneAll;
    o.a = A;
    o.b = B;
    o.h = vec4<f32>(H.rg, 0.0, 1.0);
    o.e = E;
    o.o = O;
    o.n = N;

    let cov = clamp(textureLoad(stroke, p, 0).r * cu.params.x, 0.0, 1.0);
    if (cov <= 0.0) {
        return o;
    }
    let bp = textureLoad(bake_pos, p, 0);
    if (bp.w < 0.5) {
        return o;
    }
    let clip = cu.view_proj * vec4<f32>(bp.xyz, 1.0);
    if (clip.w <= 0.0) {
        return o;
    }
    let ndc = clip.xyz / clip.w;
    let sp = vec2<f32>((ndc.x * 0.5 + 0.5) * cu.viewport.x, (0.5 - ndc.y * 0.5) * cu.viewport.y) + cu.viewport.zw;
    if (sp.x < 0.0 || sp.y < 0.0 || sp.x >= cu.viewport.x || sp.y >= cu.viewport.y) {
        return o;
    }
    let m = textureLoad(uvmap, vec2<i32>(sp), 0);
    if (m.z < 0.5) {
        return o;
    }
    let SA = textureSampleLevel(base_a, samp, m.xy, 0.0);
    let SB = textureSampleLevel(base_b, samp, m.xy, 0.0);
    let SH = textureSampleLevel(base_h, samp, m.xy, 0.0);
    let SE = textureSampleLevel(base_e, samp, m.xy, 0.0);
    let SO = textureSampleLevel(base_o, samp, m.xy, 0.0);
    let SN = textureSampleLevel(base_n, samp, m.xy, 0.0);
    return clone_blend(A, B, H, E, O, N, SA, SB, SH, SE, SO, SN, cov);
}

// 2D view: the texel's UV is its center in the layer; the source is that UV plus the offset.
// Sources outside the texture are skipped (the 3D path skips off-screen sources the same way).
fn fs_clone_uv_at(frag: vec4<f32>) -> CloneAll {
    let p = vec2<i32>(frag.xy);
    let A = textureLoad(base_a, p, 0);
    let B = textureLoad(base_b, p, 0);
    let H = textureLoad(base_h, p, 0);
    let E = textureLoad(base_e, p, 0);
    let O = textureLoad(base_o, p, 0);
    let N = textureLoad(base_n, p, 0);
    var o: CloneAll;
    o.a = A;
    o.b = B;
    o.h = vec4<f32>(H.rg, 0.0, 1.0);
    o.e = E;
    o.o = O;
    o.n = N;

    let cov = clamp(textureLoad(stroke, p, 0).r * cu.params.x, 0.0, 1.0);
    if (cov <= 0.0) {
        return o;
    }
    let dims = vec2<f32>(textureDimensions(base_a));
    let uv = (vec2<f32>(p) + vec2<f32>(0.5, 0.5)) / dims;
    let src = uv + cu.uv.xy;
    if (any(src < vec2<f32>(0.0, 0.0)) || any(src >= vec2<f32>(1.0, 1.0))) {
        return o;
    }
    let SA = textureSampleLevel(base_a, samp, src, 0.0);
    let SB = textureSampleLevel(base_b, samp, src, 0.0);
    let SH = textureSampleLevel(base_h, samp, src, 0.0);
    let SE = textureSampleLevel(base_e, samp, src, 0.0);
    let SO = textureSampleLevel(base_o, samp, src, 0.0);
    let SN = textureSampleLevel(base_n, samp, src, 0.0);
    return clone_blend(A, B, H, E, O, N, SA, SB, SH, SE, SO, SN, cov);
}

@fragment
fn fs_clone(@builtin(position) frag: vec4<f32>) -> CloneOut {
    let c = fs_clone_at(frag);
    var o: CloneOut;
    o.a = c.a;
    o.b = c.b;
    o.h = c.h;
    o.e = c.e;
    o.o = c.o;
    return o;
}

@fragment
fn fs_clone_n(@builtin(position) frag: vec4<f32>) -> @location(0) vec4<f32> {
    return fs_clone_at(frag).n;
}

@fragment
fn fs_clone_uv(@builtin(position) frag: vec4<f32>) -> CloneOut {
    let c = fs_clone_uv_at(frag);
    var o: CloneOut;
    o.a = c.a;
    o.b = c.b;
    o.h = c.h;
    o.e = c.e;
    o.o = c.o;
    return o;
}

@fragment
fn fs_clone_uv_n(@builtin(position) frag: vec4<f32>) -> @location(0) vec4<f32> {
    return fs_clone_uv_at(frag).n;
}
