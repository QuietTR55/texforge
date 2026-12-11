// Shared by every shader module (prepended at load time).

struct MeshIn {
    @location(0) pos: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) uv: vec2<f32>,
    @location(3) tangent: vec4<f32>,
    @location(4) curvature: f32,
    @location(5) color: vec3<f32>,
};

// Maps a UV coordinate to clip space so the mesh rasterizes into texture space.
fn uv_to_clip(uv: vec2<f32>) -> vec4<f32> {
    return vec4<f32>(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0, 0.0, 1.0);
}

@vertex
fn vs_fullscreen(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
    let p = vec2<f32>(f32((i << 1u) & 2u), f32(i & 2u));
    return vec4<f32>(p * 2.0 - 1.0, 0.0, 1.0);
}

fn srgb_to_linear(c: vec3<f32>) -> vec3<f32> {
    let lo = c / 12.92;
    let hi = pow((c + 0.055) / 1.055, vec3<f32>(2.4));
    return select(hi, lo, c <= vec3<f32>(0.04045));
}

fn hash3(p: vec3<f32>) -> f32 {
    let q = fract(p * 0.3183099 + vec3<f32>(0.71, 0.113, 0.419)) * 17.0;
    return fract(q.x * q.y * q.z * (q.x + q.y + q.z));
}

fn value_noise(x: vec3<f32>) -> f32 {
    let i = floor(x);
    let f = fract(x);
    let u = f * f * (3.0 - 2.0 * f);
    let n000 = hash3(i);
    let n100 = hash3(i + vec3<f32>(1.0, 0.0, 0.0));
    let n010 = hash3(i + vec3<f32>(0.0, 1.0, 0.0));
    let n110 = hash3(i + vec3<f32>(1.0, 1.0, 0.0));
    let n001 = hash3(i + vec3<f32>(0.0, 0.0, 1.0));
    let n101 = hash3(i + vec3<f32>(1.0, 0.0, 1.0));
    let n011 = hash3(i + vec3<f32>(0.0, 1.0, 1.0));
    let n111 = hash3(i + vec3<f32>(1.0, 1.0, 1.0));
    let x00 = mix(n000, n100, u.x);
    let x10 = mix(n010, n110, u.x);
    let x01 = mix(n001, n101, u.x);
    let x11 = mix(n011, n111, u.x);
    return mix(mix(x00, x10, u.y), mix(x01, x11, u.y), u.z);
}

fn fbm(p: vec3<f32>) -> f32 {
    var a = 0.5;
    var s = 0.0;
    var q = p;
    for (var i = 0; i < 5; i = i + 1) {
        s = s + a * value_noise(q);
        q = q * 2.03 + vec3<f32>(17.1, 3.7, 9.2);
        a = a * 0.5;
    }
    return s / 0.96875;
}

// Straight-alpha "over": returns (value, alpha).
fn over_scalar(v: f32, s: f32, bv: f32, ba: f32) -> vec2<f32> {
    let oa = s + ba * (1.0 - s);
    if (oa <= 1e-5) {
        return vec2<f32>(v, 0.0);
    }
    return vec2<f32>((v * s + bv * ba * (1.0 - s)) / oa, oa);
}

fn over_color(c: vec3<f32>, s: f32, bc: vec3<f32>, ba: f32) -> vec4<f32> {
    let oa = s + ba * (1.0 - s);
    if (oa <= 1e-5) {
        return vec4<f32>(c, 0.0);
    }
    return vec4<f32>((c * s + bc * ba * (1.0 - s)) / oa, oa);
}

// Procedural patterns (fill sources and mask generators). Moved from fill_resolve.wgsl.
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
