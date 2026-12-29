//! Canonical printer: fixed statement and key order, defaults omitted, shortest exact numbers.
use crate::num::{fmt_deg, fmt_f32, fmt_sun};
use crate::schema::{schema, FAR_FOG, PRIM_KEYS};
use kiln_ir::*;
use std::collections::HashMap;

/// `true` if `s` prints bare (otherwise it is quoted).
pub(crate) fn is_ident(s: &str) -> bool {
    let mut c = s.chars();
    matches!(c.next(), Some(ch) if ch.is_ascii_alphabetic() || ch == '_')
        && c.all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '_' | '.' | '-'))
}

pub(crate) fn quote(s: &str) -> String {
    let mut o = String::with_capacity(s.len() + 2);
    o.push('"');
    for ch in s.chars() {
        match ch {
            '"' => o.push_str("\\\""),
            '\\' => o.push_str("\\\\"),
            '\n' => o.push_str("\\n"),
            '\r' => o.push_str("\\r"),
            '\t' => o.push_str("\\t"),
            c if (c as u32) < 0x20 => o.push(' '),
            c => o.push(c),
        }
    }
    o.push('"');
    o
}

pub(crate) fn name(s: &str) -> String {
    if is_ident(s) {
        s.to_string()
    } else {
        quote(s)
    }
}

fn nums(v: &[f32]) -> String {
    v.iter().map(|x| fmt_f32(*x)).collect::<Vec<_>>().join(",")
}

fn degs(v: &[f32]) -> String {
    v.iter().map(|x| fmt_deg(*x)).collect::<Vec<_>>().join(",")
}

fn col(c: &[f32; 4]) -> String {
    if c[3] == 1.0 {
        nums(&c[..3])
    } else {
        nums(c)
    }
}

fn b(v: bool) -> String {
    v.to_string()
}

fn json<T: serde::Serialize + ?Sized>(v: &T) -> String {
    serde_json::to_string(v).unwrap_or_else(|_| "null".into())
}

struct P<'a> {
    s: &'a Scene,
    out: String,
    names: &'a HashMap<Id, &'a str>,
}

type Kv = Vec<(String, String)>;

impl P<'_> {
    fn n(&self, id: Id) -> String {
        name(self.names.get(&id).copied().unwrap_or("?"))
    }

    fn emit(&mut self, kw: &str, head: String, mut kv: Kv) {
        let sc = schema(kw).expect("schema");
        kv.sort_by_key(|(k, _)| {
            sc.keys
                .iter()
                .position(|(n, _)| n == k)
                .unwrap_or(usize::MAX)
        });
        debug_assert!(kv.iter().all(|(k, _)| sc.ty(k).is_some()), "{kw}: {kv:?}");
        self.out.push_str(&head);
        for (k, v) in kv {
            self.out.push(' ');
            self.out.push_str(&k);
            self.out.push('=');
            self.out.push_str(&v);
        }
        self.out.push('\n');
    }

    fn xf(&self, o: &Object, kv: &mut Kv) {
        if let Some(p) = o.parent {
            kv.push(("parent".into(), self.n(p)));
        }
        if let Some(bn) = &o.parent_bone {
            kv.push(("bone".into(), name(bn)));
        }
        if o.xf.pos != [0.0; 3] {
            kv.push(("pos".into(), nums(&o.xf.pos)));
        }
        if o.xf.rot != [0.0; 3] {
            kv.push(("rot".into(), degs(&o.xf.rot)));
        }
        if o.xf.scale != [1.0; 3] {
            kv.push(("scale".into(), nums(&o.xf.scale)));
        }
        if !o.visible {
            kv.push(("hide".into(), "true".into()));
        }
        if !o.tags.is_empty() {
            kv.push((
                "tags".into(),
                o.tags.iter().map(|t| name(t)).collect::<Vec<_>>().join(","),
            ));
        }
        if let Some(r) = &o.src {
            kv.push(("src".into(), quote(&r.to_string())));
        }
        if !o.extras.is_empty() {
            kv.push(("x".into(), json(&o.extras)));
        }
    }
}

macro_rules! nd {
    ($kv:expr, $key:expr, $v:expr, $d:expr, $f:expr) => {
        if $v != $d {
            $kv.push(($key.to_string(), $f(&$v)));
        }
    };
}

/// Canonical `.kiln` text of a scene. `parse(print(s)) == s` for scenes whose ids are canonical
/// (see [`Scene::canonical_ids`]); inline mesh data is not printable (it prints as `?inline`).
///
/// ```
/// let s = kiln_ir::Scene::new("demo");
/// let text = kiln_lang::print(&s);
/// assert!(text.starts_with("kiln 1\nscene demo\ntimeline fps=30 frames=0..59\n"));
/// ```
pub fn print(s: &Scene) -> String {
    // one edit prints the same big scene several times, to save it and to compare
    static LAST: std::sync::Mutex<Vec<(Scene, String)>> = std::sync::Mutex::new(vec![]);
    let lines = s.objects.len() + s.clips.iter().flat_map(|c| &c.tracks).map(|t| t.times.len()).sum::<usize>();
    if lines < 1000 {
        return written(s);
    }
    let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(i) = last.iter().position(|(k, _)| k == s) {
        let hit = last.remove(i);
        last.insert(0, hit);
        return last[0].1.clone();
    }
    drop(last);
    let t = written(s);
    let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
    last.insert(0, (s.clone(), t.clone()));
    last.truncate(3);
    t
}

