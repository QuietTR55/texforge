// Blends one layer onto the accumulated material (ping-pong, one pass per layer).
// accum0 = base color (sRGB) ; accum1 = roughness, metallic, height ; accum2 = emissive rgb,
// opacity (a). Bottom of the stack: emissive black, opacity 1.

struct LayerUniform {
    fill_color: vec4<f32>,  // sRGB rgb, a = color enabled
    fill_vals: vec4<f32>,   // roughness, metallic, height, _
    fill_en: vec4<f32>,     // roughness, metallic, height enabled
    params: vec4<f32>,      // kind (0 paint, 1 fill, 2 adjustment), blend mode, opacity, height_add
    gen: vec4<f32>,         // mode, level, contrast, invert
    gen2: vec4<f32>,        // noise scale, noise amount
    adj: vec4<f32>,         // hue shift (turns), saturation, brightness, contrast
    adj2: vec4<f32>,        // roughness offset, metallic offset
    levels: vec4<f32>,      // levels: input black, input white, 1/gamma, target (0 color, 1 rough, 2 metal, 3 height)
    levels_out: vec4<f32>,  // levels: output black, output white
    grad_pos: array<vec4<f32>, 2>, // gradient map: stop positions (8)
    grad_col: array<vec4<f32>, 8>, // gradient map: stop colors (rgb)
    grad_info: vec4<f32>,   // gradient map: stop count, mix (0 when off), _, _
    balance: array<vec4<f32>, 3>,  // color balance: shadows, midtones, highlights (rgb)
    post: vec4<f32>,        // posterize levels (0 off), threshold on, threshold level, _
    invert: vec4<f32>,      // invert color, roughness, metallic, height (1 = invert)
    fx: vec4<f32>,          // filters: noise grain, warp feature size (texels), monochrome, angle (rad)
    ext: vec4<f32>,         // fill: emissive rgb, emissive enabled
    ext2: vec4<f32>,        // fill: opacity, opacity enabled, _, _
};

fn rgb_to_hsv(c: vec3<f32>) -> vec3<f32> {
    let mx = max(c.r, max(c.g, c.b));
    let mn = min(c.r, min(c.g, c.b));
    let d = mx - mn;
    var h = 0.0;
    if (d > 1e-5) {
        if (mx == c.r) {
            h = (c.g - c.b) / d;
        } else if (mx == c.g) {
            h = 2.0 + (c.b - c.r) / d;
        } else {
            h = 4.0 + (c.r - c.g) / d;
        }
        h = fract(h / 6.0);
    }
    let s = select(0.0, d / mx, mx > 1e-5);
    return vec3<f32>(h, s, mx);
}

fn hsv_to_rgb(c: vec3<f32>) -> vec3<f32> {
    let k = vec3<f32>(5.0, 3.0, 1.0);
    let p = (k + c.x * 6.0) % vec3<f32>(6.0);
    return c.z - c.z * c.y * clamp(min(p, 4.0 - p), vec3<f32>(0.0), vec3<f32>(1.0));
}

fn adjust_color(c: vec3<f32>) -> vec3<f32> {
    var hsv = rgb_to_hsv(clamp(c, vec3<f32>(0.0), vec3<f32>(1.0)));
    hsv.x = fract(hsv.x + lu.adj.x + 1.0);
    hsv.y = clamp(hsv.y * lu.adj.y, 0.0, 1.0);
    hsv.z = hsv.z * lu.adj.z;
    let rgb = hsv_to_rgb(hsv);
    return clamp((rgb - 0.5) * lu.adj.w + 0.5, vec3<f32>(0.0), vec3<f32>(1.0));
}

// Levels: remaps v through the input range, gamma and the output range.
fn levels1(v: f32) -> f32 {
    let t = clamp((v - lu.levels.x) / max(lu.levels.y - lu.levels.x, 1e-4), 0.0, 1.0);
    let g = pow(t, lu.levels.z);
    return mix(lu.levels_out.x, lu.levels_out.y, g);
}

