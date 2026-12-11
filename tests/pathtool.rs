//! The Path tool: Catmull-Rom curves, even sampling, closed loops, taper, and painting a path
//! as one undo step in 3D and in the UV view.

use std::path::Path;
use texforge::alpha::Rng;
use texforge::camera::OrbitCamera;
use texforge::document::*;
use texforge::engine::{Engine, UvView, ViewSettings};
use texforge::mesh::Mesh;
use texforge::path_curve::*;
use texforge::symmetry_overlay;

fn dist(a: [f32; 3], b: [f32; 3]) -> f32 {
    (0..3).map(|c| (a[c] - b[c]).powi(2)).sum::<f32>().sqrt()
}

#[test]
fn catmull_rom_passes_through_the_control_points() {
    let pts = [[0.0, 0.0, 0.0], [1.0, 2.0, 0.0], [3.0, 1.0, 1.0], [4.0, -1.0, 2.0]];
    for closed in [false, true] {
        let n = segment_count(pts.len(), closed);
        for seg in 0..n {
            let start = catmull_rom(&pts, closed, seg, 0.0);
            assert!(dist(start, pts[seg]) < 1e-5, "segment {seg} (closed {closed}) starts at {start:?}");
        }
    }
    // The open curve ends on the last control point.
    let end = catmull_rom(&pts, false, 2, 1.0);
    assert!(dist(end, pts[3]) < 1e-5);
    // The dense polyline of an open curve ends exactly on the last point.
    let d = dense(&pts, false, 16);
    assert!(dist(*d.last().unwrap(), pts[3]) < 1e-5);
    assert!(dist(d[0], pts[0]) < 1e-5);
    assert!(dist(d[16], pts[1]) < 1e-4, "the curve passes through the second point");
}

#[test]
fn resample_gives_even_spacing() {
    // A gently bent curve, so chords are close to arcs.
    let pts: Vec<[f32; 2]> = (0..6).map(|i| [i as f32 * 20.0, (i as f32 * 0.7).sin() * 15.0]).collect();
    let poly = dense(&pts, false, 64);
    let total = length(&poly);
    for spacing in [2.5f32, 4.0, 9.0] {
        let samples = resample(&poly, spacing);
        assert!(samples.len() as f32 >= total / spacing - 1.0);
        for w in samples.windows(2) {
            let gap = (w[1].s - w[0].s).abs();
            assert!((gap - spacing).abs() <= spacing * 0.1, "arc gap {gap} for spacing {spacing}");
            let chord = ((w[1].pos[0] - w[0].pos[0]).powi(2) + (w[1].pos[1] - w[0].pos[1]).powi(2)).sqrt();
            assert!((chord - spacing).abs() <= spacing * 0.1, "chord {chord} for spacing {spacing}");
        }
        // Directions are unit length and follow the curve.
        for s in &samples {
            let l = (s.dir[0] * s.dir[0] + s.dir[1] * s.dir[1]).sqrt();
            assert!((l - 1.0).abs() < 1e-4);
        }
    }
}

#[test]
fn closed_path_wraps_back_to_its_start() {
    let pts = [[0.0, 0.0], [10.0, 0.0], [10.0, 10.0], [0.0, 10.0]];
    // The last segment of a closed loop ends on the first control point.
    let back = catmull_rom(&pts, true, 3, 1.0);
    assert!((back[0] - pts[0][0]).abs() < 1e-5 && (back[1] - pts[0][1]).abs() < 1e-5);
    // Open and closed curves through the same points differ: the loop has four segments.
    assert_eq!(segment_count(4, true), 4);
    assert_eq!(segment_count(4, false), 3);
    assert_eq!(segment_count(1, true), 0);
    let loop_len = length(&dense(&pts, true, 32));
    let open_len = length(&dense(&pts, false, 32));
    assert!(loop_len > open_len + 5.0, "loop {loop_len} vs open {open_len}");
}

