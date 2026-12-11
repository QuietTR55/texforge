// Layer-stack passes: folders, filter layers, merge down, flatten and thumbnails.
// Compiled together with composite.wgsl (appended after it), so every pass shares its
// bind group layout and helpers (`lu`, `generator`, `blend_color`, `adjust_color`...):
//   lu               the layer's LayerUniform (blend modes: params.y, channel.xyz)
//   prev0 / prev1    the accumulated material below (color, rough/metal/height)
//   prev2            the accumulated emissive (rgb) and opacity (a)
//   prev3            the accumulated normal xy (decoded)
//   layer_a/b/h/e/o/n  the layer's own textures (or whatever a pass says they are)
//   layer_mask       the layer's mask
// Filters and folders pass emissive / opacity through (the filters don't touch them yet).

fn tex_clamp(p: vec2<i32>, dims: vec2<u32>) -> vec2<i32> {
    return clamp(p, vec2<i32>(0), vec2<i32>(dims) - vec2<i32>(1));
}

// ---- Folders ----------------------------------------------------------------------------
// A folder's members composite into a scratch pair that starts as a copy of the stack so far
// (so channels they don't touch stay as they were) with alpha 0. composite.wgsl then
// accumulates, in alpha, how much of the color the members covered.

@fragment
fn fs_group_begin(@builtin(position) frag: vec4<f32>) -> CompOut {
    let p = vec2<i32>(frag.xy);
    var o: CompOut;
    o.o0 = vec4<f32>(textureLoad(prev0, p, 0).rgb, 0.0);
    o.o1 = textureLoad(prev1, p, 0);
    o.o2 = textureLoad(prev2, p, 0);
    o.o3 = textureLoad(prev3, p, 0);
    return o;
}

// One scalar channel of a folder: the group value g replaces the stack value b, or (for a
// channel blend mode) blends in with the same coverage rule as the color.
fn group_scalar(mode: u32, b: f32, g: f32, cov: f32, mask: f32, height: bool) -> f32 {
    if (mode == 0u) {
        return mix(b, g, mask);
    }
    if (cov <= 1e-4) {
        return b;
    }
    let src = clamp(b + (g - b) / cov, 0.0, 1.0);
    var bl = scalar_blend(mode, b, src);
    if (height) {
        bl = height_blend(mode, b, src);
    }
    return clamp(mix(b, bl, mask * cov), 0.0, 1.0);
}

// prev0/1 = the stack below the folder, layer_a/layer_b = the finished group, layer_mask =
// the folder's mask. Blends the group into the stack with the folder's color mode, channel
// modes and opacity.
@fragment
fn fs_group_end(@builtin(position) frag: vec4<f32>) -> CompOut {
    let p = vec2<i32>(frag.xy);
    let c0 = textureLoad(prev0, p, 0);
    let c1 = textureLoad(prev1, p, 0);
    let c2 = textureLoad(prev2, p, 0);
    let g0 = textureLoad(layer_a, p, 0);
    let g1 = textureLoad(layer_b, p, 0);
    // The group's emissive / opacity: `layer_e` holds the group's third accumulator.
    let g2 = textureLoad(layer_e, p, 0);
    // The group's normal accumulator is `layer_n` (its fourth accumulator).
    let g3 = textureLoad(layer_n, p, 0);
    let c3 = textureLoad(prev3, p, 0);
    let mask = textureLoad(layer_mask, p, 0).r * lu.params.z * generator(p);
    let mode = u32(lu.params.y + 0.5);
    var col = mix(c0.rgb, g0.rgb, mask);
    if (mode != 0u) {
        // The group result already contains the stack below; recover the color the members
        // contributed from their coverage, blend that, and weight by the coverage.
        let cov = g0.a;
        if (cov > 1e-4) {
            let src = clamp(c0.rgb + (g0.rgb - c0.rgb) / cov, vec3<f32>(0.0), vec3<f32>(1.0));
            col = mix(c0.rgb, blend_color(mode, c0.rgb, src), mask * cov);
        } else {
            col = c0.rgb;
        }
    }
    let cov = g0.a;
    var o: CompOut;
    o.o0 = vec4<f32>(col, 1.0);
    o.o1 = vec4<f32>(
        group_scalar(u32(lu.channel.x + 0.5), c1.x, g1.x, cov, mask, false),
        group_scalar(u32(lu.channel.y + 0.5), c1.y, g1.y, cov, mask, false),
        group_scalar(u32(lu.channel.z + 0.5), c1.z, g1.z, cov, mask, true),
        1.0
    );
    // Emissive and opacity mix by the folder's mask (no blend mode for emissive yet).
    o.o2 = vec4<f32>(mix(c2.rgb, g2.rgb, mask), mix(c2.a, g2.a, mask));
    o.o3 = vec4<f32>(mix(c3.xy, g3.xy, mask), 0.0, 0.0);
    return o;
}