fn levels3(c: vec3<f32>) -> vec3<f32> {
    return vec3<f32>(levels1(c.x), levels1(c.y), levels1(c.z));
}

// Color ops of an adjustment layer, after HSV/BC and Levels: color balance, gradient map,
// invert, then posterize / threshold. Luminance is Rec. 709 on the stored sRGB values, the same
// space as the other adjustments (no linearization).
fn luma(c: vec3<f32>) -> f32 {
    return dot(c, vec3<f32>(0.2126, 0.7152, 0.0722));
}

// Color balance: shadows, midtones and highlights get the RGB shifts of their tonal range.
// The weights are triangular in luminance (shadows: 1 at black, 0 at mid-gray; highlights: 1
// at white, 0 at mid-gray; midtones: the rest), so they add up to 1 at every luminance.
fn color_balance(c: vec3<f32>) -> vec3<f32> {
    let l = clamp(luma(c), 0.0, 1.0);
    let hi = clamp((l - 0.5) * 2.0, 0.0, 1.0);
    let sh = clamp((0.5 - l) * 2.0, 0.0, 1.0);
    let mid = 1.0 - sh - hi;
    let shift = sh * lu.balance[0].rgb + mid * lu.balance[1].rgb + hi * lu.balance[2].rgb;
    return clamp(c + shift, vec3<f32>(0.0), vec3<f32>(1.0));
}

fn grad_pos_at(i: u32) -> f32 {
    return lu.grad_pos[i / 4u][i % 4u];
}

// Gradient map: the luminance selects a color from the stops (piecewise linear, clamped at the
// ends), which replaces the color by `grad_info.y` of the way.
fn gradient_map(c: vec3<f32>) -> vec3<f32> {
    let n = u32(lu.grad_info.x + 0.5);
    let amt = lu.grad_info.y;
    if (amt <= 0.0 || n < 2u) {
        return c;
    }
    let t = clamp(luma(c), 0.0, 1.0);
    var g = lu.grad_col[0].rgb;
    if (t >= grad_pos_at(n - 1u)) {
        g = lu.grad_col[n - 1u].rgb;
    } else {
        for (var i = 0u; i + 1u < n; i = i + 1u) {
            let a = grad_pos_at(i);
            let b = grad_pos_at(i + 1u);
            if (t >= a && t < b) {
                g = mix(lu.grad_col[i].rgb, lu.grad_col[i + 1u].rgb, (t - a) / max(b - a, 1e-5));
                break;
            }
        }
    }
    return mix(c, g, amt);
}

// The color steps that follow Levels (see the comment above).
fn color_post(c: vec3<f32>) -> vec3<f32> {
    var o = gradient_map(color_balance(c));
    if (lu.invert.x > 0.5) {
        o = vec3<f32>(1.0) - o;
    }
    let levels = lu.post.x;
    if (levels >= 2.0) {
        o = min(floor(o * levels), vec3<f32>(levels - 1.0)) / (levels - 1.0);
    }
    if (lu.post.y > 0.5) {
        o = vec3<f32>(step(lu.post.z, luma(o)));
    }
    return o;
}

@group(0) @binding(0) var<uniform> lu: LayerUniform;
@group(0) @binding(1) var prev0: texture_2d<f32>;
@group(0) @binding(2) var prev1: texture_2d<f32>;
@group(0) @binding(3) var layer_a: texture_2d<f32>;
@group(0) @binding(4) var layer_b: texture_2d<f32>;
@group(0) @binding(5) var layer_h: texture_2d<f32>;
@group(0) @binding(6) var layer_mask: texture_2d<f32>;
@group(0) @binding(7) var bake0: texture_2d<f32>;
@group(0) @binding(8) var bake1: texture_2d<f32>;
// Emissive / opacity: the accumulator (prev2), and the layer's own E (rgb, coverage) and
// O (opacity, coverage) textures. Fill layers without a resolved texture use `ext` / `ext2`.
@group(0) @binding(9) var prev2: texture_2d<f32>;
@group(0) @binding(10) var layer_e: texture_2d<f32>;
@group(0) @binding(11) var layer_o: texture_2d<f32>;

