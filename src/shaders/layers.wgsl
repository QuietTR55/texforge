// Layer-stack passes: folders, filter layers, merge down, flatten and thumbnails.
// Compiled together with composite.wgsl (appended after it), so every pass shares its
// bind group layout and helpers (`lu`, `generator`, `blend_color`, `adjust_color`...):
//   lu               the layer's LayerUniform
//   prev0 / prev1    the accumulated material below (color, rough/metal/height)
//   layer_a/b/h      the layer's own textures (or whatever a pass says they are)
//   layer_mask       the layer's mask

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
    return o;
}

// prev0/1 = the stack below the folder, layer_a/layer_b = the finished group, layer_mask =
// the folder's mask. Blends the group into the stack with the folder's mode and opacity.
@fragment
fn fs_group_end(@builtin(position) frag: vec4<f32>) -> CompOut {
    let p = vec2<i32>(frag.xy);
    let c0 = textureLoad(prev0, p, 0);
    let c1 = textureLoad(prev1, p, 0);
    let g0 = textureLoad(layer_a, p, 0);
    let g1 = textureLoad(layer_b, p, 0);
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
    var o: CompOut;
    o.o0 = vec4<f32>(col, 1.0);
    o.o1 = vec4<f32>(mix(c1.xyz, g1.xyz, mask), 1.0);
    return o;
}

// ---- Filters ----------------------------------------------------------------------------
// Separable gaussian blur over texels that belong to a UV island (bake0 alpha), so the empty
// background doesn't bleed into the islands. Radius in texels is lu.adj.y; the kernel takes at
// most 32 taps per side and strides past that.

fn blur_axis(p: vec2<i32>, dir: vec2<i32>, use_layer: bool) -> array<vec4<f32>, 2> {
    let dims = textureDimensions(bake0);
    let radius = max(lu.adj.y, 0.0);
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
        let off = vec2<i32>(i32(round(f32(i) * step))) * dir;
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

// Horizontal pass: prev0/1 -> scratch.
@fragment
fn fs_blur_h(@builtin(position) frag: vec4<f32>) -> CompOut {
    let r = blur_axis(vec2<i32>(frag.xy), vec2<i32>(1, 0), false);
    var o: CompOut;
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
        o.a = vec4<f32>(mix(ba.rgb, adjust_color(ba.rgb), sm), bca);
        o.b = vec4<f32>(
            mix(bb.x, clamp(bb.x + lu.adj2.x, 0.0, 1.0), sm),
            mix(bb.y, clamp(bb.y + lu.adj2.y, 0.0, 1.0), sm),
            bra,
            bma
        );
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
    let r = over_s(rough, rough_a * sm, bb.x, bra);
    let m = over_s(metal, metal_a * sm, bb.y, bma);
    o.a = vec4<f32>(rgb, oa);
    o.b = vec4<f32>(r.x, m.x, r.y, m.y);
    return o;
}

@fragment
fn fs_merge_h(@builtin(position) frag: vec4<f32>) -> @location(0) vec4<f32> {
    let p = vec2<i32>(frag.xy);
    let bm = textureLoad(layer_h, p, 0).r * lu.adj2.z;
    let bh = textureLoad(prev0, p, 0);
    let ba = bh.y * bm;
    if (lu.params.x > 1.5) {
        return vec4<f32>(bh.x, ba, 0.0, 1.0);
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
    if (lu.params.w > 0.5) {
        let base = select(0.5, bh.x, ba > 0.0);
        return vec4<f32>(clamp(base + (height - 0.5) * s, 0.0, 1.0), oa, 0.0, 1.0);
    }
    let r = over_s(height, s, bh.x, ba);
    return vec4<f32>(r.x, r.y, 0.0, 1.0);
}

// ---- Flatten ----------------------------------------------------------------------------
// prev0/prev1 = the finished material (mat0/mat1). Writes an opaque paint layer.

struct FlattenOut {
    @location(0) a: vec4<f32>,
    @location(1) b: vec4<f32>,
    @location(2) h: vec4<f32>,
};

@fragment
fn fs_flatten(@builtin(position) frag: vec4<f32>) -> FlattenOut {
    let p = vec2<i32>(frag.xy);
    let c0 = textureLoad(prev0, p, 0);
    let c1 = textureLoad(prev1, p, 0);
    var o: FlattenOut;
    o.a = vec4<f32>(clamp(c0.rgb, vec3<f32>(0.0), vec3<f32>(1.0)), 1.0);
    o.b = vec4<f32>(clamp(c1.x, 0.0, 1.0), clamp(c1.y, 0.0, 1.0), 1.0, 1.0);
    o.h = vec4<f32>(clamp(c1.z, 0.0, 1.0), 1.0, 0.0, 1.0);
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

fn checker(frag: vec2<f32>) -> vec3<f32> {
    let c = (u32(frag.x / 6.0) + u32(frag.y / 6.0)) % 2u;
    return vec3<f32>(select(0.34, 0.5, c == 0u));
}

// Color of a paint layer over a checkerboard, or a fill layer's color.
@fragment
fn fs_thumb_color(@builtin(position) frag: vec4<f32>) -> @location(0) vec4<f32> {
    let bg = checker(frag.xy);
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
