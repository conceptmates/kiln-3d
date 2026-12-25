//! Picture layers as one OpenEXR file that Blender, Nuke and Resolve read as passes, and each one as a picture.
//!
//! Channels are `ViewLayer.<Pass>.<X>`, with the pass names Blender 5.3 writes where it has the same pass: `Combined`,
//! `Depth`, `Normal`, `Emission`, `Environment`, `Shadow`; `Color` and `Light` are Kiln's. Objects and materials are
//! Cryptomatte: `CryptoObject`, `CryptoAsset` (by the topmost parent) and `CryptoMaterial`, with their names in the
//! header.
use crate::Error;
use exr::prelude::*;

/// Things one pixel can show at most: three Cryptomatte levels.
pub const RANKS: usize = 6;

/// Pixels of a layer, top row first.
#[derive(Clone, Copy, Debug)]
pub enum Px<'a> {
    /// Scene-linear RGBA, or x, y, z.
    Color(&'a [[f32; 4]]),
    /// Metres of depth, or a mask.
    Value(&'a [f32]),
    /// What a pixel shows, most of it first: (place in the names + 1, share in 1/65535); 0 = nothing more.
    Cover(&'a [String], &'a [[[u16; 2]; RANKS]]),
}

const VIEW: &str = "ViewLayer";

/// The pass a layer is in the file, and its channels.
fn pass(name: &str) -> (String, &'static [&'static str]) {
    let rgb: &[&str] = &["R", "G", "B"];
    match name {
        "picture" => ("Combined".into(), &["R", "G", "B", "A"]),
        "depth" => ("Depth".into(), &["Z"]),
        "normal" => ("Normal".into(), &["X", "Y", "Z"]),
        "color" => ("Color".into(), rgb),
        "glow" => ("Emission".into(), rgb),
        "sky" => ("Environment".into(), rgb),
        "light" => ("Light".into(), rgb),
        "shadow" => ("Shadow".into(), rgb),
        "object" => ("CryptoObject".into(), &[]),
        "group" => ("CryptoAsset".into(), &[]),
        "material" => ("CryptoMaterial".into(), &[]),
        n => (n.replace([':', '.'], "_"), &["A"]),
    }
}

/// MurmurHash3, 32 bits, seed 0: the hash Cryptomatte names things by.
fn murmur3(b: &[u8]) -> u32 {
    let mix = |k: u32| k.wrapping_mul(0xcc9e_2d51).rotate_left(15).wrapping_mul(0x1b87_3593);
    let mut h = 0u32;
    let (words, rest) = b.as_chunks::<4>();
    for w in words {
        h = (h ^ mix(u32::from_le_bytes(*w))).rotate_left(13).wrapping_mul(5).wrapping_add(0xe654_6b64);
    }
    if !rest.is_empty() {
        h ^= mix(rest.iter().rev().fold(0, |k, v| k << 8 | u32::from(*v)));
    }
    h ^= b.len() as u32;
    h = (h ^ h >> 16).wrapping_mul(0x85eb_ca6b);
    h = (h ^ h >> 13).wrapping_mul(0xc2b2_ae35);
    h ^ h >> 16
}

/// The number of a name, as bits of a float that is neither a denormal, infinite nor NaN.
fn crypto_id(name: &str) -> u32 {
    let h = murmur3(name.as_bytes());
    h & 0x807f_ffff | (h >> 23 & 255).clamp(1, 254) << 23
}

/// The header entries of a Cryptomatte: only names the picture shows.
fn crypto_head(pass: &str, names: &[String], px: &[[[u16; 2]; RANKS]]) -> Vec<(String, String)> {
    let mut seen = vec![false; names.len() + 1];
    px.iter().flatten().for_each(|r| seen[r[0] as usize] = true);
    let quoted = |n: &str| n.replace('\\', "\\\\").replace('"', "\\\"");
    let list: Vec<String> =
        names.iter().enumerate().filter(|(k, _)| seen[k + 1]).map(|(_, n)| format!("\"{}\":\"{:08x}\"", quoted(n), crypto_id(n))).collect();
    let name = format!("{VIEW}.{pass}");
    let key = format!("cryptomatte/{}", &format!("{:08x}", murmur3(name.as_bytes()))[..7]);
    let all = [("name", name), ("hash", "MurmurHash3_32".into()), ("conversion", "uint32_to_float32".into()), ("manifest", format!("{{{}}}", list.join(",")))];
    all.into_iter().map(|(k, v)| (format!("{key}/{k}"), v)).collect()
}

