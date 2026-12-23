//! Surfaces: roughness, colour, metal, texture scale, leaves.
use super::*;
use kiln_ir::AlphaMode;
use kiln_oracle::geo::xdir;

/// Backdrops, pictures and screens: their texture is meant to fill them once.
const ONCE: &[&str] = &[
    "sky",
    "skybox",
    "skydome",
    "backdrop",
    "background",
    "poster",
    "photo",
    "picture",
    "painting",
    "image",
    "map",
    "label",
    "logo",
    "screen",
    "sign",
    "flag",
    "card",
    "page",
    "cover",
    "billboard",
    "banner",
    "decal",
    "canvas",
    "globe",
    "earth",
    "moon",
];

/// Visible materials the surface rules judge, most visible first: `(material, share of the frame, objects)`.
fn seen_mats(v: &View, min: f32) -> Vec<(usize, f32, Vec<usize>)> {
    let mut m: Vec<(usize, f32, Vec<usize>)> = v
        .mat_use()
        .into_iter()
        .enumerate()
        .filter(|(i, (s, _))| {
            *s >= min && plain(&v.s.materials[*i]) && !v.s.materials[*i].name.is_empty()
        })
        .map(|(i, (s, o))| (i, s, o))
        .collect();
    m.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
    m
}

/// yt_models: roughness that varies by a third is what sells a surface.
pub fn flat_rough(cx: &mut Cx, r: &Rule) {
    let v = cx.v;
    if !v.native() {
        return;
    }
    let (mut fix, mut names, mut sum) = (vec![], vec![], 0.0);
    // a library map does it better (bare-material)
    let lib: Vec<usize> = super::things::library(v).into_iter().map(|h| h.0).collect();
    for (i, share, _) in seen_mats(v, 0.03).into_iter().take(12) {
        let m = &v.s.materials[i];
        let shaded = shader(m).is_some_and(|p| p.contains("rough"));
        // a mirror and a dull surface show no variation
        if lib.contains(&i)
            || has(m, TexSlot::Mr)
            || shaded
            || m.vary > 0.0
            || m.rough < 0.25
            || m.aniso > 0.0
            || (m.rough > 0.65 && m.clearcoat < 0.2)
        {
            continue;
        }
        fix.push(format!("mat {} vary=1", q(&m.name)));
        names.push(m.name.clone());
        sum += share;
    }
    if sum > 0.06 {
        let one =
            v.s.materials
                .iter()
                .find(|m| m.name == names[0])
                .map(|m| m.rough)
                .unwrap_or(0.5);
        cx.hit(
            r,
            sum,
            names,
            format!("rough={} everywhere on {} of the picture", n(one), pct(sum)),
            fix,
        );
    }
}

/// yt_nature: no real wall, cloth or soil has one colour; two sizes of a few percent change are enough.
pub fn flat_colour(cx: &mut Cx, r: &Rule) {
    let v = cx.v;
    if !v.native() {
        return;
    }
    let (mut fix, mut names, mut sum) = (vec![], vec![], 0.0);
    // a library map does it better (bare-material)
    let lib: Vec<usize> = super::things::library(v).into_iter().map(|h| h.0).collect();
    for (i, share, obs) in seen_mats(v, 0.03).into_iter().take(12) {
        if lib.contains(&i) {
            continue;
        }
        let m = &v.s.materials[i];
        let shaded = shader(m).is_some_and(|p| p.contains("base"));
        // metal shows its surroundings, not its colour; polished plastic and paint are even
        if has(m, TexSlot::Base) || shaded || m.vertex_color || m.metal > 0.5 || m.rough < 0.45 {
            continue;
        }
        if !says(&m.name, UNEVEN) && !obs.iter().take(200).any(|&k| says(&v.ob(k).name, UNEVEN)) {
            continue;
        }
        let Some(&top) = obs
            .iter()
            .max_by(|a, b| v.obs[**a].seen.total_cmp(&v.obs[**b].seen))
        else {
            continue;
        };
        let px = v.px_per_m(v.obs[top].near);
        let l = if obs.iter().any(|&k| v.obs[k].moves) {
            // a program in world space would swim over what moves: the pattern of the material editor stays on it
            if m.extras.contains_key("jolteon_shader") {
                continue;
            }
            mottled_on(m, px * v.size_scale(top))
        } else {
            let Some(l) = shader_line(m, &mottled(px)) else {
                continue;
            };
            l
        };
        fix.push(l);
        names.push(m.name.clone());
        sum += share;
    }
    if !names.is_empty() {
        cx.hit(
            r,
            sum,
            names,
            format!("one flat colour on {} of the picture", pct(sum)),
            fix,
        );
    }
}

