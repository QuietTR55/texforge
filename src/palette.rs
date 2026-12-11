//! Color helpers for the painter: hex text, GIMP `.gpl` palettes, the recent-colors list, HSV
//! and sRGB/linear conversion, the built-in PBR reference palette and the PBR base color check.
//! Plain data and CPU code, no UI and no GPU.

use serde::{Deserialize, Serialize};

/// An 8-bit sRGB color.
pub type Rgb8 = [u8; 3];

/// How many distinct recent colors are kept.
pub const RECENT_CAP: usize = 16;

/// A named list of sRGB swatches.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Palette {
    pub name: String,
    pub colors: Vec<Rgb8>,
}

/// Converts a brush or material color (sRGB, 0..1) to 8 bits, rounding like the color picker.
pub fn to_rgb8(c: [f32; 3]) -> Rgb8 {
    c.map(|v| (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u8)
}

/// Converts 8-bit sRGB back to 0..1 sRGB floats.
pub fn from_rgb8(c: Rgb8) -> [f32; 3] {
    c.map(|v| v as f32 / 255.0)
}

/// Parses `#RRGGBB` (the `#` is optional, case does not matter). Anything else is `None`.
pub fn parse_hex(text: &str) -> Option<Rgb8> {
    let s = text.trim();
    let s = s.strip_prefix('#').unwrap_or(s);
    if s.len() != 6 || !s.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let v = |i: usize| u8::from_str_radix(&s[i..i + 2], 16).ok();
    Some([v(0)?, v(2)?, v(4)?])
}

/// Formats a color as `#RRGGBB`.
pub fn format_hex(c: Rgb8) -> String {
    format!("#{:02X}{:02X}{:02X}", c[0], c[1], c[2])
}

/// sRGB transfer curve to linear light, for one 0..1 value.
pub fn srgb_to_linear(v: f32) -> f32 {
    if v <= 0.04045 {
        v / 12.92
    } else {
        ((v + 0.055) / 1.055).powf(2.4)
    }
}

/// Hue (0..360), saturation and value (0..1) of an sRGB color.
pub fn rgb_to_hsv(c: [f32; 3]) -> [f32; 3] {
    let [r, g, b] = c;
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let d = max - min;
    let h = if d <= f32::EPSILON {
        0.0
    } else if max == r {
        60.0 * (((g - b) / d) % 6.0)
    } else if max == g {
        60.0 * ((b - r) / d + 2.0)
    } else {
        60.0 * ((r - g) / d + 4.0)
    };
    let h = if h < 0.0 { h + 360.0 } else { h };
    let s = if max <= f32::EPSILON { 0.0 } else { d / max };
    [h, s, max]
}

/// The inverse of `rgb_to_hsv`.
pub fn hsv_to_rgb(hsv: [f32; 3]) -> [f32; 3] {
    let [h, s, v] = hsv;
    let h = h.rem_euclid(360.0) / 60.0;
    let c = v * s;
    let x = c * (1.0 - (h % 2.0 - 1.0).abs());
    let m = v - c;
    let (r, g, b) = match h as u32 {
        0 => (c, x, 0.0),
        1 => (x, c, 0.0),
        2 => (0.0, c, x),
        3 => (0.0, x, c),
        4 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    [r + m, g + m, b + m]
}

/// Moves `c` to the front of a most-recent-first list. Duplicates are removed and the list
/// keeps at most `RECENT_CAP` entries.
pub fn push_recent(list: &mut Vec<Rgb8>, c: Rgb8) {
    list.retain(|&x| x != c);
    list.insert(0, c);
    list.truncate(RECENT_CAP);
}

/// Parses a GIMP palette file. The first non-blank line must be `GIMP Palette`. `Name:` and
/// `Columns:` headers are read (a missing name becomes "Untitled"), `#` starts a comment, and
/// each color line is `R G B` with optional tab or space separated text after it (ignored).
pub fn parse_gpl(text: &str) -> Result<Palette, String> {
    let text = text.trim_start_matches('\u{feff}');
    let mut lines = text.lines().enumerate().map(|(i, l)| (i + 1, l.trim())).filter(|(_, l)| !l.is_empty());
    match lines.next() {
        Some((_, "GIMP Palette")) => {}
        Some((n, _)) => return Err(format!("line {n}: missing the \"GIMP Palette\" header")),
        None => return Err("the file is empty".into()),
    }
    let mut name = None;
    let mut colors = Vec::new();
    for (n, line) in lines {
        if line.starts_with('#') {
            continue;
        }
        if let Some(v) = header_value(line, "Name:") {
            name = Some(v.to_string());
            continue;
        }
        if header_value(line, "Columns:").is_some() {
            continue;
        }
        let mut parts = line.split_whitespace();
        let mut channel = || -> Result<u8, String> {
            let t = parts.next().ok_or_else(|| format!("line {n}: expected three values"))?;
            t.parse::<u8>().map_err(|_| format!("line {n}: {t:?} is not a value from 0 to 255"))
        };
        let rgb = [channel()?, channel()?, channel()?];
        colors.push(rgb);
    }
    let name = name.filter(|s| !s.is_empty()).unwrap_or_else(|| "Untitled".into());
    Ok(Palette { name, colors })
}

fn header_value<'a>(line: &'a str, key: &str) -> Option<&'a str> {
    let rest = line.strip_prefix(key).or_else(|| line.strip_prefix(&key.to_lowercase()))?;
    Some(rest.trim())
}

