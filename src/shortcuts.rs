//! Keyboard shortcuts: every bindable editor action, its key combination, and the matching
//! rules. Plain data (serde) apart from the matching helpers, which read an `egui::InputState`.
//!
//! Matching is exact: a combination matches only when the Ctrl (command), Shift and Alt
//! state of the key event equal the combination's. Plain `B` therefore doesn't fire on
//! Ctrl+B, and Ctrl+Shift+Z is Redo, not Undo.

use eframe::egui::{Event, InputState, Key, Modifiers};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Every action that can be bound to a key. Append new variants at the end and to `ALL`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Action {
    ToolPaint,
    ToolErase,
    ToolClone,
    ToolSmudge,
    ToolBlur,
    Eyedropper,
    FillMode,
    Stencil,
    ToggleMask,
    BrushSmaller,
    BrushLarger,
    Undo,
    Redo,
    RedoAlt,
    NewProject,
    OpenProject,
    SaveProject,
    Export,
    Preferences,
    FrameMesh,
    FrameHome,
    FocusCursor,
    Ortho,
    Wireframe,
    AxisFront,
    AxisRight,
    AxisTop,
    AxisBack,
    AxisLeft,
    AxisBottom,
    Layout3d,
    Layout2d,
    LayoutSplit,
    PanHold,
    Help,
    CopyLayer,
    PasteLayer,
}

const CMD: u8 = 1;
const SHIFT: u8 = 2;
const ALT: u8 = 4;

impl Action {
    /// All actions, in the order the editor lists them.
    pub const ALL: [Action; 37] = [
        Action::ToolPaint,
        Action::ToolErase,
        Action::ToolClone,
        Action::ToolSmudge,
        Action::ToolBlur,
        Action::Eyedropper,
        Action::FillMode,
        Action::Stencil,
        Action::ToggleMask,
        Action::BrushSmaller,
        Action::BrushLarger,
        Action::Undo,
        Action::Redo,
        Action::RedoAlt,
        Action::NewProject,
        Action::OpenProject,
        Action::SaveProject,
        Action::Export,
        Action::Preferences,
        Action::FrameMesh,
        Action::FrameHome,
        Action::FocusCursor,
        Action::Ortho,
        Action::Wireframe,
        Action::AxisFront,
        Action::AxisRight,
        Action::AxisTop,
        Action::AxisBack,
        Action::AxisLeft,
        Action::AxisBottom,
        Action::Layout3d,
        Action::Layout2d,
        Action::LayoutSplit,
        Action::PanHold,
        Action::Help,
        Action::CopyLayer,
        Action::PasteLayer,
    ];

