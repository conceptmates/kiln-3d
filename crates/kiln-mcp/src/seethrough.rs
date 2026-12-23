//! Poly Haven's glTF files leave out where a surface is see-through: its colour is a JPEG, which has no alpha, and the opacity
//! is a picture of its own that only the file list knows (`glass_opacity`, `Alpha`). Read as they are, a lantern gets panes of
//! black metal and a tree is a heap of cards. Here the pictures become one, and a second glTF beside the first points to it.
//!
//! What a surface is follows from its pictures, where its triangles use them, not from a name ([`Kind`]).
use image::{GrayImage, RgbImage};
use kiln_ir::{AlphaMode, MeshSrc, ObjKind, Scene};
use serde_json::{json, Value};
use std::path::Path;

/// Texels a surface shows below and above these count as a hole and as solid.
const HOLE: u8 = 16;
const SOLID: u8 = 240;
/// The least a pane has of itself, so that it has something to reflect with.
const PANE: u8 = 20;

/// What a surface with an opacity picture is.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Kind {
    /// Nothing of it is see-through.
    Whole,
    /// Next to nothing of it is solid, it is smooth (roughness below 0.3: over the library panes have 0.01 to 0.27, leaves 0.38 to
    /// 1), and it does not glow.
    Glass,
    /// Leaves, wire, bristles: holes, or an edge the author cut.
    Cut,
    /// A flame, a film strip: soft, and no glass.
    Soft,
}

/// The library's models that were solid before Kiln knew their opacity pictures (December 2026), `*` = panes. A copy in a scene
/// from before that points to the glTF as it came, and nothing in it says that something is missing. Later models need no
/// place here: they never came solid.
const SOLID_BEFORE: &str = "\
    alarm_clock_01* anthurium_botany_01 binoculars* bolt_action_rifle_7_62* boombox brass_diya_lantern* \
    calathea_orbifolia_01 CashRegister_01* cassette_player* celandine_01 cheiridopsis_succulent chemistry_set* \
    circuit_board crystalline_iceplant dandelion_01 didelta_spinosa digital_wrist_watch* electric_stove* \
    exterior_aircon_unit fern_02 filmstrip_projector_8mm fir_sapling fir_sapling_medium fir_tree_01 flood_lights* \
    flower_empodium flower_gazania flower_heliophila flower_stinkkruid flower_ursinia grass_bermuda_01 grass_medium_01 \
    grass_medium_02 hanging_picture_frame_01* hanging_picture_frame_02* hanging_picture_frame_03* island_tree_01 \
    island_tree_02 island_tree_03 jacaranda_tree korean_fire_extinguisher_01* Lantern_01* mantel_clock_01 \
    modular_chainlink_fence modular_factory_facade modular_urban_apartments_facade* moss_01 nettle_plant \
    old_military_compressor othonna_cerarioides pachira_aquatica_01 pastic_torch_6v* periwinkle_plant pine_sapling_medium \
    pine_sapling_small pine_tree_01 plastic_broom plastic_crate_02 portable_cassette_player* portable_searchlight* \
    portable_welding_cart* potted_plant_01 potted_plant_02 retro_multimeter searsia_burchellii searsia_lucida* \
    security_camera_01* security_camera_02* security_light shrub_01 shrub_02 shrub_03 shrub_04 shrub_sorrel_01 \
    signal_flashlight* small_plastic_torch* sofa_03 standing_picture_frame_01* standing_picture_frame_02* street_lamp_01* \
    street_lamp_02* tree_small_02 vintage_electric_kettle* vintage_flashlight* vintage_grandfather_clock_01* \
    vintage_lighter vintage_microscope* vintage_microwave* vintage_oil_lamp* vintage_spacecraft_instrument* \
    vintage_telephone_wall_clock* vintage_video_camera* weed_plant_02 wild_rooibos_bush wine_bottles_01 wooden_broom \
    wooden_lantern_01*";