struct ExtSample {
    e: vec3<f32>,   // emissive
    ea: f32,        // emissive coverage
    op: f32,        // opacity
    opa: f32,       // opacity coverage
};

// The layer's emissive and opacity at p (before the mask): its textures for paint layers and
// image / procedural fills, its constants for plain fills.
fn layer_ext(p: vec2<i32>) -> ExtSample {
    var s: ExtSample;
    if (lu.params.x < 0.5 || lu.fill_vals.w > 0.5) {
        let E = textureLoad(layer_e, p, 0);
        let O = textureLoad(layer_o, p, 0);
        s.e = E.rgb;
        s.ea = E.a;
        s.op = O.r;
        s.opa = O.g;
    } else {
        s.e = lu.ext.rgb;
        s.ea = lu.ext.w;
        s.op = lu.ext2.x;
        s.opa = lu.ext2.y;
    }
    return s;
}

fn blend_color(mode: u32, a: vec3<f32>, b: vec3<f32>) -> vec3<f32> {
    switch mode {
        case 1u: { return a * b; }
        case 2u: { return 1.0 - (1.0 - a) * (1.0 - b); }
        case 3u: {
            let lo = 2.0 * a * b;
            let hi = 1.0 - 2.0 * (1.0 - a) * (1.0 - b);
            return select(hi, lo, a < vec3<f32>(0.5));
        }
        case 4u: { return min(a + b, vec3<f32>(1.0)); }
        default: { return b; }
    }
}

// Baked mesh maps and the parameters of the world-space generators (engine/bake.rs).
// maps: r = ambient occlusion, g = thickness (relative to the bake's cap)
struct GenUniform {
    axis: vec4<f32>,    // xyz: world gradient axis, w: range
    light: vec4<f32>,   // xyz: direction towards the light, w: wrap
    params: vec4<f32>,  // x: gradient offset, y: edge width, z: AO influence on edge wear
    colors: array<vec4<f32>, 8>, // color selection: rgb of each selected id color
    select: vec4<f32>,  // x: number of colors, y: tolerance, z: softness
    // Mask stack entries, 6 rows each: 0 mode, level, contrast, invert · 1 noise scale, noise
    // amount, op, opacity · 2 axis, range · 3 light, wrap · 4 offset, edge width, AO influence,
    // enabled · 5 anchor valid, anchor source.
    ents: array<array<vec4<f32>, 6>, 3>,
    anchor: vec4<f32>,  // primary generator: x = anchor valid, y = anchor source
};
@group(1) @binding(0) var bake_maps: texture_2d<f32>;
@group(1) @binding(1) var<uniform> gx: GenUniform;
// Color ID map (engine/idmask.rs): rgb = id color, a = 0 where there is no id.
@group(1) @binding(2) var id_map: texture_2d<f32>;
// The anchor layer's color+alpha (A) and height (H), read by the Anchor mode.
@group(1) @binding(3) var anchor_a: texture_2d<f32>;
@group(1) @binding(4) var anchor_h: texture_2d<f32>;

// Color selection: 1 where the id color is one of the selected colors (within the tolerance,
// with a soft falloff), 0 elsewhere and on texels without an id.
fn color_select_mask(p: vec2<i32>) -> f32 {
    let id = textureLoad(id_map, p, 0);
    if (id.a < 0.5) {
        return 0.0;
    }
    var best = 0.0;
    let count = i32(gx.select.x + 0.5);
    let tol = gx.select.y;
    let edge = tol + max(gx.select.z, 1e-4);
    for (var i = 0; i < count; i = i + 1) {
        let d = distance(id.rgb, gx.colors[i].rgb);
        best = max(best, 1.0 - smoothstep(tol, edge, d));
    }
    return best;
}

