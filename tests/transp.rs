//! Transparency in the viewport: Blend mode draws opaque texels first, then the transparent
//! ones back to front (no depth write), while painting still reaches the frontmost surface,
//! transparent or not. Cutout and Ignore keep their single-pass behaviour.

use std::path::Path;
use texforge::camera::OrbitCamera;
use texforge::document::*;
use texforge::engine::{Dab, Engine, OpacityMode, ViewSettings};
use texforge::mesh::{Mesh, Vertex};

const RES: u32 = 256;

/// Two quads facing the camera, one behind the other. The front quad (z = 0.5) owns the
/// U range 0..0.5, the back quad (z = -0.5) the range 0.5..1.
fn two_quads() -> Mesh {
    let v = |x: f32, y: f32, z: f32, u: f32| Vertex {
        pos: [x, y, z],
        normal: [0.0, 0.0, 1.0],
        uv: [u, 0.5 + y],
        tangent: [1.0, 0.0, 0.0, 1.0],
        curvature: 0.5,
        color: [0.0; 3],
    };
    let verts = vec![
        // front: u 0..0.5
        v(-0.5, -0.5, 0.5, 0.0), v(0.5, -0.5, 0.5, 0.5), v(0.5, 0.5, 0.5, 0.5), v(-0.5, 0.5, 0.5, 0.0),
        // back: u 0.5..1
        v(-0.5, -0.5, -0.5, 0.5), v(0.5, -0.5, -0.5, 1.0), v(0.5, 0.5, -0.5, 1.0), v(-0.5, 0.5, -0.5, 0.5),
    ];
    let idx = vec![0, 1, 2, 0, 2, 3, 4, 5, 6, 4, 6, 7];
    Mesh::new("two_quads", verts, idx)
}

fn gpu() -> Option<(texforge::wgpu::Device, texforge::wgpu::Queue)> {
    match texforge::headless_device() {
        Ok((d, q, _)) => Some((d, q)),
        Err(_) => {
            eprintln!("no GPU adapter, skipping");
            None
        }
    }
}

fn brush(color: [f32; 3], opacity: f32) -> Brush {
    let mut b = Brush::default();
    b.material.color = color;
    b.material.enabled = [true, false, false, false];
    b.material.enabled_ext = [false, true];
    b.material.opacity = opacity;
    b.opacity = 1.0;
    b
}

/// Engine on the two quads: the back quad opaque red, the front quad white at opacity 0.4.
fn setup() -> Option<(Engine, Document, LayerId)> {
    let (device, queue) = gpu()?;
    let mut engine = Engine::new(device, queue, two_quads(), RES);
    let mut doc = Document::default();
    let layer = doc.new_layer(LayerKind::Paint);
    let id = layer.id;
    engine.add_layer(&layer);
    doc.layers.push(layer);
    doc.selected = Some(id);
    assert!(engine.fill_faces(id, PaintTarget::Content, &[2, 3], &brush([1.0, 0.0, 0.0], 1.0), false));
    assert!(engine.fill_faces(id, PaintTarget::Content, &[0, 1], &brush([1.0, 1.0, 1.0], 0.4), false));
    engine.composite(&doc);
    Some((engine, doc, id))
}

fn settings(mode: OpacityMode) -> ViewSettings {
    ViewSettings { opacity_mode: mode, shadows: false, ssao: false, ground: false, ..ViewSettings::default() }
}

/// RGB of the center pixel of an on-screen render.
fn center(engine: &mut Engine, mode: OpacityMode) -> [u8; 3] {
    engine.render_viewport(&OrbitCamera::default(), RES, RES, &settings(mode));
    let (w, _, px) = engine.read_viewport().expect("viewport rendered");
    let i = ((RES / 2) * w + RES / 2) as usize * 4;
    [px[i], px[i + 1], px[i + 2]]
}

#[test]
fn blend_mixes_transparent_front_over_back() {
    let Some((mut engine, _doc, _id)) = setup() else { return };
    let blend = center(&mut engine, OpacityMode::Blend);
    let cutout = center(&mut engine, OpacityMode::Cutout);
    println!("center blend {blend:?} cutout {cutout:?}");
    // Cutout drops the 0.4 front quad, so only the red back quad shows.
    assert!(cutout[0] > 150 && cutout[1] < 30, "cutout shows the back quad only: {cutout:?}");
    // Blend: the white front quad contributes (green rises) while red still shows through.
    assert!(blend[1] > cutout[1] + 40, "front quad tints the back: blend {blend:?}, cutout {cutout:?}");
    assert!(blend[0] > blend[1] && blend[0] > 60, "red still shows through: {blend:?}");
}

