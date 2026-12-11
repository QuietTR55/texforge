// Pads UV islands so bilinear filtering and mipmaps don't bleed background into seams.
// `nearest` holds, for each texel, the coordinate of the closest covered texel
// (precomputed once per mesh/resolution).

@group(0) @binding(0) var src0: texture_2d<f32>;
@group(0) @binding(1) var src1: texture_2d<f32>;
@group(0) @binding(2) var nearest: texture_2d<u32>;
@group(0) @binding(3) var src2: texture_2d<f32>;   // emissive / opacity
@group(0) @binding(4) var src3: texture_2d<f32>;   // normal xy (Rg16F)

struct DilateOut {
    @location(0) o0: vec4<f32>,
    @location(1) o1: vec4<f32>,
    @location(2) o2: vec4<f32>,
    @location(3) o3: vec4<f32>,
};

@fragment
fn fs_dilate(@builtin(position) frag: vec4<f32>) -> DilateOut {
    let p = vec2<i32>(frag.xy);
    let q = vec2<i32>(textureLoad(nearest, p, 0).xy);
    var o: DilateOut;
    o.o0 = textureLoad(src0, q, 0);
    o.o1 = textureLoad(src1, q, 0);
    o.o2 = textureLoad(src2, q, 0);
    o.o3 = textureLoad(src3, q, 0);
    return o;
}