/// Surfaces a camera sees better than anyone builds them, beside those of `UNEVEN`.
const REAL: &[&str] = &["plaster", "facade", "roof", "litter", "leaves", "undergrowth", "tarmac", "marble", "slate", "thatch", "fur", "hay", "straw"];
/// Seen from above.
const BELOW: &[&str] = &[
    "ground", "floor", "soil", "dirt", "earth", "mud", "sand", "beach", "gravel", "grass", "lawn", "meadow", "field", "moss", "asphalt", "tarmac",
    "road", "street", "pavement", "sidewalk", "path", "snow", "litter", "leaves", "undergrowth", "rug", "carpet", "table", "top",
];
/// Words that say nothing to a search.
const EMPTY: &[&str] = &["mat", "material", "mesh", "obj", "object", "surface", "texture", "main", "big", "small", "left", "right", "front", "back", "new", "my", "plane"];

/// A big near surface of a natural stuff that is one colour or only noise, and what to search the web for. No finding:
/// what stands there may be meant, and no line mends it without a picture.
pub fn photo(v: &View) -> Option<(String, String)> {
    let lib: Vec<usize> = super::things::library(v).into_iter().map(|h| h.0).collect();
    let mut all: Vec<(usize, f32, Vec<usize>)> = v.mat_use().into_iter().enumerate().map(|(i, (s, o))| (i, s, o)).filter(|x| x.1 >= 0.1).collect();
    all.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
    all.into_iter().find_map(|(i, share, obs)| {
        let m = &v.s.materials[i];
        // the library has a scan of it: bare-material
        if lib.contains(&i) || m.name.is_empty() || has(m, TexSlot::Base) || m.vertex_color {
            return None;
        }
        if m.unlit || m.toon.is_some() || m.transmission > 0.5 || m.metal > 0.5 || glows(m) || says(&m.name, &["paint", "painted", "lacquer", "enamel", "plastic"]) {
            return None;
        }
        let near = obs.iter().map(|&k| v.obs[k].near).fold(f32::MAX, f32::min);
        let named = |list: &[&str]| says(&m.name, list) || obs.iter().take(200).any(|&k| says(&v.ob(k).name, list));
        if near > 8.0 || !(named(UNEVEN) || named(REAL)) {
            return None;
        }
        let made = |w: &str| ["image", "brick", "voronoi", "wave", "checker"].iter().any(|k| w.contains(k));
        let program = shader(m).unwrap_or_default();
        if made(program) || m.graph.as_ref().is_some_and(|g| g.nodes.iter().any(|n| made(&n.kind))) {
            return None;
        }
        let noise = sets(m, "base") || m.graph.as_ref().is_some_and(|g| matches!(g.out("base"), Some(kiln_ir::MatArg::N { .. })));
        let top = obs.iter().max_by(|a, b| v.obs[**a].seen.total_cmp(&v.obs[**b].seen)).map_or("", |&k| &v.ob(k).name);
        let mut w: Vec<String> = vec![];
        for x in words(&m.name).into_iter().chain(words(top)) {
            if x.len() > 2 && !EMPTY.contains(&x.as_str()) && !w.contains(&x) && w.len() < 4 {
                w.push(x);
            }
        }
        let how = if named(BELOW) { "from above" } else { "straight on" };
        let line = format!(
            "photo: {} ({} of the picture, {} m away) is {}. Search the web for \"{} texture {how}\", look at it, then: mat {} tex=<link> size=<metres> by= licence=",
            m.name,
            pct(share),
            n(near),
            if noise { "only noise" } else { "one colour" },
            w.join(" "),
            q(&m.name),
        );
        Some((m.name.clone(), line))
    })
}