fn written(s: &Scene) -> String {
    let mut names: HashMap<Id, &str> = HashMap::new();
    for k in Kind::ALL {
        names.extend(s.entities(k));
    }
    let mut p = P {
        s,
        out: String::with_capacity(4096),
        names: &names,
    };
    let f = |v: &f32| fmt_f32(*v);
    p.out.push_str("kiln 1\n");
    let mut kv: Kv = vec![];
    if s.rev != 0 {
        kv.push(("rev".into(), s.rev.to_string()));
    }
    p.emit("scene", format!("scene {}", name(&s.name)), kv);

    let tl = &s.timeline;
    p.emit(
        "timeline",
        "timeline".into(),
        vec![
            ("fps".into(), f(&tl.fps)),
            ("frames".into(), format!("{}..{}", tl.start, tl.end)),
        ],
    );

    let r = &s.render;
    let d = Render::default();
    let mode = match r.mode {
        Mode::Fast => "fast",
        Mode::Pt => "pt",
        Mode::Blender => "blender",
    };
    let mut kv: Kv = vec![
        ("mode".into(), mode.into()),
        ("res".into(), format!("{}x{}", r.res[0], r.res[1])),
    ];
    if r.engine != d.engine {
        kv.push(("engine".into(), format!("{:?}", r.engine).to_lowercase()));
    }
    nd!(kv, "pct", r.pct, d.pct, |v: &u32| v.to_string());
    if r.spp != d.spp || r.spp_set {
        kv.push(("spp".into(), r.spp.to_string()));
    }
    if let Some(on) = r.tune {
        kv.push(("tune".into(), if on { "auto" } else { "off" }.into()));
    }
    if r.denoise != d.denoise {
        kv.push(("denoise".into(), r.denoise.as_str().into()));
    }
    if r.shutter != d.shutter || r.shutter_set {
        kv.push(("shutter".into(), f(&r.shutter)));
    }
    if r.still {
        kv.push(("still".into(), "auto".into()));
    }
    if let Some(px) = r.lod {
        kv.push(("lod".into(), f(&px)));
    }
    if let Some(b) = r.bounces {
        let n = b[0];
        let one = b == [n, n.min(4), n, n, n];
        let v: Vec<String> = b.iter().map(|x| x.to_string()).collect();
        kv.push((
            "bounces".into(),
            if one { n.to_string() } else { v.join(",") },
        ));
    }
    nd!(
        kv,
        "transparent",
        r.transparent,
        d.transparent,
        |v: &bool| b(*v)
    );
    if let Some(m) = r.far {
        kv.push(("far".into(), if m > 0.0 { f(&m) } else { "auto".into() }));
    }
    if let Some(still) = r.far_fog {
        kv.push(("far_fog".into(), FAR_FOG[1 + usize::from(still)].into()));
    }
    if let Some(m) = r.round {
        kv.push(("round".into(), if m > 0.0 { f(&m) } else { "auto".into() }));
    }
    nd!(kv, "view", r.view, d.view, |v: &String| name(v));
    nd!(kv, "look", r.look, d.look, |v: &String| name(v));
    if let Some(l) = &r.lut {
        kv.push(("lut".into(), quote(l)));
    }
    nd!(kv, "lut_mix", r.lut_mix, d.lut_mix, f);
    if r.exposure != d.exposure || r.exposure_set {
        kv.push(("exposure".into(), f(&r.exposure)));
    }
    nd!(kv, "gamma", r.gamma, d.gamma, f);
    if !r.extras.is_empty() {
        kv.push(("x".into(), json(&r.extras)));
    }
    p.emit("render", "render".into(), kv);

    if let Some(bl) = &r.bloom {
        let d = Bloom::default();
        let mut kv: Kv = vec![];
        nd!(kv, "threshold", bl.threshold, d.threshold, f);
        nd!(kv, "smooth", bl.smooth, d.smooth, f);
        nd!(kv, "strength", bl.strength, d.strength, f);
        nd!(kv, "size", bl.size, d.size, f);
        nd!(kv, "max", bl.max, d.max, f);
        nd!(kv, "sat", bl.sat, d.sat, f);
        nd!(kv, "tint", bl.tint, d.tint, |v: &[f32; 3]| nums(v));
        p.emit("bloom", "bloom".into(), kv);
    }
    for l in &r.comp {
        p.out += l;
        p.out.push('\n');
    }

    let w = &s.world;
    let mut kv: Kv = vec![];
    if (w.hdri.is_none() && w.pano.is_none()) || w.color != World::default().color {
        kv.push(("color".into(), nums(&w.color)));
    }
    kv.push(("strength".into(), f(&w.strength)));
    if let Some(h) = &w.hdri {
        kv.push(("hdri".into(), quote(h)));
    }
    if let Some(a) = &w.pano {
        kv.push((if a.photo.is_some() { "photo" } else { "pano" }.into(), quote(&a.file)));
        if let Some(p) = &a.photo {
            kv.extend([("lens", p.lens), ("horizon", p.horizon)].into_iter().filter_map(|(k, v)| Some((k.into(), f(&v?)))));
            nd!(kv, "roll", p.roll, 0.0, f);
        }
        if let Some(d) = &a.depth {
            kv.push(("depth".into(), quote(&d.file)));
            kv.extend(d.ends.map(|e| ("depth_ends".into(), nums(&e))));
        }
        kv.extend([("ground", a.ground), ("dome", a.dome)].into_iter().filter_map(|(k, v)| Some((k.into(), f(&v?)))));
        kv.extend(a.at.map(|p| ("pano_at".into(), nums(&p))));
    }
    nd!(kv, "rot", w.rot, [0.0; 3], |v: &[f32; 3]| degs(v));
    if let Some(r) = w.reflect {
        kv.push(("reflect".into(), f(&r)));
    }
    if !w.room_light {
        kv.push(("room_light".into(), "false".into()));
    }
    if let Some(y) = &w.sky {
        kv.push(("sky".into(), "true".into()));
        nd!(kv, "sky_air", y.air, 1.0, f);
        nd!(kv, "sky_dust", y.dust, 1.0, f);
        nd!(kv, "sky_ozone", y.ozone, 1.0, f);
        if let Some(c) = &y.clouds {
            let d = kiln_ir::Clouds::default();
            let word = kiln_ir::Clouds::NAMES.iter().find(|n| n.1 == c.cover);
            kv.push(("clouds".into(), word.map_or_else(|| f(&c.cover), |n| n.0.into())));
            nd!(kv, "clouds_height", c.height, d.height, f);
            nd!(kv, "clouds_wind", c.wind, d.wind, |v: &[f32; 2]| nums(v));
            nd!(kv, "clouds_seed", c.seed, d.seed, |n: &u32| n.to_string());
        }
    }
    if let Some(fg) = &w.fog {
        let d = kiln_ir::Fog::default();
        kv.push(("fog".into(), f(&fg.density)));
        nd!(kv, "fog_color", fg.color, d.color, |v: &[f32; 3]| nums(v));
        nd!(kv, "fog_aniso", fg.anisotropy, d.anisotropy, f);
        if let Some([lo, hi]) = &fg.bounds {
            kv.push(("fog_min".into(), nums(lo)));
            kv.push(("fog_max".into(), nums(hi)));
        }
        nd!(kv, "fog_height", fg.height, d.height, f);
        if fg.height > 0.0 {
            nd!(kv, "fog_base", fg.base, d.base, f);
            if !w.fog_over.is_empty() {
                kv.push(("fog_over".into(), w.fog_over.iter().map(|i| p.n(*i)).collect::<Vec<_>>().join(",")));
            }
        }
        fog_noise(&mut kv, "fog", &fg.noise);
    }
    if w.fog_bounces != 0 {
        kv.push(("fog_bounces".into(), w.fog_bounces.to_string()));
    }
    if !w.extras.is_empty() {
        kv.push(("x".into(), json(&w.extras)));
    }
    p.emit("world", "world".into(), kv);

    for (k, v) in &s.extras {
        p.out.push_str(&format!("extra {} {}\n", name(k), json(v)));
    }

    for tx in &s.textures {
        let mut head = format!("tex {} {}", name(&tx.name), tx.shape.name());
        let d = Shape2::default_of(tx.shape.name()).unwrap();
        let vals: Vec<(&str, f32, f32)> = match (tx.shape, d) {
            (
                Shape2::Rect { w, h, round },
                Shape2::Rect {
                    w: a,
                    h: b,
                    round: c,
                },
            ) => {
                vec![("w", w, a), ("h", h, b), ("round", round, c)]
            }
            (Shape2::Disc { r }, Shape2::Disc { r: a }) => vec![("r", r, a)],
            (Shape2::Ring { r, inner }, Shape2::Ring { r: a, inner: b }) => {
                vec![("r", r, a), ("inner", inner, b)]
            }
            (
                Shape2::Star { r, inner, points },
                Shape2::Star {
                    r: a,
                    inner: b,
                    points: c,
                },
            ) => {
                vec![
                    ("r", r, a),
                    ("inner", inner, b),
                    ("points", points as f32, c as f32),
                ]
            }
            (Shape2::Poly { r, sides }, Shape2::Poly { r: a, sides: b }) => {
                vec![("r", r, a), ("sides", sides as f32, b as f32)]
            }
            _ => vec![],
        };
        for (k, v, dv) in vals {
            if v != dv {
                head += &format!(" {k}={}", fmt_f32(v));
            }
        }
        let dt = Texture::new(tx.id, &tx.name);
        let mut kv: Kv = vec![];
        nd!(kv, "fill", tx.fill, dt.fill, col);
        if let Some(c2) = &tx.fill2 {
            kv.push(("fill2".into(), col(c2)));
        }
        nd!(kv, "bg", tx.bg, dt.bg, col);
        nd!(kv, "size", tx.size, dt.size, |v: &u32| v.to_string());
        if !tx.extras.is_empty() {
            kv.push(("x".into(), json(&tx.extras)));
        }
        p.emit("tex", head, kv);
    }
    for rp in &s.ramps {
        let interp = format!("{:?}", rp.interp).to_lowercase();
        let stops: Vec<String> = rp
            .stops
            .iter()
            .map(|st| format!("{}:{}", fmt_f32(st.pos), col(&st.color)))
            .collect();
        p.out.push_str(&format!(
            "ramp {} {} {}\n",
            name(&rp.name),
            interp,
            stops.join(" ")
        ));
    }

    p.out += &crate::matgraph::print_defs(s);
    for m in &s.materials {
        let d = Material::new(m.id, &m.name);
        let mut kv: Kv = vec![("base".into(), col(&m.base))];
        nd!(kv, "metal", m.metal, d.metal, f);
        nd!(kv, "rough", m.rough, d.rough, f);
        nd!(kv, "ior", m.ior, d.ior, f);
        nd!(kv, "transmission", m.transmission, d.transmission, f);
        nd!(kv, "clearcoat", m.clearcoat, d.clearcoat, f);
        nd!(
            kv,
            "clearcoat_rough",
            m.clearcoat_rough,
            d.clearcoat_rough,
            f
        );
        nd!(kv, "specular", m.specular, d.specular, f);
        nd!(
            kv,
            "specular_color",
            m.specular_color,
            d.specular_color,
            |v: &[f32; 3]| nums(v)
        );
        nd!(kv, "aniso", m.aniso, d.aniso, f);
        nd!(
            kv,
            "aniso_rot",
            m.aniso_rot,
            d.aniso_rot,
            |v: &f32| fmt_deg(*v)
        );
        nd!(kv, "emit", m.emit, d.emit, |v: &[f32; 3]| nums(v));
        nd!(kv, "emit_strength", m.emit_strength, d.emit_strength, f);
        // next to a graph that sets alpha, no `alpha=` means blend
        let blends = m.toon.is_none() && m.graph.as_ref().is_some_and(|g| g.out("alpha").is_some());
        if m.alpha != if blends { AlphaMode::Blend } else { d.alpha } {
            kv.push(("alpha".into(), format!("{:?}", m.alpha).to_lowercase()));
        }
        nd!(kv, "cutoff", m.cutoff, d.cutoff, f);
        nd!(kv, "cull", m.cull, d.cull, |v: &bool| b(*v));
        nd!(kv, "unlit", m.unlit, d.unlit, |v: &bool| b(*v));
        nd!(kv, "normal_scale", m.normal_scale, d.normal_scale, f);
        nd!(kv, "relief", m.relief, d.relief, f);
        nd!(kv, "ao", m.ao, d.ao, f);
        nd!(kv, "vcol", m.vertex_color, d.vertex_color, |v: &bool| b(*v));
        nd!(
            kv,
            "clearcoat_normal_scale",
            m.clearcoat_normal_scale,
            d.clearcoat_normal_scale,
            f
        );
        if let Some(t) = m.toon {
            kv.push(("toon".into(), p.n(t)));
        }
        nd!(kv, "rim", m.rim, d.rim, f);
        nd!(kv, "bevel", m.bevel, d.bevel, f);
        nd!(kv, "vary", m.vary, d.vary, f);
        nd!(kv, "shadow", m.clear_shadow, d.clear_shadow, |c: &bool| if *c { "clear" } else { "full" }.to_string());
        nd!(kv, "translucency", m.translucency, d.translucency, f);
        if let Some(c) = &m.translucency_color {
            kv.push(("translucency_color".into(), nums(c)));
        }
        nd!(kv, "subsurface", m.subsurface, d.subsurface, f);
        if m.subsurface_radius != d.subsurface_radius {
            kv.push(("subsurface_radius".into(), nums(&m.subsurface_radius)));
        }
        nd!(
            kv,
            "subsurface_anisotropy",
            m.subsurface_anisotropy,
            d.subsurface_anisotropy,
            f
        );
        if let Some(l) = &m.layers {
            let d = kiln_ir::Layers::default();
            // what a line may not have without its layer is not written without it
            nd!(kv, "clearcoat_color", l.coat_color, d.coat_color, |v: &[f32; 3]| nums(v));
            nd!(kv, "clearcoat_ior", l.coat_ior, d.coat_ior, f);
            if let Some(x) = &l.coat_dark {
                kv.push(("clearcoat_dark".into(), f(x)));
            }
            nd!(kv, "sheen", l.sheen, d.sheen, f);
            if l.sheen != 0.0 {
                nd!(kv, "sheen_rough", l.sheen_rough, d.sheen_rough, f);
                nd!(kv, "sheen_color", l.sheen_color, d.sheen_color, |v: &[f32; 3]| nums(v));
            }
            nd!(kv, "film", l.film, d.film, f);
            if l.film != 0.0 {
                nd!(kv, "film_ior", l.film_ior, d.film_ior, f);
                nd!(kv, "film_weight", l.film_weight, d.film_weight, f);
            }
            nd!(kv, "dispersion", l.dispersion, d.dispersion, f);
            nd!(kv, "diffuse_rough", l.diffuse_rough, d.diffuse_rough, f);
            nd!(kv, "glass_depth", l.glass_depth, d.glass_depth, f);
        }
        if let Some(v) = &m.volume {
            let d = kiln_ir::Volume::default();
            kv.push(("volume".into(), f(&v.density)));
            nd!(kv, "volume_color", v.color, d.color, |v: &[f32; 3]| nums(v));
            nd!(kv, "volume_aniso", v.anisotropy, d.anisotropy, f);
            nd!(kv, "volume_soft", v.soft, d.soft, f);
            fog_noise(&mut kv, "volume", &v.noise);
        }
        for t in &m.tex {
            let k = t.slot.key();
            kv.push((format!("{k}_tex"), quote(&t.src.to_string())));
            if t.uv != 0 {
                kv.push((format!("{k}_tex_uv"), t.uv.to_string()));
            }
            if let Some(x) = &t.xf {
                kv.push((
                    format!("{k}_tex_xf"),
                    format!(
                        "{},{},{},{}",
                        nums(&x.offset),
                        fmt_deg(x.rotation),
                        nums(&x.scale[..1]),
                        nums(&x.scale[1..])
                    ),
                ));
            }
            if t.wrap != Wrap::Repeat {
                kv.push((format!("{k}_tex_wrap"), t.wrap.name().into()));
            }
            if t.filter != Filter::Linear {
                kv.push((format!("{k}_tex_filter"), t.filter.name().into()));
            }
        }
        if !m.extras.is_empty() {
            kv.push(("x".into(), json(&m.extras)));
        }
        p.emit("mat", crate::matgraph::head(m), kv);
    }

    for m in &s.meshes {
        let mut head = format!("mesh {}", name(&m.name));
        match &m.src {
            MeshSrc::Ref(r) => head += &format!(" from {}", quote(&r.to_string())),
            MeshSrc::Inline(_) => head += " from \"?inline\"",
            MeshSrc::Prim(pr) => {
                let dflt = Prim::default_of(pr.name()).unwrap();
                head += &format!(" {}", pr.name());
                let vals = prim_vals(pr);
                let dvals = prim_vals(&dflt);
                let keys = PRIM_KEYS.iter().find(|(n, _)| *n == pr.name()).unwrap().1;
                for (i, (k, _)) in keys.iter().enumerate() {
                    if vals[i] != dvals[i] {
                        head += &format!(" {k}={}", fmt_f32(vals[i]));
                    }
                }
            }
        }
        let mut kv: Kv = vec![];
        if !m.mats.is_empty() {
            kv.push((
                "mat".into(),
                m.mats.iter().map(|i| p.n(*i)).collect::<Vec<_>>().join(","),
            ));
        }
        if !m.targets.is_empty() {
            kv.push((
                "targets".into(),
                m.targets
                    .iter()
                    .map(|t| name(t))
                    .collect::<Vec<_>>()
                    .join(","),
            ));
        }
        if !m.extras.is_empty() {
            kv.push(("x".into(), json(&m.extras)));
        }
        p.emit("mesh", head, kv);
    }

    for part in crate::many::parts(&s.objects, s.objects.len(), |list| {
        let mut p = P {
            s,
            out: String::new(),
            names: &names,
        };
        objects(&mut p, list);
        p.out
    }) {
        p.out += &part;
    }

    for sk in &s.skins {
        let mut head = format!("skin {}", name(&sk.name));
        let mut kv: Kv = vec![];
        match &sk.ibm {
            Ibm::Ref(r) => head += &format!(" from {}", quote(&r.to_string())),
            Ibm::Identity => kv.push(("ibm".into(), "identity".into())),
            Ibm::Rest => {}
        }
        if let Some(r) = sk.root {
            kv.push(("root".into(), p.n(r)));
        }
        kv.push((
            "joints".into(),
            sk.joints
                .iter()
                .map(|j| p.n(*j))
                .collect::<Vec<_>>()
                .join(","),
        ));
        p.emit("skin", head, kv);
    }

    for c in &s.clips {
        let mut head = format!("clip {}", name(&c.name));
        if let Some(r) = &c.src {
            head += &format!(" from {}", quote(&r.to_string()));
        }
        let mut kv: Kv = vec![];
        if !c.bind.is_empty() {
            kv.push((
                "bind".into(),
                c.bind
                    .iter()
                    .map(|(a, id)| format!("{}:{}", name(a), p.n(*id)))
                    .collect::<Vec<_>>()
                    .join(","),
            ));
        }
        if !c.extras.is_empty() {
            kv.push(("x".into(), json(&c.extras)));
        }
        p.emit("clip", head, kv);
        let keys = c.tracks.iter().map(|t| t.times.len()).sum();
        let line = |t: &Track| {
            let interp = format!("{:?}", t.interp).to_lowercase();
            let lux = t.prop == Prop::Power
                && matches!(s.object(t.target).map(|o| &o.kind), Some(ObjKind::Light(l)) if l.kind == LightKind::Sun);
            let mut line = format!(
                "track {} {}.{} {}",
                name(&c.name),
                p.n(t.target),
                if lux { "strength" } else { t.prop.key() },
                interp
            );
            let w = t.width();
            let per = if t.interp == Interp::Cubic { 3 } else { 1 };
            let vf = |v: &[f32]| {
                if t.prop.is_angle() {
                    degs(v)
                } else if lux {
                    v.iter().map(|x| fmt_sun(*x)).collect::<Vec<_>>().join(",")
                } else {
                    nums(v)
                }
            };
            for (i, time) in t.times.iter().enumerate() {
                let base = i * w * per;
                let parts: Vec<String> = (0..per)
                    .map(|k| vf(&t.values[base + k * w..base + (k + 1) * w]))
                    .collect();
                line += &format!(" {}:{}", fmt_f32(*time), parts.join("/"));
            }
            line.push('\n');
            line
        };
        for part in crate::many::parts(&c.tracks, keys, |ts| ts.iter().map(line).collect::<String>()) {
            p.out += &part;
        }
    }

    for sh in &s.timeline.shots {
        let mut kv: Kv = vec![("frames".into(), format!("{}..{}", sh.start, sh.end))];
        if let Some(c) = sh.camera {
            kv.push(("cam".into(), p.n(c)));
        }
        if let Some(e) = &sh.ext {
            kv.push(("cam".into(), name(&e.camera)));
            kv.push(("scene".into(), quote(&e.scene)));
            kv.push(("src".into(), e.src.to_string()));
        }
        if !sh.extras.is_empty() {
            kv.push(("x".into(), json(&sh.extras)));
        }
        p.emit("shot", format!("shot {}", name(&sh.name)), kv);
    }

    for t in &s.tune {
        let mut kv: Kv = vec![("frames".into(), format!("{}..{}", t.frames[0], t.frames[1]))];
        kv.extend(kiln_tune::KNOBS.iter().filter_map(|k| Some((k.word.to_string(), f(t.set.get(k.word)?)))));
        p.emit("tune", format!("tune {}", name(&t.name)), kv);
    }

    for la in &s.lineart {
        let d = LineArt::new(la.id, &la.name);
        let mut kv: Kv = vec![("source".into(), name(&la.source))];
        nd!(kv, "color", la.color, d.color, col);
        nd!(kv, "radius", la.radius, d.radius, f);
        nd!(kv, "opacity", la.opacity, d.opacity, f);
        nd!(kv, "crease", la.crease, d.crease, |v: &f32| fmt_deg(*v));
        kv.push((
            "edges".into(),
            la.edges
                .iter()
                .map(|e| name(e))
                .collect::<Vec<_>>()
                .join(","),
        ));
        nd!(kv, "layer", la.layer, d.layer, |v: &String| name(v));
        nd!(kv, "material", la.material, d.material, |v: &String| name(
            v
        ));
        if !la.extras.is_empty() {
            kv.push(("x".into(), json(&la.extras)));
        }
        p.emit("lineart", format!("lineart {}", name(&la.name)), kv);
    }
    for o in &s.objects {
        if let Some(g) = &o.geo {
            p.out += &crate::geo::print(&o.name, g);
        }
    }
    for o in &s.objects {
        p.out += &crate::rig::print(o);
    }
    p.out += &crate::parse::moves::print(s);
    p.out += &crate::parse::phys::print(s);
    p.out += &crate::parse::strands::print(s);
    p.out += &crate::parse::paint::print(s);
    p.out += &crate::parse::particles::print(s);
    p.out += &crate::parse::smoke::print(s);
    p.out += &crate::parse::liquid::print(s);
    p.out += &crate::parse::water::print(s);
    p.out += &crate::code::print(s);
    let _ = p.s;
    p.out
}

