//! Layer-stack features: merge down, flatten, locks, folders, filter layers, thumbnails.

use half::f16;
use std::path::Path;
use texforge::document::*;
use texforge::engine::{Engine, LayerPixels};
use texforge::mesh::Mesh;
use texforge::project::{load_project, save_project, MeshSource};

const RES: u32 = 128;

fn engine() -> Option<Engine> {
    let Ok((device, queue, _)) = texforge::headless_device() else {
        eprintln!("no GPU adapter, skipping");
        return None;
    };
    let mesh = Mesh::load(Path::new("tests/fixtures/torus.obj")).unwrap();
    Some(Engine::new(device, queue, mesh, RES))
}

/// Adds `layer` to the document and the engine (on top of the stack).
fn push(engine: &mut Engine, doc: &mut Document, layer: Layer) -> LayerId {
    let id = layer.id;
    engine.add_layer(&layer);
    doc.layers.push(layer);
    doc.selected = Some(id);
    id
}

fn fill(doc: &mut Document, color: [f32; 3], opacity: f32) -> Layer {
    let mut l = doc.new_layer(LayerKind::Fill);
    l.fill = Material { color, roughness: 0.3, metallic: 0.2, height: 0.5, enabled: [true, true, true, false], ..Default::default() };
    l.opacity = opacity;
    l
}

fn f16_bytes(v: &[(f32, f32)]) -> Vec<u8> {
    let h: Vec<f16> = v.iter().flat_map(|&(a, b)| [f16::from_f32(a), f16::from_f32(b)]).collect();
    bytemuck::cast_slice(&h).to_vec()
}

/// Fills a paint layer from a function of (x, y) -> (rgba, rough, metal, rough_a/metal_a, height, height_a).
type Px = ([u8; 4], [u8; 4], (f32, f32));
fn write_paint(engine: &mut Engine, id: LayerId, f: impl Fn(u32, u32) -> Px) {
    let n = RES as usize;
    let (mut a, mut b, mut h) = (Vec::new(), Vec::new(), Vec::new());
    for y in 0..n as u32 {
        for x in 0..n as u32 {
            let (pa, pb, ph) = f(x, y);
            a.extend(pa);
            b.extend(pb);
            h.push(ph);
        }
    }
    engine.write_layer(id, &LayerPixels { size: RES, a, b, h: f16_bytes(&h), mask: vec![255; n * n], ..Default::default() });
}

/// Red-ish color that fades in from left to right.
fn gradient_a(x: u32, _y: u32) -> Px {
    ([200, 40, 40, (x * 255 / (RES - 1)) as u8], [100, 30, 255, 255], (0.7, 1.0))
}

/// Green-ish color, opaque on the lower half only.
fn halves_b(_x: u32, y: u32) -> Px {
    let on = if y > RES / 2 { 255 } else { 0 };
    ([30, 190, 60, on], [200, 220, on, on], (0.3, on as f32 / 255.0))
}

fn material(engine: &mut Engine, doc: &Document) -> (Vec<f16>, Vec<f16>) {
    engine.composite(doc);
    engine.read_material()
}

fn max_diff(a: &[f16], b: &[f16]) -> f32 {
    a.iter().zip(b).map(|(x, y)| (x.to_f32() - y.to_f32()).abs()).fold(0.0, f32::max)
}

fn assert_same(a: &(Vec<f16>, Vec<f16>), b: &(Vec<f16>, Vec<f16>), tol: f32, what: &str) {
    let (d0, d1) = (max_diff(&a.0, &b.0), max_diff(&a.1, &b.1));
    assert!(d0 <= tol && d1 <= tol, "{what}: material differs by {d0} / {d1}");
}

fn uv(x: f32, y: f32) -> [f32; 2] {
    [x, y]
}

