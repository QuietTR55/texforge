//! Headless performance benchmark. Prints one row per measurement; medians after warmup.
//!
//!     cargo run --release --bin texforge-bench
//!
//! Timings include GPU work: every measured call is followed by `device.poll(Wait)`.
//!
//! Machine: RTX 4070 (Vulkan), 12 cores. Other agents were building at the same time
//! (load average 20 to 30), so single-sample rows (project, mesh, set_resolution) and the
//! CPU-side rows are noisy: expect +-30% run to run. "before" is commit 0e77b61; "after"
//! is the final run of this batch. Medians of 3 to 10 samples unless the sample count is 1.
//! Phase timings of the 200k-triangle sphere (2048, after): Mesh::sphere generate + finalize
//! 61 ms (BVH 32 ms, topology 17 ms); OBJ parse is the rest of the mesh load.
//!
//! Layer mix at N layers: paint, fill (cavity/edges generator), adjustment, filter, and from
//! 10 layers a folder with two members. Composite is GPU-bound at 4096 (about 2.5 ms per
//! visible layer): the CPU submit time is 0.2 to 1.5 ms, the rest is the GPU.
//!
//! Composite prefix cache (`engine/compcache.rs`), stroke frame on the top layer, ms (cache
//! on / off): 2048×10 2.86 / 8.29, 2048×30 3.00 / 19.09, 4096×10 9.46 / 39.45,
//! 4096×30 9.01 / 97.75. With one layer there is nothing below to reuse (8.30 / 8.14).
//!
//! Results (ms):
//!
//! | res | layers | scenario | before (ms) | after (ms) |
//! |---|---|---|---|---|
//! | 2048 | 1 | stroke frame: dabs + composite + viewport | 2.41 | 2.63 |
//! | 2048 | 1 | composite only | 0.81 | 0.62 |
//! | 2048 | 1 | viewport 1920x1080, shadows+SSAO off | 0.31 | 0.36 |
//! | 2048 | 1 | viewport 1920x1080, shadows+SSAO on | 0.94 | 0.99 |
//! | 2048 | 1 | end_stroke (undo snapshot) | 1.63 | 2.21 |
//! | 2048 | 1 | undo one stroke (incl. composite) | 0.96 | 0.71 |
//! | 2048 | 1 | set_resolution 2048 -> 4096 | 976.98 | 430.68 |
//! | 2048 | 10 | stroke frame: dabs + composite + viewport | 7.13 | 6.85 |
//! | 2048 | 10 | composite only | 5.91 | 5.14 |
//! | 2048 | 10 | viewport 1920x1080, shadows+SSAO off | 0.37 | 0.30 |
//! | 2048 | 10 | viewport 1920x1080, shadows+SSAO on | 0.99 | 0.92 |
//! | 2048 | 10 | end_stroke (undo snapshot) | 1.72 | 1.66 |
//! | 2048 | 10 | undo one stroke (incl. composite) | 6.32 | 5.09 |
//! | 2048 | 10 | project save (10 layers, PNG) | 457.83 | 182.08 |
//! | 2048 | 10 | project load (10 layers, decode only) | 422.01 | 140.16 |
//! | 2048 | 10 | mesh load 200k tris (OBJ parse + finalize) | 202.91 | 123.28 |
//! | 2048 | 10 | set_mesh 200k tris (bake + ids + dilation) | 301.49 | 102.99 |
//! | 2048 | 10 | polygon fill (200k mesh, one step) | 1.25 | 0.96 |
//! | 2048 | 10 | set_resolution 2048 -> 4096 | 1148.12 | 444.69 |
//! | 2048 | 30 | stroke frame: dabs + composite + viewport | 22.62 | 15.79 |
//! | 2048 | 30 | composite only | 18.01 | 14.63 |
//! | 2048 | 30 | viewport 1920x1080, shadows+SSAO off | 0.29 | 0.22 |
//! | 2048 | 30 | viewport 1920x1080, shadows+SSAO on | 2.02 | 0.84 |
//! | 2048 | 30 | end_stroke (undo snapshot) | 0.14 | 1.93 |
//! | 2048 | 30 | undo one stroke (incl. composite) | 16.89 | 15.15 |
//! | 2048 | 30 | set_resolution 2048 -> 4096 | 1449.94 | 467.08 |
//! | 4096 | 1 | stroke frame: dabs + composite + viewport | 11.61 | 6.98 |
//! | 4096 | 1 | composite only | 3.07 | 2.10 |
//! | 4096 | 1 | viewport 1920x1080, shadows+SSAO off | 2.56 | 0.42 |
//! | 4096 | 1 | viewport 1920x1080, shadows+SSAO on | 2.23 | 1.09 |
//! | 4096 | 1 | end_stroke (undo snapshot) | 6.64 | 4.45 |
//! | 4096 | 1 | undo one stroke (incl. composite) | 4.16 | 2.24 |
//! | 4096 | 10 | stroke frame: dabs + composite + viewport | 29.92 | 31.58 |
//! | 4096 | 10 | composite only | 25.59 | 27.71 |
//! | 4096 | 10 | viewport 1920x1080, shadows+SSAO off | 0.47 | 0.37 |
//! | 4096 | 10 | viewport 1920x1080, shadows+SSAO on | 1.96 | 1.16 |
//! | 4096 | 10 | end_stroke (undo snapshot) | 4.76 | 5.00 |
//! | 4096 | 10 | undo one stroke (incl. composite) | 24.95 | 27.72 |
//! | 4096 | 30 | stroke frame: dabs + composite + viewport | 78.17 | 81.18 |
//! | 4096 | 30 | composite only | 70.58 | 77.87 |
//! | 4096 | 30 | viewport 1920x1080, shadows+SSAO off | 0.47 | 0.45 |
//! | 4096 | 30 | viewport 1920x1080, shadows+SSAO on | 1.20 | 1.09 |
//! | 4096 | 30 | end_stroke (undo snapshot) | 4.52 | 4.79 |
//! | 4096 | 30 | undo one stroke (incl. composite) | 70.04 | 77.20 |
//! | 2048 | 1 | composite only, CPU submit (no GPU wait) | 0.46 | 0.15 |
//! | 2048 | 10 | composite only, CPU submit (no GPU wait) | 0.84 | 0.42 |
//! | 2048 | 30 | composite only, CPU submit (no GPU wait) | 3.33 | 1.45 |
//! | 4096 | 1 | composite only, CPU submit (no GPU wait) | 0.59 | 0.34 |
//! | 4096 | 10 | composite only, CPU submit (no GPU wait) | 1.13 | 0.78 |
//! | 4096 | 30 | composite only, CPU submit (no GPU wait) | 1.94 | 1.54 |
//!
//! Composite CPU profile (`engine.rs` `composite`, 2048x30, in-process timers, ms per call):
//! before: item loop 3.24 (group-0 bind groups 1.22, generator group 1.00 incl. a fresh
//! buffer per layer), total 10.9. After reusing each layer's generator buffer (`LayerGpu::
//! gen_uniform`, written with `write_buffer`): item loop 1.11, generator group 0.64, total 5.6.
//! The submit (about 4 ms) is wgpu's own work and GPU back-pressure, not encoding. Machine load
//! from other builds makes these noisy. Composite-only rows, before / after (ms, medians):
//! 2048x10 wall 7.85 / 8.70, CPU submit 1.21 / 1.18; 2048x30 wall 23.82 / 23.90, CPU submit
//! 6.27 / 4.48. The `texforge-bench` run after this change skips 2048x30's set_resolution
//! to 4096 when GPU memory runs out (out of memory is reported as a skipped row, not a panic).
//!
//! GPU memory per layer (textures): paint 52 MiB at 2048, 208 MiB at 4096; mask-only
//! layers (fill, adjustment, filter, folder) 4 MiB / 16 MiB.