/// One file with all layers: half floats; depth and Cryptomatte in full. ZIP, without loss.
///
/// ```
/// use kiln_files::layers::{exr, Px};
/// let b = exr(1, 1, &[("picture", Px::Color(&[[2.0, 0.5, 0.0, 1.0]])), ("depth", Px::Value(&[3.5]))]).unwrap();
/// assert_eq!(&b[..4], [0x76, 0x2f, 0x31, 0x01]);
/// ```
pub fn exr(w: u32, h: u32, layers: &[(&str, Px)]) -> std::result::Result<Vec<u8>, Error> {
    let n = w as usize * h as usize;
    let mut list = SmallVec::new();
    let mut head = LayerAttributes { software_name: Some("Kiln".into()), ..Default::default() };
    // an EXR text is bytes: UTF-8 as it is
    let text = |s: &str| Text::new_or_panic(s.bytes().map(char::from).collect::<String>());
    for (name, px) in layers {
        let (pass, letters) = pass(name);
        let len = match px {
            Px::Color(p) => p.len(),
            Px::Value(p) => p.len(),
            Px::Cover(_, p) => p.len(),
        };
        if len != n {
            return Err(Error(format!("layer {name}: {len} pixels, not {w} x {h}")));
        }
        if let Px::Cover(names, px) = px {
            let ids: Vec<f32> = std::iter::once(0.0).chain(names.iter().map(|n| f32::from_bits(crypto_id(n)))).collect();
            // two things a level; a level nobody needs is left out
            let used = (1..RANKS / 2).filter(|l| px.iter().any(|p| p[l * 2][0] != 0)).max().unwrap_or(0) + 1;
            for l in 0..used {
                for (k, c) in ["r", "g", "b", "a"].iter().enumerate() {
                    let r = l * 2 + k / 2;
                    let v = if k % 2 == 0 {
                        px.iter().map(|p| ids[p[r][0] as usize]).collect()
                    } else {
                        px.iter().map(|p| f32::from(p[r][1]) / 65535.0).collect()
                    };
                    list.push(AnyChannel::new(text(&format!("{VIEW}.{pass}{l:02}.{c}")), FlatSamples::F32(v)));
                }
            }
            for (k, v) in crypto_head(&pass, names, px) {
                head.other.insert(text(&k), AttributeValue::Text(text(&v)));
            }
            continue;
        }
        for (k, c) in letters.iter().enumerate() {
            let v: Vec<f32> = match px {
                Px::Color(p) => p.iter().map(|p| p[k]).collect(),
                Px::Value(p) => p.to_vec(),
                Px::Cover(..) => continue,
            };
            let v = match *name {
                "depth" => FlatSamples::F32(v),
                _ => FlatSamples::F16(v.iter().map(|x| f16::from_f32(x.clamp(-65504.0, 65504.0))).collect()),
            };
            list.push(AnyChannel::new(text(&format!("{VIEW}.{pass}.{c}")), v));
        }
    }
    let how = Encoding { compression: Compression::ZIP16, blocks: Blocks::ScanLines, line_order: LineOrder::Increasing };
    let l = Layer::new((w as usize, h as usize), head, how, AnyChannels::sort(list));
    let mut out = std::io::Cursor::new(vec![]);
    Image::from_layer(l).write().to_buffered(&mut out).map_err(|e| Error(format!("exr: {e}")))?;
    Ok(out.into_inner())
}