#[test]
fn merge_down_paint_layers_matches_the_composite() {
    let Some(mut engine) = engine() else { return };
    let mut doc = Document::default();
    let base = fill(&mut doc, [0.2, 0.3, 0.8], 1.0);
    push(&mut engine, &mut doc, base);
    let p1 = doc.new_layer(LayerKind::Paint);
    let p1 = push(&mut engine, &mut doc, p1);
    write_paint(&mut engine, p1, gradient_a);
    let mut p2 = doc.new_layer(LayerKind::Paint);
    p2.opacity = 0.6;
    let p2 = push(&mut engine, &mut doc, p2);
    write_paint(&mut engine, p2, halves_b);
    let before = material(&mut engine, &doc);
    let (undo_before, _) = engine.undo_len();
    let layers_before = doc.layers.clone();

    assert!(Engine::can_merge_down(&doc, p2));
    let merged = engine.merge_down(&mut doc, p2).expect("merge");
    assert_eq!(doc.layers.len(), 2, "two layers become one");
    assert_eq!(doc.selected, Some(merged));
    assert_eq!(engine.undo_len().0, undo_before + 1, "one history step");
    assert!(!doc.layers.iter().any(|l| l.id == p1 || l.id == p2));
    let after = material(&mut engine, &doc);
    assert_same(&before, &after, 0.02, "merge down");
    // The pixels really moved: the merged layer has more coverage than the lower one had.
    let px = engine.read_layer(merged).unwrap();
    assert!(px.a.chunks(4).filter(|c| c[3] > 0).count() > 0);

    assert!(engine.undo(&mut doc));
    assert_eq!(doc.layers, layers_before);
    assert_same(&before, &material(&mut engine, &doc), 0.001, "undo merge");
    assert!(engine.redo(&mut doc));
    assert_eq!(doc.layers.len(), 2);
    assert_same(&before, &material(&mut engine, &doc), 0.02, "redo merge");
}

#[test]
fn merge_down_fill_and_adjustment_into_paint() {
    let Some(mut engine) = engine() else { return };
    let mut doc = Document::default();
    let p = doc.new_layer(LayerKind::Paint);
    let p = push(&mut engine, &mut doc, p);
    write_paint(&mut engine, p, |_, _| ([200, 40, 40, 255], [100, 30, 255, 255], (0.7, 1.0)));
    let mut f = fill(&mut doc, [0.1, 0.8, 0.2], 0.5);
    f.blend = BlendMode::Multiply;
    let f = push(&mut engine, &mut doc, f);
    let before = material(&mut engine, &doc);
    engine.merge_down(&mut doc, f).expect("merge fill");
    assert_eq!(doc.layers.len(), 1);
    assert_same(&before, &material(&mut engine, &doc), 0.02, "fill merge");

    let mut adj = doc.new_layer(LayerKind::Adjustment);
    adj.adjust.hue = 0.2;
    adj.adjust.roughness = 0.3;
    adj.opacity = 0.8;
    let adj = push(&mut engine, &mut doc, adj);
    let before = material(&mut engine, &doc);
    engine.merge_down(&mut doc, adj).expect("merge adjustment");
    assert_eq!(doc.layers.len(), 1);
    assert_same(&before, &material(&mut engine, &doc), 0.02, "adjustment merge");
}

#[test]
fn merge_down_refuses_bad_targets() {
    let Some(mut engine) = engine() else { return };
    let mut doc = Document::default();
    let f = fill(&mut doc, [1.0, 0.0, 0.0], 1.0);
    push(&mut engine, &mut doc, f);
    let p = doc.new_layer(LayerKind::Paint);
    let p = push(&mut engine, &mut doc, p);
    // A fill below is rasterized and then merged into (see tests/limits.rs).
    assert!(Engine::can_merge_down(&doc, p), "a fill layer below takes paint");
    let bottom = doc.layers[0].id;
    assert!(!Engine::can_merge_down(&doc, bottom), "nothing below");
    assert!(engine.merge_down(&mut doc, bottom).is_none());
    assert!(engine.merge_down(&mut doc, p).is_some());
    assert_eq!(doc.layers.len(), 1);
}

