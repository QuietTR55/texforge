//! Smart material paint pixels are resampled bilinearly (premultiplied by coverage) when a
//! material saved at one resolution is applied at another.

use std::path::Path;
use texforge::document::*;
use texforge::engine::Engine;
use texforge::mesh::Mesh;
use texforge::smart_material::SmartMaterial;

#[test]
fn painted_edges_resample_smoothly_and_flat_areas_keep_their_color() {
    let Ok((device, queue, _)) = texforge::headless_device() else {
        eprintln!("no GPU adapter, skipping");
        return;
    };
    let mesh = Mesh::load(Path::new("tests/fixtures/torus.obj")).unwrap();
    let mut engine = Engine::new(device, queue, mesh, 64);
    let mut doc = Document::default();
    let layer = doc.new_layer(LayerKind::Paint);
    engine.add_layer(&layer);
    let id = layer.id;
    doc.layers.push(layer);

    // A 2-texel-wide red line at x = 20..22 (64 px), fully opaque; everything else transparent.
    let mut px = engine.read_layer(id).unwrap();
    let n = px.size as usize;
    for y in 0..n {
        for x in 0..n {
            let i = (y * n + x) * 4;
            if x == 20 || x == 21 {
                px.a[i..i + 4].copy_from_slice(&[255, 0, 0, 255]);
                // Roughness 0.8 painted, metallic not (its coverage stays 0).
                px.b[i..i + 4].copy_from_slice(&[204, 0, 255, 0]);
            } else {
                px.a[i..i + 4].copy_from_slice(&[0, 0, 0, 0]);
                px.b[i..i + 4].copy_from_slice(&[0, 0, 0, 0]);
            }
        }
    }
    engine.write_layer(id, &px);
    let sm = SmartMaterial::from_layers(&engine, "line", &doc.layers[..1]).unwrap();

    // Apply at 256 px: the line becomes 8 texels wide, from x = 80 to 88 (before smoothing).
    engine.set_resolution(256);
    let mut doc2 = Document::default();
    let ids = sm.apply(&mut engine, &mut doc2).unwrap();
    let out = engine.read_layer(ids[0]).unwrap();
    assert_eq!(out.size, 256);
    let m = 256usize;
    let at = |x: usize| {
        let i = (128 * m + x) * 4;
        [out.a[i], out.a[i + 1], out.a[i + 2], out.a[i + 3]]
    };
    let partial: Vec<usize> = (70..100).filter(|&x| at(x)[3] > 0 && at(x)[3] < 255).collect();
    println!("edge texels with intermediate alpha: {partial:?}");
    assert!(partial.len() >= 2, "the edges should be smooth, not hard");
    // Inside the line the colour is exact (premultiplied averaging of identical texels).
    assert_eq!(at(84), [255, 0, 0, 255], "fully painted texel keeps its colour");
    // Roughness keeps its own coverage even though metallic has none.
    let b = |x: usize| {
        let i = (128 * m + x) * 4;
        [out.b[i], out.b[i + 1], out.b[i + 2], out.b[i + 3]]
    };
    assert_eq!(b(84), [204, 0, 255, 0], "roughness survives without metallic coverage");
    for &x in &partial {
        let p = b(x);
        assert!(p[2] > 0 && (p[0] as i32 - 204).abs() <= 2, "roughness edge texel {x}: {p:?}");
    }
    // Along the edge the colour stays red: no darkening from the transparent neighbours.
    for &x in &partial {
        let p = at(x);
        assert!(p[0] >= 250 && p[1] <= 5 && p[2] <= 5, "edge texel {x} darkened: {p:?}");
    }
}
