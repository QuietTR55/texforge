// Environment preparation, all as render passes over equirectangular images:
//   fs_downsample  mip chain of the source image
//   fs_prefilter   GGX-prefiltered radiance, one roughness per mip level of the result
//   fs_irradiance  cosine-convolved radiance (diffuse lighting) as a small image
//   fs_brdf        split-sum environment BRDF lookup table (x: n.v, y: roughness)
// Direction convention: u = 0.5 + atan2(d.x, -d.z) / 2pi, v = acos(d.y) / pi (v = 0 at the top).

struct EnvUniform {
    params: vec4<f32>, // roughness, sample count, source width, source height
    size: vec4<f32>,   // size of the target being rendered (pixels)
};

@group(0) @binding(0) var<uniform> eu: EnvUniform;
@group(0) @binding(1) var src: texture_2d<f32>;
@group(0) @binding(2) var samp: sampler;

const PI: f32 = 3.14159265;

fn dir_to_uv(d: vec3<f32>) -> vec2<f32> {
    return vec2<f32>(0.5 + atan2(d.x, -d.z) / (2.0 * PI), acos(clamp(d.y, -1.0, 1.0)) / PI);
}

fn uv_to_dir(uv: vec2<f32>) -> vec3<f32> {
    let phi = (uv.x - 0.5) * 2.0 * PI;
    let theta = uv.y * PI;
    return vec3<f32>(sin(theta) * sin(phi), cos(theta), -sin(theta) * cos(phi));
}

fn radical_inverse(i: u32) -> f32 {
    var b = i;
    b = (b << 16u) | (b >> 16u);
    b = ((b & 0x55555555u) << 1u) | ((b & 0xAAAAAAAAu) >> 1u);
    b = ((b & 0x33333333u) << 2u) | ((b & 0xCCCCCCCCu) >> 2u);
    b = ((b & 0x0F0F0F0Fu) << 4u) | ((b & 0xF0F0F0F0u) >> 4u);
    b = ((b & 0x00FF00FFu) << 8u) | ((b & 0xFF00FF00u) >> 8u);
    return f32(b) * 2.3283064365386963e-10;
}

fn hammersley(i: u32, n: u32) -> vec2<f32> {
    return vec2<f32>(f32(i) / f32(n), radical_inverse(i));
}

fn tangent_frame(n: vec3<f32>) -> mat3x3<f32> {
    let up = select(vec3<f32>(0.0, 1.0, 0.0), vec3<f32>(1.0, 0.0, 0.0), abs(n.y) > 0.99);
    let t = normalize(cross(up, n));
    let b = cross(n, t);
    return mat3x3<f32>(t, b, n);
}

@fragment
fn fs_downsample(@builtin(position) frag: vec4<f32>) -> @location(0) vec4<f32> {
    let p = vec2<i32>(frag.xy) * 2;
    let a = textureLoad(src, p, 0);
    let b = textureLoad(src, p + vec2<i32>(1, 0), 0);
    let c = textureLoad(src, p + vec2<i32>(0, 1), 0);
    let d = textureLoad(src, p + vec2<i32>(1, 1), 0);
    return (a + b + c + d) * 0.25;
}

// Solid angle of one texel of the source image (average over the sphere).
fn texel_solid_angle() -> f32 {
    return 4.0 * PI / (eu.params.z * eu.params.w);
}

// Filtered importance sampling: samples with a small pdf read a blurrier mip level, which
// keeps a small sample count free of fireflies.
fn sample_lod(pdf: f32, n: f32) -> f32 {
    let omega_s = 1.0 / (n * pdf + 1e-5);
    return max(0.5 * log2(omega_s / texel_solid_angle()) + 1.0, 0.0);
}

