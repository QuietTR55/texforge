// Rasterizes the mesh into UV space to bake per-texel object-space data.
// bake0 = position.xyz, coverage   bake1 = normal.xyz, curvature

struct BakeOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) pos: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) curvature: f32,
};

@vertex
fn vs_bake(v: MeshIn) -> BakeOut {
    var o: BakeOut;
    o.clip = uv_to_clip(v.uv);
    o.pos = v.pos;
    o.normal = v.normal;
    o.curvature = v.curvature;
    return o;
}

struct BakeTargets {
    @location(0) a: vec4<f32>,
    @location(1) b: vec4<f32>,
};

@fragment
fn fs_bake(i: BakeOut) -> BakeTargets {
    var o: BakeTargets;
    o.a = vec4<f32>(i.pos, 1.0);
    o.b = vec4<f32>(normalize(i.normal), i.curvature);
    return o;
}
