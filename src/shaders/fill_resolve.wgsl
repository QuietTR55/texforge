// Resolves an image / procedural fill layer into per-texel material channels, in the same
// layout paint layers use, so the composite pass reads them like painted pixels.
//   target 0 (A): color rgb (sRGB), color enabled
//   target 1 (B): roughness, metallic, roughness enabled, metallic enabled
//   target 2 (H): height, height enabled
//   target 3 (E): emissive rgb, emissive enabled (constant from the material)
//   target 4 (O): opacity, opacity enabled (constant from the material)
//   target 5 (N): normal xy as stored (rg, encoded like a paint layer's), coverage (a); the
//                 normal map is an image only, and its tangent-space xy is taken as is
// Channels 0..6 in `kind_of` / `chan_of` order: color, roughness, metallic, height, emissive
// (rgb), opacity. Emissive and opacity can come from images or patterns too. Channel 6 is
// the normal map (`kinds2.w` = 1 when it is enabled; it is always sampled as an image).

struct FillUniform {
    color: vec4<f32>,   // constant sRGB color, color enabled
    vals: vec4<f32>,    // constant roughness, metallic, height, projection (0 UV, 1 triplanar, 2 planar, 3 spherical, 4 cylindrical)
    en: vec4<f32>,      // roughness, metallic, height enabled, triplanar sharpness
    xform: vec4<f32>,   // tiling x, y, offset x, y
    xform2: vec4<f32>,  // cos(rotation), sin(rotation), triplanar scale, projection axis (0 X, 1 Y, 2 Z)
    kinds: vec4<f32>,   // per channel (color, roughness, metallic, height): 0 constant, 1 image, 2 procedural
    chan: array<vec4<f32>, 4>, // per channel: procedural kind, procedural scale, contrast, invert
    ext: vec4<f32>,     // constant emissive rgb, emissive enabled
    ext2: vec4<f32>,    // constant opacity, opacity enabled, _, _
    pxf: array<vec4<f32>, 3>, // object-space rotation matrix rows (xyz)
    pcenter: vec4<f32>, // object-space projection center (xyz)
    pstretch: vec4<f32>, // object-space per-axis stretch (xyz)
    kinds2: vec4<f32>,  // emissive, opacity: kind as above (x, y); normal: strength (z), enabled (w)
    chan2: array<vec4<f32>, 2>, // emissive, opacity: chan as above
    chsel: array<vec4<f32>, 2>, // image channel per source (0 luminance, 1..4 R G B A), six used
};

@group(0) @binding(0) var<uniform> fu: FillUniform;
@group(0) @binding(1) var bake0: texture_2d<f32>;
@group(0) @binding(2) var bake1: texture_2d<f32>;
@group(0) @binding(3) var img0: texture_2d<f32>;
@group(0) @binding(4) var img1: texture_2d<f32>;
@group(0) @binding(5) var img2: texture_2d<f32>;
@group(0) @binding(6) var img3: texture_2d<f32>;
@group(0) @binding(7) var samp: sampler;
@group(0) @binding(8) var img4: texture_2d<f32>;
@group(0) @binding(9) var img5: texture_2d<f32>;
@group(0) @binding(10) var img6: texture_2d<f32>;

// Object-space rotation of a vector (rotation only; no center, no stretch).
fn xf(v: vec3<f32>) -> vec3<f32> {
    return vec3<f32>(dot(fu.pxf[0].xyz, v), dot(fu.pxf[1].xyz, v), dot(fu.pxf[2].xyz, v));
}

// Object-space transform of a position or a derivative: rotated, then stretched per axis.
fn tf(v: vec3<f32>) -> vec3<f32> {
    return fu.pstretch.xyz * xf(v);
}

// The projector's (pole, a, b) axes: the projection axis first, then the two in-plane axes.
fn axes3(p: vec3<f32>, axis: u32) -> vec3<f32> {
    switch axis {
        case 0u: { return vec3<f32>(p.x, p.y, p.z); }
        case 1u: { return vec3<f32>(p.y, p.z, p.x); }
        default: { return vec3<f32>(p.z, p.x, p.y); }
    }
}

