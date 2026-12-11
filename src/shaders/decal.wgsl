// Decal apply (`engine/screenproj.rs`): after the normal apply pass has written the brush
// channels, the color channel is rebuilt from the pre-stroke color and the decal's rgb, mixed by
// the stroke coverage (`fs_decal`). `fs_decal_he` writes the height from the image luminance and
// the emissive from the image color the same way. Both read the pre-stroke snapshot and the
// stroke mask, and write the layer's textures.

struct DecalUniform {
    // x = brush opacity, y = color on
    p: vec4<f32>,
    // x = luminance height on, y = amount, z = invert, w = emissive on
    q: vec4<f32>,
    // x = emissive intensity
    r: vec4<f32>,
};

struct HeOut {
    @location(0) h: vec4<f32>,
    @location(1) e: vec4<f32>,
};

@group(0) @binding(0) var<uniform> du: DecalUniform;
@group(0) @binding(1) var stroke: texture_2d<f32>;
// Binding 2 is the pre-stroke A (fs_decal) or H (fs_decal_he); binding 4 is E for both.
@group(0) @binding(2) var base_prev: texture_2d<f32>;
@group(0) @binding(3) var decal_color: texture_2d<f32>;
@group(0) @binding(4) var base_e: texture_2d<f32>;

@fragment
fn fs_decal(@builtin(position) frag: vec4<f32>) -> @location(0) vec4<f32> {
    let p = vec2<i32>(frag.xy);
    let cov = clamp(textureLoad(stroke, p, 0).r * du.p.x, 0.0, 1.0);
    let base = textureLoad(base_prev, p, 0);
    let col = textureLoad(decal_color, p, 0).rgb;
    var rgb = base.rgb;
    if (du.p.y > 0.5) {
        rgb = mix(base.rgb, col, cov);
    }
    return vec4<f32>(rgb, mix(base.a, 1.0, cov));
}

@fragment
fn fs_decal_he(@builtin(position) frag: vec4<f32>) -> HeOut {
    let p = vec2<i32>(frag.xy);
    let cov = clamp(textureLoad(stroke, p, 0).r * du.p.x, 0.0, 1.0);
    let col = textureLoad(decal_color, p, 0).rgb;
    let H = textureLoad(base_prev, p, 0);
    let E = textureLoad(base_e, p, 0);
    var o: HeOut;
    o.h = vec4<f32>(H.rg, 0.0, 1.0);
    o.e = E;
    if (du.q.x > 0.5) {
        let lum = dot(col, vec3<f32>(0.2126, 0.7152, 0.0722));
        let v = select(lum, 1.0 - lum, du.q.z > 0.5);
        let hv = mix(0.5, v, du.q.y);
        let r = over_scalar(hv, cov, H.x, H.y);
        o.h = vec4<f32>(r.x, r.y, 0.0, 1.0);
    }
    if (du.q.w > 0.5) {
        o.e = over_color(col * du.r.x, cov, E.rgb, E.a);
    }
    return o;
}