/// Charcoal reflects 3 %, fresh snow 80 %.
pub fn pure(cx: &mut Cx, r: &Rule) {
    let v = cx.v;
    let (mut fix, mut names, mut sum, mut what) = (vec![], vec![], 0.0, "");
    for (i, share, obs) in seen_mats(v, 0.01).into_iter().take(12) {
        let m = &v.s.materials[i];
        if has(m, TexSlot::Base)
            || obs.iter().any(|&k| behind(v, k))
            || m.metal > 0.5
            || m.vertex_color
            || shader(m).is_some_and(|p| p.contains("base"))
        {
            continue;
        }
        if lum(m.emit) * m.emit_strength > 0.01 {
            continue;
        }
        let Some(white) = pure_of(m) else { continue };
        let to = if !white {
            what = if what == "white" {
                "black and white"
            } else {
                "black"
            };
            [0.03; 3]
        } else {
            what = if what == "black" {
                "black and white"
            } else {
                "white"
            };
            [0.8; 3]
        };
        fix.push(format!("mat {} {}", q(&m.name), base(m, to)));
        names.push(m.name.clone());
        sum += share;
    }
    if !names.is_empty() {
        cx.hit(
            r,
            sum * 2.0,
            names,
            format!("pure {what}: no real surface is, shading disappears"),
            fix,
        );
    }
}

/// Metal is on or off; between only where a map mixes the two.
pub fn half_metal(cx: &mut Cx, r: &Rule) {
    let v = cx.v;
    let (mut fix, mut names, mut sum) = (vec![], vec![], 0.0);
    for (i, share, _) in seen_mats(v, 0.01).into_iter().take(12) {
        let m = &v.s.materials[i];
        // flake paint is a mix under a clear coat
        if !(0.1..0.9).contains(&m.metal)
            || has(m, TexSlot::Mr)
            || m.clearcoat > 0.3
            || shader(m).is_some_and(|p| p.contains("metallic"))
        {
            continue;
        }
        fix.push(format!(
            "mat {} metal={}",
            q(&m.name),
            if m.metal >= 0.5 { 1 } else { 0 }
        ));
        names.push(m.name.clone());
        sum += share;
    }
    if !names.is_empty() {
        cx.hit(
            r,
            sum * 2.0,
            names,
            "half metal: real ones are 0 or 1".into(),
            fix,
        );
    }
}

/// yt_nature: copies need a few percent of colour change each.
pub fn same_colour(cx: &mut Cx, r: &Rule) {
    let v = cx.v;
    if !v.native() {
        return;
    }
    let mut count: HashMap<usize, (usize, f32)> = HashMap::new();
    let (mut fix, mut names, mut sum, mut most) = (vec![], vec![], 0.0, 0);
    for (i, share, obs) in seen_mats(v, 0.01).into_iter().take(12) {
        let m = &v.s.materials[i];
        if shader(m).is_some_and(|p| p.contains("base")) || m.vertex_color {
            continue;
        }
        count.clear();
        let mut wild: HashMap<usize, bool> = HashMap::new();
        for &k in &obs {
            let o = &v.obs[k];
            // copies of one mesh are one kind of thing: the first name speaks for all
            let is = |n: &str| says(n, NATURAL);
            if o.rect.is_some()
                && !o.moves
                && *wild
                    .entry(o.mesh)
                    .or_insert_with(|| is(&v.ob(k).name) || is(&v.s.meshes[o.mesh].name))
            {
                let c = count.entry(o.mesh).or_insert((0, 0.0));
                c.0 += 1;
                c.1 += v.size(k);
            }
        }
        let Some((c, size)) = count
            .values()
            .max_by(|a, b| a.0.cmp(&b.0))
            .copied()
            .filter(|c| c.0 >= 8)
        else {
            continue;
        };
        // one value per copy: noise much wider than a copy, sampled where each stands
        let k = n(0.35 / (size / c as f32).max(0.01));
        let Some(l) = shader_line(m, &format!("base=base*(0.65+0.7*noise(pos*{k}))")) else {
            continue;
        };
        fix.push(l);
        names.push(m.name.clone());
        sum += share;
        most = most.max(c);
    }
    if !names.is_empty() {
        cx.hit(
            r,
            sum * 2.0,
            names,
            format!("{most} natural copies in one colour"),
            fix,
        );
    }
}