/// The `obj`, `light` and `cam` lines of `list`.
fn objects(p: &mut P, list: &[Object]) {
    let f = |v: &f32| fmt_f32(*v);
    for o in list {
        let mut kv: Kv = vec![];
        match &o.kind {
            ObjKind::Empty | ObjKind::Mesh(_) => {
                if let ObjKind::Mesh(mi) = &o.kind {
                    kv.push(("mesh".into(), p.n(mi.mesh)));
                }
                if !o.mats.is_empty() {
                    let m: Vec<String> = o.mats.iter().map(|i| p.n(*i)).collect();
                    kv.push(("mat".into(), m.join(",")));
                }
                if let ObjKind::Mesh(mi) = &o.kind {
                    if let Some(sk) = mi.skin {
                        kv.push(("skin".into(), p.n(sk)));
                    }
                    if !mi.morph.is_empty() {
                        kv.push(("morph".into(), nums(&mi.morph)));
                    }
                    if let Some(ol) = &mi.outline {
                        let d = Outline::default();
                        kv.push(("outline".into(), f(&ol.thickness)));
                        if let Some(ink) = ol.ink {
                            kv.push(("ink".into(), p.n(ink)));
                        }
                        nd!(kv, "outline_offset", ol.offset, d.offset, f);
                        nd!(kv, "outline_flip", ol.flip, d.flip, |v: &bool| b(*v));
                        nd!(kv, "outline_rim", ol.rim, d.rim, |v: &bool| b(*v));
                        nd!(
                            kv,
                            "outline_mat_offset",
                            ol.mat_offset,
                            d.mat_offset,
                            |v: &i32| v.to_string()
                        );
                        nd!(kv, "outline_baked", ol.baked, d.baked, |v: &bool| b(*v));
                    }
                }
                p.xf(o, &mut kv);
                if let Some(ps) = &o.pose {
                    let d = Transform::default();
                    let n0 = kv.len();
                    if ps.rot != d.rot {
                        kv.push(("pose_rot".into(), degs(&ps.rot)));
                    }
                    if ps.scale != d.scale {
                        kv.push(("pose_scale".into(), nums(&ps.scale)));
                    }
                    if ps.pos != d.pos || kv.len() == n0 {
                        kv.push(("pose_pos".into(), nums(&ps.pos)));
                    }
                }
                if let Some(a) = o.armature {
                    kv.push(("armature".into(), p.n(a)));
                }
                if !o.shadow {
                    kv.push(("shadow".into(), b(false)));
                }
                if !o.camera {
                    kv.push(("camera".into(), b(false)));
                }
                if o.shadow_catcher {
                    kv.push(("shadow_catcher".into(), b(true)));
                }
                if o.holdout {
                    kv.push(("holdout".into(), b(true)));
                }
                if let Some(u) = &o.subsurf {
                    kv.push(("subsurf".into(), u.levels.to_string()));
                    if u.crease != 1.0 {
                        kv.push(("crease".into(), nums(&[u.angle, u.crease])));
                    } else if u.angle < 180.0 {
                        kv.push(("crease".into(), nums(&[u.angle])));
                    }
                }
                match o.uv {
                    Some(kiln_ir::UvMap::Auto) => kv.push(("uv".into(), "auto".into())),
                    Some(kiln_ir::UvMap::Box(1.0)) => kv.push(("uv".into(), "box".into())),
                    Some(kiln_ir::UvMap::Box(s)) => {
                        kv.push(("uv".into(), format!("box,{}", nums(&[s]))));
                    }
                    None => {}
                }
                if let Some(x) = &o.disp {
                    let bump = x.src == "bump";
                    kv.push(("disp".into(), if bump { x.src.clone() } else { quote(&x.src) }));
                    if x.mid != 0.0 {
                        kv.push(("height".into(), nums(&[x.height, x.mid])));
                    } else if x.height != kiln_ir::Disp::new(&x.src).height {
                        kv.push(("height".into(), nums(&[x.height])));
                    }
                    if x.dice != 4.0 {
                        kv.push(("dice".into(), nums(&[x.dice])));
                    }
                }
                p.emit("obj", format!("obj {}", name(&o.name)), kv);
            }
            ObjKind::Light(l) => {
                let d = Light::new(l.kind);
                let kind = format!("{:?}", l.kind).to_lowercase();
                if l.kind == LightKind::Sun {
                    kv.push(("strength".into(), fmt_sun(l.power)));
                } else {
                    kv.push(("power".into(), f(&l.power)));
                }
                nd!(kv, "color", l.color, d.color, |v: &[f32; 3]| nums(v));
                nd!(kv, "radius", l.radius, d.radius, f);
                nd!(kv, "angle", l.angle, d.angle, |v: &f32| fmt_deg(*v));
                nd!(kv, "cone", l.cone, d.cone, |v: &f32| fmt_deg(*v));
                nd!(kv, "blend", l.blend, d.blend, f);
                if l.shape != d.shape {
                    kv.push(("shape".into(), format!("{:?}", l.shape).to_lowercase()));
                }
                nd!(kv, "size", l.size, d.size, |v: &[f32; 2]| if v[0] == v[1] { f(&v[0]) } else { nums(v) });
                nd!(kv, "spread", l.spread, d.spread, |v: &f32| fmt_deg(*v));
                nd!(kv, "soft", l.soft, d.soft, f);
                nd!(kv, "shadow", l.shadow, d.shadow, |v: &bool| b(*v));
                if l.sky {
                    kv.push(("sky".into(), "true".into()));
                }
                let only: Vec<String> = l.only.iter().map(|i| p.n(*i)).chain(l.only_made.iter().map(|n| name(n))).collect();
                if !only.is_empty() {
                    kv.push(("only".into(), only.join(",")));
                }
                if let Some(rg) = l.range {
                    kv.push(("range".into(), f(&rg)));
                }
                nd!(
                    kv,
                    "soft_falloff",
                    l.soft_falloff,
                    d.soft_falloff,
                    |v: &bool| b(*v)
                );
                if let Some(t) = l.temp {
                    kv.push(("temp".into(), f(&t)));
                }
                p.xf(o, &mut kv);
                p.emit("light", format!("light {} {}", name(&o.name), kind), kv);
            }
            ObjKind::Camera(c) => {
                let d = Camera::default();
                if c.proj == Proj::Ortho {
                    kv.push(("ortho".into(), f(&c.ortho_scale)));
                }
                if let Some(r) = &c.ray {
                    kv.push(("ray".into(), quote(r)));
                }
                let deg = |v: &[f32; 2]| format!("{}..{}", fmt_deg(v[0]), fmt_deg(v[1]));
                if let Some(t) = &c.shot {
                    kv.extend(crate::parse::shots::print(t, &|i| p.n(i)));
                }
                if let Some(p) = &c.pano {
                    use kiln_ir::camera::Pano;
                    kv.push(("pano".into(), p.name().into()));
                    match p {
                        Pano::Equirect { lat, lon } => {
                            kv.push(("lat".into(), deg(lat)));
                            kv.push(("lon".into(), deg(lon)));
                        }
                        Pano::Equidistant { fov } | Pano::Equisolid { fov, .. } => {
                            kv.push(("fov".into(), fmt_deg(*fov)));
                        }
                        Pano::Poly { fov, k } => {
                            kv.push(("fov".into(), fmt_deg(*fov)));
                            kv.push(("k".into(), k.map(fmt_f32).join(",")));
                        }
                        Pano::Cylinder { lon, tall, radius } => {
                            kv.push(("lon".into(), deg(lon)));
                            kv.push(("tall".into(), format!("{}..{}", fmt_f32(tall[0]), fmt_f32(tall[1]))));
                            kv.push(("radius".into(), f(radius)));
                        }
                        Pano::Mirror | Pano::Face => {}
                    }
                }
                if c.shot.as_ref().is_none_or(|s| s.lens() * c.sensor / 36.0 != c.lens) {
                    kv.push(("lens".into(), f(&c.lens)));
                }
                if let Some(b) = c.blur {
                    kv.push(("blur".into(), kiln_ir::shot::Blur::NAMES[b as usize].into()));
                }
                match c.sharp {
                    Some(kiln_ir::shot::Sharp::On(o)) => kv.push(("sharp".into(), p.n(o))),
                    Some(kiln_ir::shot::Sharp::At(v)) => kv.push(("sharp".into(), f(&v))),
                    None => {}
                }
                nd!(kv, "shift", c.shift, d.shift, |v: &[f32; 2]| v.map(fmt_f32).join(","));
                if let Some(s) = &c.stereo {
                    let d = kiln_ir::camera::Stereo::default();
                    kv.push(("stereo".into(), format!("{:?}", s.mode).to_lowercase()));
                    nd!(kv, "ipd", s.ipd, d.ipd, f);
                    nd!(kv, "converge", s.converge, d.converge, f);
                    nd!(kv, "pivot", s.pivot, d.pivot, |v: &i8| crate::schema::PIVOTS[(*v + 1).clamp(0, 2) as usize].to_string());
                    nd!(kv, "spherical", s.spherical, d.spherical, |v: &bool| b(*v));
                    if let Some(v) = &s.poles {
                        kv.push(("poles".into(), deg(v)));
                    }
                    nd!(kv, "eyes", s.layout, d.layout, |v: &kiln_ir::camera::Layout| format!("{v:?}").to_lowercase());
                }
                nd!(kv, "sensor", c.sensor, d.sensor, f);
                nd!(kv, "sensor_height", c.sensor_height, d.sensor_height, f);
                if c.fit != d.fit {
                    kv.push(("fit".into(), format!("{:?}", c.fit).to_lowercase()));
                }
                if c.clip != d.clip || c.clip_set {
                    kv.push(("clip".into(), format!("{}..{}", fmt_f32(c.clip[0]), fmt_f32(c.clip[1]))));
                }
                if let Some(dof) = &c.dof {
                    let dd = Dof::default();
                    let own = c.shot.is_none() && c.blur.is_none() && c.sharp.is_none();
                    if own || dof.fstop > 0.0 {
                        kv.push(("fstop".into(), f(&dof.fstop)));
                    }
                    nd!(kv, "focus", dof.focus, if own { dd.focus } else { 0.0 }, f);
                    if let Some(fo) = dof.focus_obj {
                        kv.push(("focus_obj".into(), p.n(fo)));
                    }
                    nd!(kv, "blades", dof.blades, dd.blades, |v: &u32| v.to_string());
                    nd!(kv, "aperture_rot", dof.rotation, dd.rotation, |v: &f32| {
                        fmt_deg(*v)
                    });
                    nd!(kv, "aperture_ratio", dof.ratio, dd.ratio, f);
                }
                p.xf(o, &mut kv);
                p.emit("cam", format!("cam {}", name(&o.name)), kv);
            }
        }
    }
}