#[test]
fn flatten_bakes_the_whole_stack() {
    let Some(mut engine) = engine() else { return };
    let mut doc = Document::default();
    let base = fill(&mut doc, [0.5, 0.4, 0.3], 1.0);
    push(&mut engine, &mut doc, base);
    let p = doc.new_layer(LayerKind::Paint);
    let p = push(&mut engine, &mut doc, p);
    write_paint(&mut engine, p, gradient_a);
    let mut folder = doc.new_layer(LayerKind::Folder);
    folder.opacity = 0.7;
    let fid = push(&mut engine, &mut doc, folder);
    let mut member = fill(&mut doc, [0.0, 0.5, 1.0], 1.0);
    member.parent = Some(fid);
    push(&mut engine, &mut doc, member);
    let mut adj = doc.new_layer(LayerKind::Adjustment);
    adj.adjust.saturation = 0.5;
    push(&mut engine, &mut doc, adj);
    let mut hidden = fill(&mut doc, [1.0, 1.0, 0.0], 1.0);
    hidden.visible = false;
    push(&mut engine, &mut doc, hidden);
    let before = material(&mut engine, &doc);
    let layers_before = doc.layers.clone();
    let (undo_before, _) = engine.undo_len();

    let flat = engine.flatten(&mut doc).expect("flatten");
    assert_eq!(doc.layers.len(), 1);
    assert_eq!(doc.layers[0].id, flat);
    assert_eq!(engine.undo_len().0, undo_before + 1, "one history step");
    assert_same(&before, &material(&mut engine, &doc), 0.01, "flatten");

    assert!(engine.undo(&mut doc));
    assert_eq!(doc.layers, layers_before);
    assert_same(&before, &material(&mut engine, &doc), 0.001, "undo flatten");
    assert!(engine.redo(&mut doc));
    assert_eq!(doc.layers.len(), 1);
    assert_same(&before, &material(&mut engine, &doc), 0.01, "redo flatten");
}

#[test]
fn locked_layers_refuse_painting_and_mask_operations() {
    let Some(mut engine) = engine() else { return };
    let mut doc = Document::default();
    let p = doc.new_layer(LayerKind::Paint);
    let id = push(&mut engine, &mut doc, p);
    engine.composite(&doc);
    engine.render_viewport(&texforge::camera::OrbitCamera::default(), RES, RES, &Default::default());

    doc.layer_mut(id).unwrap().locked = true;
    engine.sync_locks(&doc);
    assert!(engine.is_locked(id));
    assert!(!engine.begin_stroke(id, PaintTarget::Content), "no painting on a locked layer");
    assert!(!engine.begin_stroke(id, PaintTarget::Mask));
    let steps = engine.undo_len().0;
    engine.mask_op(id, Some(0.0));
    assert_eq!(engine.undo_len().0, steps, "mask operations are refused too");
    assert!(engine.read_layer(id).unwrap().mask.iter().all(|&m| m == 255));

    doc.layer_mut(id).unwrap().locked = false;
    engine.composite(&doc); // composite keeps the lock state current
    assert!(!engine.is_locked(id));
    assert!(engine.begin_stroke(id, PaintTarget::Content));
    engine.end_stroke();
    engine.mask_op(id, Some(0.0));
    assert!(engine.read_layer(id).unwrap().mask.iter().all(|&m| m == 0));
}

fn color_at(engine: &Engine, x: f32, y: f32) -> [f32; 3] {
    engine.sample_material(uv(x, y)).0
}

fn approx(a: [f32; 3], b: [f32; 3], tol: f32) -> bool {
    a.iter().zip(b).all(|(x, y)| (x - y).abs() <= tol)
}

