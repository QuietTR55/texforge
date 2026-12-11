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
