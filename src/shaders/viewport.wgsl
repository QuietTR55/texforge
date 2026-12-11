// PBR viewport: image-based lighting from an equirectangular environment (prefiltered
// specular, irradiance and a split-sum BRDF table, all built by env.wgsl), shadows from the
// environment's key light, SSAO, tone mapping, height-derived normals, and channel debug views.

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
// Composited emissive (rgb) and opacity (a), with mips like mat0 / mat1.
@group(0) @binding(5) var mat2: texture_2d<f32>;
// Composited normal xy (decoded -1..1, Rg16F) with mips like mat0 / mat1: the layers' normal
// detail, combined onto the height and baked normals in fs_mesh.
@group(0) @binding(6) var mat3: texture_2d<f32>;
// Baked mesh maps (bake.rs): r = ambient occlusion, b = AO has been baked.
@group(2) @binding(0) var bake_maps: texture_2d<f32>;
// Color ID map (engine/idmask.rs), shown by the "Color ID" view mode.
@group(2) @binding(1) var id_map: texture_2d<f32>;
// High-poly baked tangent-space normal (encoded 0..1); flat 1x1 when nothing is baked (hpbake.rs).
@group(2) @binding(2) var hp_normal: texture_2d<f32>;
// Texel density map in UV space (engine/uvtools.rs): RGBA8 color per texel, alpha 0 = no face.
@group(2) @binding(3) var texel_map: texture_2d<f32>;

// Group 1: lighting resources (see ViewportFx in src/engine/viewport.rs; keep in sync with FxUniform).
struct Fx {
    light_vp: mat4x4<f32>,
    view_dir: vec4<f32>,   // xyz: unit vector towards the camera, w: 1 for an orthographic camera
    cam_right: vec4<f32>,  // xyz: right * tan(fov/2) * aspect
    cam_up: vec4<f32>,     // xyz: up * tan(fov/2), w: environment intensity
    cam_fwd: vec4<f32>,    // xyz: forward, w: tone map (0 ACES, 1 filmic/AgX, 2 linear)
    light_dir: vec4<f32>,  // xyz: towards the shadow-casting light (world), w: shadow strength
    light_rad: vec4<f32>,  // rgb: key-light radiance x solid angle (intensity applied), w: shadows on
    env_light: vec4<f32>,  // xyz: direction of the environment's own key light (world)
    shadow: vec4<f32>,     // x: map size, y: softness (texels), z: depth range, w: world units per texel
    ssao: vec4<f32>,       // x: enabled
    bg: vec4<f32>,         // rgb: background color (linear), w: environment opacity
    bg2: vec4<f32>,        // x: mode (0 gradient, 1 color, 2 environment), y: lod, z: last specular mip, w: 1 = transparent background
    ground: vec4<f32>,     // x: ground height, yz: center (world xz), w: half extent (0 = no ground drawn)
    ground2: vec4<f32>,    // x: shadow opacity on the ground, y: grid on, z: grid spacing, w: emissive intensity
};

@group(1) @binding(0) var<uniform> fx: Fx;
@group(1) @binding(1) var env_samp: sampler;
@group(1) @binding(2) var env_spec: texture_2d<f32>;
@group(1) @binding(3) var env_irr: texture_2d<f32>;
@group(1) @binding(4) var env_bg: texture_2d<f32>;
@group(1) @binding(5) var brdf_lut: texture_2d<f32>;
@group(1) @binding(6) var shadow_map: texture_depth_2d;
@group(1) @binding(7) var shadow_cmp: sampler_comparison;
@group(1) @binding(8) var ssao_tex: texture_2d<f32>;

const PI: f32 = 3.14159265;

struct VOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) world: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) tangent: vec4<f32>,
    @location(3) uv: vec2<f32>,
    @location(4) curvature: f32,
    @location(5) color: vec3<f32>,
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
    o.color = v.color;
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

// ---------------------------------------------------------------------------
// Environment lighting

fn env_uv(d: vec3<f32>) -> vec2<f32> {
    return vec2<f32>(0.5 + atan2(d.x, -d.z) / (2.0 * PI), acos(clamp(d.y, -1.0, 1.0)) / PI);
}

// Prefiltered radiance for a world-space direction; mip level k holds roughness k / last.
fn env_specular(d_world: vec3<f32>, rough: f32) -> vec3<f32> {
    let uv = env_uv(rotate_y(d_world, cam.cam_pos.w));
    return textureSampleLevel(env_spec, env_samp, uv, rough * fx.bg2.z).rgb * fx.cam_up.w;
}

