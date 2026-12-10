// Mesh map bakes in UV space. Each pass handles one direction: it reads the baked
// position / normal of every texel, projects the position into that direction's depth map
// and accumulates into an RG16F target (R = weighted value, G = weight).
//   fs_ao         occlusion: is the texel visible from the light direction?
//   fs_thickness  thickness: how far does a ray from the texel travel into the mesh?
// (bake_resolve.wgsl turns the accumulators into the final maps.)

struct BakeDir {
    view_proj: mat4x4<f32>,
    dir: vec4<f32>,   // xyz: direction towards the light, w: sample weight
    p0: vec4<f32>,    // x: depth bias, y: max occluder distance, z: depth range (all world units), w: depth map size
    p1: vec4<f32>,    // x: offset along the normal, y: thickness cap (world units)
};
@group(0) @binding(0) var<uniform> bd: BakeDir;
@group(0) @binding(1) var bake0: texture_2d<f32>;
@group(0) @binding(2) var bake1: texture_2d<f32>;
@group(0) @binding(3) var depth_map: texture_depth_2d;

struct Proj {
    depth: vec4<f32>, // depth of the map at the four texels around the point
    w: vec4<f32>,     // bilinear weights of those texels
    z: f32,           // depth of the point itself
};

fn project(p: vec3<f32>) -> Proj {
    let clip = bd.view_proj * vec4<f32>(p, 1.0);
    let size = bd.p0.w;
    let t = vec2<f32>(clip.x * 0.5 + 0.5, 0.5 - clip.y * 0.5) * size - vec2<f32>(0.5);
    let i0 = floor(t);
    let f = t - i0;
    let hi = i32(size) - 1;
    let a = vec2<i32>(clamp(i0, vec2<f32>(0.0), vec2<f32>(f32(hi))));
    let b = vec2<i32>(clamp(i0 + vec2<f32>(1.0), vec2<f32>(0.0), vec2<f32>(f32(hi))));
    var o: Proj;
    o.depth = vec4<f32>(
        textureLoad(depth_map, vec2<i32>(a.x, a.y), 0),
        textureLoad(depth_map, vec2<i32>(b.x, a.y), 0),
        textureLoad(depth_map, vec2<i32>(a.x, b.y), 0),
        textureLoad(depth_map, vec2<i32>(b.x, b.y), 0));
    o.w = vec4<f32>((1.0 - f.x) * (1.0 - f.y), f.x * (1.0 - f.y), (1.0 - f.x) * f.y, f.x * f.y);
    o.z = clip.z;
    return o;
}

fn covered(b0: vec4<f32>) -> bool {
    return b0.w > 0.5;
}

@fragment
fn fs_ao(@builtin(position) frag: vec4<f32>) -> @location(0) vec4<f32> {
    let px = vec2<i32>(frag.xy);
    let b0 = textureLoad(bake0, px, 0);
    if (!covered(b0)) {
        return vec4<f32>(0.0);
    }
    let n = normalize(textureLoad(bake1, px, 0).xyz);
    let c = dot(n, bd.dir.xyz);
    if (c <= 0.0) {
        return vec4<f32>(0.0);
    }
    let pr = project(b0.xyz + n * bd.p1.x);
    // Distance from the point to the nearest surface towards the light, per texel of the map.
    let d = (vec4<f32>(pr.z) - pr.depth) * bd.p0.z;
    let occluded = select(vec4<f32>(0.0), vec4<f32>(1.0), (d > vec4<f32>(bd.p0.x)) & (d < vec4<f32>(bd.p0.y)));
    let vis = 1.0 - dot(occluded, pr.w);
    let wt = c * bd.dir.w;
    return vec4<f32>(vis * wt, wt, 0.0, 0.0);
}

@fragment
fn fs_thickness(@builtin(position) frag: vec4<f32>) -> @location(0) vec4<f32> {
    let px = vec2<i32>(frag.xy);
    let b0 = textureLoad(bake0, px, 0);
    if (!covered(b0)) {
        return vec4<f32>(0.0);
    }
    let n = normalize(textureLoad(bake1, px, 0).xyz);
    // A ray from the texel along -dir enters the mesh when the texel faces the light.
    let c = dot(n, bd.dir.xyz);
    if (c <= 0.0) {
        return vec4<f32>(0.0);
    }
    let pr = project(b0.xyz);
    // Depth map holds the farthest surface along the ray: the ray's exit.
    let d = clamp((pr.depth - vec4<f32>(pr.z)) * bd.p0.z, vec4<f32>(0.0), vec4<f32>(bd.p1.y));
    let dist = dot(d, pr.w) / bd.p1.y;
    let wt = c * bd.dir.w;
    return vec4<f32>(dist * wt, wt, 0.0, 0.0);
}