/// Words of leaves that light shines through.
const LEAF: &[&str] = &[
    "leaf", "leaves", "foliage", "grass", "petal", "fern", "frond",
];

/// Leaves of another kind: a door leaf, the leaf of a table, gold leaf, a paper cut-out.
const NO_LEAF: &[&str] = &[
    "door", "gate", "table", "window", "shutter", "hinge", "gold", "silver", "copper", "metal",
    "steel", "brass", "iron", "gauge", "compass", "dial", "logo", "spring", "cupboard", "cabinet",
];

/// yt_nature: light from behind makes leaves glow. For thin sheets only (`mat translucency=`).
pub fn leaves(cx: &mut Cx, r: &Rule) {
    let v = cx.v;
    let (mut fix, mut names, mut sum) = (vec![], vec![], 0.0);
    for (i, share, obs) in seen_mats(v, 0.01).into_iter().take(12) {
        let m = &v.s.materials[i];
        let cut = m.alpha != AlphaMode::Opaque;
        let names_of = |k: usize| [&v.ob(k).name, &v.s.meshes[v.obs[k].mesh].name];
        // a picture cut out of a sheet is a leaf (or a needle of a tree) by its name; what is solid may be the leaf of a
        // door or a gauge, or share its paint with a wall: there everything that carries it has to be a thin leaf
        let leaf = if cut {
            let on = |n: &str| says(n, LEAF) || says(n, &["needle"]);
            on(&m.name) || obs.iter().any(|&k| names_of(k).into_iter().any(|n| on(n)))
        } else {
            let thin = |&k: &usize| {
                let n = names_of(k);
                v.obs[k].flat
                    && !v.is_set(k)
                    && !n.iter().any(|n| says(n, NO_LEAF))
                    && (says(&m.name, LEAF) || n.iter().any(|n| says(n, LEAF)))
            };
            !says(&m.name, NO_LEAF) && !obs.is_empty() && obs.iter().all(thin)
        };
        if !leaf || m.metal > 0.1 || m.translucency > 0.0 || m.subsurface > 0.0 {
            continue;
        }
        fix.push(format!("mat {} translucency=0.4", q(&m.name)));
        names.push(m.name.clone());
        sum += share;
    }
    if !names.is_empty() {
        cx.hit(
            r,
            sum * 2.0,
            names,
            "leaves block all light from behind".into(),
            fix,
        );
    }
}