use std::path::{Path, PathBuf};
use std::time::Instant;
use texforge::camera::OrbitCamera;
use texforge::document::*;
use texforge::engine::{Dab, Engine, ViewSettings};
use texforge::mesh::Mesh;
use texforge::mesh_topology::FillMode;
use texforge::project::{load_project, save_project, MeshSource};
use texforge::wgpu;

const FRAME_W: u32 = 1920;
const FRAME_H: u32 = 1080;
/// Dabs per mouse-move batch.
const DABS_PER_FRAME: usize = 8;

/// Waits for all submitted GPU work.
fn sync(device: &wgpu::Device) {
    let _ = device.poll(wgpu::PollType::Wait { submission_index: None, timeout: None });
}

/// Runs `f` (which must include its own sync) and returns the wall time in ms.
fn ms(f: impl FnOnce()) -> f64 {
    let t = Instant::now();
    f();
    t.elapsed().as_secs_f64() * 1000.0
}

/// Runs `f` `warmup` times untimed, then `n` times; prints and returns the median in ms.
fn measure(rows: &mut Vec<String>, res: u32, layers: usize, name: &str, warmup: usize, n: usize, mut f: impl FnMut() -> f64) -> f64 {
    for _ in 0..warmup {
        f();
    }
    let mut v: Vec<f64> = (0..n).map(|_| f()).collect();
    v.sort_by(|a, b| a.total_cmp(b));
    let med = v[v.len() / 2];
    let line = format!("| {res} | {layers} | {name} | {med:.2} | {n} |");
    println!("{line}");
    rows.push(line);
    med
}

