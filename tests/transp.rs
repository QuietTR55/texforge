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