/// Skin, wax, milk and marble take light in and let it out beside where it fell (`mat subsurface=`, true size and a
/// closed mesh needed).
pub fn hard_skin(cx: &mut Cx, r: &Rule) {
    let v = cx.v;
    // radius per colour in metres; skin is built in
    let kinds: &[(&[&str], &str)] = &[
        (&["skin", "face", "flesh", "hand", "ear", "body"], ""),
        (
            &["wax", "candle", "soap", "tallow"],
            " subsurface_radius=0.012,0.008,0.004",
        ),
        (
            &["milk", "cream", "yoghurt", "marble", "jade", "alabaster"],
            " subsurface_radius=0.008,0.007,0.005",
        ),
    ];
    let (mut fix, mut names, mut sum, mut near) = (vec![], vec![], 0.0, 0f32);
    for (i, share, obs) in seen_mats(v, 0.01).into_iter().take(12) {
        let m = &v.s.materials[i];
        // "body" and "hand" also name cars and clocks: those words need skin's colour, red over green over blue
        let c = m.base;
        let skin_tone = has(m, TexSlot::Base) || (c[0] > 1.15 * c[1] && c[1] > 1.05 * c[2]);
        let Some((k, (_, radius))) = kinds.iter().enumerate().find(|(_, x)| says(&m.name, x.0))
        else {
            continue;
        };
        let sure = k > 0
            || says(&m.name, &["skin", "flesh"])
            || (skin_tone && obs.iter().any(|&k| v.obs[k].skinned));
        // a figure of a few centimetres or a building is not true to size: the radius would be wrong
        let size = obs.iter().map(|&k| v.size(k)).fold(0.0, f32::max);
        if !sure
            || m.subsurface > 0.0
            || m.translucency > 0.0
            || m.metal > 0.1
            || !(0.02..4.0).contains(&size)
        {
            continue;
        }
        fix.push(format!("mat {} subsurface=1{radius}", q(&m.name)));
        names.push(m.name.clone());
        sum += share;
        // a dressed figure is one object: count its skin low, most of what is seen are clothes
        let part = |k: usize| match v.obs[k].mats.len() {
            0 | 1 => v.obs[k].seen,
            n => v.obs[k].seen / (2 * n) as f32,
        };
        near = obs.iter().map(|&k| part(k)).fold(near, f32::max);
    }
    // seen on a walking figure in full view: no change that anyone could see, so one part has to be large in the frame
    if near >= 0.03 {
        cx.hit(
            r,
            sum * 4.0,
            names,
            "skin or wax that no light enters looks like painted plastic".into(),
            fix,
        );
    }
}

/// Metres along u and v of a plane, or of the largest face of a box as `kiln-io` lays it out.
fn sides(v: &View, k: usize) -> Option<[f32; 2]> {
    let o = &v.obs[k];
    let l = |a: V3| crate::view::len(xdir(&o.m, a));
    match v.prim(k)? {
        Prim::Plane { size } => Some([size * l([1.0, 0.0, 0.0]), size * l([0.0, 1.0, 0.0])]),
        Prim::Cube { size } => {
            let [x, y, z] =
                [l([1.0, 0.0, 0.0]), l([0.0, 1.0, 0.0]), l([0.0, 0.0, 1.0])].map(|x| x * size);
            let faces = [[x, y], [x, z], [y, z]];
            faces
                .into_iter()
                .max_by(|a, b| (a[0] * a[1]).total_cmp(&(b[0] * b[1])))
        }
        _ => None,
    }
}

