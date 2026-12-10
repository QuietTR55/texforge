// Builds one mip level of the composited material: a 2x2 box filter of the level above.

@group(0) @binding(0) var src: texture_2d<f32>;

@fragment
fn fs_downsample(@builtin(position) frag: vec4<f32>) -> @location(0) vec4<f32> {
    let p = vec2<i32>(frag.xy) * 2;
    let a = textureLoad(src, p, 0);
    let b = textureLoad(src, p + vec2<i32>(1, 0), 0);
    let c = textureLoad(src, p + vec2<i32>(0, 1), 0);
    let d = textureLoad(src, p + vec2<i32>(1, 1), 0);
    return (a + b + c + d) * 0.25;
}