// Cosine-convolved radiance (irradiance / pi) for a world-space normal.
fn env_diffuse(n_world: vec3<f32>) -> vec3<f32> {
    let uv = env_uv(rotate_y(n_world, cam.cam_pos.w));
    return textureSampleLevel(env_irr, env_samp, uv, 0.0).rgb * fx.cam_up.w;
}

// Split-sum environment BRDF from the lookup table.
fn env_brdf(f0: vec3<f32>, rough: f32, nv: f32) -> vec3<f32> {
    let uv = clamp(vec2<f32>(nv, rough), vec2<f32>(0.01), vec2<f32>(0.99));
    let ab = textureSampleLevel(brdf_lut, env_samp, uv, 0.0).rg;
    return f0 * ab.x + ab.y;
}

fn view_vec(world: vec3<f32>) -> vec3<f32> {
    if (fx.view_dir.w > 0.5) {
        return fx.view_dir.xyz;
    }
    return normalize(cam.cam_pos.xyz - world);
}

fn ign(p: vec2<f32>) -> f32 {
    return fract(52.9829189 * fract(dot(p, vec2<f32>(0.06711056, 0.00583715))));
}

// Fraction of the key light that reaches a point (1 = lit), PCF-filtered.
fn shadow_factor(world: vec3<f32>, n_geo: vec3<f32>, frag: vec2<f32>) -> f32 {
    let l = fx.light_dir.xyz;
    let texel = fx.shadow.w;
    let ndl = clamp(dot(n_geo, l), 0.0, 1.0);
    let sin_t = sqrt(max(1.0 - ndl * ndl, 0.0));
    // Normal offset and a small constant bias fight shadow acne.
    let p = world + n_geo * texel * (1.0 + 0.5 * fx.shadow.y) * (0.5 + sin_t);
    let lp = fx.light_vp * vec4<f32>(p, 1.0);
    let uv = vec2<f32>(lp.x * 0.5 + 0.5, 0.5 - lp.y * 0.5);
    if (uv.x < 0.0 || uv.x > 1.0 || uv.y < 0.0 || uv.y > 1.0 || lp.z > 1.0) {
        return 1.0;
    }
    let ref_depth = lp.z - texel * 1.5 / fx.shadow.z;
    let radius = fx.shadow.y / fx.shadow.x;
    let rot = ign(frag) * 2.0 * PI;
    var sum = 0.0;
    for (var i = 0; i < 12; i = i + 1) {
        let r = sqrt((f32(i) + 0.5) / 12.0);
        let a = f32(i) * 2.39996323 + rot;
        sum = sum + textureSampleCompareLevel(shadow_map, shadow_cmp, uv + vec2<f32>(cos(a), sin(a)) * r * radius, ref_depth);
    }
    return sum / 12.0;
}

// Ambient occlusion baked into the model. One place to multiply in a baked AO map: the
// value returned here dims the diffuse and (through spec_occlusion) the specular lighting.
// For now it is derived from the curvature map.
fn baked_occlusion(curv: f32, uv: vec2<f32>) -> f32 {
    let stand_in = 1.0 - 0.45 * clamp((0.5 - curv) * 2.5, 0.0, 1.0);
    // Baked AO (`engine/bake.rs`, when there is one) replaces the curvature-based stand-in.
    let baked = textureSampleLevel(bake_maps, samp, uv, 0.0);
    return mix(stand_in, baked.x, baked.z);
}

// Specular occlusion from the diffuse one (Lagarde & de Rousiers).
fn spec_occlusion(nv: f32, ao: f32, rough: f32) -> f32 {
    return clamp(pow(nv + ao, exp2(-16.0 * rough - 1.0)) - 1.0 + ao, 0.0, 1.0);
}

// ---------------------------------------------------------------------------
// Tone mapping

fn aces(x: vec3<f32>) -> vec3<f32> {
    let a = 2.51;
    let b = 0.03;
    let c = 2.43;
    let d = 0.59;
    let e = 0.14;
    return clamp((x * (a * x + b)) / (x * (c * x + d) + e), vec3<f32>(0.0), vec3<f32>(1.0));
}

// AgX (minimal polynomial version): a filmic curve that desaturates bright colors
// gracefully instead of clipping them. Returns linear light.
fn agx_contrast(x: vec3<f32>) -> vec3<f32> {
    let x2 = x * x;
    let x4 = x2 * x2;
    return 15.5 * x4 * x2 - 40.14 * x4 * x + 31.96 * x4 - 6.868 * x2 * x + 0.4298 * x2 + 0.1191 * x - 0.00232;
}