/// A picture of a surface shows one or two metres of it. Only shapes whose UVs are known: planes and cubes.
pub fn tex_scale(cx: &mut Cx, r: &Rule) {
    let v = cx.v;
    let (mut fix, mut names, mut sum, mut why) = (vec![], vec![], 0.0, String::new());
    for (i, share, obs) in seen_mats(v, 0.03).into_iter().take(12) {
        let m = &v.s.materials[i];
        if m.tex.is_empty() || says(&m.name, ONCE) || m.tex.iter().any(|t| t.uv != 0) {
            continue;
        }
        // the largest visible carrier decides; a material shared by other shapes stays as it is
        let all: Option<Vec<[f32; 2]>> = obs.iter().map(|&k| sides(v, k)).collect();
        let Some(all) = all else { continue };
        if obs.iter().any(|&k| says(&v.ob(k).name, ONCE)) {
            continue;
        }
        let Some([a, b]) = all
            .into_iter()
            .max_by(|x, y| x[0].max(x[1]).total_cmp(&y[0].max(y[1])))
        else {
            continue;
        };
        let xf = m.tex[0]
            .xf
            .map(|x| x.scale)
            .unwrap_or([1.0; 2])
            .map(|x| x.abs().max(1e-3));
        let tile = [a / xf[0], b / xf[1]];
        let (hi, lo) = (tile[0].max(tile[1]), tile[0].min(tile[1]));
        if hi < 5.0 && (hi < 3.0 * lo || hi < 1.0) {
            continue;
        }
        let rep = [a, b].map(|x| (x / 2.0).round().max(1.0));
        // a narrow board: one repeat is what it has
        if rep == xf {
            continue;
        }
        let rep = rep.map(n);
        why = if hi >= 5.0 {
            format!("one tile covers {} m", n(hi))
        } else {
            format!("stretched {}:1", n(hi / lo))
        };
        for t in &m.tex {
            let old = t.xf.map(|x| (x.offset, x.rotation)).unwrap_or_default();
            fix.push(format!(
                "mat {} {}_tex_xf={},{},{},{},{}",
                q(&m.name),
                t.slot.key(),
                n(old.0[0]),
                n(old.0[1]),
                n(old.1.to_degrees()),
                rep[0],
                rep[1]
            ));
        }
        names.push(m.name.clone());
        sum += share;
    }
    if !names.is_empty() {
        cx.hit(r, sum, names, why, fix);
    }
}

/// Ground that may be turned: `loose()` hides its repeats altogether.
const LOOSE: &[&str] = &[
    "grass", "gravel", "leaf", "leave", "soil", "dirt", "mud", "moss", "sand", "forest", "pebble",
    "snow", "lawn",
];

/// The two colour axes of CIE Lab of an sRGB colour; brightness is left out, as every stone has light and dark places.
fn hue(c: [f32; 3]) -> [f32; 2] {
    let [r, g, b] = c.map(|x| {
        if x <= 0.04045 {
            x / 12.92
        } else {
            ((x + 0.055) / 1.055).powf(2.4)
        }
    });
    let f = |t: f32| {
        if t > 0.008856 {
            t.cbrt()
        } else {
            7.787 * t + 16.0 / 116.0
        }
    };
    let x = f((0.4124 * r + 0.3576 * g + 0.1805 * b) / 0.9505);
    let y = f(0.2126 * r + 0.7152 * g + 0.0722 * b);
    let z = f((0.0193 * r + 0.1192 * g + 0.9505 * b) / 1.089);
    [500.0 * (x - y), 200.0 * (y - z)]
}

/// The one spot of a picture whose colour is far off the rest of it, if it has one: the orange stone in a grey wall.
/// Its share of the area, and whether it is more colourful than the rest. Read on 64 x 64 cells; the picture repeats,
/// so a spot may run over its edge. Limits: 30 surface photos, where it finds an orange stone and a dark burnt place.
fn spot(px: &[[f32; 3]; 4096]) -> Option<(f32, bool)> {
    let at = |x: usize, y: usize| y % 64 * 64 + x % 64;
    let mut ab = vec![[0.0f32; 2]; 4096];
    for (i, out) in ab.iter_mut().enumerate() {
        // a little blurred: joints and single leaves are no spot
        let mut c = [0.0; 3];
        for (k, w) in [1.0, 2.0, 1.0, 2.0, 4.0, 2.0, 1.0, 2.0, 1.0]
            .into_iter()
            .enumerate()
        {
            let from = px[at(i % 64 + 63 + k % 3, i / 64 + 63 + k / 3)];
            for (c, x) in c.iter_mut().zip(from) {
                *c += x * w / 16.0;
            }
        }
        *out = hue(c);
    }
    let middle = |f: &dyn Fn(&[f32; 2]) -> f32| {
        let mut v: Vec<f32> = ab.iter().map(f).collect();
        v.sort_by(f32::total_cmp);
        v[2048]
    };
    let [a, b] = [middle(&|c| c[0]), middle(&|c| c[1])];
    let off = |c: &[f32; 2]| (c[0] - a).hypot(c[1] - b);
    let from = (4.0 * middle(&off)).max(9.0);
    let mut left: Vec<bool> = ab.iter().map(|c| off(c) > from).collect();
    // many coloured stones are a mixture, no single one stands out
    if left.iter().filter(|x| **x).count() > 4096 * 12 / 100 {
        return None;
    }
    let mut vivid = 0.0;
    let (mut most, mut next) = (0, 0);
    for i in 0..4096 {
        if !std::mem::take(&mut left[i]) {
            continue;
        }
        let (mut todo, mut size, mut colour) = (vec![i], 0, 0.0);
        while let Some(i) = todo.pop() {
            size += 1;
            colour += ab[i][0].hypot(ab[i][1]);
            let (x, y) = (i % 64, i / 64);
            for (x, y) in [(x + 1, y), (x + 63, y), (x, y + 1), (x, y + 63)] {
                let k = at(x, y);
                if std::mem::take(&mut left[k]) {
                    todo.push(k);
                }
            }
        }
        if size > most {
            (most, next) = (size, most);
            vivid = colour / size as f32;
        } else {
            next = next.max(size);
        }
    }
    (most >= 12 && most >= 2 * next).then(|| (most as f32 / 4096.0, vivid > a.hypot(b)))
}