/// The `Depth` layer of an OpenEXR file, or its only channel: width, height, and the distances from the top row down.
///
/// ```
/// use kiln_files::layers::{depth, exr, Px};
/// let z = [1.5f32, 2.0, 1e10, 4.0];
/// let f = exr(2, 2, &[("picture", Px::Color(&[[0.5; 4]; 4])), ("depth", Px::Value(&z))]).unwrap();
/// assert_eq!(depth(&f).unwrap(), (2, 2, z.to_vec()));
/// let f = exr(2, 2, &[("picture", Px::Color(&[[0.5; 4]; 4]))]).unwrap();
/// assert!(depth(&f).unwrap_err().contains("layers=depth"));
/// ```
pub fn depth(file: &[u8]) -> std::result::Result<(usize, usize, Vec<f32>), String> {
    let all = read().no_deep_data().largest_resolution_level().all_channels().all_layers().all_attributes();
    let i = all.from_buffered(std::io::Cursor::new(file)).map_err(|e| e.to_string())?;
    let one = i.layer_data.len() == 1 && i.layer_data[0].channel_data.list.len() == 1;
    for l in &i.layer_data {
        let layer = l.attributes.layer_name.as_ref().map(|n| n.to_string()).unwrap_or_default();
        for c in &l.channel_data.list {
            let name = format!("{layer}.{}", c.name);
            let last = name.rsplit('.').next().unwrap_or_default();
            if one || last == "Z" && (name.contains("Depth") || name == ".Z") || last == "Depth" {
                return Ok((l.size.0, l.size.1, c.sample_data.values_as_f32().collect()));
            }
        }
    }
    Err("no depth in it: `render layers=depth` writes it".into())
}

