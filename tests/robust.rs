//! Robustness: atomic saves, malformed project/mesh/image inputs, GPU memory estimate,
//! log rotation and the recovery decision.

use std::path::{Path, PathBuf};
use texforge::document::*;
use texforge::engine::Engine;
use texforge::mesh::Mesh;
use texforge::project::{load_project, write_atomically};
use texforge::robust;

fn scratch(name: &str) -> PathBuf {
    let d = Path::new(env!("CARGO_TARGET_TMPDIR")).join("robust").join(name);
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// Writes a `project.json` with the given resolution and layers, and returns the folder.
fn project_folder(name: &str, resolution: u64, layers: &[Layer]) -> PathBuf {
    let dir = scratch(name);
    let json = serde_json::json!({
        "version": 1,
        "resolution": resolution,
        "mesh": {"Builtin": "cube"},
        "layers": layers,
        "next_id": 100,
    });
    std::fs::write(dir.join("project.json"), json.to_string()).unwrap();
    dir
}

fn gray_png(path: &Path, w: u32, h: u32) {
    image::GrayImage::from_pixel(w, h, image::Luma([255])).save(path).unwrap();
}

#[test]
fn atomic_save_keeps_previous_project_when_write_fails() {
    let dir = scratch("atomic_fail").join("proj.tfproj");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("project.json"), "old").unwrap();
    std::fs::write(dir.join("layer_1.mask.png"), "old-mask").unwrap();

    // Writes the JSON and then fails, as a full disk or a crash would.
    let res = write_atomically(&dir, |tmp| {
        std::fs::write(tmp.join("project.json"), "new")?;
        anyhow::bail!("simulated failure after writing project.json");
    });
    assert!(res.is_err());
    assert_eq!(std::fs::read_to_string(dir.join("project.json")).unwrap(), "old");
    assert_eq!(std::fs::read_to_string(dir.join("layer_1.mask.png")).unwrap(), "old-mask");
    let leftovers: Vec<_> = std::fs::read_dir(dir.parent().unwrap()).unwrap().flatten().map(|e| e.file_name()).collect();
    assert_eq!(leftovers.len(), 1, "no temporary or backup folder may remain: {leftovers:?}");
}

#[test]
fn atomic_save_replaces_previous_project() {
    let dir = scratch("atomic_ok").join("proj.tfproj");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("project.json"), "old").unwrap();
    write_atomically(&dir, |tmp| Ok(std::fs::write(tmp.join("project.json"), "new")?)).unwrap();
    assert_eq!(std::fs::read_to_string(dir.join("project.json")).unwrap(), "new");
    let entries: Vec<_> = std::fs::read_dir(dir.parent().unwrap()).unwrap().flatten().collect();
    assert_eq!(entries.len(), 1, "the backup must be removed after a successful save");
}

#[test]
fn atomic_save_restores_backup_left_by_interrupted_swap() {
    let base = scratch("atomic_bak");
    let dir = base.join("proj.tfproj");
    let bak = base.join("proj.tfproj.bak");
    std::fs::create_dir_all(&bak).unwrap();
    std::fs::write(bak.join("project.json"), "from-backup").unwrap();
    // The folder itself is missing, as after a crash between the two renames.
    write_atomically(&dir, |tmp| Ok(std::fs::write(tmp.join("project.json"), "new")?)).unwrap();
    assert_eq!(std::fs::read_to_string(dir.join("project.json")).unwrap(), "new");
    assert!(!bak.exists());
}

#[test]
fn corrupted_project_json_is_an_error() {
    let dir = scratch("corrupt");
    std::fs::write(dir.join("project.json"), "{\"version\": 1, \"layers\": [").unwrap();
    assert!(load_project(&dir).is_err());
    std::fs::write(dir.join("project.json"), "\u{0}\u{1}garbage").unwrap();
    assert!(load_project(&dir).is_err());
    let empty = scratch("no_json");
    assert!(load_project(&empty).is_err());
}

#[test]
fn absurd_resolution_is_an_error() {
    for res in [0u64, 999_999, u32::MAX as u64 + 1] {
        let dir = project_folder(&format!("res_{res}"), res, &[]);
        assert!(load_project(&dir).is_err(), "resolution {res} must be refused");
    }
}

#[test]
fn duplicate_layer_ids_are_an_error() {
    let mut doc = Document::default();
    let mut a = doc.new_layer(LayerKind::Fill);
    let b = doc.new_layer(LayerKind::Fill);
    a.id = b.id;
    let dir = project_folder("dup_ids", 16, &[a, b]);
    let err = load_project(&dir).err().expect("duplicate ids must fail");
    assert!(format!("{err:#}").contains("twice"), "{err:#}");
}

