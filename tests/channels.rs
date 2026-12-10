//! Emissive and opacity channels: data-model side (serde compatibility, view modes, smart
//! materials). The GPU path is not covered here yet.
use texforge::document::*;

#[test]
fn material_json_without_ext_fields_loads_with_defaults() {
    // A Material as older projects wrote it: no emissive / opacity / enabled_ext.
    let old = r#"{"color":[0.1,0.2,0.3],"roughness":0.7,"metallic":1.0,"height":0.25,"enabled":[true,false,true,false]}"#;
    let m: Material = serde_json::from_str(old).unwrap();
    assert_eq!(m.color, [0.1, 0.2, 0.3]);
    assert_eq!(m.roughness, 0.7);
    assert_eq!(m.enabled, [true, false, true, false]);
    assert_eq!(m.emissive, [0.0; 3]);
    assert_eq!(m.opacity, 1.0);
    assert_eq!(m.enabled_ext, [false, false]);
}

#[test]
fn material_ext_fields_round_trip() {
    let m = Material { emissive: [1.0, 0.25, 0.0], opacity: 0.3, enabled_ext: [true, true], ..Material::default() };
    let json = serde_json::to_string(&m).unwrap();
    let back: Material = serde_json::from_str(&json).unwrap();
    assert_eq!(back, m);
}

#[test]
fn fill_layer_with_ext_material_survives_layer_json() {
    let mut doc = Document::default();
    let mut layer = doc.new_layer(LayerKind::Fill);
    layer.fill.emissive = [0.5, 0.5, 0.0];
    layer.fill.opacity = 0.3;
    layer.fill.enabled_ext = [true, true];
    let json = serde_json::to_string(&layer).unwrap();
    let back: Layer = serde_json::from_str(&json).unwrap();
    assert_eq!(back.fill.emissive, [0.5, 0.5, 0.0]);
    assert_eq!(back.fill.opacity, 0.3);
    assert_eq!(back.fill.enabled_ext, [true, true]);
}

#[test]
fn view_modes_list_emissive_and_opacity_last() {
    assert_eq!(ViewMode::ALL.len(), 11);
    assert_eq!(ViewMode::ALL[9], ViewMode::Emissive);
    assert_eq!(ViewMode::ALL[10], ViewMode::Opacity);
    assert_eq!(ViewMode::Emissive.label(), "Emissive");
    assert_eq!(ViewMode::Opacity.index(), 10);
}
