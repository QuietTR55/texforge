
// Viewport post chain (`engine/viewport.rs`): bloom from the emissive target and the bright
// part of the scene, a dual-filter blur pyramid, then vignette and color grading in one final
// pass. Everything runs on linear color; the final pass writes the sRGB viewport target.

struct PostUniform {
    bloom: vec4<f32>,   // threshold, intensity, radius, bloom on (1 when the chain ran)
    grade: vec4<f32>,   // contrast, saturation, temperature, tint
    vig: vec4<f32>,     // amount, softness
};

@group(0) @binding(0) var<uniform> post: PostUniform;
@group(0) @binding(1) var post_samp: sampler;
@group(0) @binding(2) var tex_a: texture_2d<f32>;
@group(0) @binding(3) var tex_b: texture_2d<f32>;

struct PostOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

@vertex
fn vs_post(@builtin(vertex_index) i: u32) -> PostOut {
    let p = vec2<f32>(f32((i << 1u) & 2u), f32(i & 2u));
    var o: PostOut;
    o.clip = vec4<f32>(p * 2.0 - 1.0, 0.0, 1.0);
    o.uv = vec2<f32>(p.x, 1.0 - p.y);
    return o;
}

fn post_sample(t: texture_2d<f32>, uv: vec2<f32>) -> vec3<f32> {
    return textureSampleLevel(t, post_samp, uv, 0.0).rgb;
}

// Dual-filter downsample: the center counts 4x, the four diagonal taps 1x each (/8).
fn post_down(t: texture_2d<f32>, uv: vec2<f32>) -> vec3<f32> {
    let d = 1.0 / vec2<f32>(textureDimensions(t));
    var s = 4.0 * post_sample(t, uv);
    s += post_sample(t, uv + vec2<f32>(-d.x, -d.y));
    s += post_sample(t, uv + vec2<f32>(d.x, -d.y));
    s += post_sample(t, uv + vec2<f32>(-d.x, d.y));
    s += post_sample(t, uv + vec2<f32>(d.x, d.y));
    return s / 8.0;
}

// Keeps only the part of a color above the threshold (by its largest channel).
fn post_threshold(c: vec3<f32>, t: f32) -> vec3<f32> {
    let l = max(c.r, max(c.g, c.b));
    return c * (max(l - t, 0.0) / max(l, 1e-4));
}

@fragment
fn fs_prefilter(i: PostOut) -> @location(0) vec4<f32> {
    // Half resolution: the scene's bright part plus the emissive light.
    let scene = post_down(tex_a, i.uv);
    let glow = post_down(tex_b, i.uv);
    return vec4<f32>(glow + post_threshold(scene, post.bloom.x), 1.0);
}

@fragment
fn fs_down(i: PostOut) -> @location(0) vec4<f32> {
    return vec4<f32>(post_down(tex_a, i.uv), 1.0);
}

// Tent upsample of the smaller level (`tex_a`). Blended additively onto the level it lands on.
@fragment
fn fs_up(i: PostOut) -> @location(0) vec4<f32> {
    let d = post.bloom.z / vec2<f32>(textureDimensions(tex_a));
    var s = 4.0 * post_sample(tex_a, i.uv);
    s += 2.0 * (post_sample(tex_a, i.uv + vec2<f32>(-d.x, 0.0)) + post_sample(tex_a, i.uv + vec2<f32>(d.x, 0.0)));
    s += 2.0 * (post_sample(tex_a, i.uv + vec2<f32>(0.0, -d.y)) + post_sample(tex_a, i.uv + vec2<f32>(0.0, d.y)));
    s += post_sample(tex_a, i.uv + vec2<f32>(-d.x, -d.y)) + post_sample(tex_a, i.uv + vec2<f32>(d.x, -d.y));
    s += post_sample(tex_a, i.uv + vec2<f32>(-d.x, d.y)) + post_sample(tex_a, i.uv + vec2<f32>(d.x, d.y));
    return vec4<f32>(s / 16.0, 0.0);
}

@fragment
fn fs_final(i: PostOut) -> @location(0) vec4<f32> {
    let scene = textureSampleLevel(tex_a, post_samp, i.uv, 0.0);
    var c = scene.rgb;
    let glow = post_sample(tex_b, i.uv) * post.bloom.y * post.bloom.w;
    c += glow;

    // Color grading, around middle grey (linear 0.18).
    c = max((c - 0.18) * post.grade.x + 0.18, vec3<f32>(0.0));
    let luma = dot(c, vec3<f32>(0.2126, 0.7152, 0.0722));
    c = mix(vec3<f32>(luma), c, post.grade.y);
    let temp = post.grade.z;
    let tint = post.grade.w;
    c *= max(vec3<f32>(1.0 + 0.1 * temp, 1.0 + 0.1 * tint, 1.0 - 0.1 * temp), vec3<f32>(0.0));
    c.g *= max(1.0 - 0.1 * tint, 0.0);

    // Vignette: 0 at the center, 1 at the corners (aspect corrected).
    let dims = vec2<f32>(textureDimensions(tex_a));
    let aspect = dims.x / dims.y;
    let p = (i.uv - 0.5) * vec2<f32>(aspect, 1.0);
    let r = length(p) / length(vec2<f32>(aspect, 1.0) * 0.5);
    let f = smoothstep(1.0 - max(post.vig.y, 0.001), 1.0, r);
    c *= 1.0 - post.vig.x * f;

    // Alpha is the scene's, raised by the glow so bloom over a transparent background still
    // shows when the image is composited (an unlit background stays fully transparent).
    let glow_a = clamp(max(glow.r, max(glow.g, glow.b)), 0.0, 1.0);
    return vec4<f32>(max(c, vec3<f32>(0.0)), max(scene.a, glow_a));
}