// ---- Filters ----------------------------------------------------------------------------
// Separable gaussian blur over texels that belong to a UV island (bake0 alpha), so the empty
// background doesn't bleed into the islands. Radius in texels is lu.adj.y; the kernel takes at
// most 32 taps per side and strides past that.

// Gaussian blur along `dir` (texels, may be fractional) over `radius` texels either side.
fn blur_line(p: vec2<i32>, dir: vec2<f32>, radius: f32, use_layer: bool) -> array<vec4<f32>, 2> {
    let dims = textureDimensions(bake0);
    var taps = i32(min(ceil(radius), 32.0));
    var step = 1.0;
    if (radius > 32.0) {
        taps = 32;
        step = radius / 32.0;
    }
    let sigma = max(radius / 3.0, 0.3);
    var sum0 = vec4<f32>(0.0);
    var sum1 = vec4<f32>(0.0);
    var wsum = 0.0;
    for (var i = -taps; i <= taps; i = i + 1) {
        let off = vec2<i32>(round(f32(i) * step * dir));
        let q = tex_clamp(p + off, dims);
        if (textureLoad(bake0, q, 0).a < 0.5) {
            continue;
        }
        let d = f32(i) * step;
        let w = exp(-(d * d) / (2.0 * sigma * sigma));
        if (use_layer) {
            sum0 = sum0 + w * textureLoad(layer_a, q, 0);
            sum1 = sum1 + w * textureLoad(layer_b, q, 0);
        } else {
            sum0 = sum0 + w * textureLoad(prev0, q, 0);
            sum1 = sum1 + w * textureLoad(prev1, q, 0);
        }
        wsum = wsum + w;
    }
    if (wsum <= 1e-6) {
        if (use_layer) {
            return array<vec4<f32>, 2>(textureLoad(layer_a, p, 0), textureLoad(layer_b, p, 0));
        }
        return array<vec4<f32>, 2>(textureLoad(prev0, p, 0), textureLoad(prev1, p, 0));
    }
    return array<vec4<f32>, 2>(sum0 / wsum, sum1 / wsum);
}

fn blur_axis(p: vec2<i32>, dir: vec2<i32>, use_layer: bool) -> array<vec4<f32>, 2> {
    return blur_line(p, vec2<f32>(dir), max(lu.adj.y, 0.0), use_layer);
}

// Writes a filtered result over the stack below: each enabled channel is mixed with the
// filtered value by the mask (the same rule as the blur's second pass).
fn filtered_out(c0: vec4<f32>, c1: vec4<f32>, c2: vec4<f32>, c3: vec4<f32>, f0: vec3<f32>, f1: vec3<f32>, mask: f32) -> CompOut {
    var o: CompOut;
    o.o0 = vec4<f32>(mix(c0.rgb, f0, mask * lu.fill_color.a), c0.a);
    o.o1 = vec4<f32>(
        mix(c1.x, f1.x, mask * lu.fill_en.x),
        mix(c1.y, f1.y, mask * lu.fill_en.y),
        mix(c1.z, f1.z, mask * lu.fill_en.z),
        1.0
    );
    o.o2 = c2;
    o.o3 = c3;
    return o;
}

// ---- Noise ------------------------------------------------------------------------------
// Deterministic per-cell grain in -1..1: an integer hash of the cell, so every composite gives
// the same texels. Cells are lu.fx.x texels wide. Monochrome: all channels share one value.
// Amount: lu.adj.z (0..1). Channels: lu.fill_color.a, lu.fill_en.xyz as for blur.

