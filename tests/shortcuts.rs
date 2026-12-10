//! Shortcut map and preferences: plain data, no GPU. Key matching runs on synthetic input
//! fed through `egui::Context::run`.

use eframe::egui::{self, Event, Key, Modifiers, RawInput};
use texforge::prefs::{AppPrefs, ExportChoice, ThemeChoice};
use texforge::shortcuts::{Action, KeyCombo, Shortcuts};

fn key(key: Key, modifiers: Modifiers) -> Event {
    Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers }
}

const PLAIN: Modifiers = Modifiers { alt: false, ctrl: false, shift: false, mac_cmd: false, command: false };
const CTRL: Modifiers = Modifiers { alt: false, ctrl: true, shift: false, mac_cmd: false, command: true };
const CTRL_SHIFT: Modifiers = Modifiers { alt: false, ctrl: true, shift: true, mac_cmd: false, command: true };
const SHIFT: Modifiers = Modifiers { alt: false, ctrl: false, shift: true, mac_cmd: false, command: false };

/// Runs one frame with the given events and reports what `check` sees.
fn frame(events: Vec<Event>, check: impl FnOnce(&egui::InputState)) {
    let ctx = egui::Context::default();
    // The frame's modifiers come from ModifiersChanged events, as they do in the real backend.
    let mut all = Vec::new();
    for e in &events {
        if let Event::Key { modifiers, .. } = e {
            all.push(Event::ModifiersChanged(*modifiers));
        }
        all.push(e.clone());
    }
    let raw = RawInput { events: all, ..Default::default() };
    let mut check = Some(check);
    let _ = ctx.run_ui(raw, |ctx| {
        if let Some(f) = check.take() {
            ctx.input(|i| f(i));
        }
    });
}

#[test]
fn defaults_cover_every_action() {
    let s = Shortcuts::default();
    let mut names = std::collections::HashSet::new();
    for a in Action::ALL {
        assert!(names.insert(a.name()), "duplicate id {}", a.name());
        assert_eq!(Action::from_name(a.name()), Some(a));
        assert!(a.default_combo().egui_key().is_some(), "{:?} has no valid default key", a);
        assert_eq!(s.combo(a), &a.default_combo(), "{:?} not in the default map", a);
        assert!(!a.describe().is_empty());
    }
    assert_eq!(names.len(), Action::ALL.len());
}

#[test]
fn default_bindings_have_no_conflicts() {
    assert!(Shortcuts::default().conflicts().is_empty());
}

#[test]
fn serde_round_trip() {
    let mut s = Shortcuts::default();
    s.set(Action::Undo, KeyCombo::new("Y", true, false, true));
    let json = serde_json::to_string(&s).unwrap();
    let back: Shortcuts = serde_json::from_str(&json).unwrap();
    assert_eq!(back, s);
    assert_eq!(back.combo(Action::Undo).key, "Y");
    assert!(back.combo(Action::Undo).alt);
}

