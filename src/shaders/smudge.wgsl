// Smudge and blur brushes (see engine/smudge.rs).
//
// Both read the layer's *current* content: the host copies the layer to the scratch textures
// copy_* before this pass and writes the layer from a full-texture pass. Each texel becomes
//     out = mix(current, filtered, k),   k = batch coverage * gain
// where `filtered` is either the content sampled behind the stroke's motion (smudge) or a
// coverage-weighted average around the texel (blur). Disabled channels are passed through.

struct SmudgeUniform {
    view_proj: mat4x4<f32>,
    vparams: vec4<f32>,   // 2D view: offset x, y, scale (px per UV unit), uv mode (1 = 2D view)
    viewport: vec4<f32>,  // 3D view: width, height (px)
    motion: vec4<f32>,    // brush motion this batch (screen px) x, y; smudge (1) or blur (0); gain
    blur: vec4<f32>,      // blur radius (texels), texture size (texels)
    channels: vec4<f32>,  // enabled: color, roughness, metallic, height
};

@group(0) @binding(0) var<uniform> su: SmudgeUniform;
@group(0) @binding(1) var copy_a: texture_2d<f32>;
@group(0) @binding(2) var copy_b: texture_2d<f32>;
@group(0) @binding(3) var copy_h: texture_2d<f32>;
@group(0) @binding(4) var copy_m: texture_2d<f32>;
@group(0) @binding(5) var batch: texture_2d<f32>;   // this batch's brush coverage (UV space)
@group(0) @binding(6) var bake: texture_2d<f32>;    // baked surface positions (w = covered)
@group(0) @binding(7) var samp: sampler;
// Copies of the layer's emissive (E) and opacity (O). They move with the paint: smudge and
// blur filter them like the color.
@group(0) @binding(8) var copy_e: texture_2d<f32>;
@group(0) @binding(9) var copy_o: texture_2d<f32>;
// Copy of the layer's normal (rg encoded, a coverage); it moves with the paint too.
@group(0) @binding(10) var copy_n: texture_2d<f32>;

struct SmudgeOut_all {
    a: vec4<f32>,
    b: vec4<f32>,
    h: vec4<f32>,
    e: vec4<f32>,
    o: vec4<f32>,
    n: vec4<f32>,
};

struct SmudgeOut {
    @location(0) a: vec4<f32>,
    @location(1) b: vec4<f32>,
    @location(2) h: vec4<f32>,
    @location(3) e: vec4<f32>,
    @location(4) o: vec4<f32>,
};

struct Filt {
    a: vec4<f32>,
    b: vec4<f32>,
    h: vec4<f32>,
    e: vec4<f32>,
    o: vec4<f32>,
    n: vec4<f32>,
};

// Screen position (px) of texel p, with z = 1 where the texel is covered. In the 2D view the
// texel's UV maps through the view; in 3D the texel's baked surface point is projected.
fn screen_of(p: vec2<i32>) -> vec3<f32> {
    if (su.vparams.w > 0.5) {
        let n = su.blur.y;
        let uv = (vec2<f32>(p) + 0.5) / n;
        return vec3<f32>(uv * su.vparams.z + su.vparams.xy, 1.0);
    }
    let bp = textureLoad(bake, p, 0);
    if (bp.w < 0.5) {
        return vec3<f32>(0.0, 0.0, 0.0);
    }
    let clip = su.view_proj * vec4<f32>(bp.xyz, 1.0);
    if (clip.w <= 0.0) {
        return vec3<f32>(0.0, 0.0, 0.0);
    }
    let ndc = clip.xyz / clip.w;
    let sp = vec2<f32>((ndc.x * 0.5 + 0.5) * su.viewport.x, (0.5 - ndc.y * 0.5) * su.viewport.y);
    return vec3<f32>(sp, 1.0);
}