#[test]
fn missing_and_wrong_size_layer_pngs_are_errors() {
    let mut doc = Document::default();
    let layer = doc.new_layer(LayerKind::Fill);
    let dir = project_folder("missing_png", 16, std::slice::from_ref(&layer));
    assert!(load_project(&dir).is_err(), "missing mask PNG must fail");

    let dir = project_folder("wrong_size", 16, std::slice::from_ref(&layer));
    gray_png(&dir.join(format!("layer_{}.mask.png", layer.id)), 8, 8);
    let err = load_project(&dir).err().expect("wrong PNG size must fail");
    assert!(format!("{err:#}").contains("8×8"), "{err:#}");
}

#[test]
fn bad_folder_membership_is_sanitized_not_a_cycle() {
    let mut doc = Document::default();
    let mut folder = doc.new_layer(LayerKind::Folder);
    let mut child = doc.new_layer(LayerKind::Fill);
    let mut grand = doc.new_layer(LayerKind::Fill);
    let mut self_parent = doc.new_layer(LayerKind::Fill);
    child.parent = Some(folder.id);
    grand.parent = Some(child.id); // parent is not a folder
    self_parent.parent = Some(self_parent.id);
    folder.parent = Some(999); // missing parent
    let outer = doc.new_layer(LayerKind::Folder);
    let mut inner = doc.new_layer(LayerKind::Folder);
    let mut loop_a = doc.new_layer(LayerKind::Folder);
    let mut loop_b = doc.new_layer(LayerKind::Folder);
    inner.parent = Some(outer.id); // nested folders are kept
    loop_a.parent = Some(loop_b.id);
    loop_b.parent = Some(loop_a.id); // a cycle loses one link
    let layers = [
        folder.clone(),
        child.clone(),
        grand.clone(),
        self_parent.clone(),
        outer.clone(),
        inner.clone(),
        loop_a.clone(),
        loop_b.clone(),
    ];
    let dir = project_folder("parents", 16, &layers);
    for l in &layers {
        gray_png(&dir.join(format!("layer_{}.mask.png", l.id)), 16, 16);
    }
    let loaded = load_project(&dir).expect("sanitized project loads");
    let parent_of = |id| loaded.doc.layers.iter().find(|l| l.id == id).unwrap().parent;
    assert_eq!(parent_of(child.id), Some(folder.id));
    assert_eq!(parent_of(grand.id), None);
    assert_eq!(parent_of(self_parent.id), None);
    assert_eq!(parent_of(folder.id), None);
    assert_eq!(parent_of(inner.id), Some(outer.id));
    assert!(parent_of(loop_a.id).is_none() || parent_of(loop_b.id).is_none(), "the cycle must be broken");
}

#[test]
fn atomic_save_keeps_the_users_own_files() {
    let dir = scratch("atomic_user").join("proj.tfproj");
    std::fs::create_dir_all(dir.join("notes")).unwrap();
    std::fs::write(dir.join("project.json"), "old").unwrap();
    std::fs::write(dir.join("layer_7.a.png"), "stale").unwrap();
    std::fs::write(dir.join("reference.jpg"), "mine").unwrap();
    std::fs::write(dir.join("notes/todo.txt"), "also mine").unwrap();
    write_atomically(&dir, |tmp| Ok(std::fs::write(tmp.join("project.json"), "new")?)).unwrap();
    assert_eq!(std::fs::read_to_string(dir.join("project.json")).unwrap(), "new");
    assert_eq!(std::fs::read_to_string(dir.join("reference.jpg")).unwrap(), "mine");
    assert_eq!(std::fs::read_to_string(dir.join("notes/todo.txt")).unwrap(), "also mine");
    assert!(!dir.join("layer_7.a.png").exists(), "files a save owns are not carried over");
    let entries: Vec<_> = std::fs::read_dir(dir.parent().unwrap()).unwrap().flatten().collect();
    assert_eq!(entries.len(), 1, "the backup must be removed once everything moved");
}

#[test]
fn nan_mesh_is_an_error() {
    let dir = scratch("mesh_nan");
    let path = dir.join("nan.obj");
    std::fs::write(&path, "v nan 0 0\nv 0 1 0\nv 1 0 0\nf 1 2 3\n").unwrap();
    assert!(Mesh::load(&path).is_err());
}

#[test]
fn mesh_without_triangles_is_an_error() {
    let dir = scratch("mesh_empty");
    let path = dir.join("points.obj");
    std::fs::write(&path, "v 0 0 0\nv 1 0 0\nv 0 1 0\n").unwrap();
    assert!(Mesh::load(&path).is_err());
}

#[test]
fn out_of_range_triangles_are_dropped() {
    let dir = scratch("mesh_range");
    let path = dir.join("range.obj");
    std::fs::write(&path, "v 0 0 0\nv 1 0 0\nv 0 1 0\nf 1 2 3\nf 1 2 99\n").unwrap();
    // The OBJ reader may refuse the file outright; if it loads, no bad index may remain.
    if let Ok(mesh) = Mesh::load(&path) {
        assert_eq!(mesh.indices.len(), 3);
        assert!(mesh.indices.iter().all(|&i| (i as usize) < mesh.vertices.len()));
    }
}