    /// The (id, description, default key name, default modifiers) of the action. The id is
    /// what the storage uses, so it must not change once released.
    fn spec(self) -> (&'static str, &'static str, &'static str, u8) {
        match self {
            Action::ToolPaint => ("tool_paint", "Paint tool (also leaves fill mode)", "B", 0),
            Action::ToolErase => ("tool_erase", "Erase tool", "E", 0),
            Action::ToolClone => ("tool_clone", "Clone tool (Ctrl+click sets the source)", "C", 0),
            Action::ToolSmudge => ("tool_smudge", "Smudge tool", "U", 0),
            Action::ToolBlur => ("tool_blur", "Blur tool", "J", 0),
            Action::Eyedropper => ("eyedropper", "Eyedropper: pick the material under the cursor", "I", 0),
            Action::FillMode => ("fill_mode", "Polygon fill mode (toggle)", "G", 0),
            Action::Stencil => ("stencil_hold", "Hold and drag to move the stencil (right drag scales and rotates)", "S", 0),
            Action::ToggleMask => ("toggle_mask", "Paint content / mask (toggle)", "M", 0),
            Action::BrushSmaller => ("brush_smaller", "Brush smaller", "OpenBracket", 0),
            Action::BrushLarger => ("brush_larger", "Brush larger", "CloseBracket", 0),
            Action::Undo => ("undo", "Undo", "Z", CMD),
            Action::Redo => ("redo", "Redo", "Z", CMD | SHIFT),
            Action::RedoAlt => ("redo_alt", "Redo (alternate)", "Y", CMD),
            Action::NewProject => ("new_project", "New project", "N", CMD),
            Action::OpenProject => ("open_project", "Open project", "O", CMD),
            Action::SaveProject => ("save_project", "Save project", "S", CMD),
            Action::Export => ("export", "Export textures", "E", CMD),
            Action::Preferences => ("preferences", "Preferences", "Comma", CMD),
            Action::FrameMesh => ("frame_mesh", "Frame the mesh", "F", 0),
            Action::FrameHome => ("frame_home", "Frame the mesh (also fits the 2D view when hovered)", "Home", 0),
            Action::FocusCursor => ("focus_cursor", "Orbit around the point under the cursor", "F", SHIFT),
            Action::Ortho => ("ortho", "Toggle orthographic / perspective", "5", 0),
            Action::Wireframe => ("wireframe", "Toggle wireframe", "W", 0),
            Action::AxisFront => ("view_front", "Front view", "1", 0),
            Action::AxisRight => ("view_right", "Right view", "3", 0),
            Action::AxisTop => ("view_top", "Top view", "7", 0),
            Action::AxisBack => ("view_back", "Back view (opposite of front)", "1", CMD),
            Action::AxisLeft => ("view_left", "Left view (opposite of right)", "3", CMD),
            Action::AxisBottom => ("view_bottom", "Bottom view (opposite of top)", "7", CMD),
            Action::Layout3d => ("layout_3d", "3D view only", "F2", 0),
            Action::Layout2d => ("layout_2d", "2D texture view only", "F3", 0),
            Action::LayoutSplit => ("layout_split", "3D and 2D side by side", "F4", 0),
            Action::PanHold => ("pan_hold", "2D view: hold and drag to pan", "Space", 0),
            Action::Help => ("help", "Controls window", "F1", 0),
            Action::CopyLayer => ("copy_layer", "Copy the selected layer (and its folder contents)", "C", CMD),
            Action::PasteLayer => ("paste_layer", "Paste copied layers above the selected layer", "V", CMD),
        }
    }

    /// Stable id used in storage.
    pub fn name(self) -> &'static str {
        self.spec().0
    }

    /// Looks an action up by its storage id.
    pub fn from_name(name: &str) -> Option<Action> {
        Action::ALL.into_iter().find(|a| a.name() == name)
    }

    /// Human-readable description, shown in the editor and the help window.
    pub fn describe(self) -> &'static str {
        self.spec().1
    }

    /// The built-in binding.
    pub fn default_combo(self) -> KeyCombo {
        let (_, _, key, mods) = self.spec();
        KeyCombo { key: key.into(), command: mods & CMD != 0, shift: mods & SHIFT != 0, alt: mods & ALT != 0 }
    }
}

/// One key with its modifiers. `key` is the `egui::Key` name (e.g. "S", "Num1", "Home").
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct KeyCombo {
    pub key: String,
    /// Ctrl on Linux and Windows, Cmd on macOS (egui's `command`).
    pub command: bool,
    pub shift: bool,
    pub alt: bool,
}

impl KeyCombo {
    pub fn new(key: &str, command: bool, shift: bool, alt: bool) -> Self {
        KeyCombo { key: key.into(), command, shift, alt }
    }

    /// The combination of a key press with the modifiers it was pressed with.
    pub fn from_press(key: Key, m: Modifiers) -> Self {
        KeyCombo::new(key.name(), m.command, m.shift, m.alt)
    }

    /// The egui key, if the stored name is one.
    pub fn egui_key(&self) -> Option<Key> {
        Key::from_name(&self.key)
    }

    /// Whether the modifier state of a key event is exactly this combination's.
    fn mods_match(&self, m: &Modifiers) -> bool {
        m.command == self.command && m.shift == self.shift && m.alt == self.alt
    }

