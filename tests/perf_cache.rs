//! Cached GPU objects must never go stale: every case compares the engine that reused its
//! cache against a fresh engine built from the same document.

use half::f16;
use std::path::Path;
use texforge::document::*;
use texforge::engine::Engine;
use texforge::mesh::Mesh;

const RES: u32 = 64;

/// False (with a note) when there is no GPU adapter.
fn available() -> bool {
    let ok = texforge::headless_device().is_ok();
    if !ok {
        eprintln!("no GPU adapter, skipping");
    }
    ok
}

/// An engine on `mesh` at `res`, with no layers yet.
fn engine_on(mesh: Mesh, res: u32) -> Engine {
    let (device, queue, _) = texforge::headless_device().expect("GPU");
    Engine::new(device, queue, mesh, res)
}

fn torus() -> Mesh {
    Mesh::load(Path::new("tests/fixtures/torus.obj")).unwrap()
}

/// A fill whose mask is a world-space gradient along `axis`, shifted by `offset`.
fn gradient(doc: &mut Document, axis: [f32; 3], offset: f32) -> Layer {
    let mut l = doc.new_layer(LayerKind::Fill);
    l.generator.mode = MaskGenerator::WorldGradient;
    l.world.axis = axis;
    l.world.axis_offset = offset;
    l.fill = Material { color: [0.8, 0.2, 0.1], roughness: 0.5, metallic: 0.0, height: 0.5, enabled: [true; 4], ..Default::default() };
    l
}

/// A fill whose mask is 3D noise in object space, so it changes with the mesh.
fn noise(doc: &mut Document) -> Layer {
    let mut l = doc.new_layer(LayerKind::Fill);
    l.generator.mode = MaskGenerator::Noise;
    l.fill = Material { color: [0.1, 0.6, 0.2], roughness: 0.3, metallic: 0.0, height: 0.5, enabled: [true; 4], ..Default::default() };
    l
}

/// A new engine on `mesh` at `res` holding `layers`, with no cache history.
fn fresh(mesh: Mesh, res: u32, layers: &[Layer]) -> (Engine, Document) {
    let mut engine = engine_on(mesh, res);
    let mut doc = Document::default();
    for l in layers {
        engine.add_layer(l);
        doc.layers.push(l.clone());
    }
    (engine, doc)
}

fn material(engine: &mut Engine, doc: &Document) -> (Vec<f16>, Vec<f16>) {
    engine.composite(doc);
    engine.read_material()
}

fn max_diff(a: &(Vec<f16>, Vec<f16>), b: &(Vec<f16>, Vec<f16>)) -> f32 {
    let d = |x: &[f16], y: &[f16]| x.iter().zip(y).map(|(p, q)| (p.to_f32() - q.to_f32()).abs()).fold(0.0f32, f32::max);
    d(&a.0, &b.0).max(d(&a.1, &b.1))
}

fn assert_matches(cached: &(Vec<f16>, Vec<f16>), fresh: &(Vec<f16>, Vec<f16>), what: &str) {
    let d = max_diff(cached, fresh);
    assert!(d <= 1e-4, "{what}: cached composite differs from a fresh engine by {d}");
}

#[test]
fn group_cache_follows_generator_params() {
    if !available() {
        return;
    }
    let mut engine = engine_on(torus(), RES);
    let mut doc = Document::default();
    let l = gradient(&mut doc, [0.0, 1.0, 0.0], 0.0);
    engine.add_layer(&l);
    doc.layers.push(l);
    let before = material(&mut engine, &doc);

    // Same layer, changed world-space parameters: the next composite must use them.
    doc.layers[0].world.axis = [1.0, 0.0, 0.0];
    doc.layers[0].world.axis_offset = 0.3;
    let after = material(&mut engine, &doc);
    let (mut f, fdoc) = fresh(torus(), RES, &doc.layers);
    let expected = material(&mut f, &fdoc);
    assert_matches(&after, &expected, "changed generator params");
    assert!(max_diff(&before, &after) > 0.01, "the parameter change had no visible effect");
}

#[test]
fn group_cache_survives_remove_and_readd_with_same_id() {
    if !available() {
        return;
    }
    let mut engine = engine_on(torus(), RES);
    let mut doc = Document::default();
    let l = gradient(&mut doc, [0.0, 1.0, 0.0], 0.0);
    let id = l.id;
    engine.add_layer(&l);
    doc.layers.push(l);
    material(&mut engine, &doc);

    // Remove, then re-add under the same id with different generator parameters.
    engine.remove_layer(id);
    doc.layers.clear();
    let mut again = doc.new_layer(LayerKind::Fill);
    again.id = id;
    again.generator.mode = MaskGenerator::WorldGradient;
    again.world.axis = [0.0, 0.0, 1.0];
    again.world.axis_offset = -0.2;
    again.fill = Material { color: [0.8, 0.2, 0.1], roughness: 0.5, metallic: 0.0, height: 0.5, enabled: [true; 4], ..Default::default() };
    engine.add_layer(&again);
    doc.layers.push(again.clone());
    let got = material(&mut engine, &doc);

    let (mut f, fdoc) = fresh(torus(), RES, &[again]);
    let expected = material(&mut f, &fdoc);
    assert_matches(&got, &expected, "re-added layer with the same id");
}

#[test]
fn group_cache_survives_set_resolution() {
    if !available() {
        return;
    }
    let mut engine = engine_on(torus(), RES);
    let mut doc = Document::default();
    let mut layers = vec![gradient(&mut doc, [0.0, 1.0, 0.0], 0.0)];
    layers.push(noise(&mut doc));
    for l in &layers {
        engine.add_layer(l);
        doc.layers.push(l.clone());
    }
    material(&mut engine, &doc);

    engine.set_resolution(128);
    assert!(engine.composite_dirty, "set_resolution must leave the composite dirty");
    let got = material(&mut engine, &doc);

    let (mut f, fdoc) = fresh(torus(), 128, &layers);
    let expected = material(&mut f, &fdoc);
    assert_matches(&got, &expected, "after set_resolution");
}

#[test]
fn group_cache_survives_set_mesh() {
    if !available() {
        return;
    }
    let mut engine = engine_on(torus(), RES);
    let mut doc = Document::default();
    let l = noise(&mut doc);
    engine.add_layer(&l);
    doc.layers.push(l.clone());
    let on_torus = material(&mut engine, &doc);

    // The noise is in object space, so the new mesh must show up.
    engine.set_mesh(Mesh::sphere(32, 16));
    let on_sphere = material(&mut engine, &doc);
    let (mut f, fdoc) = fresh(Mesh::sphere(32, 16), RES, &[l]);
    let expected = material(&mut f, &fdoc);
    assert_matches(&on_sphere, &expected, "after set_mesh");
    assert!(max_diff(&on_torus, &on_sphere) > 0.01, "the mesh change had no visible effect");
}
