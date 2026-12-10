// Screen-space ambient occlusion from a depth prepass: a hemisphere of samples around
// every pixel, compared against the depth buffer, then a depth-aware blur.

struct SsaoUniform {
    view_proj: mat4x4<f32>,
    inv_view_proj: mat4x4<f32>,
    params: vec4<f32>, // radius (world units), strength, near, far
    flags: vec4<f32>,  // orthographic (1/0), width, height, _
};

@group(0) @binding(0) var<uniform> u: SsaoUniform;
@group(0) @binding(1) var depth_tex: texture_depth_2d;
@group(0) @binding(2) var ao_in: texture_2d<f32>;

const PI: f32 = 3.14159265;
const SAMPLES: u32 = 16u;

fn linear_depth(d: f32) -> f32 {
    let n = u.params.z;
    let f = u.params.w;
    if (u.flags.x > 0.5) {
        return n + d * (f - n);
    }
    return n * f / (f - d * (f - n));
}

fn load_depth(p: vec2<i32>) -> f32 {
    let q = clamp(p, vec2<i32>(0, 0), vec2<i32>(u.flags.yz) - vec2<i32>(1, 1));
    return textureLoad(depth_tex, q, 0);
}

fn world_at(p: vec2<i32>, d: f32) -> vec3<f32> {
    let ndc = vec2<f32>((f32(p.x) + 0.5) / u.flags.y * 2.0 - 1.0, 1.0 - (f32(p.y) + 0.5) / u.flags.z * 2.0);
    let w = u.inv_view_proj * vec4<f32>(ndc, d, 1.0);
    return w.xyz / w.w;
}

fn ign(p: vec2<f32>) -> f32 {
    return fract(52.9829189 * fract(dot(p, vec2<f32>(0.06711056, 0.00583715))));
}

@fragment
fn fs_ssao(@builtin(position) frag: vec4<f32>) -> @location(0) vec4<f32> {
    let px = vec2<i32>(frag.xy);
    let d = load_depth(px);
    if (d >= 1.0) {
        return vec4<f32>(1.0);
    }
    let p = world_at(px, d);
    // Normal from the smaller of the two depth differences on each axis, which keeps
    // silhouettes from producing garbage.
    let dl = load_depth(px + vec2<i32>(-1, 0));
    let dr = load_depth(px + vec2<i32>(1, 0));
    let du = load_depth(px + vec2<i32>(0, -1));
    let dd = load_depth(px + vec2<i32>(0, 1));
    let ex = select(world_at(px + vec2<i32>(1, 0), dr) - p, p - world_at(px + vec2<i32>(-1, 0), dl), abs(linear_depth(dl) - linear_depth(d)) < abs(linear_depth(dr) - linear_depth(d)));
    let ey = select(world_at(px + vec2<i32>(0, 1), dd) - p, p - world_at(px + vec2<i32>(0, -1), du), abs(linear_depth(du) - linear_depth(d)) < abs(linear_depth(dd) - linear_depth(d)));
    var n = normalize(cross(ex, ey));
    // Face the camera: towards the camera is against the view ray.
    let ray = normalize(world_at(px, 1.0) - world_at(px, 0.0));
    if (dot(n, ray) > 0.0) {
        n = -n;
    }
    let radius = u.params.x;
    let t0 = normalize(cross(n, select(vec3<f32>(0.0, 1.0, 0.0), vec3<f32>(1.0, 0.0, 0.0), abs(n.y) > 0.9)));
    let b0 = cross(n, t0);
    let a = ign(frag.xy) * 2.0 * PI;
    let t = t0 * cos(a) + b0 * sin(a);
    let b = cross(n, t);
    let lin_p = linear_depth(d);
    var occ = 0.0;
    for (var i = 0u; i < SAMPLES; i = i + 1u) {
        // Cosine-ish hemisphere samples, denser near the surface.
        let fi = (f32(i) + 0.5) / f32(SAMPLES);
        let ang = f32(i) * 2.39996323;
        let r = sqrt(fi);
        let h = sqrt(max(1.0 - r * r, 0.0));
        let scale = mix(0.15, 1.0, fi * fi);
        let s = p + (t * (cos(ang) * r) + b * (sin(ang) * r) + n * h) * radius * scale;
        let clip = u.view_proj * vec4<f32>(s, 1.0);
        let ndc = clip.xyz / clip.w;
        if (abs(ndc.x) > 1.0 || abs(ndc.y) > 1.0) {
            continue;
        }
        let sp = vec2<i32>(vec2<f32>((ndc.x * 0.5 + 0.5) * u.flags.y, (0.5 - ndc.y * 0.5) * u.flags.z));
        let scene = linear_depth(load_depth(sp));
        let mine = linear_depth(ndc.z);
        if (scene < mine - 0.03 * radius) {
            occ = occ + smoothstep(0.0, 1.0, radius / max(abs(lin_p - scene), 1e-4));
        }
    }
    let ao = 1.0 - clamp(occ / f32(SAMPLES) * 1.6 * u.params.y, 0.0, 1.0);
    return vec4<f32>(ao, ao, ao, 1.0);
}

@fragment
fn fs_blur(@builtin(position) frag: vec4<f32>) -> @location(0) vec4<f32> {
    let px = vec2<i32>(frag.xy);
    let center = linear_depth(load_depth(px));
    var sum = 0.0;
    var weight = 0.0;
    for (var y = -2; y < 2; y = y + 1) {
        for (var x = -2; x < 2; x = x + 1) {
            let q = clamp(px + vec2<i32>(x, y), vec2<i32>(0, 0), vec2<i32>(u.flags.yz) - vec2<i32>(1, 1));
            let dq = linear_depth(textureLoad(depth_tex, q, 0));
            let w = select(0.0, 1.0, abs(dq - center) < 0.5 * u.params.x);
            sum = sum + textureLoad(ao_in, q, 0).r * w;
            weight = weight + w;
        }
    }
    let ao = select(1.0, sum / weight, weight > 0.0);
    return vec4<f32>(ao, ao, ao, 1.0);
}
