// Composes "layer before stroke" + stroke mask * opacity into the layer.

struct BrushUniform {
    color: vec4<f32>,     // sRGB rgb, a = stroke opacity
    values: vec4<f32>,    // roughness, metallic, height, _
    channels: vec4<f32>,  // enabled: color, roughness, metallic, height
    mode: vec4<f32>,      // x: erase, y: textured brush material (see brush_material)
};

@group(0) @binding(0) var<uniform> bu: BrushUniform;
@group(0) @binding(1) var stroke: texture_2d<f32>;
@group(0) @binding(2) var base_a: texture_2d<f32>;
@group(0) @binding(3) var base_b: texture_2d<f32>;
@group(0) @binding(4) var base_h: texture_2d<f32>;
// Textured brush material (engine/brushmat.rs), read only when mode.y is set. Same layout
// as a paint layer: A = color, B = roughness, metallic, H = height.
@group(0) @binding(5) var brush_a: texture_2d<f32>;
@group(0) @binding(6) var brush_b: texture_2d<f32>;
@group(0) @binding(7) var brush_h: texture_2d<f32>;

struct BrushSample {
    color: vec3<f32>,
    rough: f32,
    metal: f32,
    height: f32,
};

// The brush's values at texel p: the flat constants, or the textured brush material there.
fn brush_material(p: vec2<i32>) -> BrushSample {
    var m: BrushSample;
    m.color = bu.color.rgb;
    m.rough = bu.values.x;
    m.metal = bu.values.y;
    m.height = bu.values.z;
    if (bu.mode.y > 0.5) {
        m.color = textureLoad(brush_a, p, 0).rgb;
        m.rough = textureLoad(brush_b, p, 0).x;
        m.metal = textureLoad(brush_b, p, 0).y;
        m.height = textureLoad(brush_h, p, 0).x;
    }
    return m;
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
    let bm = brush_material(p);
    var o: ContentOut;
    o.a = A;
    o.b = B;
    o.h = vec4<f32>(H.rg, 0.0, 1.0);
    let erase = bu.mode.x > 0.5;
    if (bu.channels.x > 0.5) {
        if (erase) {
            o.a = vec4<f32>(A.rgb, A.a * (1.0 - s));
        } else {
            o.a = over_color(bm.color, s, A.rgb, A.a);
        }
    }
    if (bu.channels.y > 0.5) {
        if (erase) {
            o.b.z = B.z * (1.0 - s);
        } else {
            let r = over_scalar(bm.rough, s, B.x, B.z);
            o.b.x = r.x;
            o.b.z = r.y;
        }
    }
    if (bu.channels.z > 0.5) {
        if (erase) {
            o.b.w = B.w * (1.0 - s);
        } else {
            let m = over_scalar(bm.metal, s, B.y, B.w);
            o.b.y = m.x;
            o.b.w = m.y;
        }
    }
    if (bu.channels.w > 0.5) {
        if (erase) {
            o.h.y = H.y * (1.0 - s);
        } else {
            let hh = over_scalar(bm.height, s, H.x, H.y);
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
