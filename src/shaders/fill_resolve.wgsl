// Resolves an image / procedural fill layer into per-texel material channels, in the same
// layout paint layers use, so the composite pass reads them like painted pixels.
//   target 0 (A): color rgb (sRGB), color enabled
//   target 1 (B): roughness, metallic, roughness enabled, metallic enabled
//   target 2 (H): height, height enabled
//   target 3 (E): emissive rgb, emissive enabled (constant from the material)
//   target 4 (O): opacity, opacity enabled (constant from the material)

struct FillUniform {
    color: vec4<f32>,   // constant sRGB color, color enabled
    vals: vec4<f32>,    // constant roughness, metallic, height, projection (0 UV, 1 triplanar)
    en: vec4<f32>,      // roughness, metallic, height enabled, triplanar sharpness
    xform: vec4<f32>,   // tiling x, y, offset x, y
    xform2: vec4<f32>,  // cos(rotation), sin(rotation), triplanar scale, _
    kinds: vec4<f32>,   // per channel (color, roughness, metallic, height): 0 constant, 1 image, 2 procedural
    chan: array<vec4<f32>, 4>, // per channel: procedural kind, procedural scale, contrast, invert
    ext: vec4<f32>,     // constant emissive rgb, emissive enabled
    ext2: vec4<f32>,    // constant opacity, opacity enabled, _, _
};

@group(0) @binding(0) var<uniform> fu: FillUniform;
@group(0) @binding(1) var bake0: texture_2d<f32>;
@group(0) @binding(2) var bake1: texture_2d<f32>;
@group(0) @binding(3) var img0: texture_2d<f32>;
@group(0) @binding(4) var img1: texture_2d<f32>;
@group(0) @binding(5) var img2: texture_2d<f32>;
@group(0) @binding(6) var img3: texture_2d<f32>;
@group(0) @binding(7) var samp: sampler;

fn rot2(v: vec2<f32>) -> vec2<f32> {
    return vec2<f32>(fu.xform2.x * v.x - fu.xform2.y * v.y, fu.xform2.y * v.x + fu.xform2.x * v.y);
}

fn sample_img(c: i32, uv: vec2<f32>, ddx: vec2<f32>, ddy: vec2<f32>) -> vec4<f32> {
    switch c {
        case 0: { return textureSampleGrad(img0, samp, uv, ddx, ddy); }
        case 1: { return textureSampleGrad(img1, samp, uv, ddx, ddy); }
        case 2: { return textureSampleGrad(img2, samp, uv, ddx, ddy); }
        default: { return textureSampleGrad(img3, samp, uv, ddx, ddy); }
    }
}

fn kind_of(c: i32) -> u32 {
    return u32(fu.kinds[c] + 0.5);
}

fn cells3(p: vec3<f32>) -> f32 {
    let i = floor(p);
    let f = fract(p);
    var best = 8.0;
    for (var z = -1; z <= 1; z = z + 1) {
        for (var y = -1; y <= 1; y = y + 1) {
            for (var x = -1; x <= 1; x = x + 1) {
                let o = vec3<f32>(f32(x), f32(y), f32(z));
                let c = i + o;
                let j = vec3<f32>(hash3(c), hash3(c + vec3<f32>(17.3, 5.1, 9.7)), hash3(c + vec3<f32>(3.9, 23.7, 41.3)));
                let d = o + j - f;
                best = min(best, dot(d, d));
            }
        }
    }
    return clamp(1.0 - sqrt(best), 0.0, 1.0);
}

fn procedural(kind: u32, q: vec3<f32>) -> f32 {
    switch kind {
        case 1u: { return cells3(q); }
        case 2u: { return fbm(q); }
        default: { return value_noise(q); }
    }
}

struct FillOut {
    @location(0) a: vec4<f32>,
    @location(1) b: vec4<f32>,
    @location(2) h: vec4<f32>,
    @location(3) e: vec4<f32>,
    @location(4) o: vec4<f32>,
};