// Curvature (1 / world units) at a distance of `width`, from the baked position and normal
// maps: positive on convex edges, negative in creases, 0 on flat surfaces. It is measured
// one-sided along eight directions in texture space (u, v and both diagonals); the strongest
// wins, so an edge shows at full strength whichever way it runs across the UV layout and
// fades smoothly with the distance to it.
fn world_curvature(p: vec2<i32>, b0: vec4<f32>, n: vec3<f32>, width: f32) -> f32 {
    let dirs = array<vec2<i32>, 4>(vec2<i32>(1, 0), vec2<i32>(0, 1), vec2<i32>(1, 1), vec2<i32>(1, -1));
    // World size of one texel here, from the neighbours that are on the surface.
    var s1 = 0.0;
    var cnt = 0.0;
    for (var i = 0; i < 4; i = i + 1) {
        for (var sg = -1; sg <= 1; sg = sg + 2) {
            let q = textureLoad(bake0, p + dirs[i] * sg, 0);
            if (q.w > 0.5) {
                s1 = s1 + length(q.xyz - b0.xyz) / select(1.0, 1.41421356, i >= 2);
                cnt = cnt + 1.0;
            }
        }
    }
    if (cnt < 0.5 || s1 <= 0.0) {
        return 0.0;
    }
    s1 = s1 / cnt;
    let k = clamp(round(width / s1), 1.0, 32.0);
    var best = -1e9;
    for (var i = 0; i < 4; i = i + 1) {
        for (var sg = -1; sg <= 1; sg = sg + 2) {
            // Near a UV island border the full distance may fall outside the island: fall
            // back to half and quarter of it.
            for (var j = 0; j < 3; j = j + 1) {
                let kk = max(1.0, round(k / f32(1 << u32(j))));
                let off = dirs[i] * sg * i32(kk);
                let q = textureLoad(bake0, p + off, 0);
                if (q.w < 0.5) {
                    continue;
                }
                let d = q.xyz - b0.xyz;
                let l2 = dot(d, d);
                // Skip neighbours on a different UV island: much farther away in 3D than
                // the texel offset suggests.
                if (l2 < 1e-10 || l2 > 12.5 * kk * kk * s1 * s1) {
                    continue;
                }
                let nq = normalize(textureLoad(bake1, p + off, 0).xyz);
                best = max(best, dot(nq - n, d) / l2);
                break;
            }
        }
    }
    return select(0.0, best, best > -1e8);
}