fn grain_hash(c: vec2<i32>, salt: u32) -> f32 {
    var h = ((bitcast<u32>(c.x) * 0x27d4eb2du) ^ (bitcast<u32>(c.y) * 0x165667b1u)) ^ (salt * 0x9e3779b9u);
    h = (h ^ (h >> 15u)) * 0x2c1b3c6du;
    h = (h ^ (h >> 12u)) * 0x297a2d39u;
    h = h ^ (h >> 15u);
    return f32(h) / 4294967296.0 * 2.0 - 1.0;
}

// Channel k: 0-2 color rgb, 3 roughness, 4 metallic, 5 height.
fn grain(cell: vec2<i32>, k: u32, mono: bool) -> f32 {
    return grain_hash(cell, select(k, 0u, mono));
}

@fragment
fn fs_noise(@builtin(position) frag: vec4<f32>) -> CompOut {
    let p = vec2<i32>(frag.xy);
    let c0 = textureLoad(prev0, p, 0);
    let c1 = textureLoad(prev1, p, 0);
    let cell = vec2<i32>(floor(vec2<f32>(p) / lu.fx.x));
    let mono = lu.fx.z > 0.5;
    let amt = lu.adj.z;
    let mask = textureLoad(layer_mask, p, 0).r * lu.params.z * generator(p);
    let f0 = clamp(c0.rgb + amt * vec3<f32>(grain(cell, 0u, mono), grain(cell, 1u, mono), grain(cell, 2u, mono)), vec3<f32>(0.0), vec3<f32>(1.0));
    let f1 = clamp(c1.xyz + amt * vec3<f32>(grain(cell, 3u, mono), grain(cell, 4u, mono), grain(cell, 5u, mono)), vec3<f32>(0.0), vec3<f32>(1.0));
    return filtered_out(c0, c1, textureLoad(prev2, p, 0), textureLoad(prev3, p, 0), f0, f1, mask);
}

// ---- Warp -------------------------------------------------------------------------------
// Each texel reads the stack below from a displaced position: two smooth noise fields (feature
// size lu.fx.y texels) give the displacement, of up to lu.adj.y texels. The read is a bilinear
// blend weighted by the coverage (bake0 alpha), so content is not pulled across UV islands from
// empty texels, and a texel with no covered neighbours keeps its value.

@fragment
fn fs_warp(@builtin(position) frag: vec4<f32>) -> CompOut {
    let p = vec2<i32>(frag.xy);
    let dims = vec2<i32>(textureDimensions(bake0));
    let c0 = textureLoad(prev0, p, 0);
    let c1 = textureLoad(prev1, p, 0);
    let q = vec2<f32>(p) / lu.fx.y;
    let d = vec2<f32>(value_noise(vec3<f32>(q, 0.0)), value_noise(vec3<f32>(q + vec2<f32>(17.3, 5.1), 0.0))) * 2.0 - 1.0;
    let src = vec2<f32>(p) + d * lu.adj.y;
    let base = floor(src);
    let f = src - base;
    var acc0 = vec4<f32>(0.0);
    var acc1 = vec4<f32>(0.0);
    var wsum = 0.0;
    for (var j = 0; j < 2; j = j + 1) {
        for (var i = 0; i < 2; i = i + 1) {
            let t = clamp(vec2<i32>(base) + vec2<i32>(i, j), vec2<i32>(0), dims - vec2<i32>(1));
            let w = select(1.0 - f.x, f.x, i == 1) * select(1.0 - f.y, f.y, j == 1) * textureLoad(bake0, t, 0).a;
            acc0 = acc0 + w * textureLoad(prev0, t, 0);
            acc1 = acc1 + w * textureLoad(prev1, t, 0);
            wsum = wsum + w;
        }
    }
    var w0 = c0;
    var w1 = c1;
    if (wsum > 1e-6) {
        w0 = acc0 / wsum;
        w1 = acc1 / wsum;
    }
    let mask = textureLoad(layer_mask, p, 0).r * lu.params.z * generator(p);
    return filtered_out(c0, c1, textureLoad(prev2, p, 0), textureLoad(prev3, p, 0), w0.rgb, w1.xyz, mask);
}

// ---- Directional blur -------------------------------------------------------------------
// Blur along the angle lu.fx.w (radians) over lu.adj.y texels. One pass over the stack below.