@fragment
fn fs_resolve(@builtin(position) frag: vec4<f32>) -> FillOut {
    let p = vec2<i32>(frag.xy);
    let res = vec2<f32>(textureDimensions(bake0));
    let uv = frag.xy / res;
    let pos = textureLoad(bake0, p, 0).xyz;
    let nrm = textureLoad(bake1, p, 0).xyz;
    // Derivatives of the object-space position (per texel), for mip selection. Taken before
    // any branching. Texels at UV seams see a jump: the cap keeps that to a mild blur.
    var dpx = dpdx(pos);
    var dpy = dpdy(pos);
    let cap = 12.0 / res.x;
    if (length(dpx) > cap) { dpx = dpx * (cap / length(dpx)); }
    if (length(dpy) > cap) { dpy = dpy * (cap / length(dpy)); }

    let tri = fu.vals.w > 0.5;
    let tiling = fu.xform.xy;
    let offset = fu.xform.zw;
    let tscale = fu.xform2.z;
    let sharp = fu.en.w;

    // UV projection
    // Tiles start at the UV origin; rotation turns the pattern about the middle of the map.
    let uv_t = rot2((uv - 0.5) * tiling) + 0.5 * tiling + offset;
    let uv_dx = rot2(vec2<f32>(1.0 / res.x, 0.0) * tiling);
    let uv_dy = rot2(vec2<f32>(0.0, 1.0 / res.y) * tiling);

    // Triplanar projection
    var w = pow(abs(nrm) + vec3<f32>(1e-4), vec3<f32>(sharp));
    w = w / (w.x + w.y + w.z);
    let sg = select(vec3<f32>(-1.0), vec3<f32>(1.0), nrm >= vec3<f32>(0.0));
    let cx = vec2<f32>(pos.z * sg.x, pos.y) * tscale;
    let cy = vec2<f32>(pos.x * sg.y, pos.z) * tscale;
    let cz = vec2<f32>(pos.x * sg.z, pos.y) * tscale;
    let xx = rot2(cx) + offset;
    let xy = rot2(cy) + offset;
    let xz = rot2(cz) + offset;
    let gx = vec4<f32>(dpx.z * sg.x, dpx.y, dpy.z * sg.x, dpy.y) * tscale;
    let gy = vec4<f32>(dpx.x * sg.y, dpx.z, dpy.x * sg.y, dpy.z) * tscale;
    let gz = vec4<f32>(dpx.x * sg.z, dpx.y, dpy.x * sg.z, dpy.y) * tscale;

    // Procedural pattern coordinates: UV space, or object space in triplanar mode (3D, so it
    // has no seams).
    var pq = vec3<f32>(rot2(uv - 0.5) + 0.5 + offset, 0.31);
    if (tri) {
        pq = pos;
    }

    var values = array<vec4<f32>, 4>(vec4<f32>(0.0), vec4<f32>(0.0), vec4<f32>(0.0), vec4<f32>(0.0));
    for (var c = 0; c < 4; c = c + 1) {
        let kind = kind_of(c);
        var v = vec4<f32>(0.0);
        if (kind == 1u) {
            if (tri) {
                v = sample_img(c, xx, rot2(gx.xy), rot2(gx.zw)) * w.x
                  + sample_img(c, xy, rot2(gy.xy), rot2(gy.zw)) * w.y
                  + sample_img(c, xz, rot2(gz.xy), rot2(gz.zw)) * w.z;
            } else {
                v = sample_img(c, uv_t, uv_dx, uv_dy);
            }
            if (fu.chan[c].w > 0.5) {
                v = vec4<f32>(1.0 - v.rgb, v.a);
            }
            // Luminance for the scalar channels.
            let l = dot(v.rgb, vec3<f32>(0.299, 0.587, 0.114));
            v = vec4<f32>(v.rgb, l);
        } else if (kind == 2u) {
            var n = procedural(u32(fu.chan[c].x + 0.5), pq * fu.chan[c].y);
            if (fu.chan[c].w > 0.5) {
                n = 1.0 - n;
            }
            v = vec4<f32>(n, n, n, n);
        }
        values[c] = v;
    }

    // Color: constant, the image's color, or the constant color modulated by a pattern.
    var color = fu.color.rgb;
    let ck = kind_of(0);
    if (ck == 1u) {
        color = values[0].rgb;
    } else if (ck == 2u) {
        color = fu.color.rgb * values[0].a;
    }

    // Scalar channels.
    var s = vec3<f32>(fu.vals.x, fu.vals.y, fu.vals.z);
    for (var c = 1; c < 4; c = c + 1) {
        if (kind_of(c) != 0u) {
            let l = values[c].a;
            s[c - 1] = clamp((l - 0.5) * fu.chan[c].z + 0.5, 0.0, 1.0);
        }
    }

    var o: FillOut;
    o.a = vec4<f32>(color, fu.color.w);
    o.b = vec4<f32>(s.x, s.y, fu.en.x, fu.en.y);
    o.h = vec4<f32>(s.z, fu.en.z, 0.0, 0.0);
    o.e = fu.ext;
    o.o = vec4<f32>(fu.ext2.x, fu.ext2.y, 0.0, 0.0);
    return o;
}
