// Starts the bake accumulators from the stored maps, so a bake that covers only some of
// the maps keeps the others.

struct Flags {
    f: vec4<f32>,
};
@group(0) @binding(0) var<uniform> flags: Flags;
@group(0) @binding(1) var maps_in: texture_2d<f32>;

struct SeedOut {
    @location(0) ao: vec4<f32>,
    @location(1) th: vec4<f32>,
};

// flags.x / .y = 1: start that accumulator from zero; 0: continue from the stored map.
@fragment
fn fs_seed(@builtin(position) frag: vec4<f32>) -> SeedOut {
    let m = textureLoad(maps_in, vec2<i32>(frag.xy), 0);
    var o: SeedOut;
    o.ao = select(vec4<f32>(m.x, 1.0, 0.0, 0.0), vec4<f32>(0.0), flags.f.x > 0.5);
    o.th = select(vec4<f32>(m.y, 1.0, 0.0, 0.0), vec4<f32>(0.0), flags.f.y > 0.5);
    return o;
}