@fragment
fn fs_dir_blur(@builtin(position) frag: vec4<f32>) -> CompOut {
    let p = vec2<i32>(frag.xy);
    let c0 = textureLoad(prev0, p, 0);
    let c1 = textureLoad(prev1, p, 0);
    let dir = vec2<f32>(cos(lu.fx.w), sin(lu.fx.w));
    let b = blur_line(p, dir, max(lu.adj.y, 0.0), false);
    let mask = textureLoad(layer_mask, p, 0).r * lu.params.z * generator(p);
    return filtered_out(c0, c1, textureLoad(prev2, p, 0), textureLoad(prev3, p, 0), b[0].rgb, b[1].xyz, mask);
}

struct BlurOut {
    @location(0) o0: vec4<f32>,
    @location(1) o1: vec4<f32>,
};

// Horizontal pass: prev0/1 -> scratch.
@fragment
fn fs_blur_h(@builtin(position) frag: vec4<f32>) -> BlurOut {
    let r = blur_axis(vec2<i32>(frag.xy), vec2<i32>(1, 0), false);
    var o: BlurOut;
    o.o0 = r[0];
    o.o1 = r[1];
    return o;
}

// Vertical pass over the scratch (layer_a/b), then blend the filtered result with the
// original (prev0/1) through the mask. Filter mode: lu.adj.x (0 blur, 1 sharpen), amount:
// lu.adj.z. Channels: color lu.fill_color.a, rough/metal/height lu.fill_en.xyz.
@fragment
fn fs_blur_v(@builtin(position) frag: vec4<f32>) -> CompOut {
    let p = vec2<i32>(frag.xy);
    let c0 = textureLoad(prev0, p, 0);
    let c1 = textureLoad(prev1, p, 0);
    let b = blur_axis(p, vec2<i32>(0, 1), true);
    var f0 = b[0].rgb;
    var f1 = b[1].xyz;
    if (lu.adj.x > 0.5) {
        f0 = clamp(c0.rgb + (c0.rgb - b[0].rgb) * lu.adj.z, vec3<f32>(0.0), vec3<f32>(1.0));
        f1 = clamp(c1.xyz + (c1.xyz - b[1].xyz) * lu.adj.z, vec3<f32>(0.0), vec3<f32>(1.0));
    }
    let mask = textureLoad(layer_mask, p, 0).r * lu.params.z * generator(p);
    var o: CompOut;
    o.o0 = vec4<f32>(mix(c0.rgb, f0, mask * lu.fill_color.a), c0.a);
    o.o1 = vec4<f32>(
        mix(c1.x, f1.x, mask * lu.fill_en.x),
        mix(c1.y, f1.y, mask * lu.fill_en.y),
        mix(c1.z, f1.z, mask * lu.fill_en.z),
        1.0
    );
    o.o2 = textureLoad(prev2, p, 0);
    o.o3 = textureLoad(prev3, p, 0);
    return o;
}

// ---- Merge down -------------------------------------------------------------------------
// Merges layer S (lu) into paint layer B. B's mask and opacity (lu.adj2.z) are baked into its
// alphas; S is composited over it with the usual straight-alpha "over" and S's blend mode.
// Two passes because of the binding count.
//   pass 1 (fs_merge_ab): prev0 = B.a, prev1 = B.b, layer_a/b = S.a/b, layer_h = B.mask,
//                         layer_mask = S.mask
//   pass 2 (fs_merge_h):  prev0 = B.h, layer_a = S.h, layer_h = B.mask, layer_mask = S.mask

fn over_s(v: f32, s: f32, bv: f32, ba: f32) -> vec2<f32> {
    let oa = s + ba * (1.0 - s);
    if (oa <= 1e-5) {
        return vec2<f32>(bv, 0.0);
    }
    return vec2<f32>((v * s + bv * ba * (1.0 - s)) / oa, oa);
}

fn merge_mask(p: vec2<i32>) -> f32 {
    var m = textureLoad(layer_mask, p, 0).r * lu.params.z;
    if (lu.params.x > 0.5) {
        m = m * generator(p);
    }
    return m;
}

struct MergeABOut {
    @location(0) a: vec4<f32>,
    @location(1) b: vec4<f32>,
};