#[test]
fn taper_ramps_both_ends() {
    let (total, ramp) = (100.0, 20.0);
    assert!(taper_scale(0.0, total, ramp) < 0.1);
    assert!(taper_scale(total, total, ramp) < 0.1);
    assert!((taper_scale(50.0, total, ramp) - 1.0).abs() < 1e-6);
    let mut prev = 0.0;
    for s in 0..=10 {
        let v = taper_scale(s as f32 * 2.0, total, ramp);
        assert!(v + 1e-6 >= prev, "monotonic up to the middle: {v} after {prev}");
        prev = v;
    }
    assert_eq!(taper_scale(3.0, total, 0.0), 1.0, "no taper when the ramp is zero");
}

#[test]
fn visible_runs_split_at_hidden_points() {
    let p = |x: f32| Some([x, 0.0]);
    let runs = visible_runs(&[p(0.0), p(1.0), None, p(5.0), p(6.0), p(7.0), None, p(9.0)]);
    assert_eq!(runs.len(), 2, "a lone visible point makes no run");
    assert_eq!(runs[0].len(), 2);
    assert_eq!(runs[1].len(), 3);
}

#[test]
fn dabs_follow_the_brush_spacing_and_direction() {
    let brush = Brush { radius: 10.0, size_jitter: 0.0, scatter: 0.0, angle_jitter: 0.0, flow_jitter: 0.0, spacing: 0.25, ..Brush::default() };
    let run = vec![[0.0f32, 0.0], [200.0, 0.0]];
    let dabs = dabs_for_runs(&[run], 10.0, &brush, 0.0, &mut Rng(3));
    // Spacing is radius * 0.25 = 2.5 px: 200 px gives about 81 dabs.
    assert!((dabs.len() as i32 - 81).abs() <= 1, "{} dabs", dabs.len());
    for w in dabs.windows(2) {
        let gap = ((w[1].x - w[0].x).powi(2) + (w[1].y - w[0].y).powi(2)).sqrt();
        assert!((gap - 2.5).abs() < 0.25, "gap {gap}");
        assert!(w[0].angle.abs() < 1e-5, "no follow-stroke: angle stays 0");
    }
    // With follow-stroke on, a run along +Y turns the alpha by 90 degrees.
    let follow = Brush { follow_stroke: true, ..brush };
    let up = dabs_for_runs(&[vec![[0.0f32, 0.0], [0.0, 50.0]]], 10.0, &follow, 0.0, &mut Rng(3));
    assert!(up.iter().all(|d| (d.angle - std::f32::consts::FRAC_PI_2).abs() < 1e-3), "follow angle");
}

#[test]
fn taper_makes_the_dabs_smaller_at_the_ends() {
    let brush = Brush { radius: 10.0, size_jitter: 0.0, spacing: 0.25, ..Brush::default() };
    let run = vec![[0.0f32, 0.0], [300.0, 0.0]];
    let dabs = dabs_for_runs(&[run], 10.0, &brush, 0.3, &mut Rng(1));
    let first = dabs.first().unwrap().radius;
    let mid = dabs[dabs.len() / 2].radius;
    let last = dabs.last().unwrap().radius;
    assert!(first < mid * 0.5 && last < mid * 0.5, "first {first}, mid {mid}, last {last}");
    assert!((mid - 10.0).abs() < 1e-3);
}

// ---------------------------------------------------------------------------------------------
// GPU

const VIEW: u32 = 256;

fn setup() -> Option<(Engine, Document, LayerId)> {
    let Ok((device, queue, _)) = texforge::headless_device() else {
        eprintln!("no GPU adapter, skipping");
        return None;
    };
    let mesh = Mesh::load(Path::new("tests/fixtures/torus.obj")).unwrap();
    let mut engine = Engine::new(device, queue, mesh, 256);
    let mut doc = Document::default();
    let layer = doc.new_layer(LayerKind::Paint);
    let id = layer.id;
    engine.add_layer(&layer);
    doc.layers.push(layer);
    doc.selected = Some(id);
    engine.composite(&doc);
    Some((engine, doc, id))
}