// UV to sample for the smudge: the texel moved back by the brush motion. The motion is
// converted to texels with the local screen-per-texel Jacobian (finite differences of
// screen_of), so it follows the surface's stretching. Degenerate spots keep the texel itself.
fn source_uv(p: vec2<i32>) -> vec2<f32> {
    let n = su.blur.y;
    let center = (vec2<f32>(p) + 0.5) / n;
    let s0 = screen_of(p);
    let dx = select(1, -1, f32(p.x) + 1.0 >= n);
    let dy = select(1, -1, f32(p.y) + 1.0 >= n);
    let sx = screen_of(p + vec2<i32>(dx, 0));
    let sy = screen_of(p + vec2<i32>(0, dy));
    if (s0.z < 0.5 || sx.z < 0.5 || sy.z < 0.5) {
        return center;
    }
    // Columns: screen change per texel along u and v (sign fixed for backward differences).
    let c0 = (sx.xy - s0.xy) * f32(dx);
    let c1 = (sy.xy - s0.xy) * f32(dy);
    let det = c0.x * c1.y - c1.x * c0.y;
    if (abs(det) < 1e-6) {
        return center;
    }
    let mv = su.motion.xy;
    // Solve [c0 c1] d = mv (Cramer's rule): d is the motion in texels.
    var d = vec2<f32>(mv.x * c1.y - c1.x * mv.y, c0.x * mv.y - mv.x * c0.y) / det;
    let len = length(d);
    let max_len = 0.5 * n;
    if (len > max_len) {
        d = d * (max_len / len);
    }
    return center - d / n;
}

// Coverage-weighted box-like average (5 x 5 taps, spacing from the blur radius). The weight
// of a tap is its alpha, so transparent texels (and UV-island gaps) don't pull in color.
fn blur_content(p: vec2<i32>) -> Filt {
    let n = su.blur.y;
    let c = vec2<f32>(p) + 0.5;
    let step = su.blur.x * 0.5;
    var sa = vec4<f32>(0.0);
    var sb = vec4<f32>(0.0);
    var sh = vec4<f32>(0.0);
    var se = vec4<f32>(0.0);
    var so = vec4<f32>(0.0);
    var sn = vec4<f32>(0.0);
    var wsum = 0.0;
    for (var j = -2; j <= 2; j = j + 1) {
        for (var i = -2; i <= 2; i = i + 1) {
            let w = exp(-0.5 * f32(i * i + j * j));
            let uv = (c + vec2<f32>(f32(i), f32(j)) * step) / n;
            let ta = textureSampleLevel(copy_a, samp, uv, 0.0);
            let wa = w * ta.a;
            sa = sa + ta * wa;
            sb = sb + textureSampleLevel(copy_b, samp, uv, 0.0) * wa;
            sh = sh + textureSampleLevel(copy_h, samp, uv, 0.0) * wa;
            se = se + textureSampleLevel(copy_e, samp, uv, 0.0) * wa;
            so = so + textureSampleLevel(copy_o, samp, uv, 0.0) * wa;
            sn = sn + textureSampleLevel(copy_n, samp, uv, 0.0) * wa;
            wsum = wsum + wa;
        }
    }
    var f: Filt;
    if (wsum > 1e-5) {
        f.a = sa / wsum;
        f.b = sb / wsum;
        f.h = sh / wsum;
        f.e = se / wsum;
        f.o = so / wsum;
        f.n = sn / wsum;
    } else {
        f.a = textureLoad(copy_a, p, 0);
        f.b = textureLoad(copy_b, p, 0);
        f.h = textureLoad(copy_h, p, 0);
        f.e = textureLoad(copy_e, p, 0);
        f.o = textureLoad(copy_o, p, 0);
        f.n = textureLoad(copy_n, p, 0);
    }
    return f;
}