/// Document with `n` layers: paint, fill with generator, adjustment, filter, and (from 10
/// layers) a folder with two members. Layer 0 is paint so strokes can start.
fn build_doc(engine: &mut Engine, n: usize) -> Document {
    let mut doc = Document::default();
    let folder_at = (n >= 10).then_some(4usize);
    let mut layers = Vec::new();
    for i in 0..n {
        let kind = match i {
            _ if Some(i) == folder_at => LayerKind::Folder,
            _ => match i % 5 {
                0 | 4 => LayerKind::Paint,
                1 => LayerKind::Fill,
                2 => LayerKind::Adjustment,
                _ => LayerKind::Filter,
            },
        };
        let mut l = doc.new_layer(kind);
        if kind == LayerKind::Fill {
            l.generator.mode = if i % 2 == 0 { MaskGenerator::Cavity } else { MaskGenerator::Edges };
            l.fill = Material { color: [0.5, 0.3, 0.2], roughness: 0.4, metallic: 0.0, height: 0.5, enabled: [true; 4], ..Default::default() };
        }
        layers.push(l);
    }
    if let Some(f) = folder_at {
        let fid = layers[f].id;
        for i in [5usize, 6] {
            layers[i].parent = Some(fid);
        }
    }
    for l in layers {
        engine.add_layer(&l);
        doc.layers.push(l);
    }
    doc.selected = doc.layers.first().map(|l| l.id);
    doc
}

fn dabs_at(frame: usize) -> Vec<Dab> {
    let (x0, y0) = (FRAME_W as f32 * 0.5 - 200.0 + frame as f32 * 12.0, FRAME_H as f32 * 0.5);
    (0..DABS_PER_FRAME)
        .map(|k| Dab { x: x0 + k as f32 * 3.0, y: y0 + (k as f32 * 0.7).sin() * 4.0, radius: 24.0, strength: 0.6, angle: 0.0 })
        .collect()
}

/// Bytes of GPU memory one layer takes at `res` (textures only).
fn layer_bytes(kind: LayerKind, res: u64) -> u64 {
    let texel = res * res;
    match kind {
        // A RGBA8 (4) + B RGBA8 (4) + H RG16F (4) + mask R8 (1).
        LayerKind::Paint => texel * 13,
        // Mask only: the three content textures are 1x1.
        _ => texel,
    }
}

fn write_obj(m: &Mesh, path: &Path) -> anyhow::Result<()> {
    use std::fmt::Write;
    let mut s = String::with_capacity(m.vertices.len() * 60);
    for v in &m.vertices {
        let _ = writeln!(s, "v {} {} {}", v.pos[0], v.pos[1], v.pos[2]);
    }
    for v in &m.vertices {
        let _ = writeln!(s, "vt {} {}", v.uv[0], v.uv[1]);
    }
    for t in m.indices.as_chunks::<3>().0 {
        let (a, b, c) = (t[0] + 1, t[1] + 1, t[2] + 1);
        let _ = writeln!(s, "f {a}/{a} {b}/{b} {c}/{c}");
    }
    std::fs::write(path, s)?;
    Ok(())
}