// One generator evaluated with the given parameters (the primary generator of the layer, or
// one entry of its mask stack). `anc_ok` / `anc_src`: the Anchor mode reads anchor_a / anchor_h
// when the layer's anchor is valid for this entry.
fn generator_eval(p: vec2<i32>, mode: u32, level: f32, contrast: f32, noise_scale: f32, noise_amount: f32, invert: bool, axis: vec4<f32>, light: vec4<f32>, params: vec4<f32>, anc_ok: bool, anc_src: u32) -> f32 {
    if (mode == 0u) {
        return 1.0;
    }
    let b0 = textureLoad(bake0, p, 0);
    let b1 = textureLoad(bake1, p, 0);
    if (mode == 11u) {
        let sel = color_select_mask(p);
        return select(sel, 1.0 - sel, invert);
    }
    // Anchor: the anchor paint layer's alpha, height or luminance at this texel, unfiltered.
    if (mode == 12u) {
        if (!anc_ok) {
            return 0.0;
        }
        let a = textureLoad(anchor_a, p, 0);
        let h = textureLoad(anchor_h, p, 0);
        var v = a.a;
        if (anc_src == 1u) {
            v = h.x;
        } else if (anc_src == 2u) {
            v = dot(a.rgb, vec3<f32>(0.2126, 0.7152, 0.0722));
        }
        let c = clamp(v, 0.0, 1.0);
        return select(c, 1.0 - c, invert);
    }
    let maps = textureLoad(bake_maps, p, 0);
    let noise = fbm(b0.xyz * noise_scale + vec3<f32>(3.1, 7.7, 1.3));
    var feature = 0.0;
    switch mode {
        case 1u: { feature = clamp((b1.w - 0.5) * 2.0, 0.0, 1.0); }
        case 2u: { feature = clamp((0.5 - b1.w) * 2.0, 0.0, 1.0); }
        case 3u: { feature = clamp(b1.y, 0.0, 1.0); }
        case 5u: { feature = clamp(b0.y * 0.5 + 0.5, 0.0, 1.0); }
        // AO dirt: occluded areas
        case 6u: { feature = clamp(1.0 - maps.x, 0.0, 1.0); }
        // Thickness
        case 7u: { feature = clamp(maps.y, 0.0, 1.0); }
        // World gradient along an axis, centered on an offset
        case 8u: {
            let t = (dot(b0.xyz, normalize(axis.xyz)) - params.x) / (2.0 * axis.w);
            feature = clamp(0.5 + t, 0.0, 1.0);
        }
        // Edge wear: curvature at a world-space width, kept off occluded edges by AO
        case 9u: {
            let n = normalize(b1.xyz);
            let c = world_curvature(p, b0, n, params.y) * params.y;
            feature = clamp(c, 0.0, 1.0) * mix(1.0, maps.x * maps.x, params.z);
        }
        // Directional light, N . L with optional wrap
        case 10u: {
            let nl = dot(normalize(b1.xyz), normalize(light.xyz));
            feature = clamp((nl + light.w) / (1.0 + light.w), 0.0, 1.0);
        }
        default: { feature = noise; }
    }
    if (mode != 4u) {
        feature = feature + (noise - 0.5) * noise_amount * 2.0;
    }
    let width = (1.0 - contrast) * 0.5 + 0.005;
    let threshold = 1.0 - level;
    var g = smoothstep(threshold - width, threshold + width, feature);
    if (invert) {
        g = 1.0 - g;
    }
    return g;
}

// The primary generator of the layer (`LayerUniform.gen*`, world parameters in `GenUniform`).
fn generator_primary(p: vec2<i32>) -> f32 {
    return generator_eval(p, u32(lu.gen.x + 0.5), lu.gen.y, lu.gen.z, lu.gen2.x, lu.gen2.y, lu.gen.w > 0.5, gx.axis, gx.light, gx.params, gx.anchor.x > 0.5, u32(gx.anchor.y + 0.5));
}

// Combines the value so far with an effect's value (`MaskOp` order).
fn combine_op(g: f32, v: f32, op: u32) -> f32 {
    switch op {
        case 1u: { return min(g + v, 1.0); }
        case 2u: { return max(g - v, 0.0); }
        case 3u: { return max(g, v); }
        case 4u: { return min(g, v); }
        case 5u: { return v; }
        default: { return g * v; }
    }
}

// The layer's mask value at p: the primary generator, then each enabled mask-stack effect
// (`ents`, at most 3), mixed in by its opacity.
fn generator(p: vec2<i32>) -> f32 {
    var g = generator_primary(p);
    for (var i = 0; i < 3; i = i + 1) {
        let e = gx.ents[i];
        if (e[4].w < 0.5) {
            continue;
        }
        let v = generator_eval(p, u32(e[0].x + 0.5), e[0].y, e[0].z, e[1].x, e[1].y, e[0].w > 0.5, e[2], e[3], e[4], e[5].x > 0.5, u32(e[5].y + 0.5));
        g = mix(g, combine_op(g, v, u32(e[1].z + 0.5)), e[1].w);
    }
    return g;
}

// Alpha of accum0 tracks how much of a folder's color the layers inside have touched (the
// main stack starts at 1 and stays there). See layers.wgsl.
fn union_alpha(prev: f32, cover: f32) -> f32 {
    return 1.0 - (1.0 - prev) * (1.0 - clamp(cover, 0.0, 1.0));
}

struct CompOut {
    @location(0) o0: vec4<f32>,
    @location(1) o1: vec4<f32>,
    @location(2) o2: vec4<f32>,
};

