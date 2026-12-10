// Turns the bake accumulators (R = weighted sum, G = weight) into the final maps and
// dilates them into the padding around UV islands.
// Output: R = ambient occlusion, G = thickness, B / A = whether those maps hold a bake.

struct Flags {
    f: vec4<f32>,
};
@group(0) @binding(0) var<uniform> flags: Flags;
@group(0) @binding(1) var ao_acc: texture_2d<f32>;
@group(0) @binding(2) var th_acc: texture_2d<f32>;
@group(0) @binding(3) var nearest: texture_2d<u32>;

// flags.x / .y: the AO / thickness map holds a bake.
@fragment
fn fs_resolve(@builtin(position) frag: vec4<f32>) -> @location(0) vec4<f32> {
    let px = vec2<i32>(frag.xy);
    let s = vec2<i32>(textureLoad(nearest, px, 0).xy);
    let a = textureLoad(ao_acc, s, 0);
    let t = textureLoad(th_acc, s, 0);
    var ao = 1.0;
    if (a.y > 1e-6 && flags.f.x > 0.5) {
        ao = clamp(a.x / a.y, 0.0, 1.0);
    }
    var th = 0.0;
    if (t.y > 1e-6 && flags.f.y > 0.5) {
        th = clamp(t.x / t.y, 0.0, 1.0);
    }
    return vec4<f32>(ao, th, flags.f.x, flags.f.y);
}