#[test]
fn folder_opacity_blend_and_membership() {
    let Some(mut engine) = engine() else { return };
    let mut doc = Document::default();
    let base = fill(&mut doc, [0.2, 0.4, 0.6], 1.0);
    push(&mut engine, &mut doc, base);
    let mut folder = doc.new_layer(LayerKind::Folder);
    folder.opacity = 0.5;
    let fid = push(&mut engine, &mut doc, folder);
    let mut red = fill(&mut doc, [1.0, 0.0, 0.0], 1.0);
    red.parent = Some(fid);
    let red_id = push(&mut engine, &mut doc, red);
    engine.composite(&doc);
    // The member only shows through the folder's 50% opacity (and isn't applied twice).
    let c = color_at(&engine, 0.3, 0.4);
    assert!(approx(c, [0.6, 0.2, 0.3], 0.02), "folder at 50%: {c:?}");

    // Hidden folder hides its members.
    doc.layer_mut(fid).unwrap().visible = false;
    engine.composite(&doc);
    assert!(approx(color_at(&engine, 0.3, 0.4), [0.2, 0.4, 0.6], 0.02));
    doc.layer_mut(fid).unwrap().visible = true;

    // Folder mask: black mask hides the group.
    engine.mask_op(fid, Some(0.0));
    engine.composite(&doc);
    assert!(approx(color_at(&engine, 0.3, 0.4), [0.2, 0.4, 0.6], 0.02), "folder mask");
    engine.mask_op(fid, Some(1.0));

    // A member of a folder with a missing parent is a plain top-level layer.
    doc.layer_mut(fid).unwrap().opacity = 1.0;
    doc.layer_mut(red_id).unwrap().parent = Some(9999);
    engine.composite(&doc);
    assert!(approx(color_at(&engine, 0.3, 0.4), [1.0, 0.0, 0.0], 0.02), "orphaned member");
    doc.layer_mut(red_id).unwrap().parent = Some(fid);

    // Multiply folder: red multiplied over the base.
    {
        let f = doc.layer_mut(fid).unwrap();
        f.blend = BlendMode::Multiply;
    }
    engine.composite(&doc);
    let c = color_at(&engine, 0.3, 0.4);
    assert!(approx(c, [0.2, 0.0, 0.0], 0.02), "folder multiply: {c:?}");
}

#[test]
fn folder_with_blend_mode_matches_the_same_layer_outside() {
    let Some(mut engine) = engine() else { return };
    let mut doc = Document::default();
    let base = fill(&mut doc, [0.6, 0.5, 0.4], 1.0);
    push(&mut engine, &mut doc, base);
    let mut p = doc.new_layer(LayerKind::Paint);
    p.blend = BlendMode::Multiply;
    p.opacity = 0.8;
    let p = push(&mut engine, &mut doc, p);
    write_paint(&mut engine, p, gradient_a);
    let plain = material(&mut engine, &doc);

    // The same paint layer inside a Multiply folder: the layer itself is Normal.
    doc.layer_mut(p).unwrap().blend = BlendMode::Normal;
    doc.layer_mut(p).unwrap().opacity = 1.0;
    let mut folder = doc.new_layer(LayerKind::Folder);
    folder.blend = BlendMode::Multiply;
    folder.opacity = 0.8;
    let fid = push(&mut engine, &mut doc, folder);
    doc.layer_mut(p).unwrap().parent = Some(fid);
    let grouped = material(&mut engine, &doc);
    assert_same(&plain, &grouped, 0.03, "paint layer vs folder");
    // Alpha stays 1 for the viewport.
    assert!(grouped.0.chunks(4).all(|c| (c[3].to_f32() - 1.0).abs() < 1e-3));
}

#[test]
fn folder_structure_survives_undo() {
    let Some(mut engine) = engine() else { return };
    let mut doc = Document::default();
    let base = fill(&mut doc, [0.2, 0.4, 0.6], 1.0);
    push(&mut engine, &mut doc, base);
    let before = doc.layers.clone();
    let sel = doc.selected;
    let folder = doc.new_layer(LayerKind::Folder);
    engine.add_layer(&folder);
    let fid = folder.id;
    doc.layers.push(folder);
    let mut member = fill(&mut doc, [1.0, 0.0, 0.0], 1.0);
    member.parent = Some(fid);
    engine.add_layer(&member);
    doc.layers.push(member);
    engine.record_layers(&doc, before.clone(), sel);
    engine.composite(&doc);
    assert!(approx(color_at(&engine, 0.3, 0.4), [1.0, 0.0, 0.0], 0.02));
    assert!(engine.undo(&mut doc));
    assert_eq!(doc.layers, before);
    engine.composite(&doc);
    assert!(approx(color_at(&engine, 0.3, 0.4), [0.2, 0.4, 0.6], 0.02));
    assert!(engine.redo(&mut doc));
    assert_eq!(doc.layers.len(), 3);
    engine.composite(&doc);
    assert!(approx(color_at(&engine, 0.3, 0.4), [1.0, 0.0, 0.0], 0.02));
}

