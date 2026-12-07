// Blends one layer onto the accumulated material (ping-pong, one pass per layer).
// accum0 = base color (sRGB) ; accum1 = roughness, metallic, height

struct LayerUniform {
    fill_color: vec4<f32>,  // sRGB rgb, a = color enabled
    fill_vals: vec4<f32>,   // roughness, metallic, height, _
    fill_en: vec4<f32>,     // roughness, metallic, height enabled
    params: vec4<f32>,      // kind (0 paint, 1 fill), blend mode, opacity, height_add
    gen: vec4<f32>,         // mode, level, contrast, invert
    gen2: vec4<f32>,        // noise scale, noise amount
};

@group(0) @binding(0) var<uniform> lu: LayerUniform;
@group(0) @binding(1) var prev0: texture_2d<f32>;
@group(0) @binding(2) var prev1: texture_2d<f32>;
@group(0) @binding(3) var layer_a: texture_2d<f32>;
@group(0) @binding(4) var layer_b: texture_2d<f32>;
@group(0) @binding(5) var layer_h: texture_2d<f32>;
@group(0) @binding(6) var layer_mask: texture_2d<f32>;
@group(0) @binding(7) var bake0: texture_2d<f32>;
@group(0) @binding(8) var bake1: texture_2d<f32>;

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

fn generator(p: vec2<i32>) -> f32 {
    let mode = u32(lu.gen.x + 0.5);
    if (mode == 0u) {
        return 1.0;
    }
    let b0 = textureLoad(bake0, p, 0);
    let b1 = textureLoad(bake1, p, 0);
    let noise = fbm(b0.xyz * lu.gen2.x + vec3<f32>(3.1, 7.7, 1.3));
    var feature = 0.0;
    switch mode {
        case 1u: { feature = clamp((b1.w - 0.5) * 2.0, 0.0, 1.0); }
        case 2u: { feature = clamp((0.5 - b1.w) * 2.0, 0.0, 1.0); }
        case 3u: { feature = clamp(b1.y, 0.0, 1.0); }
        default: { feature = noise; }
    }
    if (mode != 4u) {
        feature = feature + (noise - 0.5) * lu.gen2.y * 2.0;
    }
    let width = (1.0 - lu.gen.z) * 0.5 + 0.005;
    let threshold = 1.0 - lu.gen.y;
    var g = smoothstep(threshold - width, threshold + width, feature);
    if (lu.gen.w > 0.5) {
        g = 1.0 - g;
    }
    return g;
}

struct CompOut {
    @location(0) o0: vec4<f32>,
    @location(1) o1: vec4<f32>,
};

@fragment
fn fs_composite(@builtin(position) frag: vec4<f32>) -> CompOut {
    let p = vec2<i32>(frag.xy);
    let c0 = textureLoad(prev0, p, 0);
    let c1 = textureLoad(prev1, p, 0);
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
    }

    var o: CompOut;
    let blended = blend_color(u32(lu.params.y + 0.5), c0.rgb, col);
    o.o0 = vec4<f32>(mix(c0.rgb, blended, col_a * mask), 1.0);
    let r = mix(c1.x, rough, rough_a * mask);
    let m = mix(c1.y, metal, metal_a * mask);
    var h = mix(c1.z, height, height_a * mask);
    if (lu.params.w > 0.5) {
        h = clamp(c1.z + (height - 0.5) * height_a * mask, 0.0, 1.0);
    }
    o.o1 = vec4<f32>(r, m, h, 1.0);
    return o;
}