fn blur_mask(p: vec2<i32>) -> f32 {
    let n = su.blur.y;
    let c = vec2<f32>(p) + 0.5;
    let step = su.blur.x * 0.5;
    var s = 0.0;
    var wsum = 0.0;
    for (var j = -2; j <= 2; j = j + 1) {
        for (var i = -2; i <= 2; i = i + 1) {
            let w = exp(-0.5 * f32(i * i + j * j));
            let uv = (c + vec2<f32>(f32(i), f32(j)) * step) / n;
            s = s + textureSampleLevel(copy_m, samp, uv, 0.0).r * w;
            wsum = wsum + w;
        }
    }
    return s / wsum;
}

fn fs_content_at(frag: vec4<f32>) -> SmudgeOut_all {
    let p = vec2<i32>(frag.xy);
    let A = textureLoad(copy_a, p, 0);
    let B = textureLoad(copy_b, p, 0);
    let H = textureLoad(copy_h, p, 0);
    let E = textureLoad(copy_e, p, 0);
    let O = textureLoad(copy_o, p, 0);
    let N = textureLoad(copy_n, p, 0);
    var o: SmudgeOut_all;
    o.a = A;
    o.b = B;
    o.h = vec4<f32>(H.rg, 0.0, 1.0);
    o.e = E;
    o.o = O;
    o.n = N;
    let k = clamp(textureLoad(batch, p, 0).r * su.motion.w, 0.0, 1.0);
    if (k <= 0.0) {
        return o;
    }
    var f: Filt;
    if (su.motion.z > 0.5) {
        let uv = source_uv(p);
        f.a = textureSampleLevel(copy_a, samp, uv, 0.0);
        f.b = textureSampleLevel(copy_b, samp, uv, 0.0);
        f.h = textureSampleLevel(copy_h, samp, uv, 0.0);
        f.e = textureSampleLevel(copy_e, samp, uv, 0.0);
        f.o = textureSampleLevel(copy_o, samp, uv, 0.0);
        f.n = textureSampleLevel(copy_n, samp, uv, 0.0);
    } else {
        f = blur_content(p);
    }
    if (su.channels.x > 0.5) {
        o.a = mix(A, f.a, k);
    }
    if (su.channels.y > 0.5) {
        o.b.x = mix(B.x, f.b.x, k);
        o.b.z = mix(B.z, f.b.z, k);
    }
    if (su.channels.z > 0.5) {
        o.b.y = mix(B.y, f.b.y, k);
        o.b.w = mix(B.w, f.b.w, k);
    }
    if (su.channels.w > 0.5) {
        o.h.x = mix(H.x, f.h.x, k);
        o.h.y = mix(H.y, f.h.y, k);
    }
    o.e = mix(E, f.e, k);
    o.o = mix(O, f.o, k);
    o.n = mix(N, f.n, k);
    return o;
}

@fragment
fn fs_mask(@builtin(position) frag: vec4<f32>) -> @location(0) vec4<f32> {
    let p = vec2<i32>(frag.xy);
    let m = textureLoad(copy_m, p, 0).r;
    let k = clamp(textureLoad(batch, p, 0).r * su.motion.w, 0.0, 1.0);
    if (k <= 0.0) {
        return vec4<f32>(m, 0.0, 0.0, 1.0);
    }
    var filtered = m;
    if (su.motion.z > 0.5) {
        filtered = textureSampleLevel(copy_m, samp, source_uv(p), 0.0).r;
    } else {
        filtered = blur_mask(p);
    }
    return vec4<f32>(mix(m, filtered, k), 0.0, 0.0, 1.0);
}

@fragment
fn fs_content(@builtin(position) frag: vec4<f32>) -> SmudgeOut {
    let c = fs_content_at(frag);
    var o: SmudgeOut;
    o.a = c.a;
    o.b = c.b;
    o.h = c.h;
    o.e = c.e;
    o.o = c.o;
    return o;
}

@fragment
fn fs_content_n(@builtin(position) frag: vec4<f32>) -> @location(0) vec4<f32> {
    return fs_content_at(frag).n;
}