// UV of the planar (2), spherical (3) and cylindrical (4) projections for an object-space
// point p (already transformed by the stretch and rotation). Spherical maps longitude / latitude
// onto the image's width / height times `tiling`; cylindrical maps longitude times tiling.x and
// height times the repeat scale and tiling.y. Planar lays the image over the two in-plane axes
// times the repeat scale, turned by the 2D rotation about the image middle.
fn nonuv_uv(p: vec3<f32>, mode: u32, axis: u32) -> vec2<f32> {
    let q = axes3(p, axis);
    let off = fu.xform.zw;
    let til = fu.xform.xy;
    let s = fu.xform2.z;
    let lon = atan2(q.z, q.y) / 6.2831853 + 0.5;
    let lat = acos(clamp(q.x / max(length(p), 1e-5), -1.0, 1.0)) / 3.1415927;
    switch mode {
        // The 2D rotation turns the plane about its middle, like the UV projection.
        case 2u: { return rot2(q.yz * s - 0.5) + 0.5 + off; }
        case 3u: { return vec2<f32>(lon * til.x, lat * til.y) + off; }
        default: { return vec2<f32>(lon * til.x, q.x * s * til.y) + off; }
    }
}

// A UV step across a seam wraps around to a small difference again.
fn wrap_step(d: vec2<f32>) -> vec2<f32> {
    return d - round(d);
}

fn rot2(v: vec2<f32>) -> vec2<f32> {
    return vec2<f32>(fu.xform2.x * v.x - fu.xform2.y * v.y, fu.xform2.y * v.x + fu.xform2.x * v.y);
}

fn sample_img(c: i32, uv: vec2<f32>, ddx: vec2<f32>, ddy: vec2<f32>) -> vec4<f32> {
    switch c {
        case 0: { return textureSampleGrad(img0, samp, uv, ddx, ddy); }
        case 1: { return textureSampleGrad(img1, samp, uv, ddx, ddy); }
        case 2: { return textureSampleGrad(img2, samp, uv, ddx, ddy); }
        case 3: { return textureSampleGrad(img3, samp, uv, ddx, ddy); }
        case 4: { return textureSampleGrad(img4, samp, uv, ddx, ddy); }
        case 5: { return textureSampleGrad(img5, samp, uv, ddx, ddy); }
        default: { return textureSampleGrad(img6, samp, uv, ddx, ddy); }
    }
}

fn kind_of(c: i32) -> u32 {
    var k = 0.0;
    switch c {
        case 0: { k = fu.kinds.x; }
        case 1: { k = fu.kinds.y; }
        case 2: { k = fu.kinds.z; }
        case 3: { k = fu.kinds.w; }
        case 4: { k = fu.kinds2.x; }
        case 5: { k = fu.kinds2.y; }
        default: { k = 1.0; }
    }
    return u32(k + 0.5);
}

fn chan_of(c: i32) -> vec4<f32> {
    switch c {
        case 0: { return fu.chan[0]; }
        case 1: { return fu.chan[1]; }
        case 2: { return fu.chan[2]; }
        case 3: { return fu.chan[3]; }
        case 4: { return fu.chan2[0]; }
        default: { return fu.chan2[1]; }
    }
}

