//! `mat X openpbr ...`: a material in the words of OpenPBR 1.1 (Academy Software Foundation), turned into Kiln's own keys.
//! Lengths are centimetres, the film is in micrometres, light in nits, as in that specification.

use crate::lex::Tok;
use crate::num::fmt_f32;
use crate::parse::{p_num, p_vec};
use crate::Error;

/// Every input with one number, and its default.
const NUM: &[(&str, f32)] = &[
    ("base_weight", 1.0),
    ("base_diffuse_roughness", 0.0),
    ("base_metalness", 0.0),
    ("specular_weight", 1.0),
    ("specular_roughness", 0.3),
    ("specular_roughness_anisotropy", 0.0),
    ("specular_ior", 1.5),
    ("transmission_weight", 0.0),
    ("transmission_depth", 0.0),
    ("transmission_dispersion_scale", 0.0),
    ("transmission_dispersion_abbe_number", 20.0),
    ("subsurface_weight", 0.0),
    ("subsurface_radius", 1.0),
    ("subsurface_scatter_anisotropy", 0.0),
    ("coat_weight", 0.0),
    ("coat_roughness", 0.0),
    ("coat_ior", 1.6),
    ("coat_darkening", 1.0),
    ("fuzz_weight", 0.0),
    ("fuzz_roughness", 0.5),
    ("thin_film_weight", 0.0),
    ("thin_film_thickness", 0.5),
    ("thin_film_ior", 1.4),
    ("emission_luminance", 0.0),
    ("geometry_opacity", 1.0),
];

/// Every input with a colour, and its default.
const RGB: &[(&str, [f32; 3])] = &[
    ("base_color", [0.8; 3]),
    ("specular_color", [1.0; 3]),
    ("transmission_color", [1.0; 3]),
    ("subsurface_color", [0.8; 3]),
    ("subsurface_radius_scale", [1.0, 0.5, 0.25]),
    ("coat_color", [1.0; 3]),
    ("fuzz_color", [1.0; 3]),
    ("emission_color", [1.0; 3]),
];

/// Inputs Kiln has nothing for, and what to write instead.
const NOT: &[(&str, &str)] = &[
    ("transmission_scatter", "leave it out; for milky things use subsurface_weight=1"),
    ("transmission_scatter_anisotropy", "leave it out"),
    ("coat_roughness_anisotropy", "leave it out: the coat is equally rough both ways"),
    ("geometry_thin_walled", "leave it out; for window panes add shadow=clear"),
    ("geometry_normal", "use normal_tex=\"file.png\""),
    ("geometry_tangent", "use aniso_rot=<degrees>"),
    ("geometry_coat_normal", "use clearcoat_normal_tex=\"file.png\""),
    ("geometry_coat_tangent", "leave it out"),
];

/// Light in nits that counts as strength 1: one watt per steradian and square metre at the eye's best wavelength.
const NITS: f32 = 683.0;

type Line = (Vec<Tok>, Vec<(Tok, Tok)>);

fn mix(a: [f32; 3], b: [f32; 3], t: f32) -> [f32; 3] {
    [0, 1, 2].map(|i| a[i] + (b[i] - a[i]) * t)
}

