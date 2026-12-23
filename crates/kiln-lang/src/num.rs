//! Number text: shortest forms that parse back to the identical `f32`.

/// Shortest decimal that parses back to `v` (`-0` prints as `0`).
///
/// ```
/// assert_eq!(kiln_lang::num::fmt_f32(0.6000000238418579_f64 as f32), "0.6");
/// assert_eq!(kiln_lang::num::fmt_f32(-0.0), "0");
/// ```
pub fn fmt_f32(v: f32) -> String {
    if v == 0.0 {
        "0".into()
    } else {
        format!("{v}")
    }
}

fn trim(mut s: String) -> String {
    if s.contains('.') {
        while s.ends_with('0') {
            s.pop();
        }
        if s.ends_with('.') {
            s.pop();
        }
    }
    if s == "-0" {
        s = "0".into();
    }
    s
}

/// Shortest decimal `d` of `x` such that `back(d) == target`.
fn shortest(target: f32, x: f64, back: impl Fn(f64) -> f32) -> String {
    if target == 0.0 {
        return "0".into();
    }
    for p in 0..=12 {
        let s = trim(format!("{x:.p$}"));
        if s.parse::<f64>().map(&back) == Ok(target) {
            return s;
        }
    }
    format!("{x}")
}

/// Degrees text for an angle in radians; [`deg_to_rad`] of the text gives back the same `f32`.
///
/// ```
/// use kiln_lang::num::*;
/// let r = 90f64.to_radians() as f32;
/// assert_eq!(fmt_deg(r), "90");
/// assert_eq!(deg_to_rad(fmt_deg(0.6981316804885864).parse().unwrap()), 0.6981316804885864_f64 as f32);
/// ```
pub fn fmt_deg(rad: f32) -> String {
    shortest(rad, (rad as f64).to_degrees(), deg_to_rad)
}

/// Degrees (as written in `.kiln`) to IR radians.
///
/// ```
/// assert_eq!(kiln_lang::num::deg_to_rad(180.0), std::f32::consts::PI);
/// ```
pub fn deg_to_rad(d: f64) -> f32 {
    d.to_radians() as f32
}

/// Sun strength text (Blender W/m²) for an IR illuminance in lux.
///
/// ```
/// assert_eq!(kiln_lang::num::fmt_sun(2732.0), "4");
/// ```
pub fn fmt_sun(lux: f32) -> String {
    shortest(lux, lux as f64 / kiln_ir::LUX_PER_W_M2 as f64, sun_to_lux)
}

/// Blender sun strength (W/m²) to lux.
///
/// ```
/// assert_eq!(kiln_lang::num::sun_to_lux(3.0), 2049.0);
/// ```
pub fn sun_to_lux(w: f64) -> f32 {
    (w * kiln_ir::LUX_PER_W_M2 as f64) as f32
}

/// Blender's name for look `look` under view transform `view`: AgX and Filmic looks are
/// "<view> - <look>" (Blender 4+ rejects the bare name), typed in any case with `_`/`-` for
/// spaces; `contrast` is Medium High Contrast, `none` is None; unknown names are kept.
///
/// ```
/// use kiln_lang::num::look_name;
/// assert_eq!(look_name("AgX", "punchy"), "AgX - Punchy");
/// assert_eq!(look_name("AgX", "contrast"), "AgX - Medium High Contrast");
/// assert_eq!(look_name("AgX", "AgX - High Contrast"), "AgX - High Contrast");
/// assert_eq!(look_name("Filmic", "very_high_contrast"), "Filmic - Very High Contrast");
/// assert_eq!(look_name("Standard", "high-contrast"), "High Contrast");
/// assert_eq!(look_name("Standard", "AgX - Punchy"), "AgX - Punchy");
/// assert_eq!(look_name("AgX", "NONE"), "None");
/// assert_eq!(look_name("AgX", "Mine"), "Mine");
/// ```
pub fn look_name(view: &str, look: &str) -> String {
    const LOOKS: [&str; 9] = [
        "Punchy",
        "Greyscale",
        "Very High Contrast",
        "High Contrast",
        "Medium High Contrast",
        "Base Contrast",
        "Medium Low Contrast",
        "Low Contrast",
        "Very Low Contrast",
    ];
    let words = |t: &str| -> String {
        t.replace(['_', '-'], " ")
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
            .to_lowercase()
    };
    let mut n = words(look);
    // a name typed with its view (AgX - Punchy) keeps that view
    let mut pre = (view == "AgX" || view == "Filmic").then_some(view);
    for (v, name) in [("agx ", "AgX"), ("filmic ", "Filmic")] {
        if let Some(rest) = n.strip_prefix(v) {
            n = rest.to_string();
            pre = Some(name);
        }
    }
    if n == "none" {
        return "None".into();
    }
    if n == "contrast" {
        n = "medium high contrast".into();
    }
    match LOOKS.iter().find(|l| l.to_lowercase() == n) {
        Some(l) => match pre {
            Some(v) => format!("{v} - {l}"),
            None => l.to_string(),
        },
        None => look.to_string(),
    }
}