#[test]
fn image_dimensions_are_checked_before_decoding() {
    // 20000 × 1 is cheap to encode but over the limit.
    let mut bytes = Vec::new();
    image::RgbaImage::new(20000, 1)
        .write_to(&mut std::io::Cursor::new(&mut bytes), image::ImageFormat::Png)
        .unwrap();
    assert!(robust::check_image_bytes(&bytes).is_err());
    assert!(robust::check_image_dims(0, 16).is_err());
    assert!(robust::check_image_dims(16, 0).is_err());
    assert!(robust::check_image_dims(20000, 20000).is_err());
    assert!(robust::check_image_dims(4096, 4096).is_ok());
    assert!(robust::check_image_bytes(b"not an image").is_err());
}

#[test]
fn gpu_memory_estimate_is_linear_in_layers_and_quadratic_in_resolution() {
    let e = |res, layers| robust::estimate_bytes(res, layers, 0);
    let step = e(512, 2) - e(512, 1);
    assert_eq!(e(512, 3) - e(512, 2), step, "per-layer cost is constant");
    assert_eq!(e(512, 0) + 3 * step, e(512, 3));
    // Bakes and composite targets make the base cost; compare the quadratic part only.
    let base = |res| e(res, 0);
    assert_eq!(base(1024), 4 * base(512));
    assert_eq!(e(1024, 2) - e(512, 2), 3 * (base(512) + 2 * (e(512, 1) - e(512, 0))));
    // The undo budget adds on top, unchanged.
    assert_eq!(robust::estimate_bytes(512, 2, 1 << 20), e(512, 2) + (1 << 20));
    // 76 MB per layer at 2048, as the README states.
    assert_eq!(step, 23 * 512 * 512);
    assert_eq!(robust::LAYER_BYTES_PER_TEXEL * 2048 * 2048 / (1 << 20), 92);
}

#[test]
fn engine_memory_estimate_follows_layers_and_resolution() {
    let Ok((device, queue, _)) = texforge::headless_device() else {
        eprintln!("no GPU adapter, skipping");
        return;
    };
    let engine = Engine::new(device, queue, Mesh::rounded_cube(8, 0.1), 256);
    let base = engine.gpu_memory_estimate();
    assert_eq!(base, engine.gpu_memory_estimate_at(256));
    // The undo budget is a flat add-on; the texture part grows with the square of the size.
    let undo = engine.undo_budget;
    assert_eq!(engine.gpu_memory_estimate_at(512) - undo, 4 * (base - undo));
}

#[test]
fn rotation_keeps_three_log_files() {
    let dir = scratch("logs");
    std::fs::write(dir.join("texforge.log"), "run3").unwrap();
    std::fs::write(dir.join("texforge.1.log"), "run2").unwrap();
    std::fs::write(dir.join("texforge.2.log"), "run1").unwrap();
    robust::rotate_logs(&dir, 3).unwrap();
    assert!(!dir.join("texforge.log").exists());
    assert_eq!(std::fs::read_to_string(dir.join("texforge.1.log")).unwrap(), "run3");
    assert_eq!(std::fs::read_to_string(dir.join("texforge.2.log")).unwrap(), "run2");
    assert!(!dir.join("texforge.3.log").exists());

    // A fresh session writes a new current log, and the next rotation drops the oldest.
    std::fs::write(dir.join("texforge.log"), "run4").unwrap();
    robust::rotate_logs(&dir, 3).unwrap();
    assert_eq!(std::fs::read_to_string(dir.join("texforge.2.log")).unwrap(), "run3");
    let count = std::fs::read_dir(&dir).unwrap().count();
    assert_eq!(count, 2);
}

#[test]
fn recovery_offer_needs_an_unclean_exit_or_a_panic() {
    assert!(!robust::should_offer_recovery(false, true, true), "no autosave, nothing to offer");
    assert!(!robust::should_offer_recovery(true, false, false), "clean exit: autosave is stale");
    assert!(robust::should_offer_recovery(true, true, false), "crash");
    assert!(robust::should_offer_recovery(true, false, true), "panic marker, even with an older autosave");
}

#[test]
fn panic_marker_and_lock_drive_the_previous_session_state() {
    let dir = scratch("session");
    // First launch: nothing to report.
    let first = robust::begin_session(&dir);
    assert!(!first.unclean_exit);
    assert!(first.panic_message.is_none());
    // The app died without end_session: its lock is still there but its heartbeat has gone
    // stale (a live editor would keep refreshing it), and a panic left a marker.
    std::fs::write(dir.join(robust::SESSION_LOCK), "4000000 1").unwrap();
    robust::write_panic_marker(&dir, "panic: test message");
    let second = robust::begin_session(&dir);
    assert!(second.unclean_exit);
    assert_eq!(second.panic_message.as_deref(), Some("panic: test message"));
    robust::end_session(&dir);
    let third = robust::begin_session(&dir);
    assert!(!third.unclean_exit && third.panic_message.is_none());
}
