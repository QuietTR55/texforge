// The 2D texture view: the composited material as a flat image, with pan/zoom
// (`view`), channel modes, a background for uncovered texels and a UV wireframe.

struct UvU {
    view: vec4<f32>,   // offset x, y (target pixels of UV 0,0), pixels per UV unit, texture resolution
    size: vec4<f32>,   // target width, height, mode, flags (bit 0: checker background)
    extra: vec4<f32>,  // normal strength, _, _, _
    wire: vec4<f32>,   // wireframe color (linear rgba)
};

@group(0) @binding(0) var<uniform> uvu: UvU;
@group(0) @binding(1) var samp: sampler;
@group(0) @binding(2) var mat0: texture_2d<f32>;
@group(0) @binding(3) var mat1: texture_2d<f32>;
@group(0) @binding(4) var bake0: texture_2d<f32>;
@group(0) @binding(5) var bake1: texture_2d<f32>;
@group(0) @binding(6) var layer_mask: texture_2d<f32>;
// Composited emissive (rgb) and opacity (a).
@group(0) @binding(7) var mat2: texture_2d<f32>;

fn gray_lin(v: f32) -> vec3<f32> {
    return srgb_to_linear(vec3<f32>(clamp(v, 0.0, 1.0)));
}

@fragment
fn fs_uv_view(@builtin(position) frag: vec4<f32>) -> @location(0) vec4<f32> {
    let res = uvu.view.w;
    let uv = (frag.xy - uvu.view.xy) / uvu.view.z;
    let cell = floor(frag.xy / 12.0);
    let chk = fract((cell.x + cell.y) * 0.5) * 2.0;
    let checker_bg = (u32(uvu.size.w + 0.5) & 1u) != 0u;
    let bg = select(0.13, mix(0.2, 0.3, chk), checker_bg);
    if (uv.x < 0.0 || uv.y < 0.0 || uv.x >= 1.0 || uv.y >= 1.0) {
        return vec4<f32>(gray_lin(0.07), 1.0);
    }
    let tp = uv * res;
    let texel = vec2<i32>(floor(tp));
    // Magnified: show crisp texels. Minified: trilinear from the mip chain.
    var suv = uv;
    if (uvu.view.z > res) {
        suv = (floor(tp) + vec2<f32>(0.5)) / res;
    }
    let lod = max(log2(res / uvu.view.z), 0.0);
    let covered = textureLoad(bake0, texel, 0).w > 0.5;
    let mode = u32(uvu.size.z + 0.5);
    var c = vec3<f32>(0.0);
    switch mode {
        case 1u: { c = gray_lin(textureSampleLevel(mat1, samp, suv, lod).x); }
        case 2u: { c = gray_lin(textureSampleLevel(mat1, samp, suv, lod).y); }
        case 3u: { c = gray_lin(textureSampleLevel(mat1, samp, suv, lod).z); }
        case 4u: {
            let t = 1.0 / res;
            let hl = textureSampleLevel(mat1, samp, suv - vec2<f32>(t, 0.0), 0.0).z;
            let hr = textureSampleLevel(mat1, samp, suv + vec2<f32>(t, 0.0), 0.0).z;
            let hu = textureSampleLevel(mat1, samp, suv - vec2<f32>(0.0, t), 0.0).z;
            let hd = textureSampleLevel(mat1, samp, suv + vec2<f32>(0.0, t), 0.0).z;
            let k = uvu.extra.x * res / 20.0;
            // Tangent-space normal, +Y up (OpenGL convention); image V runs down.
            let n = normalize(vec3<f32>(-k * (hr - hl) * 0.5, k * (hd - hu) * 0.5, 1.0));
            c = srgb_to_linear(n * 0.5 + 0.5);
        }
        case 5u: { c = gray_lin(textureLoad(bake1, texel, 0).w); }
        case 6u: {
            let dims = vec2<f32>(textureDimensions(layer_mask));
            let m = textureLoad(layer_mask, vec2<i32>(floor(uv * dims)), 0).x;
            c = gray_lin(m);
        }
        case 7u: { c = srgb_to_linear(textureSampleLevel(mat2, samp, suv, lod).rgb); }
        case 8u: { c = gray_lin(textureSampleLevel(mat2, samp, suv, lod).a); }
        default: { c = srgb_to_linear(textureSampleLevel(mat0, samp, suv, lod).rgb); }
    }
    if (!covered) {
        // Outside the UV islands: the dilated padding shows through faintly.
        c = mix(gray_lin(bg), c, 0.3);
    }
    return vec4<f32>(c, 1.0);
}

@vertex
fn vs_uv_wire(v: MeshIn) -> @builtin(position) vec4<f32> {
    let px = v.uv * uvu.view.z + uvu.view.xy;
    return vec4<f32>(px.x / uvu.size.x * 2.0 - 1.0, 1.0 - px.y / uvu.size.y * 2.0, 0.0, 1.0);
}

@fragment
fn fs_uv_wire() -> @location(0) vec4<f32> {
    return uvu.wire;
}