/// The copies in a scene from before: the object, and whether its glass (else its cut-outs) is solid.
pub(crate) fn solid(s: &Scene) -> Vec<(String, bool)> {
    let mut all: Vec<(String, bool, bool)> = vec![];
    for o in &s.objects {
        let ObjKind::Mesh(m) = &o.kind else { continue };
        let Some(MeshSrc::Ref(r)) = s.meshes.iter().find(|x| x.id == m.mesh).map(|m| &m.src) else { continue };
        let Some((dir, file)) = r.file.split_once("assets/polyhaven/").and_then(|x| x.1.split_once('/')) else { continue };
        let id = dir.rsplit_once('_').map_or(dir, |x| x.0);
        let Some(m) = SOLID_BEFORE.split(' ').find(|m| m.trim_end_matches('*') == id) else { continue };
        if file.ends_with("_cut.gltf") {
            continue;
        }
        let mut top = o;
        for _ in 0..64 {
            let Some(p) = top.parent.and_then(|p| s.object(p)) else { break };
            top = p;
        }
        // somebody may have repaired it by hand
        let clear = s.obj_mats(o).iter().filter_map(|m| s.material(*m)).any(|m| m.alpha != AlphaMode::Opaque || m.transmission > 0.0);
        match all.iter_mut().find(|x| x.0 == top.name) {
            Some(x) => x.2 |= clear,
            None => all.push((top.name.clone(), m.ends_with('*'), clear)),
        }
    }
    all.into_iter().filter(|x| !x.2).map(|x| (x.0, x.1)).collect()
}

/// Whether `key` of a model's file list is such a picture.
pub(crate) fn is_opacity(key: &str) -> bool {
    let k = key.to_ascii_lowercase();
    k == "alpha" || k.ends_with("_alpha") || k.ends_with("opacity")
}

/// The part of a file's name two pictures of one surface share: `lamp_glass_` of `lamp_glass_opacity_1k.jpg`.
fn surface(file: &str) -> Option<&str> {
    let at = file.rfind("opacity").or_else(|| file.rfind("alpha"))?;
    Some(&file[..at]).filter(|p| !p.is_empty())
}

/// `text`, a glTF in `dir`, with the opacity pictures `cuts` in its colours: the new text and the pictures made for it, relative
/// to `dir`. `None`: nothing in it lost its alpha.
pub(crate) fn join(dir: &Path, text: &str, cuts: &[String]) -> Option<(String, Vec<String>)> {
    let mut g: Value = serde_json::from_str(text).ok()?;
    let name = |p: &str| p.rsplit('/').next().unwrap_or(p).to_string();
    let mut made: Vec<String> = vec![];
    for i in 0..g["materials"].as_array().map_or(0, Vec::len) {
        let m = &g["materials"][i];
        let pbr = &m["pbrMetallicRoughness"];
        if !m["extensions"]["KHR_materials_transmission"].is_null() || pbr["baseColorFactor"][3].as_f64().is_some_and(|a| a < 1.0) {
            continue; // see-through already
        }
        let color = uri(&g, &pbr["baseColorTexture"]);
        if color.as_ref().is_some_and(|c| !c.ends_with(".jpg") && !c.ends_with(".jpeg")) {
            continue; // brings its own alpha
        }
        // the picture's name, or the surface's where it has no picture
        let own = color.as_deref().map_or_else(|| m["name"].as_str().unwrap_or("").to_string(), name);
        let fits = |c: &&String| surface(&name(c)).filter(|s| own.starts_with(s)).map_or(0, str::len);
        let Some(cut) = cuts.iter().max_by_key(fits).filter(|c| fits(c) > 0) else { continue };
        let Some(opacity) = image::open(dir.join(cut)).ok().map(|i| i.to_luma8()) else { continue };
        let mr = uri(&g, &pbr["metallicRoughnessTexture"]);
        let rough = mr.and_then(|u| Some(image::open(dir.join(u)).ok()?.to_rgb8()));
        let told = m["alphaMode"].as_str().unwrap_or("OPAQUE").to_string();
        let glows = !m["emissiveTexture"].is_null() || !m["emissiveFactor"].is_null();
        let used = used(&g, dir, i, &opacity, rough.as_ref());
        let kind = kind(used, &told, glows);
        if kind == Kind::Whole {
            continue;
        }
        let stem = match &color {
            Some(c) => c.rsplit_once('.')?.0.to_string(),
            None => cut.rsplit_once('.')?.0.to_string(),
        };
        let (word, least) = if kind == Kind::Glass { ("pane", PANE) } else { ("cut", 0) };
        let png = format!("{stem}_{word}.png");
        if !dir.join(&png).is_file() {
            merge(color.map(|c| dir.join(c)).as_deref(), &opacity, least, &dir.join(&png))?;
        }
        // an entry of its own: other surfaces may use the same JPEG and stay whole
        let t = &pbr["baseColorTexture"]["index"];
        let mut entry = t.as_u64().map_or(json!({}), |t| g["textures"][t as usize].clone());
        entry["source"] = json!(push(&mut g["images"], json!({"uri": png, "mimeType": "image/png"}))?);
        let t = push(&mut g["textures"], entry)?;
        let m = &mut g["materials"][i];
        m["pbrMetallicRoughness"]["baseColorTexture"]["index"] = json!(t);
        m["alphaMode"] = json!(if kind == Kind::Cut { "MASK" } else { "BLEND" });
        if let (Kind::Glass, Some([.., thick])) = (kind, used) {
            // Alpha takes the reflection away with the rest, and glass reflects all of its 4 %: so much more of it goes in. A pane
            // that bends the light (transmission) shows nothing of what is right behind it, being one sheet without a back.
            let more = 1.0 / thick.max(f64::from(PANE) / 255.0);
            m["pbrMetallicRoughness"]["metallicFactor"] = json!(0.0);
            m["extensions"]["KHR_materials_specular"] = json!({"specularColorFactor": [more, more, more]});
        }
        if !made.contains(&png) {
            made.push(png);
        }
    }
    (!made.is_empty()).then(|| (g.to_string(), made))
}

