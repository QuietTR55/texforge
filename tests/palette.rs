//! Color palettes: GIMP `.gpl` round trip, hex parsing, recent colors, HSV and the PBR hint.
//! CPU only; no GPU is needed.

use texforge::palette::{self, Palette, RECENT_CAP};

#[test]
fn gpl_round_trip_keeps_name_and_colors() {
    let p = Palette { name: "Warm Earth Tones".into(), colors: vec![[0, 0, 0], [255, 255, 255], [128, 64, 32]] };
    let text = palette::write_gpl(&p);
    assert!(text.starts_with("GIMP Palette\n"));
    assert!(text.contains("Name: Warm Earth Tones\n"));
    let back = palette::parse_gpl(&text).expect("written palette parses");
    assert_eq!(back, p);
    println!("gpl round trip ok: {} colors", back.colors.len());
}

#[test]
fn gpl_accepts_comments_tabs_and_spaces() {
    let text = "\u{feff}GIMP Palette\nName: Mixed  Input\nColumns: 4\n# a comment\n\n\
                255\t0\t0\tRed\n  0   255 0   Green with words\n# another\n0 0 255\n";
    let p = palette::parse_gpl(text).expect("parses");
    assert_eq!(p.name, "Mixed  Input");
    assert_eq!(p.colors, vec![[255, 0, 0], [0, 255, 0], [0, 0, 255]]);
}

#[test]
fn gpl_missing_name_gets_a_default() {
    let p = palette::parse_gpl("GIMP Palette\n10 20 30\n").expect("parses");
    assert_eq!(p.name, "Untitled");
    assert_eq!(p.colors, vec![[10, 20, 30]]);
}

#[test]
fn gpl_rejects_bad_input() {
    assert!(palette::parse_gpl("").is_err(), "empty file");
    assert!(palette::parse_gpl("Name: x\n1 2 3\n").is_err(), "no header");
    assert!(palette::parse_gpl("GIMP Palette\n1 2\n").is_err(), "two values");
    assert!(palette::parse_gpl("GIMP Palette\n1 2 300\n").is_err(), "value over 255");
    assert!(palette::parse_gpl("GIMP Palette\n1 2 -3\n").is_err(), "negative value");
}

#[test]
fn hex_round_trip_and_invalid_inputs() {
    assert_eq!(palette::parse_hex("#1a2B3c"), Some([0x1a, 0x2b, 0x3c]));
    assert_eq!(palette::parse_hex("  ff8000 "), Some([255, 128, 0]));
    assert_eq!(palette::format_hex([255, 128, 0]), "#FF8000");
    for c in [[0, 0, 0], [1, 2, 3], [254, 255, 0]] {
        assert_eq!(palette::parse_hex(&palette::format_hex(c)), Some(c));
    }
    for bad in ["", "#", "#12345", "#1234567", "#GG0000", "12 34 56", "#12345g", "#-12345"] {
        assert_eq!(palette::parse_hex(bad), None, "{bad:?} must be rejected");
    }
}

#[test]
fn recent_colors_dedupe_cap_and_order() {
    let mut list = Vec::new();
    palette::push_recent(&mut list, [1, 1, 1]);
    palette::push_recent(&mut list, [2, 2, 2]);
    palette::push_recent(&mut list, [1, 1, 1]);
    assert_eq!(list, vec![[1, 1, 1], [2, 2, 2]], "a repeat moves to the front");
    for i in 0..40u8 {
        palette::push_recent(&mut list, [i, 0, 0]);
    }
    assert_eq!(list.len(), RECENT_CAP);
    assert_eq!(RECENT_CAP, 16);
    assert_eq!(list[0], [39, 0, 0], "most recent first");
    assert_eq!(list[RECENT_CAP - 1], [24, 0, 0], "oldest kept is 16 pushes back");
    println!("recent colors ok: {} entries", list.len());
}

#[test]
fn hsv_round_trip() {
    for c in [[0.2f32, 0.5, 0.9], [0.9, 0.1, 0.1], [0.3, 0.3, 0.3], [0.0, 1.0, 0.5]] {
        let back = palette::hsv_to_rgb(palette::rgb_to_hsv(c));
        for k in 0..3 {
            assert!((back[k] - c[k]).abs() < 1e-5, "{c:?} -> {back:?}");
        }
    }
    assert_eq!(palette::rgb_to_hsv([1.0, 0.0, 0.0])[0], 0.0);
    assert!((palette::rgb_to_hsv([0.0, 0.0, 1.0])[0] - 240.0).abs() < 1e-4);
}

#[test]
fn srgb_to_linear_known_points() {
    assert_eq!(palette::srgb_to_linear(0.0), 0.0);
    assert!((palette::srgb_to_linear(1.0) - 1.0).abs() < 1e-6);
    // sRGB 56/255 is about linear 0.04, the charcoal reference value.
    assert!((palette::srgb_to_linear(56.0 / 255.0) - 0.0395).abs() < 0.002);
}

#[test]
fn pbr_thresholds_for_dielectrics() {
    assert!(palette::pbr_warning([29, 29, 29], 0.0).is_some(), "darker than 30");
    assert!(palette::pbr_warning([30, 30, 30], 0.0).is_none(), "30 is the limit");
    assert!(palette::pbr_warning([240, 240, 240], 0.0).is_none(), "240 is the limit");
    assert!(palette::pbr_warning([241, 241, 241], 0.0).is_some(), "brighter than 240");
    assert!(palette::pbr_warning([20, 20, 20], 0.5).is_some(), "metallic 0.5 is still a dielectric");
}

#[test]
fn pbr_thresholds_for_metals() {
    assert!(palette::pbr_warning([179, 179, 179], 1.0).is_some(), "dark metal");
    assert!(palette::pbr_warning([180, 180, 180], 1.0).is_none(), "180 is the limit");
    assert!(palette::pbr_warning([250, 250, 250], 0.6).is_none(), "bright metal");
    assert!(palette::pbr_warning([20, 20, 20], 0.4).is_some(), "dielectric rule applies below 0.5");
}

#[test]
fn builtin_pbr_reference_is_clean() {
    let p = palette::pbr_reference();
    assert_eq!(p.name, "PBR reference");
    assert!(p.colors.len() >= 10);
    // The built-in values must pass the hint with their own metallic state.
    for (i, c) in p.colors.iter().enumerate() {
        let metallic = if i >= 8 { 1.0 } else { 0.0 };
        assert!(palette::pbr_warning(*c, metallic).is_none(), "{} {:?} trips the hint", i, c);
    }
    assert!(palette::parse_gpl(&palette::write_gpl(&p)).is_ok());
    println!("pbr reference ok: {} colors", p.colors.len());
}