fn painted(engine: &Engine, id: LayerId) -> Vec<usize> {
    engine.read_layer(id).unwrap().a.chunks(4).enumerate().filter(|(_, c)| c[3] > 0).map(|(i, _)| i).collect()
}

#[test]
fn path_paints_one_undoable_stroke_along_the_model() {
    let Some((mut engine, mut doc, id)) = setup() else { return };
    let cam = OrbitCamera { yaw: 0.0, pitch: 0.6, ..OrbitCamera::default() };
    engine.render_viewport(&cam, VIEW, VIEW, &ViewSettings::default());
    let size = [VIEW as f32, VIEW as f32];
    let vp = cam.view_proj(1.0);

    // Three control points: surface hits along a row across the torus.
    // Scan a pixel row across the torus and keep the first, middle and last surface hits.
    let hits: Vec<[f32; 3]> = (0..VIEW)
        .step_by(2)
        .filter_map(|x| {
            let (o, d) = cam.ray(x as f32, 128.0, size[0], size[1]);
            engine.mesh.raycast(o, d).map(|h| h.pos)
        })
        .collect();
    assert!(hits.len() >= 3, "the torus fixture is under the row of pixels ({} hits)", hits.len());
    let pts = vec![hits[0], hits[hits.len() / 2], hits[hits.len() - 1]];
    let curve = dense(&pts, false, 24);
    let screen: Vec<Option<[f32; 2]>> = curve.iter().map(|p| symmetry_overlay::project(vp, *p, size)).collect();
    let runs = visible_runs(&screen);
    assert!(!runs.is_empty());
    let brush = Brush { radius: 6.0, hardness: 1.0, flow: 1.0, size_jitter: 0.0, flow_jitter: 0.0, ..Brush::default() };
    let dabs = dabs_for_runs(&runs, brush.radius, &brush, 0.0, &mut Rng(5));
    assert!(dabs.len() > 10);

    let undo_before = engine.undo_len().0;
    assert!(engine.begin_stroke_named(id, PaintTarget::Content, "Path"));
    engine.stroke_dabs(&dabs, &brush, Tool::Paint);
    engine.end_stroke();
    assert_eq!(engine.undo_len().0, undo_before + 1, "the whole path is one undo step");
    let after = painted(&engine, id);
    println!("path painted {} texels with {} dabs", after.len(), dabs.len());
    assert!(!after.is_empty(), "the path painted something");
    assert!(after.len() < 256 * 256 / 4, "only a thin band changed ({} texels)", after.len());

    // One undo reverts the whole path.
    assert!(engine.undo(&mut doc));
    assert!(painted(&engine, id).is_empty(), "one undo clears the whole path");
}

#[test]
fn path_paints_in_uv_space() {
    let Some((mut engine, _doc, id)) = setup() else { return };
    let res = 256u32;
    let view = UvView::fit(res, res);
    let pts = [[0.2f32, 0.5], [0.5, 0.3], [0.8, 0.5]];
    let curve = dense(&pts, false, 24);
    let runs = vec![curve.iter().map(|u| view.uv_to_px(*u)).collect::<Vec<[f32; 2]>>()];
    let brush = Brush { radius: 6.0, hardness: 1.0, flow: 1.0, size_jitter: 0.0, flow_jitter: 0.0, ..Brush::default() };
    let dabs = dabs_for_runs(&runs, brush.radius * view.texel_px(res), &brush, 0.0, &mut Rng(9));
    assert!(engine.begin_stroke_uv(id, PaintTarget::Content, &view), "2D stroke starts");
    engine.stroke_dabs(&dabs, &brush, Tool::Paint);
    engine.end_stroke();
    let px = painted(&engine, id);
    assert!(!px.is_empty(), "the UV path painted something");
    // The curve passes through (0.5, 0.3): the texel there is painted, the far corner is not.
    let at = |u: f32, v: f32| (v * res as f32) as usize * res as usize + (u * res as f32) as usize;
    assert!(px.contains(&at(0.5, 0.3)), "control point texel painted");
    assert!(!px.contains(&at(0.02, 0.02)), "far corner untouched");
    println!("UV path painted {} texels", px.len());
}