#[test]
fn missing_actions_fall_back_to_defaults() {
    let s: Shortcuts = serde_json::from_str(r#"{"undo": {"key": "Y", "command": true}}"#).unwrap();
    assert_eq!(s.combo(Action::Undo), &KeyCombo::new("Y", true, false, false));
    for a in Action::ALL.into_iter().filter(|a| *a != Action::Undo) {
        assert_eq!(s.combo(a), &a.default_combo(), "{:?}", a);
    }
    let empty: Shortcuts = serde_json::from_str("{}").unwrap();
    assert_eq!(empty, Shortcuts::default());
}

#[test]
fn unknown_action_names_are_ignored() {
    let s: Shortcuts = serde_json::from_str(r#"{"no_such_action": {"key": "X"}, "help": {"key": "H"}}"#).unwrap();
    assert_eq!(s.combo(Action::Help).key, "H");
    assert!(Action::from_name("no_such_action").is_none());
    let mut s2 = s.clone();
    s2.reset(Action::Help);
    assert_eq!(s2, Shortcuts::default());
}

#[test]
fn conflict_detection_finds_a_duplicate() {
    let mut s = Shortcuts::default();
    s.set(Action::ToolErase, Action::ToolPaint.default_combo());
    assert_eq!(s.conflicts(), vec![(Action::ToolPaint, Action::ToolErase)]);
    assert_eq!(s.conflicts_with(Action::ToolPaint), vec![Action::ToolErase]);
    s.reset(Action::ToolErase);
    assert!(s.conflicts().is_empty());
}

#[test]
fn plain_key_matches_only_its_action() {
    let s = Shortcuts::default();
    frame(vec![key(Key::B, PLAIN)], |i| {
        assert!(s.matches(Action::ToolPaint, i));
        assert!(!s.matches(Action::ToolErase, i));
        assert!(!s.matches(Action::SaveProject, i));
    });
}

#[test]
fn ctrl_combo_does_not_trigger_plain_key() {
    let s = Shortcuts::default();
    frame(vec![key(Key::S, CTRL)], |i| {
        assert!(s.matches(Action::SaveProject, i));
        assert!(!s.matches(Action::Stencil, i), "Ctrl+S must not act as plain S");
    });
    frame(vec![key(Key::B, CTRL)], |i| {
        assert!(!s.matches(Action::ToolPaint, i), "Ctrl+B must not select the paint tool");
    });
}

#[test]
fn shift_combo_is_distinct_from_plain() {
    let s = Shortcuts::default();
    frame(vec![key(Key::Z, CTRL_SHIFT)], |i| {
        assert!(s.matches(Action::Redo, i));
        assert!(!s.matches(Action::Undo, i));
    });
    frame(vec![key(Key::F, SHIFT)], |i| {
        assert!(s.matches(Action::FocusCursor, i));
        assert!(!s.matches(Action::FrameMesh, i));
    });
}

#[test]
fn consume_removes_only_the_matching_press() {
    let s = Shortcuts::default();
    let ctx = egui::Context::default();
    let raw = RawInput { events: vec![Event::ModifiersChanged(CTRL), key(Key::Z, CTRL), Event::ModifiersChanged(CTRL_SHIFT), key(Key::Z, CTRL_SHIFT)], ..Default::default() };
    let _ = ctx.run_ui(raw, |ctx| {
        ctx.input_mut(|i| {
            assert!(s.consume(Action::Undo, i));
            assert!(!s.consume(Action::Undo, i), "consumed once");
            assert!(s.consume(Action::Redo, i), "the Shift press is still there");
        });
    });
}

#[test]
fn held_key_needs_its_modifiers() {
    let s = Shortcuts::default();
    frame(vec![key(Key::S, PLAIN)], |i| assert!(s.held(Action::Stencil, i)));
    frame(vec![key(Key::S, CTRL)], |i| assert!(!s.held(Action::Stencil, i)));
}

#[test]
fn labels_read_naturally() {
    assert_eq!(Action::Redo.default_combo().label(), "Ctrl+Shift+Z");
    assert_eq!(Action::BrushSmaller.default_combo().label(), "[");
    assert_eq!(Action::AxisFront.default_combo().label(), "1");
    assert_eq!(Action::AxisBack.default_combo().label(), "Ctrl+1");
}

#[test]
fn empty_prefs_file_gives_defaults() {
    let p: AppPrefs = serde_json::from_str("{}").unwrap();
    assert_eq!(p, AppPrefs::default());
    assert_eq!(p.autosave_minutes, 3);
    assert_eq!(p.recent_count, 8);
    assert_eq!(p.default_resolution, 2048);
    assert_eq!(p.theme, ThemeChoice::System);
    assert_eq!(p.default_export, ExportChoice::AllMaps);
}

#[test]
fn prefs_round_trip_and_sanitize() {
    let mut p = AppPrefs { ui_scale: 9.0, default_resolution: 700, recent_count: 0, autosave_minutes: 9999, ..Default::default() };
    p.theme = ThemeChoice::Light;
    let back: AppPrefs = serde_json::from_str(&serde_json::to_string(&p).unwrap()).unwrap();
    assert_eq!(back, p);
    let clean = p.sanitized();
    assert_eq!(clean.ui_scale, 2.0);
    assert_eq!(clean.default_resolution, 512);
    assert_eq!(clean.recent_count, 1);
    assert_eq!(clean.autosave_minutes, 240);
}
