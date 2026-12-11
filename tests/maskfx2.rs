//! Mask effects that respect UV islands and the live preview (`engine/maskfx.rs`).

use texforge::document::*;
use texforge::engine::maskfx::MaskFx;
use texforge::engine::Engine;
use texforge::mesh::{Mesh, Vertex};

const RES: u32 = 128;

/// Two quads with disjoint UV rectangles (two UV islands, side by side, a narrow gutter between).
/// Island A covers texels x 6..=60, island B x 67..=121, both y 13..=114.
fn two_islands() -> Mesh {
    let (mut v, mut i) = (Vec::new(), Vec::new());
    for (u0, u1) in [(0.05f32, 0.48f32), (0.52, 0.95)] {
        let base = v.len() as u32;
        for (p, uv) in [([u0, -1.0], [u0, 0.1]), ([u1, -1.0], [u1, 0.1]), ([u1, 1.0], [u1, 0.9]), ([u0, 1.0], [u0, 0.9])] {
            v.push(Vertex { pos: [p[0], p[1], 0.0], normal: [0.0, 0.0, 1.0], uv, ..Default::default() });
        }
        i.extend_from_slice(&[base, base + 1, base + 2, base, base + 2, base + 3]);
    }
    Mesh::new("two_islands", v, i)
}

fn engine() -> Option<Engine> {
    let Ok((device, queue, _)) = texforge::headless_device() else {
        eprintln!("no GPU adapter, skipping");
        return None;
    };
    Some(Engine::new(device, queue, two_islands(), RES))
}

fn add(engine: &mut Engine, doc: &mut Document) -> LayerId {
    let layer = doc.new_layer(LayerKind::Paint);
    let id = layer.id;
    engine.add_layer(&layer);
    doc.layers.push(layer);
    doc.selected = Some(id);
    id
}

/// Texel centre inside island A / island B (the quads' UV rectangles).
fn in_a(x: u32, y: u32) -> bool {
    (6..=60).contains(&x) && (13..=114).contains(&y)
}

fn in_b(x: u32, y: u32) -> bool {
    (67..=121).contains(&x) && (13..=114).contains(&y)
}

fn set_mask(engine: &mut Engine, id: LayerId, f: impl Fn(u32, u32) -> u8) {
    let mut px = engine.read_layer(id).expect("layer pixels");
    for y in 0..RES {
        for x in 0..RES {
            px.mask[(y * RES + x) as usize] = f(x, y);
        }
    }
    engine.write_layer(id, &px);
}

fn mask(engine: &Engine, id: LayerId) -> Vec<u8> {
    engine.read_layer(id).expect("layer pixels").mask
}

fn at(m: &[u8], x: u32, y: u32) -> u8 {
    m[(y * RES + x) as usize]
}

/// Island A holds a square at its right edge, island B a constant 200.
fn painted(x: u32, y: u32) -> u8 {
    if in_b(x, y) {
        200
    } else if in_a(x, y) && (52..=60).contains(&x) && (40..=60).contains(&y) {
        255
    } else {
        0
    }
}

/// Asserts every texel of island B is unchanged between `before` and `after`.
fn assert_island_b_unchanged(before: &[u8], after: &[u8], what: &str) {
    let mut n = 0;
    for y in 0..RES {
        for x in 0..RES {
            if in_b(x, y) {
                n += 1;
                assert_eq!(at(after, x, y), at(before, x, y), "{what}: island B texel ({x}, {y}) changed");
            }
        }
    }
    println!("{what}: {n} island B texels unchanged");
}

#[test]
fn blur_and_grow_do_not_bleed_into_the_other_island() {
    let Some(mut e) = engine() else { return };
    let mut doc = Document::default();
    let id = add(&mut e, &mut doc);

    // Grow by 8: the square reaches x 68 across the gutter, which must not touch island B.
    set_mask(&mut e, id, painted);
    let before = mask(&e, id);
    assert!(e.mask_grow(&doc, id, 8));
    let after = mask(&e, id);
    assert_island_b_unchanged(&before, &after, "grow 8");
    // Inside island A the grow works as before: the square spreads 8 texels to the left and
    // the gutter (not covered) stays empty.
    assert_eq!(at(&after, 44, 50), 255);
    assert_eq!(at(&after, 43, 50), 0);
    assert_eq!(at(&after, 61, 50), 0, "uncovered gutter texel must be left as it was");

    // Blur with a reach past the gutter.
    set_mask(&mut e, id, painted);
    let before = mask(&e, id);
    assert!(e.mask_blur(&doc, id, 10.0));
    let after = mask(&e, id);
    assert_island_b_unchanged(&before, &after, "blur 10");
    let edge = at(&after, 51, 50);
    assert!(edge > 0 && edge < 255, "blur should soften the island A edge, got {edge}");
    assert_eq!(at(&after, 61, 50), 0, "uncovered gutter texel must be left as it was");

    // Sharpen reads a 3x3 neighbourhood: island B stays put as well.
    set_mask(&mut e, id, painted);
    let before = mask(&e, id);
    assert!(e.mask_sharpen(&doc, id, 2.0));
    assert_island_b_unchanged(&before, &mask(&e, id), "sharpen 2");
}

#[test]
fn preview_shows_the_effect_without_touching_the_mask_or_history() {
    let Some(mut e) = engine() else { return };
    let mut doc = Document::default();
    let id = add(&mut e, &mut doc);
    let mut px = e.read_layer(id).expect("layer pixels");
    for c in px.a.as_chunks_mut::<4>().0 {
        *c = [255, 0, 0, 255];
    }
    e.write_layer(id, &px);
    set_mask(&mut e, id, |x, y| if in_a(x, y) && (52..=60).contains(&x) && (40..=60).contains(&y) { 255 } else { 0 });

    e.composite(&doc);
    let base = e.read_material();
    let stored = mask(&e, id);
    let (rev, undo) = (e.revision, e.undo_len());

    assert!(e.mask_preview(&doc, id, MaskFx::Grow { px: 8 }));
    assert_eq!(e.mask_preview_layer(), Some(id));
    e.composite(&doc);
    let shown = e.read_material();
    assert!(shown != base, "the preview should change the composite");
    assert_eq!(mask(&e, id), stored, "the stored mask must not change");
    assert_eq!(e.revision, rev, "a preview is not a content change");
    assert_eq!(e.undo_len(), undo, "a preview adds no history");

    e.mask_preview_clear();
    assert_eq!(e.mask_preview_layer(), None);
    e.composite(&doc);
    assert!(e.read_material() == base, "clearing the preview restores the composite exactly");

    // Apply after a preview gives the same result as the preview.
    assert!(e.mask_preview(&doc, id, MaskFx::Grow { px: 8 }));
    e.composite(&doc);
    let preview_again = e.read_material();
    assert!(preview_again == shown, "a repeated preview is deterministic");
    e.mask_preview_clear();
    assert!(e.mask_fx_apply(&doc, id, MaskFx::Grow { px: 8 }));
    e.composite(&doc);
    assert!(e.read_material() == shown, "Apply must match the preview");
    println!("preview: composite differs with the preview, matches after Apply");
}