@fragment
fn fs_merge_ab(@builtin(position) frag: vec4<f32>) -> MergeABOut {
    let p = vec2<i32>(frag.xy);
    let bm = textureLoad(layer_h, p, 0).r * lu.adj2.z;
    let ba = textureLoad(prev0, p, 0);
    let bb = textureLoad(prev1, p, 0);
    let bca = ba.a * bm;
    let bra = bb.z * bm;
    let bma = bb.w * bm;
    let sm = merge_mask(p);
    var o: MergeABOut;
    if (lu.params.x > 1.5) {
        // Adjustment layer: change what the paint layer holds.
        o.a = vec4<f32>(mix(ba.rgb, color_post(adjust_color(ba.rgb)), sm), bca);
        var nr = clamp(bb.x + lu.adj2.x, 0.0, 1.0);
        var nm = clamp(bb.y + lu.adj2.y, 0.0, 1.0);
        if (lu.invert.y > 0.5) { nr = 1.0 - nr; }
        if (lu.invert.z > 0.5) { nm = 1.0 - nm; }
        o.b = vec4<f32>(mix(bb.x, nr, sm), mix(bb.y, nm, sm), bra, bma);
        return o;
    }
    var col = lu.fill_color.rgb;
    var col_a = lu.fill_color.a;
    var rough = lu.fill_vals.x;
    var rough_a = lu.fill_en.x;
    var metal = lu.fill_vals.y;
    var metal_a = lu.fill_en.y;
    // Paint layers and image / procedural fills (fill_vals.w, resolved into layer_a/b/h).
    if (lu.params.x < 0.5 || lu.fill_vals.w > 0.5) {
        let sa = textureLoad(layer_a, p, 0);
        let sb = textureLoad(layer_b, p, 0);
        col = sa.rgb;
        col_a = sa.a;
        rough = sb.x;
        metal = sb.y;
        rough_a = sb.z;
        metal_a = sb.w;
    }
    let mode = u32(lu.params.y + 0.5);
    let blended = mix(col, blend_color(mode, ba.rgb, col), bca);
    let sca = col_a * sm;
    let oa = sca + bca * (1.0 - sca);
    var rgb = ba.rgb;
    if (oa > 1e-5) {
        rgb = (blended * sca + ba.rgb * bca * (1.0 - sca)) / oa;
    }
    // Channel blend modes work like the color one: the source value is blended with the base
    // where the base is covered, then composited over it.
    let cr = mix(rough, scalar_blend(u32(lu.channel.x + 0.5), bb.x, rough), bra);
    let cm = mix(metal, scalar_blend(u32(lu.channel.y + 0.5), bb.y, metal), bma);
    let r = over_s(cr, rough_a * sm, bb.x, bra);
    let m = over_s(cm, metal_a * sm, bb.y, bma);
    o.a = vec4<f32>(rgb, oa);
    o.b = vec4<f32>(clamp(r.x, 0.0, 1.0), clamp(m.x, 0.0, 1.0), r.y, m.y);
    return o;
}

struct MergeEOOut {
    @location(0) e: vec4<f32>,
    @location(1) o: vec4<f32>,
};

// Emissive and opacity of the merge, same rules as the composite: the upper layer's coverage
// over the paint layer's, with B's mask and opacity baked in. prev0 = B.e, prev1 = B.o,
// layer_e/layer_o = S.e/S.o (through `layer_ext`), layer_h = B.mask, layer_mask = S.mask.
@fragment
fn fs_merge_eo(@builtin(position) frag: vec4<f32>) -> MergeEOOut {
    let p = vec2<i32>(frag.xy);
    let bm = textureLoad(layer_h, p, 0).r * lu.adj2.z;
    let be = textureLoad(prev0, p, 0);
    let bo = textureLoad(prev1, p, 0);
    let bea = be.a * bm;
    let boa = bo.g * bm;
    var o: MergeEOOut;
    if (lu.params.x > 1.5) {
        o.e = vec4<f32>(be.rgb, bea);
        o.o = vec4<f32>(bo.r, boa, 0.0, 0.0);
        return o;
    }
    let sm = merge_mask(p);
    let ex = layer_ext(p);
    let sea = ex.ea * sm;
    let mode = u32(lu.params.y + 0.5);
    let blended = blend_color(mode, be.rgb, ex.e);
    let oa = sea + bea * (1.0 - sea);
    var rgb = be.rgb;
    if (oa > 1e-5) {
        rgb = (blended * sea + be.rgb * bea * (1.0 - sea)) / oa;
    }
    let op = over_s(ex.op, ex.opa * sm, bo.r, boa);
    o.e = vec4<f32>(rgb, oa);
    o.o = vec4<f32>(op.x, op.y, 0.0, 0.0);
    return o;
}

