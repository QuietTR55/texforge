// Builds one mip level of an image: bilinear fetch at the center of each 2x2 block (a box filter).
@group(0) @binding(0) var src: texture_2d<f32>;
@group(0) @binding(1) var samp: sampler;

@fragment
fn fs_image_mip(@builtin(position) frag: vec4<f32>) -> @location(0) vec4<f32> {
    let dst = max(vec2<f32>(textureDimensions(src)) * 0.5, vec2<f32>(1.0));
    return textureSampleLevel(src, samp, frag.xy / dst, 0.0);
}