/// The file of a texture entry.
fn uri(g: &Value, tex: &Value) -> Option<String> {
    let s = g["textures"][tex["index"].as_u64()? as usize]["source"].as_u64()?;
    Some(g["images"][s as usize]["uri"].as_str()?.to_string())
}

fn push(list: &mut Value, v: Value) -> Option<usize> {
    if list.is_null() {
        *list = json!([]);
    }
    let l = list.as_array_mut()?;
    l.push(v);
    Some(l.len() - 1)
}

/// What the shares of [`used`] say; `told` = the glTF's own word. Unread: what the glTF says.
fn kind(used: Option<[f64; 5]>, told: &str, glows: bool) -> Kind {
    let Some([hole, half, solid, rough, _]) = used else {
        return if told == "BLEND" { Kind::Soft } else if told == "MASK" { Kind::Cut } else { Kind::Whole };
    };
    if hole + half < 0.02 || told == "OPAQUE" && hole < 0.005 {
        Kind::Whole
    } else if told == "MASK" {
        Kind::Cut
    } else if solid < 0.25 && rough < 0.3 && !glows {
        Kind::Glass
    } else if hole > 0.005 && solid > half * 0.7 {
        Kind::Cut
    } else {
        Kind::Soft
    }
}

/// How much of the area with material `mat` is a hole, half see-through and solid, how rough it is where it is not solid, and its
/// mean opacity.
fn used(g: &Value, dir: &Path, mat: usize, opacity: &GrayImage, mr: Option<&RgbImage>) -> Option<[f64; 5]> {
    let int = |v: &Value| v.as_u64().map(|v| v as usize);
    let files: Vec<Vec<u8>> = g["buffers"].as_array()?.iter().map(|b| std::fs::read(dir.join(b["uri"].as_str()?)).ok()).collect::<Option<_>>()?;
    // `n` numbers of element `i`
    let read = |acc: &Value, i: usize, n: usize| -> Option<[f64; 3]> {
        let a = &g["accessors"][int(acc)?];
        let v = &g["bufferViews"][int(&a["bufferView"])?];
        let size = match int(&a["componentType"])? {
            5121 => 1,
            5123 => 2,
            _ => 4,
        };
        let step = int(&v["byteStride"]).unwrap_or(size * n);
        let at = int(&v["byteOffset"]).unwrap_or(0) + int(&a["byteOffset"]).unwrap_or(0) + i * step;
        let b = files.get(int(&v["buffer"])?)?.get(at..at + size * n)?;
        let mut o = [0.0; 3];
        for (o, c) in o.iter_mut().zip(b.chunks(size)) {
            *o = match (size, int(&a["componentType"])?) {
                (1, _) => c[0] as f64,
                (2, _) => u16::from_le_bytes([c[0], c[1]]) as f64,
                (_, 5126) => f32::from_le_bytes([c[0], c[1], c[2], c[3]]) as f64,
                _ => u32::from_le_bytes([c[0], c[1], c[2], c[3]]) as f64,
            };
        }
        Some(o)
    };
    let parts = || g["meshes"].as_array().into_iter().flatten().flat_map(|m| m["primitives"].as_array().into_iter().flatten()).filter(|p| int(&p["material"]) == Some(mat));
    let count = |p: &Value| int(&g["accessors"][int(&p["indices"])?]["count"]).map(|c| c / 3);
    let all: usize = parts().filter_map(count).sum();
    let (mut share, mut rough, mut thick) = ([0.0; 3], 0.0, 0.0);
    let mut spot = (0.5, 0.5);
    for p in parts() {
        let n = count(p)?;
        let take = (3000 * n / all.max(1)).clamp(1, n.max(1));
        for k in 0..take.min(n) {
            let mut c = [([0.0; 3], [0.0; 3]); 3];
            for (j, c) in c.iter_mut().enumerate() {
                let v = read(&p["indices"], 3 * (k * n / take) + j, 1)?[0] as usize;
                *c = (read(&p["attributes"]["POSITION"], v, 3)?, read(&p["attributes"]["TEXCOORD_0"], v, 2)?);
            }
            let e = |j: usize| [0, 1, 2].map(|a| c[j].0[a] - c[0].0[a]);
            let (a, b) = (e(1), e(2));
            let x = [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]];
            let area = x.iter().map(|v| v * v).sum::<f64>().sqrt() * n as f64 / take as f64;
            for _ in 0..4 {
                // spots spread evenly over triangle after triangle
                spot = ((spot.0 + 0.754_877_666_f64).fract(), (spot.1 + 0.569_840_291_f64).fract());
                let (r, s) = if spot.0 + spot.1 > 1.0 { (1.0 - spot.0, 1.0 - spot.1) } else { spot };
                let uv = [0, 1].map(|a| (c[0].1[a] + r * (c[1].1[a] - c[0].1[a]) + s * (c[2].1[a] - c[0].1[a])).rem_euclid(1.0));
                let texel = |(w, h): (u32, u32)| (((uv[0] * w as f64) as u32).min(w - 1), ((uv[1] * h as f64) as u32).min(h - 1));
                let (tx, ty) = texel(opacity.dimensions());
                let o = opacity.get_pixel(tx, ty)[0];
                let h = usize::from(o >= HOLE) + usize::from(o >= SOLID);
                share[h] += area;
                thick += area * f64::from(o) / 255.0;
                if h < 2 {
                    let own = || g["materials"][mat]["pbrMetallicRoughness"]["roughnessFactor"].as_f64().unwrap_or(1.0);
                    rough += area * mr.map_or_else(own, |m| { let (x, y) = texel(m.dimensions()); m.get_pixel(x, y)[1] as f64 / 255.0 });
                }
            }
        }
    }
    let sum: f64 = share.iter().sum();
    let mean = if share[0] + share[1] > 0.0 { rough / (share[0] + share[1]) } else { 1.0 };
    (sum > 0.0).then(|| [share[0] / sum, share[1] / sum, share[2] / sum, mean, thick / sum])
}

/// `color` (none = white) with `opacity`, at least `least`, as its alpha.
fn merge(color: Option<&Path>, opacity: &GrayImage, least: u8, to: &Path) -> Option<()> {
    let mut c = match color {
        Some(p) => image::open(p).ok()?.to_rgba8(),
        None => image::RgbaImage::from_pixel(opacity.width(), opacity.height(), image::Rgba([255; 4])),
    };
    let fit = (opacity.dimensions() != c.dimensions()).then(|| image::imageops::resize(opacity, c.width(), c.height(), image::imageops::FilterType::Triangle));
    for (p, a) in c.pixels_mut().zip(fit.as_ref().unwrap_or(opacity).pixels()) {
        // what JPEG leaves of an even 0 or 255
        p[3] = match a[0] {
            0..=4 => least,
            251.. => 255,
            v => v.max(least),
        };
    }
    let tmp = to.with_extension(format!("{}.tmp", std::process::id()));
    c.save_with_format(&tmp, image::ImageFormat::Png).ok()?;
    std::fs::rename(&tmp, to).ok()
}
