//! Known-limit fixes: animated GIF turntables, the session lock heartbeat, the anchor source
//! rules for mask stacks, and smart materials that carry paint.
use std::path::{Path, PathBuf};
use texforge::anchor_rules::{allowed_anchor_sources, anchor_mismatch, leading_anchor, AnchorSlot};
use texforge::document::*;
use texforge::engine::{Engine, LayerPixels};
use texforge::mesh::Mesh;
use texforge::robust::{begin_session, end_session, lock_state, LockState, SESSION_LOCK};
use texforge::turntable::{gif_delay_ms, GifWriter};

fn temp_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("texforge_limits2_{tag}_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn gif_turntable_has_frames_delay_and_alpha() {
    let dir = temp_dir("gif");
    let path = dir.join("turn.gif");
    let fps = 20;
    let frames = 5u32;
    let mut w = GifWriter::create(&path, fps, true).unwrap();
    for i in 0..frames {
        let mut img = image::RgbaImage::from_pixel(16, 16, image::Rgba([200, 40, 40, 255]));
        // A transparent corner, and a shade that changes per frame.
        img.put_pixel(0, 0, image::Rgba([0, 0, 0, 0]));
        img.put_pixel(8, 8, image::Rgba([10 * i as u8, 90, 200, 255]));
        w.push(&img).unwrap();
    }
    w.finish().unwrap();
    assert_eq!(gif_delay_ms(fps), 50);

    let file = std::io::BufReader::new(std::fs::File::open(&path).unwrap());
    let decoder = image::codecs::gif::GifDecoder::new(file).unwrap();
    use image::AnimationDecoder;
    let decoded = decoder.into_frames().collect_frames().unwrap();
    assert_eq!(decoded.len(), frames as usize, "frame count");
    for f in &decoded {
        let (num, den) = f.delay().numer_denom_ms();
        assert_eq!(num / den, 50, "frame delay in ms");
        let corner = f.buffer().get_pixel(0, 0);
        assert_eq!(corner[3], 0, "transparent corner keeps 1-bit alpha");
        assert_eq!(f.buffer().get_pixel(15, 15)[3], 255, "opaque pixels stay opaque");
    }
    println!("gif: {} frames, 50 ms delay, alpha checked", decoded.len());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn lock_state_fresh_stale_missing() {
    let now = 1_000_000;
    let alive = |_: u32| true;
    let dead = |_: u32| false;
    assert_eq!(lock_state(None, now, alive), LockState::Missing);
    assert_eq!(lock_state(Some(&format!("42 {}", now - 10)), now, alive), LockState::Live { pid: 42 });
    // Heartbeat older than two minutes: crashed, even with the process alive.
    assert_eq!(lock_state(Some(&format!("42 {}", now - 300)), now, alive), LockState::Stale { pid: 42 });
    // Fresh heartbeat but the process is gone: crashed.
    assert_eq!(lock_state(Some(&format!("42 {}", now - 10)), now, dead), LockState::Stale { pid: 42 });
    // Old format (no heartbeat) and garbage count as stale.
    assert_eq!(lock_state(Some("42"), now, alive), LockState::Stale { pid: 42 });
    assert!(matches!(lock_state(Some("junk"), now, alive), LockState::Stale { .. }));
    println!("lock states: fresh/alive=live, old=stale, dead pid=stale, missing=clean");
}

#[test]
fn second_session_sees_first_and_does_not_mark_crash() {
    let dir = temp_dir("lock");
    let first = begin_session(&dir);
    assert!(!first.unclean_exit);
    assert_eq!(first.other_instance, None);
    assert!(dir.join(SESSION_LOCK).exists());

    // Same process stands in for a second editor: its pid is alive and the heartbeat is fresh.
    let second = begin_session(&dir);
    assert!(!second.unclean_exit, "a live editor is not a crash");
    assert_eq!(second.other_instance, Some(std::process::id()));
    let note = second.other_instance_note().expect("note");
    assert!(note.contains("another instance running"), "{note}");
    // The second session must not steal or remove the first one's lock.
    end_session(&dir);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn stale_lock_from_crash_is_reported() {
    let dir = temp_dir("crash");
    std::fs::write(dir.join(SESSION_LOCK), "4000000 1").unwrap();
    let prev = begin_session(&dir);
    assert!(prev.unclean_exit);
    assert_eq!(prev.other_instance, None);
    end_session(&dir);
    assert!(!dir.join(SESSION_LOCK).exists(), "own lock is removed on a clean exit");
    let _ = std::fs::remove_dir_all(&dir);
}

/// A paint layer whose primary Anchor reads `sources[0]` and whose stack Anchor entries read
/// `sources[1..]`, all naming `target`.
fn anchor_layer(doc: &mut Document, target: LayerId, sources: &[AnchorSource]) -> Layer {
    let mut l = doc.new_layer(LayerKind::Paint);
    l.generator = GeneratorParams { mode: MaskGenerator::Anchor, ..Default::default() };
    l.world.anchor_layer = Some(target);
    l.world.anchor_source = sources[0];
    for &s in &sources[1..] {
        let mut e = MaskEffect::default();
        e.generator.mode = MaskGenerator::Anchor;
        e.world.anchor_layer = Some(target);
        e.world.anchor_source = s;
        l.mask_stack.push(e);
    }
    l
}

#[test]
fn anchor_rules_offer_only_matching_kind_and_warn() {
    let mut doc = Document::default();
    let target = doc.new_layer(LayerKind::Paint).id;
    // Primary reads height; the first stack entry reads alpha (conflict), the second height.
    let layer = anchor_layer(&mut doc, target, &[AnchorSource::Height, AnchorSource::Alpha, AnchorSource::Height]);
    let lead = leading_anchor(&layer);
    assert_eq!(lead, Some((AnchorSlot::Primary, AnchorSource::Height)));
    // Primary is the leader: all sources offered, no warning.
    assert_eq!(allowed_anchor_sources(lead, AnchorSlot::Primary).len(), 3);
    assert_eq!(anchor_mismatch(lead, AnchorSlot::Primary, AnchorSource::Height), None);
    // Stack entry 0 (alpha) conflicts: only height is offered and a warning names the leader.
    assert_eq!(allowed_anchor_sources(lead, AnchorSlot::Stack(0)), vec![AnchorSource::Height]);
    let warn = anchor_mismatch(lead, AnchorSlot::Stack(0), AnchorSource::Alpha).expect("warning");
    assert!(warn.contains("reads nothing") && warn.contains("reads height"), "{warn}");
    // Stack entry 1 agrees with the leader: no warning.
    assert_eq!(anchor_mismatch(lead, AnchorSlot::Stack(1), AnchorSource::Height), None);

    // With a color-kind leader, the stack offers alpha and luminance only.
    let color = anchor_layer(&mut doc, target, &[AnchorSource::Luminance, AnchorSource::Height]);
    let lead = leading_anchor(&color);
    assert_eq!(allowed_anchor_sources(lead, AnchorSlot::Stack(0)), vec![AnchorSource::Alpha, AnchorSource::Luminance]);
    assert!(anchor_mismatch(lead, AnchorSlot::Stack(0), AnchorSource::Height).unwrap().contains("alpha or luminance"));
}

fn engine_at(res: u32) -> Option<Engine> {
    let Ok((device, queue, _)) = texforge::headless_device() else {
        eprintln!("no GPU adapter, skipping");
        return None;
    };
    let mesh = Mesh::load(Path::new("tests/fixtures/torus.obj")).unwrap();
    Some(Engine::new(device, queue, mesh, res))
}

#[test]
fn smart_material_with_paint_round_trips_and_resamples() {
    let Some(mut e) = engine_at(64) else { return };
    e.clear_all_layers();
    let mut doc = Document::default();
    let mut paint = doc.new_layer(LayerKind::Paint);
    paint.name = "Painted".into();
    let id = paint.id;
    e.add_layer(&paint);
    doc.layers.push(paint);
    // Paint a red square in the middle, and paint the mask of the layer half-black.
    let n = 64usize;
    let (mut a, mut b, mut h) = (vec![0u8; n * n * 4], vec![128u8; n * n * 4], Vec::new());
    for y in 0..n {
        for x in 0..n {
            let inside = (16..48).contains(&x) && (16..48).contains(&y);
            if inside {
                a[(y * n + x) * 4..(y * n + x) * 4 + 4].copy_from_slice(&[220, 20, 20, 255]);
            }
            b[(y * n + x) * 4 + 3] = 255;
        }
    }
    for _ in 0..n * n {
        h.extend_from_slice(&half_bits(0.5));
        h.extend_from_slice(&half_bits(1.0));
    }
    let mask: Vec<u8> = (0..n * n).map(|i| if i % n < n / 2 { 255 } else { 0 }).collect();
    e.write_layer(id, &LayerPixels { size: 64, a, b, h, mask, ..Default::default() });

    let sm = texforge::smart_material::SmartMaterial::from_layers(&e, "Painted test", &doc.layers).unwrap();
    assert_eq!(sm.pixels.len(), 1, "paint layer with painted mask is saved");
    let dir = temp_dir("tfmat");
    let path = dir.join("painted.tfmat");
    sm.save(&path).unwrap();
    let loaded = texforge::smart_material::SmartMaterial::load(&path).unwrap();

    // Apply at a different resolution: the painted red square must survive, resampled.
    e.set_resolution(128);
    let mut target = Document::default();
    let ids = loaded.apply(&mut e, &mut target).unwrap();
    assert_eq!(ids.len(), 1);
    let px = e.read_layer(ids[0]).unwrap();
    assert_eq!(px.size, 128);
    let center = (64 * 128 + 64) * 4;
    assert_eq!(&px.a[center..center + 4], &[220, 20, 20, 255], "painted texel present at the new resolution");
    let mask_left = px.mask[64 * 128 + 10];
    let mask_right = px.mask[64 * 128 + 120];
    assert_eq!((mask_left, mask_right), (255, 0), "painted mask carried over");
    println!("smart material: paint and mask round-tripped at 64 -> 128");
    let _ = std::fs::remove_dir_all(&dir);
}

/// IEEE half-float bits of a value, little-endian bytes.
fn half_bits(v: f32) -> [u8; 2] {
    use half::f16;
    f16::from_f32(v).to_bits().to_le_bytes()
}