fn agx(color: vec3<f32>) -> vec3<f32> {
    let m = mat3x3<f32>(
        vec3<f32>(0.842479062253094, 0.0423282422610123, 0.0423756549057051),
        vec3<f32>(0.0784335999999992, 0.878468636469772, 0.0784336),
        vec3<f32>(0.0792237451477643, 0.0791661274605434, 0.879142973793104),
    );
    let m_inv = mat3x3<f32>(
        vec3<f32>(1.19687900512017, -0.0528968517574562, -0.0529716355144438),
        vec3<f32>(-0.0980208811401368, 1.15190312990417, -0.0980434501171241),
        vec3<f32>(-0.0990297440797205, -0.0989611768448433, 1.15107367264116),
    );
    let min_ev = -12.47393;
    let max_ev = 4.026069;
    var v = m * max(color, vec3<f32>(1e-10));
    v = clamp(log2(v), vec3<f32>(min_ev), vec3<f32>(max_ev));
    v = (v - min_ev) / (max_ev - min_ev);
    v = agx_contrast(v);
    v = m_inv * v;
    return pow(clamp(v, vec3<f32>(0.0), vec3<f32>(1.0)), vec3<f32>(2.2));
}

fn tonemap(c: vec3<f32>) -> vec3<f32> {
    let kind = u32(fx.cam_fwd.w + 0.5);
    if (kind == 1u) {
        return agx(c);
    }
    if (kind == 2u) {
        return clamp(c, vec3<f32>(0.0), vec3<f32>(1.0));
    }
    return aces(c);
}

fn gray(v: f32) -> vec4<f32> {
    let l = srgb_to_linear(vec3<f32>(clamp(v, 0.0, 1.0)));
    return vec4<f32>(l, 1.0);
}

fn clamp_len(v: vec2<f32>, m: f32) -> vec2<f32> {
    let l = length(v);
    return select(v, v * (m / l), l > m);
}

// Color out, and the emissive light (exposure applied) out to the bloom target.
struct MeshOut {
    @location(0) color: vec4<f32>,
    @location(1) glow: vec4<f32>,
};

// Which part of a blended mesh a draw covers: 0 everything (Cutout, Ignore and the default),
// 1 the opaque texels (opacity >= 0.99, depth written), 2 the transparent texels (drawn after
// the opaque ones, back faces then front faces, depth read only). The split only applies in
// Blend mode and to the material view; debug views draw everything in the opaque pass.
@fragment
fn fs_mesh(i: VOut) -> MeshOut {
    return mesh_out(i, 0u);
}

@fragment
fn fs_mesh_opaque(i: VOut) -> MeshOut {
    return mesh_out(i, 1u);
}

@fragment
fn fs_mesh_glass(i: VOut) -> MeshOut {
    return mesh_out(i, 2u);
}

fn mesh_out(i: VOut, part: u32) -> MeshOut {
    var glow = vec3<f32>(0.0);
    var o: MeshOut;
    o.color = mesh_color(i, part, &glow);
    // Transparent texels add their glow scaled by opacity (the glass passes add, see `mesh_part_pipeline`).
    let k = select(1.0, o.color.a, part == 2u);
    o.glow = vec4<f32>(glow * cam.params.w * k, 0.0);
    return o;
}

// Depth-only prepass for the SSAO occluders: in Blend mode transparent texels don't occlude.
@fragment
fn fs_depth_ao(i: VOut) {
    let o = clamp(textureSampleLevel(mat2, samp, i.uv, 0.0).a, 0.0, 1.0);
    if (u32(cam.viewport.z + 0.5) == 1u && o < 0.99) {
        discard;
    }
}