#[test]
fn cutout_and_ignore_are_unchanged() {
    let Some((mut engine, _doc, _id)) = setup() else { return };
    let cutout_a = center(&mut engine, OpacityMode::Cutout);
    let cutout_b = center(&mut engine, OpacityMode::Cutout);
    assert_eq!(cutout_a, cutout_b, "cutout renders are deterministic");
    // Ignore draws the front quad fully opaque white.
    let ignore = center(&mut engine, OpacityMode::Ignore);
    println!("ignore {ignore:?}");
    assert!(ignore[1] > 150 && ignore[0] > 150, "ignore draws the front quad opaque: {ignore:?}");
}

#[test]
fn screenshot_path_matches_viewport_in_blend() {
    let Some((mut engine, _doc, _id)) = setup() else { return };
    let cam = OrbitCamera::default();
    let s = settings(OpacityMode::Blend);
    let img = engine.render_viewport_image(&cam, RES, RES, &s);
    let shot = img.get_pixel(RES / 2, RES / 2).0;
    let on_screen = center(&mut engine, OpacityMode::Blend);
    println!("screenshot {shot:?} viewport {on_screen:?}");
    assert!(shot[1] > 40 && shot[0] > 60, "screenshot shows the blended front quad: {shot:?}");
    assert_eq!(&shot[..3], &on_screen[..], "screenshot and viewport agree");
}

#[test]
fn paint_through_transparent_front_hits_front_quad() {
    let Some((mut engine, doc, id)) = setup() else { return };
    let cam = OrbitCamera::default();
    engine.render_viewport(&cam, RES, RES, &settings(OpacityMode::Blend));
    let mut green = Brush { radius: 6.0, hardness: 1.0, flow: 1.0, ..Brush::default() };
    green.material.color = [0.0, 1.0, 0.0];
    green.material.enabled = [true, false, false, false];
    assert!(engine.begin_stroke(id, PaintTarget::Content));
    engine.stroke_dabs(&[Dab { x: RES as f32 / 2.0, y: RES as f32 / 2.0, radius: 6.0, strength: 1.0, angle: 0.0 }], &green, Tool::Paint);
    engine.end_stroke();
    engine.composite(&doc);
    let px = engine.read_layer(id).expect("layer").a;
    let half = RES as usize / 2;
    let texel = |t: usize| [px[t * 4], px[t * 4 + 1], px[t * 4 + 2]];
    let greens: Vec<usize> = (0..(RES * RES) as usize).filter(|&t| texel(t)[1] > 200 && texel(t)[0] < 60).collect();
    let front_greens = greens.iter().filter(|&&t| t % (RES as usize) < half).count();
    let back_greens = greens.len() - front_greens;
    println!("green texels: front {front_greens} back {back_greens}");
    assert!(front_greens > 100, "the stroke landed on the front quad: {front_greens}");
    assert_eq!(back_greens, 0, "no stroke texel on the back quad (behind the transparent front)");
    // The back quad's painted texels stay red.
    let red_back = (0..(RES * RES) as usize).filter(|&t| t % (RES as usize) >= half && texel(t)[0] > 200 && texel(t)[1] < 60).count();
    assert!(red_back > 10_000, "back quad still red: {red_back}");
    // Keep the render path in the test output for a visual check.
    if let Ok(dir) = std::env::var("TEXFORGE_RENDER_DIR") {
        let p = Path::new(&dir).join("transp_blend.png");
        engine.render_viewport_image(&cam, RES, RES, &settings(OpacityMode::Blend)).save(&p).expect("save render");
    }
}

/// Opaque floor (faces 0,1, y = -0.5, u 0..0.5) and a small transparent blocker above it
/// (faces 2,3, y = 0, u 0.5..1). Painted with the blocker at `opacity`.
fn floor_and_blocker() -> Mesh {
    let v = |x: f32, y: f32, z: f32, u: f32, vv: f32| Vertex {
        pos: [x, y, z],
        normal: [0.0, 1.0, 0.0],
        uv: [u, vv],
        tangent: [1.0, 0.0, 0.0, 1.0],
        curvature: 0.5,
        color: [0.0; 3],
    };
    let verts = vec![
        v(-1.0, -0.5, -1.0, 0.0, 0.0), v(1.0, -0.5, -1.0, 0.5, 0.0), v(1.0, -0.5, 1.0, 0.5, 1.0), v(-1.0, -0.5, 1.0, 0.0, 1.0),
        v(-0.2, 0.0, -0.2, 0.5, 0.4), v(0.2, 0.0, -0.2, 1.0, 0.4), v(0.2, 0.0, 0.2, 1.0, 0.6), v(-0.2, 0.0, 0.2, 0.5, 0.6),
    ];
    Mesh::new("floor_blocker", verts, vec![0, 1, 2, 0, 2, 3, 4, 5, 6, 4, 6, 7])
}