@fragment
fn fs_merge_h(@builtin(position) frag: vec4<f32>) -> @location(0) vec4<f32> {
    let p = vec2<i32>(frag.xy);
    let bm = textureLoad(layer_h, p, 0).r * lu.adj2.z;
    let bh = textureLoad(prev0, p, 0);
    let ba = bh.y * bm;
    if (lu.params.x > 1.5) {
        var nh = bh.x;
        if (lu.invert.w > 0.5) { nh = 1.0 - nh; }
        return vec4<f32>(mix(bh.x, nh, merge_mask(p)), ba, 0.0, 1.0);
    }
    var height = lu.fill_vals.z;
    var height_a = lu.fill_en.z;
    if (lu.params.x < 0.5 || lu.fill_vals.w > 0.5) {
        let sh = textureLoad(layer_a, p, 0);
        height = sh.x;
        height_a = sh.y;
    }
    let s = height_a * merge_mask(p);
    let oa = s + ba * (1.0 - s);
    let hm = u32(lu.channel.z + 0.5);
    if (hm == 2u || hm == 3u) {
        // Add / Subtract are relative to the neutral 0.5 (see height_blend). Where nothing is
        // below, they start from neutral.
        let base = select(0.5, bh.x, ba > 0.0);
        return vec4<f32>(clamp(mix(base, height_blend(hm, base, height), s), 0.0, 1.0), oa, 0.0, 1.0);
    }
    let hb = mix(height, height_blend(hm, bh.x, height), ba);
    let r = over_s(hb, s, bh.x, ba);
    return vec4<f32>(r.x, r.y, 0.0, 1.0);
}

// ---- Normal merge -----------------------------------------------------------------------
// Merges the normal of layer S (lu) into paint layer B: B's normal (prev0, rg encoded, a
// coverage, with B's mask and opacity baked in) under S's, by S's coverage and the NormalBlend.
// prev0 = B.n, layer_n = S.n (through `layer_normal`), layer_h = B.mask, layer_mask = S.mask.
@fragment
fn fs_merge_n(@builtin(position) frag: vec4<f32>) -> @location(0) vec4<f32> {
    let p = vec2<i32>(frag.xy);
    let bm = textureLoad(layer_h, p, 0).r * lu.adj2.z;
    let bn = textureLoad(prev0, p, 0);
    let ba = bn.a * bm;
    if (lu.params.x > 1.5) {
        return vec4<f32>(bn.rg, ba, 0.0);
    }
    let sl = layer_normal(p);
    let sa = sl.z * merge_mask(p);
    let base = select(vec2<f32>(0.0), bn.rg * 2.0 - 1.0, ba > 0.0);
    let xy = mix(base, normal_mix(base, sl.xy, u32(lu.channel.w + 0.5)), sa);
    let oa = sa + ba * (1.0 - sa);
    if (oa <= 1e-5) {
        return vec4<f32>(0.5, 0.5, 0.0, 0.0);
    }
    return vec4<f32>(xy * 0.5 + 0.5, 0.0, oa);
}

// ---- Flatten ----------------------------------------------------------------------------
// prev0/prev1 = the finished material (mat0/mat1). Writes an opaque paint layer.

struct FlattenOut_all {
    a: vec4<f32>,
    b: vec4<f32>,
    h: vec4<f32>,
    e: vec4<f32>,
    o: vec4<f32>,
    n: vec4<f32>,
};

struct FlattenOut {
    @location(0) a: vec4<f32>,
    @location(1) b: vec4<f32>,
    @location(2) h: vec4<f32>,
    @location(3) e: vec4<f32>,
    @location(4) o: vec4<f32>,
};