@fragment
fn fs_composite(@builtin(position) frag: vec4<f32>) -> CompOut {
    let p = vec2<i32>(frag.xy);
    let c0 = textureLoad(prev0, p, 0);
    let c1 = textureLoad(prev1, p, 0);
    let c2 = textureLoad(prev2, p, 0);
    var mask = textureLoad(layer_mask, p, 0).r * lu.params.z;

    var col = lu.fill_color.rgb;
    var col_a = lu.fill_color.a;
    var rough = lu.fill_vals.x;
    var rough_a = lu.fill_en.x;
    var metal = lu.fill_vals.y;
    var metal_a = lu.fill_en.y;
    var height = lu.fill_vals.z;
    var height_a = lu.fill_en.z;

    if (lu.params.x < 0.5) {
        let A = textureLoad(layer_a, p, 0);
        let B = textureLoad(layer_b, p, 0);
        let H = textureLoad(layer_h, p, 0);
        col = A.rgb;
        col_a = A.a;
        rough = B.x;
        metal = B.y;
        rough_a = B.z;
        metal_a = B.w;
        height = H.x;
        height_a = H.y;
    } else {
        mask = mask * generator(p);
        if (lu.fill_vals.w > 0.5) {
            // Image / procedural fill: its channels were resolved into layer_a/b/h (fill_resolve.wgsl).
            let A = textureLoad(layer_a, p, 0);
            let B = textureLoad(layer_b, p, 0);
            let H = textureLoad(layer_h, p, 0);
            col = A.rgb;
            col_a = A.a;
            rough = B.x;
            metal = B.y;
            rough_a = B.z;
            metal_a = B.w;
            height = H.x;
            height_a = H.y;
        }
    }

    var o: CompOut;
    if (lu.params.x > 1.5) {
        // Adjustment: change what's below, as far as the mask (and generator) reach.
        let tgt = u32(lu.levels.w + 0.5);
        var adj = adjust_color(c0.rgb);
        if (tgt == 0u) {
            adj = levels3(adj);
        }
        adj = color_post(adj);
        o.o0 = vec4<f32>(mix(c0.rgb, adj, mask), union_alpha(c0.a, mask));
        var ar = clamp(c1.x + lu.adj2.x, 0.0, 1.0);
        var am = clamp(c1.y + lu.adj2.y, 0.0, 1.0);
        var ah = c1.z;
        if (tgt == 1u) { ar = levels1(ar); }
        if (tgt == 2u) { am = levels1(am); }
        if (tgt == 3u) { ah = levels1(ah); }
        if (lu.invert.y > 0.5) { ar = 1.0 - ar; }
        if (lu.invert.z > 0.5) { am = 1.0 - am; }
        if (lu.invert.w > 0.5) { ah = 1.0 - ah; }
        o.o1 = vec4<f32>(mix(c1.x, ar, mask), mix(c1.y, am, mask), mix(c1.z, ah, mask), 1.0);
        o.o2 = c2;
        return o;
    }
    let blended = blend_color(u32(lu.params.y + 0.5), c0.rgb, col);
    o.o0 = vec4<f32>(mix(c0.rgb, blended, col_a * mask), union_alpha(c0.a, col_a * mask));
    let r = mix(c1.x, rough, rough_a * mask);
    let m = mix(c1.y, metal, metal_a * mask);
    var h = mix(c1.z, height, height_a * mask);
    if (lu.params.w > 0.5) {
        h = clamp(c1.z + (height - 0.5) * height_a * mask, 0.0, 1.0);
    }
    o.o1 = vec4<f32>(r, m, h, 1.0);
    // Emissive blends with the layer's blend mode, weighted by its coverage; opacity blends Normal.
    let ex = layer_ext(p);
    let ecov = ex.ea * mask;
    let eblend = blend_color(u32(lu.params.y + 0.5), c2.rgb, ex.e);
    o.o2 = vec4<f32>(mix(c2.rgb, eblend, ecov), mix(c2.a, ex.op, ex.opa * mask));
    return o;
}