/// Engine on the floor and blocker with the blocker painted at `opacity`; the camera looks
/// down from above.
fn shadow_engine(opacity: f32) -> Option<(Engine, Document, LayerId)> {
    let (device, queue) = gpu()?;
    let mut engine = Engine::new(device, queue, floor_and_blocker(), RES);
    let mut doc = Document::default();
    let layer = doc.new_layer(LayerKind::Paint);
    let id = layer.id;
    engine.add_layer(&layer);
    doc.layers.push(layer);
    doc.selected = Some(id);
    assert!(engine.fill_faces(id, PaintTarget::Content, &[0, 1], &brush([1.0, 1.0, 1.0], 1.0), false));
    assert!(engine.fill_faces(id, PaintTarget::Content, &[2, 3], &brush([1.0, 1.0, 1.0], opacity), false));
    engine.composite(&doc);
    Some((engine, doc, id))
}

fn top_camera() -> OrbitCamera {
    OrbitCamera { yaw: 0.0, pitch: 1.4, distance: 3.6, target: glam::Vec3::ZERO, fov_y: 40f32.to_radians(), ortho: false }
}

fn shadow_settings(mode: OpacityMode) -> ViewSettings {
    ViewSettings {
        opacity_mode: mode,
        shadows: true,
        light_auto: false,
        light_yaw: 0.0,
        light_pitch: 1.2,
        shadow_strength: 1.0,
        ssao: false,
        ground: false,
        ..ViewSettings::default()
    }
}

/// Render of the scene; returns the pixels as RGB bytes.
fn render_shadow(engine: &mut Engine, mode: OpacityMode) -> Vec<u8> {
    engine.render_viewport(&top_camera(), RES, RES, &shadow_settings(mode));
    let (_, _, px) = engine.read_viewport().expect("viewport rendered");
    px
}

/// Total absolute difference of two renders over RGB.
fn diff(a: &[u8], b: &[u8]) -> u64 {
    a.chunks(4).zip(b.chunks(4)).map(|(x, y)| (0..3).map(|c| (x[c] as i64 - y[c] as i64).unsigned_abs()).sum::<u64>()).sum()
}

#[test]
fn half_transparent_blocker_casts_shadow_only_when_mostly_opaque() {
    let Some((mut engine, doc, id)) = shadow_engine(0.0) else { return };
    let reference = render_shadow(&mut engine, OpacityMode::Blend);
    let shadow = |engine: &mut Engine, opacity: f32, mode: OpacityMode| {
        let mut b = brush([1.0, 1.0, 1.0], opacity);
        b.opacity = 1.0;
        assert!(engine.fill_faces(id, PaintTarget::Content, &[2, 3], &b, false));
        engine.composite(&doc);
        render_shadow(engine, mode)
    };
    let low = shadow(&mut engine, 0.2, OpacityMode::Blend);
    let high = shadow(&mut engine, 0.8, OpacityMode::Blend);
    let d_low = diff(&reference, &low);
    let d_high = diff(&reference, &high);
    println!("blend shadow diff: opacity 0.2 -> {d_low}, opacity 0.8 -> {d_high}");
    assert!(d_high > d_low * 2 && d_high > 0, "a mostly opaque blocker shadows the floor: low {d_low} high {d_high}");
    // Cutout drops texels below half opacity before they reach the shadow map: 0.4 is invisible
    // and casts nothing, 0.6 shadows the floor.
    let cut_reference = shadow(&mut engine, 0.0, OpacityMode::Cutout);
    let cut_low = shadow(&mut engine, 0.4, OpacityMode::Cutout);
    let cut_high = shadow(&mut engine, 0.6, OpacityMode::Cutout);
    let c_low = diff(&cut_reference, &cut_low);
    let c_high = diff(&cut_reference, &cut_high);
    println!("cutout shadow diff: opacity 0.4 -> {c_low}, opacity 0.6 -> {c_high}");
    assert_eq!(c_low, 0, "cutout texels under 0.5 cast no shadow and show nothing");
    assert!(c_high > 0, "cutout texels at 0.6 cast a shadow");
    if let Ok(dir) = std::env::var("TEXFORGE_RENDER_DIR") {
        let p = Path::new(&dir).join("transp_shadow_blend_0.8.png");
        engine.render_viewport_image(&top_camera(), RES, RES, &shadow_settings(OpacityMode::Blend)).save(&p).expect("save render");
    }
}