// prev2 = the finished emissive / opacity (mat2). Fully covered: the flat layer holds it all.
fn fs_flatten_at(frag: vec4<f32>) -> FlattenOut_all {
    let p = vec2<i32>(frag.xy);
    let c0 = textureLoad(prev0, p, 0);
    let c1 = textureLoad(prev1, p, 0);
    let c2 = textureLoad(prev2, p, 0);
    var o: FlattenOut_all;
    o.a = vec4<f32>(clamp(c0.rgb, vec3<f32>(0.0), vec3<f32>(1.0)), 1.0);
    o.b = vec4<f32>(clamp(c1.x, 0.0, 1.0), clamp(c1.y, 0.0, 1.0), 1.0, 1.0);
    o.h = vec4<f32>(clamp(c1.z, 0.0, 1.0), 1.0, 0.0, 1.0);
    o.e = vec4<f32>(clamp(c2.rgb, vec3<f32>(0.0), vec3<f32>(1.0)), 1.0);
    o.o = vec4<f32>(clamp(c2.a, 0.0, 1.0), 1.0, 0.0, 1.0);
    let c3 = textureLoad(prev3, p, 0);
    o.n = vec4<f32>(clamp(c3.xy * 0.5 + 0.5, vec2<f32>(0.0), vec2<f32>(1.0)), 0.0, 1.0);
    return o;
}

// ---- Thumbnails -------------------------------------------------------------------------
// 48x48 previews. Each output texel averages an 8x8 grid of taps over its share of the layer.

const THUMB: f32 = 48.0;
const TAPS: i32 = 8;

fn thumb_tap(frag: vec2<f32>, i: i32, j: i32, dims: vec2<u32>) -> vec2<i32> {
    let uv = (frag + (vec2<f32>(f32(i), f32(j)) + 0.5) / f32(TAPS) - 0.5) / THUMB;
    return tex_clamp(vec2<i32>(floor(uv * vec2<f32>(dims))), dims);
}

fn thumb_checker(frag: vec2<f32>) -> vec3<f32> {
    let c = (u32(frag.x / 6.0) + u32(frag.y / 6.0)) % 2u;
    return vec3<f32>(select(0.34, 0.5, c == 0u));
}

// Color of a paint layer over a checkerboard, or a fill layer's color.
@fragment
fn fs_thumb_color(@builtin(position) frag: vec4<f32>) -> @location(0) vec4<f32> {
    let bg = thumb_checker(frag.xy);
    if (lu.params.x > 0.5 && lu.fill_vals.w < 0.5) {
        let c = select(vec3<f32>(0.5), lu.fill_color.rgb, lu.fill_color.a > 0.5);
        return vec4<f32>(c, 1.0);
    }
    let dims = textureDimensions(layer_a);
    var rgb = vec3<f32>(0.0);
    var a = 0.0;
    for (var j = 0; j < TAPS; j = j + 1) {
        for (var i = 0; i < TAPS; i = i + 1) {
            let t = textureLoad(layer_a, thumb_tap(frag.xy, i, j, dims), 0);
            rgb = rgb + t.rgb * t.a;
            a = a + t.a;
        }
    }
    let n = f32(TAPS * TAPS);
    let cover = a / n;
    let col = select(vec3<f32>(0.0), rgb / a, a > 0.0);
    return vec4<f32>(mix(bg, col, cover), 1.0);
}

// Mask as grayscale (times the generator, for the layers that have one).
@fragment
fn fs_thumb_mask(@builtin(position) frag: vec4<f32>) -> @location(0) vec4<f32> {
    let dims = textureDimensions(layer_mask);
    let gdims = textureDimensions(bake0);
    var sum = 0.0;
    for (var j = 0; j < TAPS; j = j + 1) {
        for (var i = 0; i < TAPS; i = i + 1) {
            var v = textureLoad(layer_mask, thumb_tap(frag.xy, i, j, dims), 0).r;
            if (lu.params.x > 0.5) {
                v = v * generator(thumb_tap(frag.xy, i, j, gdims));
            }
            sum = sum + v;
        }
    }
    let v = sum / f32(TAPS * TAPS);
    return vec4<f32>(v, v, v, 1.0);
}

// ---- Layer operations (engine/layerops.rs) ----------------------------------------------
// Mask baking: the layer's mask times its generator (mask stack included), into an R8 target.
@fragment
fn fs_mask_bake(@builtin(position) frag: vec4<f32>) -> @location(0) vec4<f32> {
    let p = vec2<i32>(frag.xy);
    return vec4<f32>(textureLoad(layer_mask, p, 0).r * generator(p), 0.0, 0.0, 1.0);
}

