//! Anchor generator with each source kind (alpha, luminance, height) on an engine created with
//! the default device limits. The composite binds one anchor texture per layer, so this also
//! checks that the fragment stage stays within the default 16 sampled textures.
use half::f16;
use std::path::Path;
use texforge::document::*;
use texforge::engine::{Engine, LayerPixels};
use texforge::mesh::Mesh;

const RES: u32 = 128;

/// Engine with the default limits (headless_device requests none). None without a GPU.
fn engine() -> Option<Engine> {
    let Ok((device, queue, _)) = texforge::headless_device() else {
        eprintln!("no GPU adapter, skipping");
        return None;
    };
    let mesh = Mesh::load(Path::new("tests/fixtures/torus.obj")).unwrap();
    Some(Engine::new(device, queue, mesh, RES))
}

/// Anchor paint layer: inside a square its color is gray 153 (luminance 0.6) with alpha 255, and
/// outside gray 51 (luminance 0.2) with alpha 0. Its height is 0.8 inside and 0.2 outside.
fn anchor(engine: &mut Engine, doc: &mut Document) -> LayerId {
    let mut l = doc.new_layer(LayerKind::Paint);
    l.anchor = true;
    l.visible = false;
    let id = l.id;
    engine.add_layer(&l);
    doc.layers.push(l);
    let n = RES as usize;
    let inside = |x: usize, y: usize| (24..104).contains(&x) && (24..104).contains(&y);
    let (mut a, mut b, mut h) = (Vec::new(), Vec::new(), Vec::new());
    for y in 0..n {
        for x in 0..n {
            let on = inside(x, y);
            a.extend(if on { [153, 153, 153, 255] } else { [51, 51, 51, 0] });
            b.extend([100, 30, 255, 255]);
            h.push(f16::from_f32(if on { 0.8 } else { 0.2 }));
            h.push(f16::from_f32(1.0));
        }
    }
    let h: Vec<u8> = bytemuck::cast_slice(&h).to_vec();
    engine.write_layer(id, &LayerPixels { size: RES, a, b, h, mask: vec![255; n * n], ..Default::default() });
    id
}

/// A white fill masked by the Anchor generator reading `source`; returns its red channel.
fn masked_by_anchor(source: AnchorSource) -> Option<Vec<f32>> {
    let mut e = engine()?;
    e.clear_all_layers();
    let mut doc = Document::default();
    let base = doc.new_layer(LayerKind::Fill);
    let mut base = base;
    base.fill = Material { color: [0.0; 3], roughness: 0.5, metallic: 0.0, height: 0.5, enabled: [true, false, false, false], ..Default::default() };
    e.add_layer(&base);
    doc.layers.push(base);
    let src = anchor(&mut e, &mut doc);
    let mut fill = doc.new_layer(LayerKind::Fill);
    fill.fill = Material { color: [1.0; 3], roughness: 0.5, metallic: 0.0, height: 0.5, enabled: [true, false, false, false], ..Default::default() };
    fill.generator = GeneratorParams { mode: MaskGenerator::Anchor, ..GeneratorParams::default() };
    fill.world.anchor_layer = Some(src);
    fill.world.anchor_source = source;
    e.add_layer(&fill);
    doc.layers.push(fill);
    e.composite(&doc);
    let (mat, _) = e.read_material();
    Some(mat.chunks(4).map(|px| px[0].to_f32()).collect())
}

fn at(v: &[f32], x: usize, y: usize) -> f32 {
    v[y * RES as usize + x]
}

#[test]
fn anchor_alpha_luminance_and_height_read_their_own_values() {
    let Some(alpha) = masked_by_anchor(AnchorSource::Alpha) else { return };
    let lum = masked_by_anchor(AnchorSource::Luminance).unwrap();
    let height = masked_by_anchor(AnchorSource::Height).unwrap();
    let (inside, outside) = ((64, 64), (4, 4));
    let check = |v: &[f32], want_in: f32, want_out: f32, what: &str| {
        let (i, o) = (at(v, inside.0, inside.1), at(v, outside.0, outside.1));
        assert!((i - want_in).abs() < 0.02, "{what} inside: {i} want {want_in}");
        assert!((o - want_out).abs() < 0.02, "{what} outside: {o} want {want_out}");
        println!("{what}: inside {i:.3}, outside {o:.3}");
    };
    check(&alpha, 1.0, 0.0, "alpha");
    check(&lum, 0.6, 0.2, "luminance");
    check(&height, 0.8, 0.2, "height");
}
