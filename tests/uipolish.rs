//! UI polish helpers: the new default shortcuts, the export padding label, and the symmetry
//! guide geometry. None of this needs a window or a GPU.

use eframe::egui::{Key, Modifiers};
use texforge::camera::OrbitCamera;
use texforge::engine::Padding;
use texforge::shortcuts::{Action, KeyCombo, Shortcuts};
use texforge::symmetry_overlay::{mirror_planes, project, radial_axis, uv_mirror_lines, GUIDE_EXTENT};

const NEW_ACTIONS: [Action; 16] = [
    Action::NewPaintLayer,
    Action::NewFillLayer,
    Action::DuplicateLayer,
    Action::DeleteLayer,
    Action::MergeDown,
    Action::Flatten,
    Action::SaveProjectAs,
    Action::Bookmark1,
    Action::Bookmark2,
    Action::Bookmark3,
    Action::Bookmark4,
    Action::Bookmark5,
    Action::Bookmark6,
    Action::Bookmark7,
    Action::Bookmark8,
    Action::Bookmark9,
];

#[test]
fn new_default_bindings_do_not_collide() {
    let s = Shortcuts::default();
    for a in NEW_ACTIONS {
        assert!(s.conflicts_with(a).is_empty(), "{:?} collides with {:?}", a, s.conflicts_with(a));
        assert!(a.default_combo().egui_key().is_some(), "{:?} has no valid key", a);
        assert!(!a.describe().is_empty());
    }
    assert!(s.conflicts().is_empty());
}

#[test]
fn new_default_labels_and_bookmark_slots() {
    let s = Shortcuts::default();
    assert_eq!(s.label(Action::SaveProjectAs), "Ctrl+Shift+S");
    assert_eq!(s.label(Action::DeleteLayer), "Delete");
    assert_eq!(s.label(Action::NewPaintLayer), "Ctrl+Alt+N");
    assert_eq!(s.label(Action::Bookmark3), "Ctrl+Alt+3");
    for (i, a) in [Action::Bookmark1, Action::Bookmark2, Action::Bookmark9].into_iter().enumerate() {
        assert_eq!(a.bookmark_slot(), Some([0, 1, 8][i]));
    }
    assert_eq!(Action::Undo.bookmark_slot(), None);
}

#[test]
fn new_bindings_serialize_and_load_back() {
    let mut s = Shortcuts::default();
    s.set(Action::Flatten, KeyCombo::new("F", true, true, false));
    let json = serde_json::to_string(&s).unwrap();
    let back: Shortcuts = serde_json::from_str(&json).unwrap();
    assert_eq!(back, s);
    assert_eq!(Action::from_name("bookmark_5"), Some(Action::Bookmark5));
    assert_eq!(Action::from_name("save_project_as"), Some(Action::SaveProjectAs));
    let key = Key::from_name("5").expect("egui key");
    let mods = Modifiers { alt: true, ctrl: true, shift: false, mac_cmd: false, command: true };
    assert_eq!(KeyCombo::from_press(key, mods), Action::Bookmark5.default_combo());
}

#[test]
fn padding_label_marks_the_engine_default() {
    assert_eq!(Padding::Pixels(0).label(), "None");
    assert_eq!(Padding::Pixels(5).label(), "5 px");
    assert_eq!(Padding::Infinite.label(), "Infinite");
    let def = Padding::ENGINE.label();
    assert!(def.ends_with(" px (default)"), "{def}");
    assert!(def.starts_with(char::is_numeric));
    assert!(!Padding::Pixels(5).label().contains("default"));
}

#[test]
fn mirror_planes_pass_through_the_center() {
    let c = [0.25, -0.5, 1.0];
    let planes = mirror_planes(c, [true, false, true], GUIDE_EXTENT);
    assert_eq!(planes.len(), 2);
    // The first plane is the X mirror: every corner has x == center.x.
    for p in planes[0] {
        assert!((p[0] - c[0]).abs() < 1e-6, "{p:?}");
    }
    // The second is the Z mirror: every corner has z == center.z.
    for p in planes[1] {
        assert!((p[2] - c[2]).abs() < 1e-6, "{p:?}");
    }
    assert!(mirror_planes(c, [false; 3], GUIDE_EXTENT).is_empty());
    // The square spans the extent on both tangent axes.
    let corner = planes[0][2];
    assert!(((corner[1] - c[1]).abs() - GUIDE_EXTENT).abs() < 1e-6);
    assert!(((corner[2] - c[2]).abs() - GUIDE_EXTENT).abs() < 1e-6);
}

#[test]
fn radial_axis_is_centered_on_the_axis() {
    let c = [0.0, 0.3, -0.2];
    let (a, b) = radial_axis(c, 1, 2.0).unwrap();
    assert_eq!(a, [0.0, 0.3 - 2.0, -0.2]);
    assert_eq!(b, [0.0, 0.3 + 2.0, -0.2]);
    assert!(radial_axis(c, 3, 2.0).is_none());
}

#[test]
fn uv_mirror_lines_follow_the_flags() {
    assert!(uv_mirror_lines([false, false]).is_empty());
    assert_eq!(uv_mirror_lines([true, false]), vec![([0.5, 0.0], [0.5, 1.0])]);
    assert_eq!(uv_mirror_lines([false, true]), vec![([0.0, 0.5], [1.0, 0.5])]);
    assert_eq!(uv_mirror_lines([true, true]).len(), 2);
}

#[test]
fn projected_camera_target_lands_mid_screen() {
    let cam = OrbitCamera::default();
    let vp = cam.view_proj(1.5);
    let size = [600.0, 400.0];
    let p = project(vp, cam.target.to_array(), size).expect("target is in front of the camera");
    assert!((p[0] - 300.0).abs() < 1e-2 && (p[1] - 200.0).abs() < 1e-2, "{p:?}");
    // A point behind the camera is not drawn.
    let behind = cam.eye() + (cam.eye() - cam.target);
    assert!(project(vp, behind.to_array(), size).is_none());
}
