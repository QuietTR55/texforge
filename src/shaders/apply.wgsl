// Composes "layer before stroke" + stroke mask * opacity into the layer.

struct BrushUniform {
    color: vec4<f32>,     // sRGB rgb, a = stroke opacity
    values: vec4<f32>,    // roughness, metallic, height, _
    channels: vec4<f32>,  // enabled: color, roughness, metallic, height
    mode: vec4<f32>,      // x: erase
};

@group(0) @binding(0) var<uniform> bu: BrushUniform;
@group(0) @binding(1) var stroke: texture_2d<f32>;
@group(0) @binding(2) var base_a: texture_2d<f32>;
@group(0) @binding(3) var base_b: texture_2d<f32>;
@group(0) @binding(4) var base_h: texture_2d<f32>;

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

struct ContentOut {
    @location(0) a: vec4<f32>,
    @location(1) b: vec4<f32>,
    @location(2) h: vec4<f32>,
};

@fragment
fn fs_apply_content(@builtin(position) frag: vec4<f32>) -> ContentOut {
    let p = vec2<i32>(frag.xy);
    let s = clamp(textureLoad(stroke, p, 0).r * bu.color.a, 0.0, 1.0);
    let A = textureLoad(base_a, p, 0);
    let B = textureLoad(base_b, p, 0); // rough, metal, rough_a, metal_a
    let H = textureLoad(base_h, p, 0); // height, height_a
    var o: ContentOut;
    o.a = A;
    o.b = B;
    o.h = vec4<f32>(H.rg, 0.0, 1.0);
    let erase = bu.mode.x > 0.5;
    if (bu.channels.x > 0.5) {
        if (erase) {
            o.a = vec4<f32>(A.rgb, A.a * (1.0 - s));
        } else {
            o.a = over_color(bu.color.rgb, s, A.rgb, A.a);
        }
    }
    if (bu.channels.y > 0.5) {
        if (erase) {
            o.b.z = B.z * (1.0 - s);
        } else {
            let r = over_scalar(bu.values.x, s, B.x, B.z);
            o.b.x = r.x;
            o.b.z = r.y;
        }
    }
    if (bu.channels.z > 0.5) {
        if (erase) {
            o.b.w = B.w * (1.0 - s);
        } else {
            let m = over_scalar(bu.values.y, s, B.y, B.w);
            o.b.y = m.x;
            o.b.w = m.y;
        }
    }
    if (bu.channels.w > 0.5) {
        if (erase) {
            o.h.y = H.y * (1.0 - s);
        } else {
            let hh = over_scalar(bu.values.z, s, H.x, H.y);
            o.h.x = hh.x;
            o.h.y = hh.y;
        }
    }
    return o;
}

@fragment
fn fs_apply_mask(@builtin(position) frag: vec4<f32>) -> @location(0) vec4<f32> {
    let p = vec2<i32>(frag.xy);
    let s = clamp(textureLoad(stroke, p, 0).r * bu.color.a, 0.0, 1.0);
    let m = textureLoad(base_a, p, 0).r;
    let target_value = select(1.0, 0.0, bu.mode.x > 0.5);
    let v = mix(m, target_value, s);
    return vec4<f32>(v, v, v, 1.0);
}