fn mesh_color(i: VOut, part: u32, glow: ptr<function, vec3<f32>>) -> vec4<f32> {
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
    let s2 = textureSampleGrad(mat2, samp, i.uv, gx, gy);

    let n_geo = normalize(i.normal);
    var tangent = i.tangent.xyz - n_geo * dot(n_geo, i.tangent.xyz);
    tangent = normalize(tangent + vec3<f32>(1e-6));
    let bitangent = cross(n_geo, tangent) * i.tangent.w; // +V (image down)
    let k = cam.params.y * res / 20.0;
    let dhdu = (hr - hl) * 0.5 * slope_scale;
    let dhdv = (hd - hu) * 0.5 * slope_scale;
    // Height as a tangent-space normal (x: +U, y: +V, z: N), whiteout-blended with the baked
    // high-poly normal. With the flat fallback this is the height normal unchanged.
    let ts_h = normalize(vec3<f32>(-k * dhdu, -k * dhdv, 1.0));
    let hpn = textureSample(hp_normal, samp, i.uv).xyz * 2.0 - 1.0;
    var ts = normalize(vec3<f32>(hpn.xy + ts_h.xy, hpn.z * ts_h.z));
    // The layers' normal detail goes on top (whiteout), where a layer has tilted the texel.
    let nl = textureSampleGrad(mat3, samp, i.uv, gx, gy).xy;
    if (any(nl != vec2<f32>(0.0, 0.0))) {
        let zl = sqrt(max(0.0, 1.0 - dot(nl, nl)));
        ts = normalize(vec3<f32>(ts.xy + nl, ts.z * zl));
    }
    let n = normalize(tangent * ts.x + bitangent * ts.y + n_geo * ts.z);

    let mode = u32(cam.params.x + 0.5);
    if (part != 0u && u32(cam.viewport.z + 0.5) == 1u) {
        if (part == 1u && s2.a < 0.99 && mode == 0u) {
            discard;
        }
        if (part == 2u && (s2.a >= 0.99 || mode != 0u)) {
            discard;
        }
    }
    switch mode {
        case 1u: { return vec4<f32>(srgb_to_linear(s0.rgb), 1.0); }
        case 2u: { return gray(s1.x); }
        case 3u: { return gray(s1.y); }
        case 4u: { return gray(s1.z); }
        case 5u: { return vec4<f32>(srgb_to_linear(n * 0.5 + 0.5), 1.0); }
        case 6u: { return gray(curv_tex); }
        case 8u: {
            let dims = vec2<i32>(textureDimensions(id_map, 0));
            let id = textureLoad(id_map, clamp(vec2<i32>(floor(i.uv * vec2<f32>(dims))), vec2<i32>(0), dims - 1), 0);
            return vec4<f32>(srgb_to_linear(select(vec3<f32>(0.05), id.rgb, id.a > 0.5)), 1.0);
        }
        case 9u: { return vec4<f32>(srgb_to_linear(s2.rgb), 1.0); }
        case 12u: { return vec4<f32>(srgb_to_linear(i.color), 1.0); }
        case 10u: { return gray(s2.a); }
        case 11u: {
            let dims = vec2<i32>(textureDimensions(texel_map, 0));
            let t = textureLoad(texel_map, clamp(vec2<i32>(floor(i.uv * vec2<f32>(dims))), vec2<i32>(0), dims - 1), 0);
            return vec4<f32>(srgb_to_linear(select(vec3<f32>(0.05), t.rgb, t.a > 0.5)), 1.0);
        }
        case 7u: {
            let cell = floor(i.uv * 32.0);
            let chk = fract((cell.x + cell.y) * 0.5) * 2.0;
            let tint = vec3<f32>(fract(i.uv.x * 4.0), 0.4, fract(i.uv.y * 4.0));
            return vec4<f32>(srgb_to_linear(mix(tint * 0.5, vec3<f32>(0.9), chk)), 1.0);
        }
        default: {}
    }

    // Opacity: cut out below half (Cutout), or blend over the background (Blend, via alpha).
    let opacity = clamp(s2.a, 0.0, 1.0);
    let omode = u32(cam.viewport.z + 0.5);
    if (omode == 0u && opacity < 0.5) {
        discard;
    }
    let base = srgb_to_linear(s0.rgb);
    let rough = clamp(s1.x, 0.03, 1.0);
    let metal = clamp(s1.y, 0.0, 1.0);
    let v = view_vec(i.world);
    let nv = clamp(dot(n, v), 0.001, 1.0);
    let r = reflect(-v, n);
    let f0 = mix(vec3<f32>(0.04), base, metal);

    var ao = baked_occlusion(curv_tex, i.uv);
    if (fx.ssao.x > 0.5) {
        ao = ao * textureLoad(ssao_tex, vec2<i32>(i.clip.xy), 0).r;
    }

    var irr = env_diffuse(n);
    var spec_vis = 1.0;
    if (fx.light_rad.w > 0.5) {
        // Shadows: split the key light out of the environment lighting, shadow only that
        // part and keep the rest as ambient light. `removed` never exceeds most of the
        // irradiance, so an environment without a clear light just shadows weakly.
        let key_env = fx.light_rad.xyz * max(dot(n, fx.env_light.xyz), 0.0) / PI;
        let removed = min(key_env, irr * 0.85);
        let keep = removed / max(key_env, vec3<f32>(1e-6));
        let lit = shadow_factor(i.world, n_geo, i.clip.xy);
        let s = mix(1.0, lit, fx.light_dir.w);
        let key_new = fx.light_rad.xyz * max(dot(n, fx.light_dir.xyz), 0.0) / PI * keep * s;
        irr = irr - removed + key_new;
        spec_vis = 1.0 - fx.light_dir.w * (1.0 - lit) * 0.8 * pow(max(dot(r, fx.light_dir.xyz), 0.0), 12.0);
    }

    let diffuse = base * (1.0 - metal) * irr * ao;
    let specular = env_specular(r, rough) * env_brdf(f0, rough, nv) * spec_occlusion(nv, ao, rough) * spec_vis;
    // Emissive is light the surface gives off: added to the lit color, before tone mapping.
    let emissive = srgb_to_linear(s2.rgb) * fx.ground2.w;
    *glow = emissive;
    let color = (diffuse + specular + emissive) * cam.params.w;
    return vec4<f32>(tonemap(color), select(1.0, opacity, omode == 1u));
}