// Mask from the layer's coverage: the alpha of its color (a constant fill's color alpha).
@fragment
fn fs_mask_alpha(@builtin(position) frag: vec4<f32>) -> @location(0) vec4<f32> {
    let p = vec2<i32>(frag.xy);
    var a = textureLoad(layer_a, p, 0).a;
    if (lu.params.x > 0.5 && lu.fill_vals.w < 0.5) {
        a = lu.fill_color.a;
    }
    return vec4<f32>(a, 0.0, 0.0, 1.0);
}

struct RasterOut_all {
    a: vec4<f32>,
    b: vec4<f32>,
    h: vec4<f32>,
    e: vec4<f32>,
    o: vec4<f32>,
    n: vec4<f32>,
};

struct RasterOut {
    @location(0) a: vec4<f32>,
    @location(1) b: vec4<f32>,
    @location(2) h: vec4<f32>,
    @location(3) e: vec4<f32>,
    @location(4) o: vec4<f32>,
};

// Rasterizes a fill into paint-layer pixels: the same values fs_composite reads from a fill,
// with the mask and generator folded into the alpha channels (the paint layer keeps its mask
// at 1). Opacity, blend mode and height_add stay on the layer.
fn fs_rasterize_at(frag: vec4<f32>) -> RasterOut_all {
    let p = vec2<i32>(frag.xy);
    let m = textureLoad(layer_mask, p, 0).r * generator(p);
    var col = lu.fill_color.rgb;
    var col_a = lu.fill_color.a;
    var rough = lu.fill_vals.x;
    var metal = lu.fill_vals.y;
    var rough_a = lu.fill_en.x;
    var metal_a = lu.fill_en.y;
    var height = lu.fill_vals.z;
    var height_a = lu.fill_en.z;
    var emis = lu.ext.rgb;
    var emis_a = lu.ext.w;
    var opac = lu.ext2.x;
    var opac_a = lu.ext2.y;
    if (lu.fill_vals.w > 0.5) {
        let A = textureLoad(layer_a, p, 0);
        let B = textureLoad(layer_b, p, 0);
        let H = textureLoad(layer_h, p, 0);
        let E = textureLoad(layer_e, p, 0);
        let O = textureLoad(layer_o, p, 0);
        emis = E.rgb;
        emis_a = E.a;
        opac = O.r;
        opac_a = O.g;
        col = A.rgb;
        col_a = A.a;
        rough = B.x;
        metal = B.y;
        rough_a = B.z;
        metal_a = B.w;
        height = H.x;
        height_a = H.y;
    }
    // Normal: an image fill's normal map (coverage from its enable flag), or none.
    var nrm = vec4<f32>(0.5, 0.5, 0.0, 0.0);
    if (lu.fill_vals.w > 0.5) {
        let N = textureLoad(layer_n, p, 0);
        nrm = vec4<f32>(N.rg, 0.0, N.a);
    }
    var o: RasterOut_all;
    o.n = vec4<f32>(nrm.rg, 0.0, nrm.a * m);
    o.a = vec4<f32>(col, col_a * m);
    o.b = vec4<f32>(rough, metal, rough_a * m, metal_a * m);
    o.h = vec4<f32>(height, height_a * m, 0.0, 0.0);
    o.e = vec4<f32>(emis, emis_a * m);
    o.o = vec4<f32>(opac, opac_a * m, 0.0, 0.0);
    return o;
}

@fragment
fn fs_rasterize(@builtin(position) frag: vec4<f32>) -> RasterOut {
    let c = fs_rasterize_at(frag);
    var o: RasterOut;
    o.a = c.a;
    o.b = c.b;
    o.h = c.h;
    o.e = c.e;
    o.o = c.o;
    return o;
}

@fragment
fn fs_rasterize_n(@builtin(position) frag: vec4<f32>) -> @location(0) vec4<f32> {
    return fs_rasterize_at(frag).n;
}

@fragment
fn fs_flatten(@builtin(position) frag: vec4<f32>) -> FlattenOut {
    let c = fs_flatten_at(frag);
    var o: FlattenOut;
    o.a = c.a;
    o.b = c.b;
    o.h = c.h;
    o.e = c.e;
    o.o = c.o;
    return o;
}

@fragment
fn fs_flatten_n(@builtin(position) frag: vec4<f32>) -> @location(0) vec4<f32> {
    return fs_flatten_at(frag).n;
}