/// The view transforms there are (Blender's, for an sRGB display).
pub const VIEWS: [&str; 9] = [
    "Standard",
    "Khronos PBR Neutral",
    "AgX",
    "Filmic",
    "Filmic Log",
    "ACES 1.3",
    "ACES 2.0",
    "False Color",
    "Raw",
];

/// Blender's spelling of a view transform name typed in any case, with `_`/`-` for spaces
/// (`standard` -> `Standard`, `agx` -> `AgX`, `filmic_log` -> `Filmic Log`); unknown names are kept.
///
/// ```
/// assert_eq!(kiln_lang::num::view_name("standard"), "Standard");
/// assert_eq!(kiln_lang::num::view_name("AGX"), "AgX");
/// assert_eq!(kiln_lang::num::view_name("khronos-pbr-neutral"), "Khronos PBR Neutral");
/// assert_eq!(kiln_lang::num::view_name("aces"), "ACES 1.3");
/// assert_eq!(kiln_lang::num::view_name("khronos"), "Khronos PBR Neutral");
/// assert_eq!(kiln_lang::num::view_name("Mine"), "Mine");
/// ```
pub fn view_name(s: &str) -> String {
    let key = |x: &str| {
        x.chars()
            .filter(|c| c.is_ascii_alphanumeric())
            .collect::<String>()
            .to_lowercase()
    };
    let k = match key(s).as_str() {
        "aces" => "aces13".into(),
        "khronos" | "neutral" | "pbrneutral" => "khronospbrneutral".into(),
        k => k.to_string(),
    };
    VIEWS
        .iter()
        .find(|v| key(v) == k)
        .map_or_else(|| s.to_string(), |v| v.to_string())
}

/// sRGB hex (`#rrggbb` or `#rrggbbaa`) to linear RGBA.
///
/// ```
/// let c = kiln_lang::num::hex_to_linear("#ffffff").unwrap();
/// assert_eq!(c, [1.0, 1.0, 1.0, 1.0]);
/// ```
pub fn hex_to_linear(s: &str) -> Option<[f32; 4]> {
    let h = s.strip_prefix('#')?;
    if !(h.len() == 6 || h.len() == 8) || !h.chars().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    let byte = |i: usize| {
        u8::from_str_radix(&h[i..i + 2], 16)
            .ok()
            .map(|b| b as f64 / 255.0)
    };
    let lin = |c: f64| {
        if c <= 0.04045 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        }
    };
    let a = if h.len() == 8 { byte(6)? } else { 1.0 };
    Some([
        lin(byte(0)?) as f32,
        lin(byte(2)?) as f32,
        lin(byte(4)?) as f32,
        a as f32,
    ])
}

/// Linear RGB to the nearest sRGB hex colour.
///
/// ```
/// use kiln_lang::num::{hex_to_linear, linear_to_hex};
/// let c = hex_to_linear("#ff8a02").unwrap();
/// assert_eq!(linear_to_hex([c[0], c[1], c[2]]), "#ff8a02");
/// ```
pub fn linear_to_hex(c: [f32; 3]) -> String {
    let b = c.map(|v| {
        let v = v as f64;
        let s = if v <= 0.0031308 {
            v * 12.92
        } else {
            1.055 * v.powf(1.0 / 2.4) - 0.055
        };
        (s * 255.0).round().clamp(0.0, 255.0) as u8
    });
    format!("#{:02x}{:02x}{:02x}", b[0], b[1], b[2])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn angles_roundtrip_exactly() {
        let mut x = 0.000123f32;
        for _ in 0..2000 {
            for v in [x, -x, x * 7.3] {
                let s = fmt_deg(v);
                assert_eq!(deg_to_rad(s.parse().unwrap()), v, "{v} -> {s}");
                let s = fmt_sun(v);
                assert_eq!(sun_to_lux(s.parse().unwrap()), v, "{v} -> {s}");
                assert_eq!(fmt_f32(v).parse::<f32>().unwrap(), v);
            }
            x = x * 1.0137 + 0.0003;
        }
    }
}
