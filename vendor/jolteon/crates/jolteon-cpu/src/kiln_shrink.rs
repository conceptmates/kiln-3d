//! kiln patch k163: a picture that is made smaller keeps its light.
//!
//! Colour is averaged in linear light, not by its stored numbers: black beside white is half the light (188 in sRGB), not 128,
//! which is a fifth of it. Where a picture is cut out, what is see-through gives no colour to the edge. Normals keep length 1.
//! All other numbers are averaged as they are.
use crate::loaders::JVal;
use jolteon_ir::{linear_to_srgb, srgb_u8_to_linear};
use std::sync::OnceLock;

/// What a picture is for. Used in two ways, it is made smaller for the one further down.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Use {
    /// Roughness, metal, occlusion.
    Numbers,
    Normal,
    Colour,
    /// Colour of a material that is see-through where alpha says so. (Alpha of any other one means nothing in glTF.)
    CutOut,
}

/// What each of `n` pictures is for in `materials`; `source` is the picture of a texture.
pub(crate) fn uses(materials: &[JVal], n: usize, source: impl Fn(usize) -> Option<usize>) -> Vec<Use> {
    let mut all = vec![Use::Numbers; n];
    for m in materials {
        let base = match m.get("alphaMode").and_then(|a| a.as_str()) {
            Some("MASK" | "BLEND") => Use::CutOut,
            _ => Use::Colour,
        };
        let through = m.get("extensions").and_then(|e| e.get("KHR_materials_diffuse_transmission"));
        for (t, is) in [
            (m.get("pbrMetallicRoughness").and_then(|p| p.get("baseColorTexture")), base),
            (m.get("emissiveTexture"), Use::Colour),
            (through.and_then(|d| d.get("diffuseTransmissionColorTexture")), Use::Colour),
            (m.get("normalTexture"), Use::Normal),
        ] {
            let i = t.and_then(|t| t.get("index")).and_then(|i| i.as_usize()).and_then(&source);
            if let Some(u) = i.and_then(|i| all.get_mut(i)) {
                *u = is.max(*u);
            }
        }
    }
    all
}

/// kiln patch k171: the longest side that each of `n` pictures may have: the most that a material with it asks for in
/// `extras.kiln_most`, in pixels. One that says nothing asks for 1024.
pub(crate) fn most(materials: &[JVal], n: usize, source: impl Fn(usize) -> Option<usize>) -> Vec<u32> {
    fn pictures(j: &JVal, to: &mut dyn FnMut(usize)) {
        let JVal::Obj(all) = j else { return };
        for (k, v) in all {
            match v.get("index").and_then(|i| i.as_usize()) {
                Some(i) if k.ends_with("Texture") => to(i),
                _ => pictures(v, to),
            }
        }
    }
    let mut all = vec![0; n];
    for m in materials {
        let says = m.get("extras").and_then(|e| e.get("kiln_most")).and_then(|x| x.as_usize());
        let says = says.map_or(1024, |x| x.clamp(1, 16384) as u32);
        pictures(m, &mut |t| if let Some(x) = source(t).and_then(|i| all.get_mut(i)) { *x = says.max(*x) });
    }
    all.into_iter().map(|x| if x == 0 { 1024 } else { x }).collect()
}

/// sRGB for linear light in 4096 steps: enough that every stored value comes back as it was.
fn to_srgb(light: f32) -> u8 {
    static OF: OnceLock<Vec<u8>> = OnceLock::new();
    let of = OF.get_or_init(|| (0..=4096).map(|i| (linear_to_srgb(i as f32 / 4096.0) * 255.0 + 0.5) as u8).collect());
    of[((light * 4096.0 + 0.5) as usize).min(4096)]
}

/// Halves an RGBA8 picture until no side is longer than `most`. One that fits comes back untouched.
pub(crate) fn shrink(mut w: u32, mut h: u32, mut px: Vec<u8>, most: u32, is: Use) -> (u32, u32, Vec<u8>) {
    while w > most || h > most {
        let (nw, nh) = ((w / 2).max(1), (h / 2).max(1));
        let mut out = vec![0u8; nw as usize * nh as usize * 4];
        for (y, row) in out.chunks_exact_mut(nw as usize * 4).enumerate() {
            let rows = [y * 2, y * 2 + 1].map(|y| y.min(h as usize - 1) * w as usize);
            for (x, o) in row.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                let cols = [x * 2, x * 2 + 1].map(|x| x.min(w as usize - 1));
                let of = [rows[0] + cols[0], rows[0] + cols[1], rows[1] + cols[0], rows[1] + cols[1]];
                *o = one(of.map(|i| [px[i * 4], px[i * 4 + 1], px[i * 4 + 2], px[i * 4 + 3]]), is);
            }
        }
        (w, h, px) = (nw, nh, out);
    }
    (w, h, px)
}

/// The pixel that four become.
fn one(p: [[u8; 4]; 4], is: Use) -> [u8; 4] {
    let sum = |c: usize| p.iter().map(|p| u32::from(p[c])).sum::<u32>();
    let plain = |c: usize| ((sum(c) + 2) >> 2) as u8;
    match is {
        Use::Numbers => [0, 1, 2, 3].map(plain),
        Use::Normal => {
            let v = [0, 1, 2].map(|c| sum(c) as f32 / (4.0 * 127.5) - 1.0);
            let len = v.iter().map(|x| x * x).sum::<f32>().sqrt();
            let v = if len > 1e-3 { v.map(|x| x / len) } else { [0.0, 0.0, 1.0] };
            let [x, y, z] = v.map(|x| ((x + 1.0) * 127.5 + 0.5) as u8);
            [x, y, z, plain(3)]
        }
        Use::Colour | Use::CutOut => {
            // nothing of it can be seen: the colour stays, for whoever blurs it further
            let by_alpha = is == Use::CutOut && sum(3) > 0;
            let weight = p.map(|p| if by_alpha { f32::from(p[3]) } else { 1.0 });
            let all = weight.iter().sum::<f32>();
            let light = |c: usize| p.iter().zip(weight).map(|(p, w)| srgb_u8_to_linear(p[c]) * w).sum::<f32>() / all;
            [to_srgb(light(0)), to_srgb(light(1)), to_srgb(light(2)), plain(3)]
        }
    }
}