/// A layer as RGBA8 to look at: depth from white (near) to black (far), normals as colours, objects and materials each
/// in a colour of its own, light by 1 - e^-light, so that bright places keep their shape.
///
/// ```
/// use kiln_files::layers::{view, Px};
/// assert_eq!(view("depth", Px::Value(&[2.0, 3.0, 1e10])), [255, 255, 255, 255, 38, 38, 38, 255, 0, 0, 0, 255]);
/// assert_eq!(view("normal", Px::Color(&[[0.0, 0.0, 1.0, 1.0]])), [128, 128, 255, 255]);
/// assert_eq!(view("picture", Px::Color(&[[0.5, 0.5, 0.0, 0.5], [0.0; 4]])), [255, 255, 0, 128, 0, 0, 0, 0]);
/// assert_eq!(view("light", Px::Color(&[[0.0, 1.0, 3.0, 1.0]])), [0, 208, 249, 255]);
/// ```
pub fn view(name: &str, px: Px) -> Vec<u8> {
    let b = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
    let srgb = |v: f32| b(if v <= 0.003_130_8 { v * 12.92 } else { 1.055 * v.powf(1.0 / 2.4) - 0.055 });
    match px {
        Px::Color(p) if name == "normal" => {
            let one = |p: &[f32; 4]| if p[..3] == [0.0; 3] { [0, 0, 0, 255] } else { [b(p[0] * 0.5 + 0.5), b(p[1] * 0.5 + 0.5), b(p[2] * 0.5 + 0.5), 255] };
            p.iter().flat_map(one).collect()
        }
        Px::Color(p) if name == "light" => p.iter().flat_map(|p| [0, 1, 2, 3].map(|k| if k < 3 { srgb(1.0 - (-p[k]).exp()) } else { 255 })).collect(),
        // a PNG has the colour by itself, not mixed with black by its alpha
        Px::Color(p) if name == "picture" => {
            let one = |p: &[f32; 4]| [0, 1, 2, 3].map(|k| if k == 3 { b(p[3]) } else { srgb(p[k] / if p[3] > 1e-4 { p[3] } else { 1.0 }) });
            p.iter().flat_map(one).collect()
        }
        Px::Color(p) => p.iter().flat_map(|p| [srgb(p[0]), srgb(p[1]), srgb(p[2]), 255]).collect(),
        Px::Value(p) if name == "depth" => {
            let hit = || p.iter().copied().filter(|d| *d < 1e9);
            let (lo, hi) = (hit().fold(f32::MAX, f32::min), hit().fold(f32::MIN, f32::max));
            // what is there stays off the black of nothing
            let g = |d: f32| if d < 1e9 { b(1.0 - 0.85 * (d - lo) / (hi - lo).max(1e-6)) } else { 0 };
            p.iter().flat_map(|d| [g(*d), g(*d), g(*d), 255]).collect()
        }
        Px::Value(p) => p.iter().flat_map(|v| [b(*v), b(*v), b(*v), 255]).collect(),
        Px::Cover(names, p) => {
            // a hue by the golden angle, so that neighbours in the list differ
            let hue = |k: usize| {
                let t = k as f32 * 0.618_034;
                [0.0, 1.0 / 3.0, 2.0 / 3.0].map(|o| 0.5 + 0.45 * (std::f32::consts::TAU * (t + o)).cos() * if k.is_multiple_of(2) { 1.0 } else { 0.6 })
            };
            let all: Vec<[f32; 3]> = std::iter::once([0.0; 3]).chain((0..names.len()).map(hue)).collect();
            let one = |p: &[[u16; 2]; RANKS]| {
                let mut c = [0.0f32; 3];
                for r in p {
                    c.iter_mut().zip(all[r[0] as usize]).for_each(|(c, a)| *c += a * f32::from(r[1]) / 65535.0);
                }
                [b(c[0]), b(c[1]), b(c[2]), 255]
            };
            p.iter().flat_map(one).collect()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Numbers Blender 5.3 wrote for these names.
    #[test]
    fn names_have_blenders_numbers() {
        for (n, h) in [("Cube", 0xa8fc_e865), ("Light", 0xc77d_43e5), ("World", 0x8940_8cc1), ("object", 0x055e_c73d), ("default_surface", 0x78d0_5529)] {
            assert_eq!((murmur3(n.as_bytes()), crypto_id(n)), (h, h), "{n}");
        }
        assert_eq!((murmur3(b"ViewLayer.CryptoObject") >> 4, murmur3(b"ViewLayer.CryptoMaterial") >> 4), (0x542_cafa, 0xc7d_bf5e));
        // a number that is no float is moved to the nearest that is
        assert!((0..4000).map(|k| f32::from_bits(crypto_id(&format!("o{k}")))).all(f32::is_normal));
    }

    #[test]
    fn a_file_has_every_layer_by_name() {
        let (pic, depth, mask) = ([[4.0, 0.5, 0.25, 1.0]; 6], [1.5, 2.0, 2.5, 3.0, 1e10, 1e10], [0.0, 0.5, 1.0, 1.0, 0.0, 0.0]);
        let names = ["Chair".to_string(), "Käfer \"2\"".to_string(), "Hidden".to_string()];
        let mut on = [[[0u16; 2]; RANKS]; 6];
        on[1] = [[2, 49151], [1, 16384], [0; 2], [0; 2], [0; 2], [0; 2]];
        let all = [("picture", Px::Color(&pic)), ("normal", Px::Color(&pic)), ("depth", Px::Value(&depth)), ("mask:Body.001", Px::Value(&mask)), ("object", Px::Cover(&names, &on))];
        let b = exr(3, 2, &all).unwrap();
        let r = read().no_deep_data().largest_resolution_level().all_channels().first_valid_layer().all_attributes();
        let i = r.from_buffered(std::io::Cursor::new(b)).unwrap();
        let get = |n: &str| -> Vec<f32> {
            let c = i.layer_data.channel_data.list.iter().find(|c| c.name.eq(&format!("ViewLayer.{n}")));
            c.unwrap_or_else(|| panic!("{n}")).sample_data.values_as_f32().collect()
        };
        assert_eq!(i.layer_data.channel_data.list.len(), 13);
        assert_eq!((get("Combined.R")[0], get("Normal.Y")[5]), (4.0, 0.5));
        assert_eq!((get("Depth.Z"), get("mask_Body_001.A")), (depth.to_vec(), mask.to_vec()));
        assert_eq!(get("CryptoObject00.b")[1].to_bits(), crypto_id("Chair"));
        assert!((get("CryptoObject00.a")[1] - 0.25).abs() < 1e-4 && get("CryptoObject00.r")[0] == 0.0);
        let list = i.layer_data.attributes.other.iter().find(|(k, _)| k.to_string().ends_with("/manifest")).map(|(_, v)| format!("{v:?}")).unwrap();
        assert!(list.contains("Chair") && !list.contains("Hidden"), "{list}");
        assert!(exr(4, 2, &all).is_err());
    }
}