/// The words and keys of a `mat` line without `openpbr`; `None` when the line does not have that word.
pub(crate) fn native(pos: &[Tok], kv: &[(Tok, Tok)], no: usize, errs: &mut Vec<Error>) -> Option<Line> {
    let word = pos.get(1).filter(|t| t.text == "openpbr")?;
    let mut nums: Vec<(&str, f32)> = NUM.to_vec();
    let mut rgbs: Vec<(&str, [f32; 3])> = RGB.to_vec();
    let mut set: Vec<&str> = vec![];
    let mut rest: Vec<(Tok, Tok)> = vec![];
    for (k, v) in kv {
        let key = k.text.as_str();
        let once = |set: &mut Vec<&str>, errs: &mut Vec<Error>, name: &'static str| {
            if set.contains(&name) {
                errs.push(Error::new(no, k.col, format!("'{name}' given twice"), "keep one"));
            }
            set.push(name);
        };
        if let Some(i) = NUM.iter().position(|n| n.0 == key) {
            once(&mut set, errs, NUM[i].0);
            match p_num(v, no) {
                Ok(x) => nums[i].1 = x,
                Err(e) => errs.push(e),
            }
        } else if let Some(i) = RGB.iter().position(|n| n.0 == key) {
            once(&mut set, errs, RGB[i].0);
            match p_vec(v, no, &[3], key) {
                Ok(c) => rgbs[i].1 = [c[0], c[1], c[2]],
                Err(e) => errs.push(e),
            }
        } else if let Some((_, hint)) = NOT.iter().find(|n| n.0 == key) {
            errs.push(Error::new(no, k.col, format!("Kiln has no {key}"), *hint));
        } else {
            rest.push((k.clone(), v.clone()));
        }
    }
    let n = |k: &str| nums.iter().find(|x| x.0 == k).map_or(0.0, |x| x.1);
    let c = |k: &str| rgbs.iter().find(|x| x.0 == k).map_or([0.0; 3], |x| x.1);
    let w = |k: &str| n(k).clamp(0.0, 1.0);

    let mut out: Vec<(&str, String)> = vec![];
    let mut num = |k: &'static str, v: f32| out.push((k, fmt_f32(v)));

    // Kiln has one colour where OpenPBR has three: they are mixed by how much of the surface each has
    let (metal, clear, inside) = (w("base_metalness"), w("transmission_weight"), w("subsurface_weight"));
    let matte = mix(c("base_color").map(|x| x * n("base_weight")), c("subsurface_color"), inside * (1.0 - metal));
    let base = mix(matte, c("transmission_color"), clear * (1.0 - metal));

    num("metal", metal);
    // OpenPBR stretches the highlight a little differently: the same two widths in Blender's words
    let aniso = w("specular_roughness_anisotropy").min(0.9);
    let thin = 1.0 - aniso;
    num("rough", w("specular_roughness") * (2.0 * thin / (1.0 + thin * thin)).powf(0.25));
    if aniso > 0.0 {
        num("aniso", aniso / 0.9);
    }
    // the weight scales what the surface mirrors seen straight on; above 1 only a higher index can do that
    let (ior, weight) = (n("specular_ior").clamp(1.0, 3.0), n("specular_weight").max(0.0));
    if weight > 1.0 {
        let e = (((ior - 1.0) / (ior + 1.0)) * weight.sqrt()).min(0.9);
        num("ior", (1.0 + e) / (1.0 - e));
    } else {
        num("ior", ior);
        num("specular", weight);
    }
    if n("base_diffuse_roughness") > 0.0 {
        num("diffuse_rough", w("base_diffuse_roughness"));
    }
    if clear > 0.0 {
        num("transmission", clear);
        if n("transmission_depth") > 0.0 {
            num("glass_depth", n("transmission_depth") * 0.01);
        }
        if n("transmission_dispersion_scale") > 0.0 {
            num("dispersion", 20.0 * n("transmission_dispersion_scale") / n("transmission_dispersion_abbe_number").max(1.0));
        }
    }
    if inside > 0.0 {
        num("subsurface", inside);
        num("subsurface_anisotropy", n("subsurface_scatter_anisotropy"));
    }
    if w("coat_weight") > 0.0 {
        num("clearcoat", w("coat_weight"));
        num("clearcoat_rough", w("coat_roughness"));
        num("clearcoat_ior", n("coat_ior"));
        num("clearcoat_dark", w("coat_darkening"));
    }
    if w("fuzz_weight") > 0.0 {
        num("sheen", w("fuzz_weight"));
        num("sheen_rough", w("fuzz_roughness"));
    }
    if w("thin_film_weight") > 0.0 && n("thin_film_thickness") > 0.0 {
        num("film", n("thin_film_thickness") * 1000.0);
        num("film_ior", n("thin_film_ior"));
        num("film_weight", w("thin_film_weight"));
    }
    if n("emission_luminance") > 0.0 {
        num("emit_strength", n("emission_luminance") / NITS);
    }

    let rgb = |v: [f32; 3]| v.map(fmt_f32).join(",");
    let opacity = w("geometry_opacity");
    out.push(("base", if opacity < 1.0 { format!("{},{}", rgb(base), fmt_f32(opacity)) } else { rgb(base) }));
    if opacity < 1.0 {
        out.push(("alpha", "blend".into()));
    }
    if c("specular_color") != [1.0; 3] {
        out.push(("specular_color", rgb(c("specular_color"))));
    }
    if inside > 0.0 {
        let r = c("subsurface_radius_scale").map(|s| (s * n("subsurface_radius") * 0.01).max(0.0));
        out.push(("subsurface_radius", rgb(r)));
    }
    if w("coat_weight") > 0.0 && c("coat_color") != [1.0; 3] {
        out.push(("clearcoat_color", rgb(c("coat_color"))));
    }
    if w("fuzz_weight") > 0.0 && c("fuzz_color") != [1.0; 3] {
        out.push(("sheen_color", rgb(c("fuzz_color"))));
    }
    if n("emission_luminance") > 0.0 {
        out.push(("emit", rgb(c("emission_color"))));
    }

    // a key in Kiln's own words on the same line goes before what comes from the specification
    let sc = crate::schema::schema("mat");
    let canon = |k: &str| sc.map_or(k.to_string(), |s| s.canon(k).to_string());
    let own: Vec<String> = rest.iter().map(|(k, _)| canon(&k.text)).collect();
    let tok = |text: String| Tok { text, col: word.col };
    let made = out.into_iter().filter(|(k, _)| !own.iter().any(|o| o == k)).map(|(k, v)| (tok(k.into()), tok(v)));
    let made: Vec<(Tok, Tok)> = made.collect();
    rest.extend(made);
    let words = pos.iter().take(1).chain(pos.iter().skip(2)).cloned().collect();
    Some((words, rest))
}

/// A `mat X openpbr ...` line in Kiln's own keys; `None` when it is not one, or has something wrong in it.
pub(crate) fn line(l: &str) -> Option<String> {
    use crate::lex::{atoms, tokenize, Atom};
    if !l.contains("openpbr") {
        return None;
    }
    let (mut pos, mut kv) = (vec![], vec![]);
    for a in atoms(tokenize(l, 1).ok()?) {
        match a {
            Atom::Pos(t) => pos.push(t),
            Atom::Kv(k, v) => kv.push((k, v)),
        }
    }
    let kw = pos.first()?.text.clone();
    if kw != "mat" && kw != "material" {
        return None;
    }
    let mut errs = vec![];
    let (pos, kv) = native(&pos[1..], &kv, 1, &mut errs)?;
    let words = pos.into_iter().map(|t| t.text).chain(kv.into_iter().map(|(k, v)| format!("{}={}", k.text, v.text)));
    errs.is_empty().then(|| std::iter::once(kw).chain(words).collect::<Vec<_>>().join(" "))
}