// Image channel select of channel c (see `chsel` in the uniform).
fn chsel_of(c: i32) -> u32 {
    var k = 0.0;
    switch c {
        case 0: { k = fu.chsel[0].x; }
        case 1: { k = fu.chsel[0].y; }
        case 2: { k = fu.chsel[0].z; }
        case 3: { k = fu.chsel[0].w; }
        case 4: { k = fu.chsel[1].x; }
        default: { k = fu.chsel[1].y; }
    }
    return u32(k + 0.5);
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

// Patterns below the first three. Each returns 0..1 and is deterministic (hash based). The 2D
// patterns read only .xy; the triplanar projection blends three planes for them (see
// `procedural_blend`).

// Thin random lines: one line per column cell, tilted slightly, broken into segments along y.
fn scratches(p: vec3<f32>) -> f32 {
    let i = floor(p.x);
    var best = 0.0;
    for (var k = -2; k <= 2; k = k + 1) {
        let c = i + f32(k);
        let h = hash3(vec3<f32>(c, 3.1, 7.7));
        let h2 = hash3(vec3<f32>(c, 11.3, 2.9));
        let x = c + 0.15 + 0.7 * h2 + (h - 0.5) * 0.04 * p.y;
        let d = abs(p.x - x);
        let seg = step(0.1, hash3(vec3<f32>(floor(p.y * 0.6 + h * 9.0), c, 1.0)));
        best = max(best, (1.0 - smoothstep(0.0, 0.06, d)) * seg);
    }
    return best;
}

// Layered, warped noise with ridges and soft blotches (worn surfaces).
fn grunge(p: vec3<f32>) -> f32 {
    let w = vec3<f32>(
        fbm(p + vec3<f32>(1.7, 9.2, 3.1)),
        fbm(p + vec3<f32>(8.3, 2.8, 5.4)),
        fbm(p + vec3<f32>(3.3, 7.1, 1.9)),
    );
    let q = p + 1.6 * (w - vec3<f32>(0.5));
    let n = fbm(q * 1.3);
    let ridge = 1.0 - abs(2.0 * n - 1.0);
    let blotch = smoothstep(0.4, 0.65, fbm(p * 0.35 + vec3<f32>(5.0, 1.0, 2.0)));
    return clamp(0.55 * ridge * ridge + 0.45 * blotch, 0.0, 1.0);
}

// Running bond: mortar is dark (0.22, so a color pattern keeps it visible), bricks vary per
// brick. Bricks are one unit long in x and half a unit high, rows offset by half a brick.
fn bricks(p: vec3<f32>) -> f32 {
    let yy = p.y * 2.0;
    let row = floor(yy);
    let x = p.x + select(0.0, 0.5, fract(row * 0.5) > 0.25);
    let col = floor(x);
    let fx = fract(x);
    let fy = fract(yy);
    let edge_x = min(fx, 1.0 - fx);
    let edge_y = min(fy, 1.0 - fy) * 0.5;
    let inside = smoothstep(0.02, 0.04, edge_x) * smoothstep(0.02, 0.04, edge_y);
    let v = 0.55 + 0.35 * hash3(vec3<f32>(col, row, 4.4)) + 0.08 * value_noise(p * 6.0);
    return clamp(mix(0.22, v, inside), 0.0, 1.0);
}

// Square tiles with grout lines and per-tile value variation.
fn tiles(p: vec3<f32>) -> f32 {
    let c = floor(p.xy);
    let f = fract(p.xy);
    let edge = min(min(f.x, 1.0 - f.x), min(f.y, 1.0 - f.y));
    let inside = smoothstep(0.03, 0.06, edge);
    let v = 0.75 + 0.25 * hash3(vec3<f32>(c, 2.0));
    return mix(0.22, v, inside);
}

// Parallel bands along x, with hard-ish edges.
fn stripes(p: vec3<f32>) -> f32 {
    let t = fract(p.x);
    return smoothstep(0.0, 0.06, t) * (1.0 - smoothstep(0.5, 0.56, t));
}

// Round dots on a grid, each with its own radius.
fn dots(p: vec3<f32>) -> f32 {
    let c = floor(p.xy);
    let f = fract(p.xy) - vec2<f32>(0.5);
    let r = 0.2 + 0.2 * hash3(vec3<f32>(c, 6.6));
    let d = length(f);
    return 1.0 - smoothstep(r - 0.04, r, d);
}

// Worley F2 - F1: bright along the cell borders (cracks, crazing).
fn cell_edges(p: vec3<f32>) -> f32 {
    let i = floor(p);
    let f = fract(p);
    var f1 = 8.0;
    var f2 = 8.0;
    for (var z = -1; z <= 1; z = z + 1) {
        for (var y = -1; y <= 1; y = y + 1) {
            for (var x = -1; x <= 1; x = x + 1) {
                let o = vec3<f32>(f32(x), f32(y), f32(z));
                let c = i + o;
                let j = vec3<f32>(hash3(c), hash3(c + vec3<f32>(17.3, 5.1, 9.7)), hash3(c + vec3<f32>(3.9, 23.7, 41.3)));
                let d = o + j - f;
                let dd = sqrt(dot(d, d));
                if (dd < f1) {
                    f2 = f1;
                    f1 = dd;
                } else if (dd < f2) {
                    f2 = dd;
                }
            }
        }
    }
    return clamp(1.0 - (f2 - f1) * 5.0, 0.0, 1.0);
}

// Rings along x, warped by noise: grain lines running along y.
fn wood_grain(p: vec3<f32>) -> f32 {
    let warp = fbm(vec3<f32>(p.xy * vec2<f32>(0.35, 0.08), 0.0));
    let r = sin((p.x + 2.5 * warp) * 6.2831853);
    // Late wood (dark rings) to early wood: 0.45..1, so a color pattern stays wood-colored.
    return 0.45 + 0.55 * (0.5 + 0.5 * r);
}

// Vertical streaks: columns of varying length and intensity (rust runs, dirt). Streaks run
// along y (down in object space).
fn leaks(p: vec3<f32>) -> f32 {
    let col = smoothstep(0.35, 0.75, value_noise(vec3<f32>(p.x * 0.9, 0.0, 5.0)));
    let run = value_noise(vec3<f32>(p.x * 5.0, p.y * 0.12, 7.0));
    let drip = smoothstep(0.45, 0.8, value_noise(vec3<f32>(p.x * 14.0, p.y * 0.05, 9.0)));
    return clamp(col * (0.55 * run + 0.45 * drip) * 1.4, 0.0, 1.0);
}

// Checkerboard with 0.15 / 0.9 squares.
fn checker(p: vec3<f32>) -> f32 {
    let s = floor(p.x) + floor(p.y);
    return select(0.15, 0.9, fract(s * 0.5) > 0.25);
}

fn procedural(kind: u32, q: vec3<f32>) -> f32 {
    switch kind {
        case 1u: { return cells3(q); }
        case 2u: { return fbm(q); }
        case 3u: { return scratches(q); }
        case 4u: { return grunge(q); }
        case 5u: { return bricks(q); }
        case 6u: { return tiles(q); }
        case 7u: { return stripes(q); }
        case 8u: { return dots(q); }
        case 9u: { return cell_edges(q); }
        case 10u: { return wood_grain(q); }
        case 11u: { return leaks(q); }
        case 12u: { return checker(q); }
        default: { return value_noise(q); }
    }
}

// Kinds that are planar patterns (they read only .xy).
fn planar_kind(kind: u32) -> bool {
    return kind == 3u || (kind >= 5u && kind <= 8u) || kind == 10u || kind == 11u || kind == 12u;
}

// Triplanar blend of a planar pattern: three xy-planes through the object-space point, blended
// by the same weights as the image projection. `q` is the scaled object-space point.
fn procedural_blend(kind: u32, q: vec3<f32>, w: vec3<f32>, sg: vec3<f32>) -> f32 {
    let a = procedural(kind, vec3<f32>(q.z * sg.x, q.y, 0.0));
    let b = procedural(kind, vec3<f32>(q.x * sg.y, q.z, 0.0));
    let c = procedural(kind, vec3<f32>(q.x * sg.z, q.y, 0.0));
    return a * w.x + b * w.y + c * w.z;
}

struct FillOut_all {
    a: vec4<f32>,
    b: vec4<f32>,
    h: vec4<f32>,
    e: vec4<f32>,
    o: vec4<f32>,
    n: vec4<f32>,
};

struct FillOut {
    @location(0) a: vec4<f32>,
    @location(1) b: vec4<f32>,
    @location(2) h: vec4<f32>,
    @location(3) e: vec4<f32>,
    @location(4) o: vec4<f32>,
};

fn fs_resolve_at(frag: vec4<f32>) -> FillOut_all {
    let p = vec2<i32>(frag.xy);
    let res = vec2<f32>(textureDimensions(bake0));
    let uv = frag.xy / res;
    let pos_raw = textureLoad(bake0, p, 0).xyz;
    let nrm_raw = textureLoad(bake1, p, 0).xyz;
    // Derivatives of the object-space position (per texel), for mip selection. Taken before
    // any branching. Texels at UV seams see a jump: the cap keeps that to a mild blur.
    var dpx = dpdx(pos_raw);
    var dpy = dpdy(pos_raw);
    let cap = 12.0 / res.x;
    if (length(dpx) > cap) { dpx = dpx * (cap / length(dpx)); }
    if (length(dpy) > cap) { dpy = dpy * (cap / length(dpy)); }

    // Object-space projections work on the transformed position, normal and derivatives.
    let mode = u32(fu.vals.w + 0.5);
    let axis = u32(fu.xform2.w + 0.5);
    let tri = mode == 1u;
    let nonuv = mode >= 2u;
    let pos = tf(pos_raw - fu.pcenter.xyz);
    let nrm = xf(nrm_raw);
    dpx = tf(dpx);
    dpy = tf(dpy);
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

    // Planar, spherical and cylindrical coordinates and their per-texel steps. The steps come
    // from finite differences of the mapping, with seam wrap-around removed.
    var nuv = vec2<f32>(0.0);
    var nuv_dx = vec2<f32>(0.0);
    var nuv_dy = vec2<f32>(0.0);
    if (nonuv) {
        nuv = nonuv_uv(pos, mode, axis);
        nuv_dx = wrap_step(nonuv_uv(pos + dpx, mode, axis) - nuv);
        nuv_dy = wrap_step(nonuv_uv(pos + dpy, mode, axis) - nuv);
        // Near a spherical pole the longitude changes arbitrarily fast, so the finite steps
        // blow up. Capping them at one image width picks the coarsest mip there: the pole
        // blurs to its average color instead of shimmering.
        if (mode == 3u) {
            if (length(nuv_dx) > 1.0) { nuv_dx = nuv_dx / length(nuv_dx); }
            if (length(nuv_dy) > 1.0) { nuv_dy = nuv_dy / length(nuv_dy); }
        }
    }

    // Procedural pattern coordinates: UV space, or object space in the 3D projections (no
    // seams).
    var pq = vec3<f32>(rot2(uv - 0.5) + 0.5 + offset, 0.31);
    if (mode >= 1u) {
        pq = pos;
    }

    var values = array<vec4<f32>, 7>(vec4<f32>(0.0), vec4<f32>(0.0), vec4<f32>(0.0), vec4<f32>(0.0), vec4<f32>(0.0), vec4<f32>(0.0), vec4<f32>(0.0));
    for (var c = 0; c < 7; c = c + 1) {
        let kind = kind_of(c);
        var v = vec4<f32>(0.0);
        if (kind == 1u) {
            if (tri) {
                v = sample_img(c, xx, rot2(gx.xy), rot2(gx.zw)) * w.x
                  + sample_img(c, xy, rot2(gy.xy), rot2(gy.zw)) * w.y
                  + sample_img(c, xz, rot2(gz.xy), rot2(gz.zw)) * w.z;
            } else if (nonuv) {
                v = sample_img(c, nuv, nuv_dx, nuv_dy);
            } else {
                v = sample_img(c, uv_t, uv_dx, uv_dy);
            }
            if (c < 6 && chan_of(c).w > 0.5) {
                v = vec4<f32>(1.0 - v.rgb, v.a);
            }
            // Luminance for the scalar channels, or one picked channel of a packed map (the normal
            // map keeps its xy).
            var l = dot(v.rgb, vec3<f32>(0.299, 0.587, 0.114));
            let sel = chsel_of(c);
            if (sel > 0u) {
                l = v[sel - 1u];
            }
            v = vec4<f32>(v.rgb, l);
        } else if (kind == 2u && c < 6) {
            let pk = u32(chan_of(c).x + 0.5);
            var n = 0.0;
            if (tri && planar_kind(pk)) {
                n = procedural_blend(pk, pq * chan_of(c).y, w, sg);
            } else {
                n = procedural(pk, pq * chan_of(c).y);
            }
            if (chan_of(c).w > 0.5) {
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
            s[c - 1] = clamp((l - 0.5) * chan_of(c).z + 0.5, 0.0, 1.0);
        }
    }

    var o: FillOut_all;
    o.a = vec4<f32>(color, fu.color.w);
    o.b = vec4<f32>(s.x, s.y, fu.en.x, fu.en.y);
    o.h = vec4<f32>(s.z, fu.en.z, 0.0, 0.0);
    // Emissive and opacity: constant, the image's color or luminance, or the constant
    // modulated by a pattern (like the color channel).
    var emis = fu.ext.rgb;
    let ek = kind_of(4);
    if (ek == 1u) {
        emis = values[4].rgb;
    } else if (ek == 2u) {
        emis = fu.ext.rgb * values[4].a;
    }
    var opac = fu.ext2.x;
    let ok = kind_of(5);
    if (ok == 1u) {
        opac = values[5].a;
    } else if (ok == 2u) {
        opac = fu.ext2.x * values[5].a;
    }
    o.e = vec4<f32>(emis, fu.ext.w);
    o.o = vec4<f32>(opac, fu.ext2.y, 0.0, 0.0);
    // Normal map: the image's xy (tangent space, as stored) with the enable flag as coverage.
    // Strength scales the tilt (kinds2.z, the normal source's contrast field): 1 keeps the map.
    var tilt = (values[6].rg * 2.0 - 1.0) * fu.kinds2.z;
    // A DirectX normal map (+Y down) flips green (chsel slot 6).
    if (fu.chsel[1].z > 0.5) {
        tilt.y = -tilt.y;
    }
    o.n = vec4<f32>(tilt * 0.5 + 0.5, 0.0, fu.kinds2.w);
    return o;
}

@fragment
fn fs_resolve(@builtin(position) frag: vec4<f32>) -> FillOut {
    let c = fs_resolve_at(frag);
    var o: FillOut;
    o.a = c.a;
    o.b = c.b;
    o.h = c.h;
    o.e = c.e;
    o.o = c.o;
    return o;
}

@fragment
fn fs_resolve_n(@builtin(position) frag: vec4<f32>) -> @location(0) vec4<f32> {
    return fs_resolve_at(frag).n;
}