/// `spot` of a picture file; `None` when it cannot be read.
fn spot_of(path: &std::path::Path) -> Option<(f32, bool)> {
    let b = std::fs::read(path).ok()?;
    let (w, h, px) = if kiln_io::webp::is_webp(&b) {
        kiln_io::webp::decode(&b).ok()?
    } else {
        jolteon_cpu::loaders::decode_image_rgba(&b).ok()?
    };
    let (w, h) = (w as usize, h as usize);
    if w < 64 || h < 64 {
        return None;
    }
    // sixteen looks into each cell are enough to know its colour
    let mut cells = Box::new([[0.0f32; 3]; 4096]);
    for (i, c) in cells.iter_mut().enumerate() {
        for k in 0..16 {
            let at = |cell: usize, sub: usize, n: usize| ((cell * 4 + sub) * 2 + 1) * n / 512;
            let p = (at(i / 64, k / 4, h) * w + at(i % 64, k % 4, w)) * 4;
            for (c, x) in c.iter_mut().zip(&px[p..p + 3]) {
                *c += *x as f32 / 255.0 / 16.0;
            }
        }
    }
    spot(&cells)
}

/// The words after a photo that make its copies differ, as the edit line writes them; `None` when nothing is left to say.
/// `old` = the program of the material, `calm` = `laid()` knows that word.
fn calmed(old: Option<&str>, loose: bool, calm: bool) -> Option<String> {
    let word = match () {
        _ if loose => "loose()",
        _ if calm => "laid(calm=0.8)",
        _ => "laid()",
    };
    let Some(old) = old.map(str::trim).filter(|x| !x.is_empty()) else {
        return Some(word.to_string());
    };
    // only the library's words: what somebody mixed on their own stays
    let own = |l: &str| !l.is_empty() && !l.starts_with("laid(") && !l.starts_with("dust(");
    if old.split([';', '\n']).any(|l| own(l.trim())) || old.contains("calm") {
        return None;
    }
    let Some((a, b)) = old.split_once("laid(") else {
        return Some(format!("{{ {word}; {old} }}"));
    };
    let more = if b.trim_start().starts_with(')') {
        ""
    } else {
        ", "
    };
    calm.then(|| format!("{{ {a}laid(calm=0.8{more}{b} }}"))
}