    /// Text for menus and the help window, e.g. "Ctrl+Shift+Z". Empty when unbound.
    pub fn label(&self) -> String {
        if self.key.is_empty() {
            return "None".into();
        }
        let mut s = String::new();
        if self.command {
            s += "Ctrl+";
        }
        if self.alt {
            s += "Alt+";
        }
        if self.shift {
            s += "Shift+";
        }
        let key = match self.key.as_str() {
            "OpenBracket" => "[".to_string(),
            "CloseBracket" => "]".to_string(),
            "Comma" => ",".to_string(),
            "Period" => ".".to_string(),
            k => k.to_string(),
        };
        s + &key
    }
}

/// The key combination of every action. Actions missing from storage keep their defaults.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(from = "BTreeMap<String, KeyCombo>", into = "BTreeMap<String, KeyCombo>")]
pub struct Shortcuts {
    map: BTreeMap<Action, KeyCombo>,
}

impl Default for Shortcuts {
    fn default() -> Self {
        Shortcuts { map: Action::ALL.into_iter().map(|a| (a, a.default_combo())).collect() }
    }
}

impl From<BTreeMap<String, KeyCombo>> for Shortcuts {
    /// Unknown action names are ignored, so a file from a newer version still loads.
    fn from(stored: BTreeMap<String, KeyCombo>) -> Self {
        let mut s = Shortcuts::default();
        for (name, combo) in stored {
            if let Some(a) = Action::from_name(&name) {
                s.map.insert(a, combo);
            }
        }
        s
    }
}

impl From<Shortcuts> for BTreeMap<String, KeyCombo> {
    fn from(s: Shortcuts) -> Self {
        s.map.into_iter().map(|(a, c)| (a.name().to_string(), c)).collect()
    }
}

impl Shortcuts {
    pub fn combo(&self, action: Action) -> &KeyCombo {
        &self.map[&action]
    }

    pub fn set(&mut self, action: Action, combo: KeyCombo) {
        self.map.insert(action, combo);
    }

    pub fn reset(&mut self, action: Action) {
        self.map.insert(action, action.default_combo());
    }

    pub fn reset_all(&mut self) {
        *self = Shortcuts::default();
    }

    pub fn is_default(&self, action: Action) -> bool {
        *self.combo(action) == action.default_combo()
    }

    pub fn label(&self, action: Action) -> String {
        self.combo(action).label()
    }

    /// True when the key was pressed this frame with exactly this action's modifiers. Repeats
    /// count, so `[` and `]` keep stepping while held.
    pub fn matches(&self, action: Action, i: &InputState) -> bool {
        let combo = self.combo(action);
        let Some(key) = combo.egui_key() else { return false };
        i.events.iter().any(|e| matches!(e, Event::Key { key: k, pressed: true, modifiers, .. } if *k == key && combo.mods_match(modifiers)))
    }

    /// True while the key is held down with exactly this action's modifiers.
    pub fn held(&self, action: Action, i: &InputState) -> bool {
        let combo = self.combo(action);
        combo.egui_key().is_some_and(|k| i.key_down(k)) && combo.mods_match(&i.modifiers)
    }

    /// Like `matches`, but removes the press from the input so no other widget sees it.
    pub fn consume(&self, action: Action, i: &mut InputState) -> bool {
        let combo = self.combo(action);
        let Some(key) = combo.egui_key() else { return false };
        let before = i.events.len();
        i.events.retain(|e| !matches!(e, Event::Key { key: k, pressed: true, modifiers, .. } if *k == key && combo.mods_match(modifiers)));
        i.events.len() != before
    }

    /// Other actions bound to the same combination as `action`.
    pub fn conflicts_with(&self, action: Action) -> Vec<Action> {
        let mine = self.combo(action);
        if mine.key.is_empty() {
            return Vec::new();
        }
        self.map.iter().filter(|(a, c)| **a != action && *c == mine).map(|(a, _)| *a).collect()
    }

    /// Every pair of actions bound to the same combination.
    pub fn conflicts(&self) -> Vec<(Action, Action)> {
        let mut out = Vec::new();
        for a in Action::ALL {
            for b in self.conflicts_with(a) {
                if a < b {
                    out.push((a, b));
                }
            }
        }
        out
    }
}