pub(crate) fn prim_vals(p: &Prim) -> Vec<f32> {
    match *p {
        Prim::Cube { size } | Prim::Plane { size } => vec![size],
        Prim::Sphere { r, seg, rings } => vec![r, seg as f32, rings as f32],
        Prim::Ico { r, subdiv } => vec![r, subdiv as f32],
        Prim::Cylinder { r, depth, verts } => vec![r, depth, verts as f32],
        Prim::Cone {
            r1,
            r2,
            depth,
            verts,
        } => vec![r1, r2, depth, verts as f32],
        Prim::Torus {
            r,
            minor,
            seg,
            rings,
        } => vec![r, minor, seg as f32, rings as f32],
        Prim::Star { r, inner, points } => vec![r, inner, points as f32],
        Prim::Poly { r, sides } => vec![r, sides as f32],
        Prim::Rrect { w, h, round } => vec![w, h, round],
    }
}

/// `<p>_noise=`, `<p>_noise_size=`, `<p>_wind=` (see `parse::fog_noise`).
fn fog_noise(kv: &mut Vec<(String, String)>, p: &str, n: &kiln_ir::FogNoise) {
    let d = kiln_ir::FogNoise::default();
    if n.amount != d.amount {
        kv.push((format!("{p}_noise"), fmt_f32(n.amount)));
    }
    if n.size != d.size {
        kv.push((format!("{p}_noise_size"), fmt_f32(n.size)));
    }
    if n.wind != d.wind {
        kv.push((format!("{p}_wind"), nums(&n.wind)));
    }
}
