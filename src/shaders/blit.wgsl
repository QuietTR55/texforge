// Resampling (resolution changes) and simple per-texel ops.

struct BlitUniform {
    dst_size: vec4<f32>,
};

@group(0) @binding(0) var<uniform> bl: BlitUniform;
@group(0) @binding(1) var src: texture_2d<f32>;
@group(0) @binding(2) var samp: sampler;

@fragment
fn fs_resample(@builtin(position) frag: vec4<f32>) -> @location(0) vec4<f32> {
    let uv = frag.xy / bl.dst_size.xy;
    return textureSampleLevel(src, samp, uv, 0.0);
}

@fragment
fn fs_invert(@builtin(position) frag: vec4<f32>) -> @location(0) vec4<f32> {
    let uv = frag.xy / bl.dst_size.xy;
    let v = 1.0 - textureSampleLevel(src, samp, uv, 0.0).r;
    return vec4<f32>(v, v, v, 1.0);
}