/// One orange stone among grey ones, in the same place of every copy of the photo, stands in a row.
pub fn same_stone(cx: &mut Cx, r: &Rule) {
    let v = cx.v;
    let calm = kiln_lang::parse("kiln 1\nscene s\nmat W laid(calm=0.8)\n").is_ok();
    let mut hits = vec![];
    for (i, (share, obs)) in v.mat_use().into_iter().enumerate() {
        let m = &v.s.materials[i];
        let photo = m.tex.iter().find(|t| t.slot == TexSlot::Base);
        let Some(t) = photo.filter(|t| t.uv == 0 && t.wrap != kiln_ir::Wrap::Clamp) else {
            continue;
        };
        if share < 0.05 || m.name.is_empty() || m.unlit || sets(m, "base") || says(&m.name, ONCE) {
            continue;
        }
        let xf =
            t.xf.map(|x| x.scale)
                .unwrap_or([1.0; 2])
                .map(|x| x.abs().max(1e-3));
        // how often the picture is seen, and its width in pixels where it is seen best
        let (mut copies, mut wide) = (0.0f32, 0.0f32);
        for &k in &obs {
            let o = &v.obs[k];
            let size = match v.ob(k).uv {
                Some(kiln_ir::UvMap::Box(d)) => Some([d; 2]),
                Some(kiln_ir::UvMap::Auto) => None,
                None => sides(v, k),
            };
            let Some([a, b]) = size else { continue };
            let px = v.px_per_m(o.near);
            let one = a / xf[0] * b / xf[1] * px * px;
            let [w, h] = v.s.render.res.map(|x| x as f32);
            let seen = o.seen / o.mats.len().max(1) as f32 * 1920.0 * 1920.0 * h / w;
            copies += seen / one.max(1.0);
            wide = wide.max(one.sqrt());
        }
        if copies < 3.0 {
            continue;
        }
        let loose = says(&m.name, LOOSE) || says(&t.src.file, LOOSE);
        let Some(words) = calmed(m.graph.as_ref().map(|g| g.src.as_str()), loose, calm) else {
            continue;
        };
        let path = cx.cache.assets.path(&t.src.file);
        let one = *cx.facts.spot.entry(path).or_insert_with_key(|p| spot_of(p));
        // a stone of a few pixels nobody knows again
        let known = |&(a, _): &(f32, bool)| a.sqrt() * wide >= 16.0;
        // `laid()` takes colour out of a place, it has nothing for a grey one
        if let Some((a, _)) = one.filter(known).filter(|x| x.1 || loose) {
            hits.push((share, m.name.clone(), copies, a, words));
        }
    }
    hits.sort_by(|a, b| b.0.total_cmp(&a.0));
    let Some((_, _, copies, a, _)) = hits.first() else {
        return;
    };
    let why = format!(
        "the same spot of another colour ({}% of the photo) comes back {} times; or mix in a second photo, or lay a larger piece",
        n(a * 100.0),
        copies.round()
    );
    let share = hits.iter().map(|h| h.0).sum();
    let names = hits.iter().map(|h| h.1.clone()).collect();
    let fix = hits
        .iter()
        .map(|h| format!("mat {} {}", q(&h.1), h.4))
        .collect();
    cx.hit(r, share, names, why, fix);
}

#[cfg(test)]
mod tests {
    use super::calmed;

    #[test]
    fn the_words_go_in_front_of_what_is_there() {
        let of = |old: &str, loose, calm| calmed(Some(old), loose, calm).unwrap_or_default();
        assert_eq!(calmed(None, false, true).unwrap(), "laid(calm=0.8)");
        assert_eq!(of("", false, false), "laid()");
        assert_eq!(of("dust()", true, true), "{ loose(); dust() }");
        assert_eq!(of("dust()", false, false), "{ laid(); dust() }");
        assert_eq!(
            of("laid(patches=0.1); dust()", false, true),
            "{ laid(calm=0.8, patches=0.1); dust() }"
        );
        assert_eq!(of("laid()", false, true), "{ laid(calm=0.8) }");
        // nothing left to say
        for (old, calm) in [
            ("laid()", false),
            ("laid(calm=0.3)", true),
            ("loose()", true),
            ("base = base*0.5; laid()", true),
        ] {
            assert_eq!(calmed(Some(old), false, calm), None, "{old}");
        }
    }
}