/// Brightness sum of a render (RGB), used for bloom comparisons.
fn brightness(px: &[u8]) -> u64 {
    px.chunks(4).map(|p| p[0] as u64 + p[1] as u64 + p[2] as u64).sum()
}

#[test]
fn emissive_glass_adds_to_bloom() {
    let Some((mut engine, doc, id)) = setup() else { return };
    let bloom = |engine: &mut Engine, on: bool| {
        let s = ViewSettings { bloom: on, bloom_threshold: 0.2, bloom_intensity: 1.0, ..settings(OpacityMode::Blend) };
        engine.render_viewport(&OrbitCamera::default(), RES, RES, &s);
        let (_, _, px) = engine.read_viewport().expect("viewport rendered");
        brightness(&px)
    };
    // Plain glass: bloom changes little; emissive glass: the glass glow adds to the halo.
    let plain = (bloom(&mut engine, false), bloom(&mut engine, true));
    let mut emis = brush([1.0, 1.0, 1.0], 0.4);
    emis.material.emissive = [1.0, 1.0, 1.0];
    emis.material.enabled_ext = [true, true];
    assert!(engine.fill_faces(id, PaintTarget::Content, &[0, 1], &emis, false));
    engine.composite(&doc);
    let glowing = (bloom(&mut engine, false), bloom(&mut engine, true));
    let halo_plain = plain.1 as i64 - plain.0 as i64;
    let halo_glow = glowing.1 as i64 - glowing.0 as i64;
    println!("bloom halo plain {halo_plain} emissive glass {halo_glow} (off {} on {})", glowing.0, glowing.1);
    assert!(halo_glow > halo_plain + 1000, "emissive glass adds bloom: plain {halo_plain}, glowing {halo_glow}");
}

#[test]
fn glass_triangles_sorted_back_to_front() {
    let Some((device, queue)) = gpu() else { return };
    // Quad A (blue, z = 0.5) is listed first, quad B (green, z = -0.5) second, opaque red C
    // at z = -1 last. Without sorting B would be drawn over A.
    // Each quad gets its own third of the UV square so the paints don't overlap.
    let v = |x: f32, y: f32, z: f32, part: f32| Vertex {
        pos: [x, y, z],
        normal: [0.0, 0.0, 1.0],
        uv: [part / 3.0 + (x + 0.5) / 3.0, 0.5 + y * 0.25],
        tangent: [1.0, 0.0, 0.0, 1.0],
        curvature: 0.5,
        color: [0.0; 3],
    };
    let quad = |z: f32, part: f32| vec![v(-0.5, -0.5, z, part), v(0.5, -0.5, z, part), v(0.5, 0.5, z, part), v(-0.5, 0.5, z, part)];
    let mut verts = quad(0.5, 0.0);
    verts.extend(quad(-0.5, 1.0));
    verts.extend(quad(-1.0, 2.0));
    let mesh = Mesh::new("sorted_glass", verts, vec![0, 1, 2, 0, 2, 3, 4, 5, 6, 4, 6, 7, 8, 9, 10, 8, 10, 11]);
    let mut engine = Engine::new(device, queue, mesh, RES);
    let mut doc = Document::default();
    let layer = doc.new_layer(LayerKind::Paint);
    let id = layer.id;
    engine.add_layer(&layer);
    doc.layers.push(layer);
    doc.selected = Some(id);
    assert!(engine.fill_faces(id, PaintTarget::Content, &[0, 1], &brush([0.0, 0.0, 1.0], 0.5), false));
    assert!(engine.fill_faces(id, PaintTarget::Content, &[2, 3], &brush([0.0, 1.0, 0.0], 0.5), false));
    assert!(engine.fill_faces(id, PaintTarget::Content, &[4, 5], &brush([1.0, 0.0, 0.0], 1.0), false));
    engine.composite(&doc);
    let cam = OrbitCamera::default();
    let s = settings(OpacityMode::Blend);
    engine.render_viewport(&cam, RES, RES, &s);
    let (w, _, px) = engine.read_viewport().expect("viewport rendered");
    let i = ((RES / 2) * w + RES / 2) as usize * 4;
    let c = [px[i], px[i + 1], px[i + 2]];
    println!("sorted glass center {c:?}");
    // Correct order (A over B over red) leaves the blue tint on top of the green one.
    assert!(c[2] > c[1] + 20, "front blue glass covers the green behind it: {c:?}");
    let _ = (&mut engine, &doc);
    if let Ok(dir) = std::env::var("TEXFORGE_RENDER_DIR") {
        let p = Path::new(&dir).join("transp_sorted.png");
        engine.render_viewport_image(&cam, RES, RES, &s).save(&p).expect("save render");
    }
}