/// Writes a palette as a GIMP `.gpl` file. Colors have no names of their own.
pub fn write_gpl(p: &Palette) -> String {
    let name = p.name.replace(['\n', '\r'], " ");
    let name = if name.trim().is_empty() { "Untitled" } else { name.trim() };
    let mut out = format!("GIMP Palette\nName: {name}\nColumns: 0\n# Written by TexForge\n");
    for c in &p.colors {
        out.push_str(&format!("{:>3} {:>3} {:>3}\tswatch\n", c[0], c[1], c[2]));
    }
    out
}

/// The built-in PBR reference palette: dielectric base colors and metal F0 values. The metal
/// values are linear F0 figures from the common PBR tables, converted to sRGB.
pub fn pbr_reference() -> Palette {
    let colors: Vec<Rgb8> = vec![
        // Dielectrics (sRGB, mean between about 30 and 240).
        [56, 56, 56],    // charcoal, linear 0.04
        [237, 237, 237], // fresh snow, linear 0.85
        [224, 172, 150], // skin, light
        [120, 80, 62],   // skin, dark
        [150, 110, 70],  // wood, oak
        [70, 52, 36],    // wood, dark walnut
        [150, 150, 147], // concrete
        [56, 58, 60],    // asphalt
        // Metals (F0, sRGB; all brighter than 180).
        [195, 197, 199], // iron
        [255, 220, 145], // gold
        [249, 212, 193], // copper
        [245, 246, 246], // aluminum
        [254, 248, 241], // silver
    ];
    Palette { name: "PBR reference".into(), colors }
}

/// The PBR base color hint: a warning for a dielectric (metallic <= 0.5) darker than about 30
/// sRGB or brighter than about 240, or a metal (metallic > 0.5) darker than about 180. The
/// brightness of a color is the mean of its three sRGB channels.
pub fn pbr_warning(color: Rgb8, metallic: f32) -> Option<&'static str> {
    let mean = (color[0] as f32 + color[1] as f32 + color[2] as f32) / 3.0;
    if metallic > 0.5 {
        (mean < 180.0).then_some("Metal base color is darker than ~180 sRGB (metal F0 is bright)")
    } else if mean < 30.0 {
        Some("Dielectric base color is darker than ~30 sRGB (too dark for real materials)")
    } else if mean > 240.0 {
        Some("Dielectric base color is brighter than ~240 sRGB (too bright for real materials)")
    } else {
        None
    }
}