// ---------------------------------------------------------------------------

@fragment
fn fs_background(@builtin(position) frag: vec4<f32>) -> @location(0) vec4<f32> {
    let uv = frag.xy / cam.viewport.xy;
    let d = distance(uv, vec2<f32>(0.5, 0.45));
    let top = vec3<f32>(0.075, 0.078, 0.085);
    let bottom = vec3<f32>(0.03, 0.03, 0.034);
    var base = mix(top, bottom, uv.y) * (1.15 - d * 0.6);
    let mode = u32(fx.bg2.x + 0.5);
    if (mode != 0u) {
        base = fx.bg.rgb;
    }
    if (mode == 2u && fx.bg.w > 0.0) {
        // A view ray per pixel; orthographic cameras use the same fan of rays so the
        // environment still shows something other than one flat color.
        let ndc = vec2<f32>(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0);
        let dir = normalize(fx.cam_fwd.xyz + fx.cam_right.xyz * ndc.x + fx.cam_up.xyz * ndc.y);
        let e = textureSampleLevel(env_bg, env_samp, env_uv(rotate_y(dir, cam.cam_pos.w)), fx.bg2.y).rgb;
        base = mix(base, tonemap(e * fx.cam_up.w * cam.params.w), fx.bg.w);
    }
    // Beauty renders with a transparent background: the mesh and ground keep their alpha.
    return vec4<f32>(base, select(1.0, 0.0, fx.bg2.w > 0.5));
}

// Ground plane (shadow catcher). Drawn after the background and before the mesh, blended over
// it, with depth testing but no depth writes: painting reads the viewport depth buffer.
struct GroundOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) world: vec3<f32>,
};

@vertex
fn vs_ground(@builtin(vertex_index) vi: u32) -> GroundOut {
    var corners = array<vec2<f32>, 6>(
        vec2<f32>(-1.0, -1.0), vec2<f32>(1.0, -1.0), vec2<f32>(1.0, 1.0),
        vec2<f32>(-1.0, -1.0), vec2<f32>(1.0, 1.0), vec2<f32>(-1.0, 1.0),
    );
    let c = corners[vi];
    let e = fx.ground.w;
    let world = vec3<f32>(fx.ground.y + c.x * e, fx.ground.x, fx.ground.z + c.y * e);
    var o: GroundOut;
    o.clip = cam.view_proj * vec4<f32>(world, 1.0);
    o.world = world;
    return o;
}

@fragment
fn fs_ground(i: GroundOut) -> @location(0) vec4<f32> {
    // Fades out towards the edge of the plane.
    let e = fx.ground.w;
    let fade = 1.0 - smoothstep(0.5 * e, e, distance(i.world.xz, fx.ground.yz));
    // Shadow catcher: black with the shadow's strength, so the background shows through darkened.
    var shadow_a = 0.0;
    if (fx.light_rad.w > 0.5 && fx.ground2.x > 0.0) {
        shadow_a = (1.0 - shadow_factor(i.world, vec3<f32>(0.0, 1.0, 0.0), i.clip.xy)) * fx.ground2.x;
    }
    // Optional grid lines, antialiased with the screen-space derivatives.
    var grid_a = 0.0;
    if (fx.ground2.y > 0.5) {
        let q = i.world.xz / fx.ground2.z;
        let w = max(fwidth(q), vec2<f32>(1e-4));
        let f = abs(fract(q - 0.5) - 0.5) / w;
        grid_a = (1.0 - clamp(min(f.x, f.y), 0.0, 1.0)) * 0.22;
    }
    let sa = shadow_a * fade;
    let ga = grid_a * fade;
    let alpha = max(sa, ga);
    if (alpha <= 0.0) {
        discard;
    }
    return vec4<f32>(vec3<f32>(0.8) * (ga / alpha), alpha);
}