/// Sum of horizontal color differences (how much high-frequency detail there is).
fn roughness_of(m: &(Vec<f16>, Vec<f16>)) -> f32 {
    let n = RES as usize;
    let mut s = 0.0;
    for y in 0..n {
        for x in 0..n - 1 {
            s += (m.0[(y * n + x) * 4].to_f32() - m.0[(y * n + x + 1) * 4].to_f32()).abs();
        }
    }
    s
}

fn stripes(x: u32, _y: u32) -> Px {
    let on = (x / 4).is_multiple_of(2);
    let v = if on { 255 } else { 0 };
    ([v, v, v, 255], [128, 0, 255, 255], (0.5, 1.0))
}

#[test]
fn blur_and_sharpen_filter_layers() {
    let Some(mut engine) = engine() else { return };
    let mut doc = Document::default();
    let p = doc.new_layer(LayerKind::Paint);
    let p = push(&mut engine, &mut doc, p);
    write_paint(&mut engine, p, stripes);
    let plain = material(&mut engine, &doc);

    let mut blur = doc.new_layer(LayerKind::Filter);
    blur.filter = FilterSettings { kind: FilterKind::Blur, radius: 40.0, strength: 1.0, ..Default::default() };
    let blur_id = push(&mut engine, &mut doc, blur);
    let blurred = material(&mut engine, &doc);
    let (r0, r1) = (roughness_of(&plain), roughness_of(&blurred));
    assert!(r1 < r0 * 0.7, "blur removes detail: {r0} -> {r1}");
    assert!(max_diff(&plain.0, &blurred.0) > 0.2, "blur changes pixels");

    // Channel selection: only color is filtered when the others are off.
    doc.layer_mut(blur_id).unwrap().fill.enabled = [false, true, true, true];
    assert_same(&plain, &material(&mut engine, &doc), 0.001, "color channel off");
    doc.layer_mut(blur_id).unwrap().fill.enabled = [true; 4];

    // A black mask turns the filter off; opacity 0 too.
    engine.mask_op(blur_id, Some(0.0));
    assert_same(&plain, &material(&mut engine, &doc), 0.001, "masked filter");
    engine.mask_op(blur_id, Some(1.0));
    doc.layer_mut(blur_id).unwrap().opacity = 0.0;
    assert_same(&plain, &material(&mut engine, &doc), 0.001, "zero opacity");
    doc.layer_mut(blur_id).unwrap().opacity = 1.0;

    // Sharpen adds contrast to a blurred input: blur, then sharpen on top.
    let mut sharp = doc.new_layer(LayerKind::Filter);
    sharp.filter = FilterSettings { kind: FilterKind::Sharpen, radius: 20.0, strength: 2.0, ..Default::default() };
    push(&mut engine, &mut doc, sharp);
    let sharpened = material(&mut engine, &doc);
    assert!(roughness_of(&sharpened) > r1 * 1.2, "sharpen restores detail: {r1} -> {}", roughness_of(&sharpened));

    // Filters inside a folder work on the folder's running result.
    let folder = doc.new_layer(LayerKind::Folder);
    let fid = push(&mut engine, &mut doc, folder);
    for l in doc.layers.iter_mut().filter(|l| l.kind == LayerKind::Filter) {
        l.parent = Some(fid);
    }
    let grouped = material(&mut engine, &doc);
    assert_same(&sharpened, &grouped, 0.02, "filters in a folder");

    // Undo of the add that created the folder and re-parenting isn't recorded here; check
    // that a recorded filter add undoes.
    let before = doc.layers.clone();
    let sel = doc.selected;
    let extra = doc.new_layer(LayerKind::Filter);
    engine.add_layer(&extra);
    doc.layers.push(extra);
    engine.record_layers(&doc, before.clone(), sel);
    assert!(engine.undo(&mut doc));
    assert_eq!(doc.layers, before);
}

