// Destructive effects on a layer's R8 mask (`engine/maskfx.rs`). Every entry point reads the
// pre-effect mask (`src`) with textureLoad at integer texel coordinates, clamped to the
// texture, so nothing reads outside it. Separable passes set `dir` to (1,0) or (0,1).
//
// `isl` holds the UV island of every texel (island + 1; 0 = not covered). Blur, morphology and
// sharpen only gather neighbours of the centre's own island, so nothing bleeds across a seam.
// A centre outside every island is returned unchanged.

struct MaskFxUniform {
    // xy: texel step of this pass for the separable filters (1,0) or (0,1); zw: mask size.
    dir: vec4<f32>,
    // Blur: x = sigma (the kernel reaches 3 sigma texels). Morphology: x = radius (texels), y = 1 dilate / 0 erode.
    // Levels: x = in black, y = in white, z = gamma, w = out black. Sharpen: x = amount.
    // Gradient: xy = from (uv), zw = to (uv).
    p: vec4<f32>,
    // Levels: x = out white.
    q: vec4<f32>,
};

@group(0) @binding(0) var<uniform> fx: MaskFxUniform;
@group(0) @binding(1) var src: texture_2d<f32>;
@group(0) @binding(2) var isl: texture_2d<f32>;

fn clamp_texel(c: vec2<i32>) -> vec2<i32> {
    let dims = vec2<i32>(fx.dir.zw);
    return clamp(c, vec2<i32>(0, 0), dims - vec2<i32>(1, 1));
}

fn load_clamped(c: vec2<i32>) -> f32 {
    return textureLoad(src, clamp_texel(c), 0).r;
}

// Island id of a texel (0 = not covered).
fn island_at(c: vec2<i32>) -> f32 {
    return textureLoad(isl, clamp_texel(c), 0).r;
}

// Whether texel `c` may take part in a centre texel of island `me`: same covered island.
fn same_island(c: vec2<i32>, me: f32) -> bool {
    return me > 0.5 && island_at(c) == me;
}

fn texel(frag: vec4<f32>) -> vec2<i32> {
    return vec2<i32>(floor(frag.xy));
}

@fragment
fn fs_blur(@builtin(position) frag: vec4<f32>) -> @location(0) vec4<f32> {
    let sigma = max(fx.p.x, 0.5);
    let r = i32(ceil(sigma * 3.0));
    let step = vec2<i32>(fx.dir.xy);
    let c = texel(frag);
    let me = island_at(c);
    var sum = 0.0;
    var wsum = 0.0;
    for (var i = -r; i <= r; i = i + 1) {
        let p = c + step * i;
        if (same_island(p, me)) {
            let x = f32(i);
            let w = exp(-x * x / (2.0 * sigma * sigma));
            sum = sum + w * load_clamped(p);
            wsum = wsum + w;
        }
    }
    // The centre is always gathered (weight 1) when it is covered; uncovered texels stay.
    let v = select(load_clamped(c), sum / max(wsum, 1e-8), wsum > 0.0);
    return vec4<f32>(v, v, v, 1.0);
}

// Separable max (grow) or min (shrink) over a window of `radius` texels on each side. Square
// windows from two passes, so a painted square grows by exactly `radius` texels per side.
@fragment
fn fs_morph(@builtin(position) frag: vec4<f32>) -> @location(0) vec4<f32> {
    let r = i32(fx.p.x);
    let step = vec2<i32>(fx.dir.xy);
    let c = texel(frag);
    let me = island_at(c);
    let dilate = fx.p.y > 0.5;
    var v = select(1.0, 0.0, dilate);
    for (var i = -r; i <= r; i = i + 1) {
        let p = c + step * i;
        if (same_island(p, me)) {
            let s = load_clamped(p);
            v = select(min(v, s), max(v, s), dilate);
        }
    }
    // Uncovered texels are not morphed.
    let res = select(load_clamped(c), v, me > 0.5);
    return vec4<f32>(res, res, res, 1.0);
}

// Unsharp mask: v + amount * (v - 3x3 box blur of v), the box over the centre's island only.
@fragment
fn fs_sharpen(@builtin(position) frag: vec4<f32>) -> @location(0) vec4<f32> {
    let c = texel(frag);
    let me = island_at(c);
    let v = load_clamped(c);
    var sum = 0.0;
    var cnt = 0.0;
    for (var dy = -1; dy <= 1; dy = dy + 1) {
        for (var dx = -1; dx <= 1; dx = dx + 1) {
            let p = c + vec2<i32>(dx, dy);
            if (same_island(p, me)) {
                sum = sum + load_clamped(p);
                cnt = cnt + 1.0;
            }
        }
    }
    let blur = select(v, sum / max(cnt, 1.0), cnt > 0.0);
    let res = clamp(v + fx.p.x * (v - blur), 0.0, 1.0);
    return vec4<f32>(res, res, res, 1.0);
}

// Levels: input window, gamma (> 1 brightens the midtones), output window.
@fragment
fn fs_levels(@builtin(position) frag: vec4<f32>) -> @location(0) vec4<f32> {
    let v = load_clamped(texel(frag));
    let span = max(fx.p.y - fx.p.x, 1e-4);
    let t = pow(clamp((v - fx.p.x) / span, 0.0, 1.0), 1.0 / max(fx.p.z, 1e-3));
    let res = clamp(fx.p.w + t * (fx.q.x - fx.p.w), 0.0, 1.0);
    return vec4<f32>(res, res, res, 1.0);
}

// Linear gradient in the mask's own UV space (texel (0,0) is uv (0,0)): 0 at `from`,
// 1 at `to`, clamped beyond.
@fragment
fn fs_gradient(@builtin(position) frag: vec4<f32>) -> @location(0) vec4<f32> {
    let uv = frag.xy / fx.dir.zw;
    let g0 = fx.p.xy;
    let g1 = fx.p.zw;
    let d = g1 - g0;
    let len2 = max(dot(d, d), 1e-8);
    let t = clamp(dot(uv - g0, d) / len2, 0.0, 1.0);
    return vec4<f32>(t, t, t, 1.0);
}