fn main() -> anyhow::Result<()> {
    let (device, queue, gpu) = texforge::headless_device()?;
    println!("GPU: {gpu}");
    let cam = OrbitCamera::default();
    let base = ViewSettings { shadows: false, ssao: false, ..Default::default() };
    let full = ViewSettings { shadows: true, ssao: true, ..Default::default() };
    let brush = Brush::default();
    let mesh = || Mesh::sphere(320, 320);
    let mut rows = Vec::new();
    println!("| res | layers | scenario | median ms | samples |\n|---|---|---|---|---|");

    for &res in &[2048u32, 4096] {
        for &n in &[1usize, 10, 30] {
            // Errors (out of GPU memory, shared with other processes) are captured by an error
            // scope instead of panicking; a size that hits one is reported as skipped.
            // Validation errors follow an allocation that failed, so both are captured.
            let scope_val = device.push_error_scope(wgpu::ErrorFilter::Validation);
            let scope = device.push_error_scope(wgpu::ErrorFilter::OutOfMemory);
            let mut engine = Engine::new(device.clone(), queue.clone(), mesh(), res);
            let mut doc = build_doc(&mut engine, n);
            let paint = doc.layers[0].id;
            engine.render_viewport(&cam, FRAME_W, FRAME_H, &base);
            engine.composite(&doc);
            sync(&device);

            // One stroke frame: 8 dabs, composite, viewport render (no shadows/SSAO).
            assert!(engine.begin_stroke(paint, PaintTarget::Content));
            let mut frame = 0usize;
            measure(&mut rows, res, n, "stroke frame: dabs + composite + viewport", 3, 10, || {
                frame += 1;
                ms(|| {
                    engine.stroke_dabs(&dabs_at(frame), &brush, Tool::Paint);
                    engine.composite(&doc);
                    engine.render_viewport(&cam, FRAME_W, FRAME_H, &base);
                    sync(&device);
                })
            });
            engine.end_stroke();

            // Paint on the top layer: the composite prefix cache (`engine/compcache.rs`) reuses
            // everything below it, so this is the cheap case. Same frame as above.
            let top = doc.layers[n - 1].id;
            assert!(engine.begin_stroke(top, PaintTarget::Content));
            let mut frame = 0usize;
            measure(&mut rows, res, n, "stroke frame on top layer: dabs + composite + viewport", 3, 10, || {
                frame += 1;
                ms(|| {
                    engine.stroke_dabs(&dabs_at(frame), &brush, Tool::Paint);
                    engine.composite(&doc);
                    engine.render_viewport(&cam, FRAME_W, FRAME_H, &base);
                    sync(&device);
                })
            });
            engine.end_stroke();

            // The same with the prefix cache off, for comparison.
            engine.set_composite_cache(false);
            assert!(engine.begin_stroke(top, PaintTarget::Content));
            let mut frame = 0usize;
            measure(&mut rows, res, n, "stroke frame on top layer, prefix cache off", 3, 10, || {
                frame += 1;
                ms(|| {
                    engine.stroke_dabs(&dabs_at(frame), &brush, Tool::Paint);
                    engine.composite(&doc);
                    engine.render_viewport(&cam, FRAME_W, FRAME_H, &base);
                    sync(&device);
                })
            });
            engine.end_stroke();
            engine.set_composite_cache(true);

            measure(&mut rows, res, n, "composite only", 2, 10, || ms(|| {
                engine.composite(&doc);
                sync(&device);
            }));
            measure(&mut rows, res, n, "composite only, CPU submit (no GPU wait)", 2, 10, || {
                let t = ms(|| engine.composite(&doc));
                sync(&device);
                t
            });
            measure(&mut rows, res, n, "viewport 1920x1080, shadows+SSAO off", 2, 10, || ms(|| {
                engine.render_viewport(&cam, FRAME_W, FRAME_H, &base);
                sync(&device);
            }));
            measure(&mut rows, res, n, "viewport 1920x1080, shadows+SSAO on", 2, 10, || ms(|| {
                engine.render_viewport(&cam, FRAME_W, FRAME_H, &full);
                sync(&device);
            }));

            // Commit one stroke (undo snapshot), then undo it, redo it.
            measure(&mut rows, res, n, "end_stroke (undo snapshot)", 1, 5, || {
                assert!(engine.begin_stroke(paint, PaintTarget::Content));
                engine.stroke_dabs(&dabs_at(1), &brush, Tool::Paint);
                ms(|| {
                    engine.end_stroke();
                    sync(&device);
                })
            });
            measure(&mut rows, res, n, "undo one stroke (incl. composite)", 1, 5, || {
                let t = ms(|| {
                    engine.undo(&mut doc);
                    engine.composite(&doc);
                    sync(&device);
                });
                engine.redo(&mut doc);
                sync(&device);
                t
            });
            engine.composite(&doc);

            if n == 10 && res == 2048 {
                let dir: PathBuf = std::env::temp_dir().join("texforge-bench-proj");
                let _ = std::fs::remove_dir_all(&dir);
                measure(&mut rows, res, n, "project save (10 layers, PNG)", 0, 3, || ms(|| {
                    save_project(&dir, &engine, &doc, &MeshSource::Builtin("cube".into())).unwrap();
                }));
                measure(&mut rows, res, n, "project load (10 layers, decode only)", 0, 3, || ms(|| {
                    let _ = load_project(&dir).unwrap();
                }));
                let _ = std::fs::remove_dir_all(&dir);

                let obj = std::env::temp_dir().join("texforge-bench-sphere.obj");
                write_obj(&mesh(), &obj)?;
                measure(&mut rows, res, n, "mesh load 200k tris (OBJ parse + finalize)", 0, 3, || ms(|| {
                    let _ = Mesh::load(&obj).unwrap();
                }));
                // Phases of the 200k mesh build, on the same geometry.
                let geo = mesh();
                let t_gen = ms(|| {
                    let _ = Mesh::sphere(320, 320);
                });
                let t_bvh = ms(|| {
                    let _ = texforge::bvh::Bvh::build(&geo.vertices, &geo.indices);
                });
                let t_topo = ms(|| {
                    let _ = texforge::mesh_topology::Topology::build(&geo);
                });
                println!("| {res} | {n} | phase: Mesh::sphere (generate + finalize) | {t_gen:.2} | 1 |");
                println!("| {res} | {n} | phase: BVH build (in finalize) | {t_bvh:.2} | 1 |");
                println!("| {res} | {n} | phase: topology build (in finalize) | {t_topo:.2} | 1 |");
                let big = Mesh::load(&obj)?;
                let _ = std::fs::remove_file(&obj);
                measure(&mut rows, res, n, "set_mesh 200k tris (bake + ids + dilation)", 0, 3, || {
                    let m = big.clone();
                    ms(|| {
                        engine.set_mesh(m);
                        sync(&device);
                    })
                });
                let faces = big.fill_faces(FillMode::Polygon, 1000);
                measure(&mut rows, res, n, "polygon fill (200k mesh, one step)", 1, 3, || ms(|| {
                    assert!(engine.fill_faces(paint, PaintTarget::Content, &faces, &brush, false));
                    sync(&device);
                }));
                engine.set_mesh(mesh());
            }
            if res == 2048 {
                measure(&mut rows, res, n, "set_resolution 2048 -> 4096", 0, 1, || ms(|| {
                    engine.set_resolution(4096);
                    sync(&device);
                }));
            }
            drop(engine);
            sync(&device);
            let oom = pollster::block_on(scope.pop());
            let val = pollster::block_on(scope_val.pop());
            if let Some(err) = oom.or(val) {
                println!("| {res} | {n} | skipped: out of GPU memory ({err}) | - | 0 |");
            }
        }
    }

    println!("\nGPU memory estimate (textures only, per layer):");
    for (name, kind) in [("paint", LayerKind::Paint), ("fill/adjust/filter/folder", LayerKind::Fill)] {
        for res in [2048u64, 4096] {
            println!("  {name:<28} res {res}: {:>8.1} MiB", layer_bytes(kind, res) as f64 / (1024.0 * 1024.0));
        }
    }
    Ok(())
}
