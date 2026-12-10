// PBR viewport: GGX-style image-based lighting from an analytic studio
// environment, height-derived normals, and channel debug views.

struct Camera {
    view_proj: mat4x4<f32>,
    cam_pos: vec4<f32>,   // xyz, env rotation (radians)
    params: vec4<f32>,    // view mode, normal strength, texture resolution, exposure
    viewport: vec4<f32>,  // width, height
};

@group(0) @binding(0) var<uniform> cam: Camera;
@group(0) @binding(1) var samp: sampler;
@group(0) @binding(2) var mat0: texture_2d<f32>;
@group(0) @binding(3) var mat1: texture_2d<f32>;
@group(0) @binding(4) var bake1: texture_2d<f32>;
// Baked mesh maps (bake.rs): r = ambient occlusion, b = AO has been baked.
@group(1) @binding(0) var bake_maps: texture_2d<f32>;

const PI: f32 = 3.14159265;

struct VOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) world: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) tangent: vec4<f32>,
    @location(3) uv: vec2<f32>,
    @location(4) curvature: f32,
};

@vertex
fn vs_mesh(v: MeshIn) -> VOut {
    var o: VOut;
    o.clip = cam.view_proj * vec4<f32>(v.pos, 1.0);
    o.world = v.pos;
    o.normal = v.normal;
    o.tangent = v.tangent;
    o.uv = v.uv;
    o.curvature = v.curvature;
    return o;
}

// Wireframe overlay: mesh edges as lines, pulled slightly towards the camera so they win
// the depth test against the surface they lie on.
@vertex
fn vs_wire(v: MeshIn) -> @builtin(position) vec4<f32> {
    var clip = cam.view_proj * vec4<f32>(v.pos, 1.0);
    clip.z = clip.z - 0.0004 * clip.w;
    return clip;
}

@fragment
fn fs_wire() -> @location(0) vec4<f32> {
    return vec4<f32>(0.0, 0.0, 0.0, 0.55);
}

fn rotate_y(d: vec3<f32>, a: f32) -> vec3<f32> {
    let c = cos(a);
    let s = sin(a);
    return vec3<f32>(c * d.x + s * d.z, d.y, -s * d.x + c * d.z);
}

// Light sources of the studio environment (direction, color*power).
fn key_dir() -> vec3<f32> { return normalize(vec3<f32>(0.6, 0.75, 0.55)); }
fn rim_dir() -> vec3<f32> { return normalize(vec3<f32>(-0.7, 0.35, -0.6)); }
fn fill_dir() -> vec3<f32> { return normalize(vec3<f32>(-0.8, 0.2, 0.7)); }

fn sky_gradient(d: vec3<f32>) -> vec3<f32> {
    let horizon = vec3<f32>(0.4, 0.4, 0.43);
    let zenith = vec3<f32>(0.16, 0.19, 0.25);
    let ground = vec3<f32>(0.05, 0.045, 0.04);
    let up = mix(horizon, zenith, sqrt(clamp(d.y, 0.0, 1.0)));
    let down = mix(horizon, ground, smoothstep(0.0, 0.45, -d.y));
    return select(down, up, d.y >= 0.0);
}

// Normalized Phong lobe: sharp for smooth surfaces, wide for rough ones.
fn lobe(d: vec3<f32>, l: vec3<f32>, rough: f32, power: f32) -> f32 {
    let r2 = rough * rough;
    let n = mix(3000.0, 2.0, sqrt(r2));
    return power * (n + 2.0) / (2.0 * PI) * pow(max(dot(d, l), 0.0), n);
}

fn env_specular(d_world: vec3<f32>, rough: f32) -> vec3<f32> {
    let d = rotate_y(d_world, cam.cam_pos.w);
    let base = mix(sky_gradient(d), env_diffuse_rot(d), clamp(rough * 1.2, 0.0, 1.0));
    return base
        + vec3<f32>(1.0, 0.96, 0.9) * lobe(d, key_dir(), rough, 1.2)
        + vec3<f32>(0.75, 0.85, 1.0) * lobe(d, rim_dir(), rough, 0.6)
        + vec3<f32>(1.0, 1.0, 1.0) * lobe(d, fill_dir(), rough, 0.25);
}

fn env_diffuse_rot(n: vec3<f32>) -> vec3<f32> {
    let hemi = mix(vec3<f32>(0.12, 0.11, 0.1), vec3<f32>(0.3, 0.31, 0.34), n.y * 0.5 + 0.5);
    return hemi
        + vec3<f32>(1.0, 0.96, 0.9) * 1.2 * max(dot(n, key_dir()), 0.0) / PI
        + vec3<f32>(0.75, 0.85, 1.0) * 0.6 * max(dot(n, rim_dir()), 0.0) / PI
        + vec3<f32>(1.0, 1.0, 1.0) * 0.25 * max(dot(n, fill_dir()), 0.0) / PI;
}

fn env_diffuse(n_world: vec3<f32>) -> vec3<f32> {
    return env_diffuse_rot(rotate_y(n_world, cam.cam_pos.w));
}

// Karis' analytic approximation of the split-sum environment BRDF.
fn env_brdf(f0: vec3<f32>, rough: f32, nv: f32) -> vec3<f32> {
    let c0 = vec4<f32>(-1.0, -0.0275, -0.572, 0.022);
    let c1 = vec4<f32>(1.0, 0.0425, 1.04, -0.04);
    let r = rough * c0 + c1;
    let a004 = min(r.x * r.x, exp2(-9.28 * nv)) * r.x + r.y;
    let ab = vec2<f32>(-1.04, 1.04) * a004 + r.zw;
    return f0 * ab.x + ab.y;
}

