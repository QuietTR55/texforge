// Decal apply (`engine/screenproj.rs`): after the normal apply pass has written the brush
// channels, the color channel is rebuilt from the pre-stroke color and the decal's rgb, mixed by
// the stroke coverage. Reads the snapshot and the stroke mask, writes the layer's A texture.

struct DecalUniform {
    // x = brush opacity
    p: vec4<f32>,
};

@group(0) @binding(0) var<uniform> du: DecalUniform;
@group(0) @binding(1) var stroke: texture_2d<f32>;
@group(0) @binding(2) var base_a: texture_2d<f32>;
@group(0) @binding(3) var decal_color: texture_2d<f32>;

@fragment
fn fs_decal(@builtin(position) frag: vec4<f32>) -> @location(0) vec4<f32> {
    let p = vec2<i32>(frag.xy);
    let cov = clamp(textureLoad(stroke, p, 0).r * du.p.x, 0.0, 1.0);
    let base = textureLoad(base_a, p, 0);
    let col = textureLoad(decal_color, p, 0).rgb;
    return vec4<f32>(mix(base.rgb, col, cov), mix(base.a, 1.0, cov));
}