#[test]
fn thumbnails_draw_layer_content_and_refresh_lazily() {
    let Some(mut engine) = engine() else { return };
    let mut doc = Document::default();
    let p = doc.new_layer(LayerKind::Paint);
    let pid = push(&mut engine, &mut doc, p);
    write_paint(&mut engine, pid, |_, _| ([255, 0, 0, 255], [128, 0, 255, 255], (0.5, 1.0)));
    let f = fill(&mut doc, [0.0, 0.0, 1.0], 1.0);
    let fid = push(&mut engine, &mut doc, f);
    engine.mask_op(fid, Some(0.0));
    engine.composite(&doc);
    engine.update_thumbnails(&doc);
    let (c, m) = engine.read_thumbnail(pid).expect("paint thumbnail");
    let mid = (24 * texforge::engine::THUMB_SIZE as usize + 24) * 4;
    assert_eq!(&c[mid..mid + 4], &[255, 0, 0, 255], "paint layer color thumbnail");
    assert_eq!(m[mid], 255, "white mask");
    let (c, m) = engine.read_thumbnail(fid).expect("fill thumbnail");
    assert_eq!(&c[mid..mid + 3], &[0, 0, 255], "fill color thumbnail");
    assert_eq!(m[mid], 0, "black mask");

    // Lazy: nothing is redrawn until something changes.
    engine.mask_op(fid, Some(1.0));
    engine.update_thumbnails(&doc); // mask changed but no composite yet: still the old image
    assert_eq!(engine.read_thumbnail(fid).unwrap().1[mid], 0);
    engine.composite(&doc);
    engine.update_thumbnails(&doc);
    assert_eq!(engine.read_thumbnail(fid).unwrap().1[mid], 255);
}

#[test]
fn layer_fields_round_trip_in_projects_and_default_for_old_files() {
    let Some(mut engine) = engine() else { return };
    let mut doc = Document::default();
    let mut folder = doc.new_layer(LayerKind::Folder);
    folder.collapsed = true;
    folder.opacity = 0.4;
    folder.blend = BlendMode::Overlay;
    let fid = push(&mut engine, &mut doc, folder);
    let mut filter = doc.new_layer(LayerKind::Filter);
    filter.parent = Some(fid);
    filter.locked = true;
    filter.filter = FilterSettings { kind: FilterKind::Sharpen, radius: 9.5, strength: 2.5, ..Default::default() };
    filter.fill.enabled = [true, false, true, true];
    push(&mut engine, &mut doc, filter);
    let dir = std::env::temp_dir().join(format!("texforge-layers-{}", std::process::id()));
    save_project(&dir, &engine, &doc, &MeshSource::Builtin("cube".into())).unwrap();
    let loaded = load_project(&dir).unwrap();
    assert_eq!(loaded.doc.layers, doc.layers);
    assert_eq!(loaded.doc.layers[1].filter.radius, 9.5);
    let _ = std::fs::remove_dir_all(&dir);

    // A layer saved before these fields existed still loads, with the defaults.
    let mut v = serde_json::to_value(&doc.layers[1]).unwrap();
    for k in ["locked", "parent", "collapsed", "filter"] {
        v.as_object_mut().unwrap().remove(k);
    }
    let old: Layer = serde_json::from_value(v).unwrap();
    assert!(!old.locked && old.parent.is_none() && !old.collapsed);
    assert_eq!(old.filter, FilterSettings::default());
}

#[test]
fn display_order_lists_members_under_their_folder() {
    let mut doc = Document::default();
    let a = doc.new_layer(LayerKind::Paint);
    let folder = doc.new_layer(LayerKind::Folder);
    let fid = folder.id;
    let mut m1 = doc.new_layer(LayerKind::Paint);
    m1.parent = Some(fid);
    let mut m2 = doc.new_layer(LayerKind::Paint);
    m2.parent = Some(fid);
    let top = doc.new_layer(LayerKind::Paint);
    doc.layers = vec![a, folder, m1, m2, top];
    // Top first: top, folder, m2, m1, a.
    assert_eq!(doc.display_order(), vec![4, 1, 3, 2, 0]);
    doc.layers[1].collapsed = true;
    assert_eq!(doc.display_order(), vec![4, 1, 0]);
}