fn aces(x: vec3<f32>) -> vec3<f32> {
    let a = 2.51;
    let b = 0.03;
    let c = 2.43;
    let d = 0.59;
    let e = 0.14;
    return clamp((x * (a * x + b)) / (x * (c * x + d) + e), vec3<f32>(0.0), vec3<f32>(1.0));
}

fn gray(v: f32) -> vec4<f32> {
    let l = srgb_to_linear(vec3<f32>(clamp(v, 0.0, 1.0)));
    return vec4<f32>(l, 1.0);
}

fn clamp_len(v: vec2<f32>, m: f32) -> vec2<f32> {
    let l = length(v);
    return select(v, v * (m / l), l > m);
}

@fragment
fn fs_mesh(i: VOut) -> @location(0) vec4<f32> {
    let res = cam.params.z;
    // Height differences are taken one *sampled* texel apart: when the material is seen
    // from far away (a coarser mip), the step widens and the slope is scaled back to
    // per-texel units, so bumps keep their strength instead of flattening out.
    // Pixel quads that straddle a UV seam see huge derivatives; clamping them keeps those
    // pixels from jumping to a tiny mip (a visible line along the seam).
    let gx = clamp_len(dpdx(i.uv), 16.0 / res);
    let gy = clamp_len(dpdy(i.uv), 16.0 / res);
    let t = clamp(max(length(gx), length(gy)), 1.0 / res, 4.0 / res);
    let slope_scale = 1.0 / (t * res);
    let s0 = textureSampleGrad(mat0, samp, i.uv, gx, gy);
    let s1 = textureSampleGrad(mat1, samp, i.uv, gx, gy);
    let hl = textureSampleGrad(mat1, samp, i.uv - vec2<f32>(t, 0.0), gx, gy).z;
    let hr = textureSampleGrad(mat1, samp, i.uv + vec2<f32>(t, 0.0), gx, gy).z;
    let hu = textureSampleGrad(mat1, samp, i.uv - vec2<f32>(0.0, t), gx, gy).z;
    let hd = textureSampleGrad(mat1, samp, i.uv + vec2<f32>(0.0, t), gx, gy).z;
    let curv_tex = textureSample(bake1, samp, i.uv).w;

    let n_geo = normalize(i.normal);
    var tangent = i.tangent.xyz - n_geo * dot(n_geo, i.tangent.xyz);
    tangent = normalize(tangent + vec3<f32>(1e-6));
    let bitangent = cross(n_geo, tangent) * i.tangent.w; // +V (image down)
    let k = cam.params.y * res / 20.0;
    let dhdu = (hr - hl) * 0.5 * slope_scale;
    let dhdv = (hd - hu) * 0.5 * slope_scale;
    let n = normalize(n_geo - k * (dhdu * tangent + dhdv * bitangent));

    let mode = u32(cam.params.x + 0.5);
    switch mode {
        case 1u: { return vec4<f32>(srgb_to_linear(s0.rgb), 1.0); }
        case 2u: { return gray(s1.x); }
        case 3u: { return gray(s1.y); }
        case 4u: { return gray(s1.z); }
        case 5u: { return vec4<f32>(srgb_to_linear(n * 0.5 + 0.5), 1.0); }
        case 6u: { return gray(curv_tex); }
        case 7u: {
            let cell = floor(i.uv * 32.0);
            let chk = fract((cell.x + cell.y) * 0.5) * 2.0;
            let tint = vec3<f32>(fract(i.uv.x * 4.0), 0.4, fract(i.uv.y * 4.0));
            return vec4<f32>(srgb_to_linear(mix(tint * 0.5, vec3<f32>(0.9), chk)), 1.0);
        }
        default: {}
    }

    let base = srgb_to_linear(s0.rgb);
    let rough = clamp(s1.x, 0.03, 1.0);
    let metal = clamp(s1.y, 0.0, 1.0);
    let v = normalize(cam.cam_pos.xyz - i.world);
    let nv = clamp(dot(n, v), 0.001, 1.0);
    let r = reflect(-v, n);
    let f0 = mix(vec3<f32>(0.04), base, metal);
    var ao = 1.0 - 0.45 * clamp((0.5 - curv_tex) * 2.5, 0.0, 1.0);
    // Baked AO (when there is one) replaces the curvature-based stand-in above.
    let baked = textureSample(bake_maps, samp, i.uv);
    ao = mix(ao, baked.x, baked.z);

    let diffuse = base * (1.0 - metal) * env_diffuse(n);
    let specular = env_specular(r, rough) * env_brdf(f0, rough, nv);
    let color = (diffuse + specular) * ao * cam.params.w;
    return vec4<f32>(aces(color), 1.0);
}

// ---------------------------------------------------------------------------

@fragment
fn fs_background(@builtin(position) frag: vec4<f32>) -> @location(0) vec4<f32> {
    let uv = frag.xy / cam.viewport.xy;
    let d = distance(uv, vec2<f32>(0.5, 0.45));
    let top = vec3<f32>(0.075, 0.078, 0.085);
    let bottom = vec3<f32>(0.03, 0.03, 0.034);
    let c = mix(top, bottom, uv.y) * (1.15 - d * 0.6);
    return vec4<f32>(c, 1.0);
}
