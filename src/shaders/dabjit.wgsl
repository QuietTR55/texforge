// Per-dab variation recolor (`engine/dabjit.rs`): after the apply pass, every painted texel's
// color and roughness / metallic are rebuilt from the pre-stroke snapshot with the brush value
// shifted by that texel's offsets (the dab that last covered it). Same "over" as apply.wgsl.

struct RecolorUniform {
    color: vec4<f32>,    // sRGB rgb, a = stroke opacity
    values: vec4<f32>,   // roughness, metallic, _, _
    channels: vec4<f32>, // enabled: color, roughness, metallic
};

@group(0) @binding(0) var<uniform> ru: RecolorUniform;
@group(0) @binding(1) var stroke: texture_2d<f32>;
@group(0) @binding(2) var snap_a: texture_2d<f32>;
@group(0) @binding(3) var snap_b: texture_2d<f32>;
@group(0) @binding(4) var jit_hsvr: texture_2d<f32>; // offsets h, s, v, roughness (0..1 encoded)
@group(0) @binding(5) var jit_m: texture_2d<f32>;    // metallic offset (0..1 encoded)

struct RecolorOut {
    @location(0) a: vec4<f32>,
    @location(1) b: vec4<f32>,
};

fn rgb_to_hsv_d(c: vec3<f32>) -> vec3<f32> {
    let k = vec4<f32>(0.0, -1.0 / 3.0, 2.0 / 3.0, -1.0);
    let p = mix(vec4<f32>(c.bg, k.wz), vec4<f32>(c.gb, k.xy), step(c.b, c.g));
    let q = mix(vec4<f32>(p.xyw, c.r), vec4<f32>(c.r, p.yzx), step(p.x, c.r));
    let d = q.x - min(q.w, q.y);
    let e = 1e-10;
    return vec3<f32>(abs(q.z + (q.w - q.y) / (6.0 * d + e)), d / (q.x + e), q.x);
}

fn hsv_to_rgb_d(c: vec3<f32>) -> vec3<f32> {
    let k = vec4<f32>(1.0, 2.0 / 3.0, 1.0 / 3.0, 3.0);
    let p = abs(fract(c.xxx + k.xyz) * 6.0 - k.www);
    return c.z * mix(k.xxx, clamp(p - k.xxx, vec3<f32>(0.0), vec3<f32>(1.0)), c.y);
}

@fragment
fn fs_recolor(@builtin(position) frag: vec4<f32>) -> RecolorOut {
    let p = vec2<i32>(frag.xy);
    let s = clamp(textureLoad(stroke, p, 0).r * ru.color.a, 0.0, 1.0);
    let A = textureLoad(snap_a, p, 0);
    let B = textureLoad(snap_b, p, 0);
    var o: RecolorOut;
    o.a = A;
    o.b = B;
    if (s <= 0.0) {
        return o;
    }
    let off = textureLoad(jit_hsvr, p, 0) * 2.0 - vec4<f32>(1.0);
    let om = textureLoad(jit_m, p, 0).r * 2.0 - 1.0;
    if (ru.channels.x > 0.5) {
        let hsv = rgb_to_hsv_d(ru.color.rgb);
        let c = hsv_to_rgb_d(vec3<f32>(fract(hsv.x + off.x), clamp(hsv.y + off.y, 0.0, 1.0), clamp(hsv.z + off.z, 0.0, 1.0)));
        o.a = over_color(c, s, A.rgb, A.a);
    }
    if (ru.channels.y > 0.5) {
        let r = over_scalar(clamp(ru.values.x + off.w, 0.0, 1.0), s, B.x, B.z);
        o.b.x = r.x;
        o.b.z = r.y;
    }
    if (ru.channels.z > 0.5) {
        let m = over_scalar(clamp(ru.values.y + om, 0.0, 1.0), s, B.y, B.w);
        o.b.y = m.x;
        o.b.w = m.y;
    }
    return o;
}