@fragment
fn fs_prefilter(@builtin(position) frag: vec4<f32>) -> @location(0) vec4<f32> {
    let uv = frag.xy / eu.size.xy;
    let rough = eu.params.x;
    if (rough <= 0.001) {
        return textureSampleLevel(src, samp, uv, 0.0);
    }
    let n = uv_to_dir(uv);
    let frame = tangent_frame(n);
    let a = rough * rough;
    let a2 = a * a;
    let count = u32(eu.params.y);
    var sum = vec3<f32>(0.0);
    var weight = 0.0;
    for (var i = 0u; i < count; i = i + 1u) {
        let xi = hammersley(i, count);
        // GGX half vector in tangent space, V = N so that V.H = N.H.
        let phi = 2.0 * PI * xi.x;
        let cos_t = sqrt((1.0 - xi.y) / (1.0 + (a2 - 1.0) * xi.y));
        let sin_t = sqrt(max(1.0 - cos_t * cos_t, 0.0));
        let h = frame * vec3<f32>(sin_t * cos(phi), sin_t * sin(phi), cos_t);
        let l = 2.0 * dot(n, h) * h - n;
        let ndl = dot(n, l);
        if (ndl > 0.0) {
            let d = a2 / (PI * pow(cos_t * cos_t * (a2 - 1.0) + 1.0, 2.0));
            let pdf = d / 4.0;
            let lod = sample_lod(pdf, f32(count));
            sum = sum + textureSampleLevel(src, samp, dir_to_uv(l), lod).rgb * ndl;
            weight = weight + ndl;
        }
    }
    return vec4<f32>(sum / max(weight, 1e-4), 1.0);
}

@fragment
fn fs_irradiance(@builtin(position) frag: vec4<f32>) -> @location(0) vec4<f32> {
    let uv = frag.xy / eu.size.xy;
    let n = uv_to_dir(uv);
    let frame = tangent_frame(n);
    let count = u32(eu.params.y);
    var sum = vec3<f32>(0.0);
    for (var i = 0u; i < count; i = i + 1u) {
        let xi = hammersley(i, count);
        // Cosine-weighted hemisphere sample: the average is the irradiance divided by pi.
        let phi = 2.0 * PI * xi.x;
        let cos_t = sqrt(1.0 - xi.y);
        let sin_t = sqrt(xi.y);
        let l = frame * vec3<f32>(sin_t * cos(phi), sin_t * sin(phi), cos_t);
        let lod = sample_lod(cos_t / PI, f32(count));
        sum = sum + textureSampleLevel(src, samp, dir_to_uv(l), lod).rgb;
    }
    return vec4<f32>(sum / f32(count), 1.0);
}

@fragment
fn fs_brdf(@builtin(position) frag: vec4<f32>) -> @location(0) vec4<f32> {
    let uv = frag.xy / eu.size.xy;
    let nv = max(uv.x, 0.002);
    let rough = max(uv.y, 0.02);
    let v = vec3<f32>(sqrt(1.0 - nv * nv), 0.0, nv);
    let a = rough * rough;
    let a2 = a * a;
    let k = a / 2.0;
    var sa = 0.0;
    var sb = 0.0;
    let count = 256u;
    for (var i = 0u; i < count; i = i + 1u) {
        let xi = hammersley(i, count);
        let phi = 2.0 * PI * xi.x;
        let cos_t = sqrt((1.0 - xi.y) / (1.0 + (a2 - 1.0) * xi.y));
        let sin_t = sqrt(max(1.0 - cos_t * cos_t, 0.0));
        let h = vec3<f32>(sin_t * cos(phi), sin_t * sin(phi), cos_t);
        let l = 2.0 * dot(v, h) * h - v;
        let nl = clamp(l.z, 0.0, 1.0);
        let nh = clamp(h.z, 0.0, 1.0);
        let vh = clamp(dot(v, h), 0.0, 1.0);
        if (nl > 0.0) {
            let gv = nv / (nv * (1.0 - k) + k);
            let gl = nl / (nl * (1.0 - k) + k);
            let g_vis = gv * gl * vh / (nh * nv);
            let fc = pow(1.0 - vh, 5.0);
            sa = sa + (1.0 - fc) * g_vis;
            sb = sb + fc * g_vis;
        }
    }
    return vec4<f32>(sa / f32(count), sb / f32(count), 0.0, 1.0);
}
