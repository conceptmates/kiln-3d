//! Canonical printer: fixed statement and key order, defaults omitted, shortest exact numbers.
use crate::num::{fmt_deg, fmt_f32, fmt_sun};
use crate::schema::{schema, PRIM_KEYS};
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
    names: HashMap<Id, &'a str>,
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
    let mut names: HashMap<Id, &str> = HashMap::new();
    for k in Kind::ALL {
        names.extend(s.entities(k));
    }
    let mut p = P {
        s,
        out: String::with_capacity(4096),
        names,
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
    if r.denoise != d.denoise {
        kv.push(("denoise".into(), r.denoise.as_str().into()));
    }
    nd!(kv, "shutter", r.shutter, d.shutter, f);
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
    nd!(kv, "view", r.view, d.view, |v: &String| name(v));
    nd!(kv, "look", r.look, d.look, |v: &String| name(v));
    nd!(kv, "exposure", r.exposure, d.exposure, f);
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
    if w.hdri.is_none() || w.color != World::default().color {
        kv.push(("color".into(), nums(&w.color)));
    }
    kv.push(("strength".into(), f(&w.strength)));
    if let Some(h) = &w.hdri {
        kv.push(("hdri".into(), quote(h)));
    }
    nd!(kv, "rot", w.rot, [0.0; 3], |v: &[f32; 3]| degs(v));
    if let Some(r) = w.reflect {
        kv.push(("reflect".into(), f(&r)));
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
        if m.alpha != d.alpha {
            kv.push(("alpha".into(), format!("{:?}", m.alpha).to_lowercase()));
        }
        nd!(kv, "cutoff", m.cutoff, d.cutoff, f);
        nd!(kv, "cull", m.cull, d.cull, |v: &bool| b(*v));
        nd!(kv, "unlit", m.unlit, d.unlit, |v: &bool| b(*v));
        nd!(kv, "normal_scale", m.normal_scale, d.normal_scale, f);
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
        nd!(kv, "translucency", m.translucency, d.translucency, f);
        if let Some(c) = &m.translucency_color {
            kv.push(("translucency_color".into(), nums(c)));
        }
        nd!(kv, "subsurface", m.subsurface, d.subsurface, f);
        if m.subsurface_radius != d.subsurface_radius {
            kv.push(("subsurface_radius".into(), nums(&m.subsurface_radius)));
        }
        nd!(kv, "subsurface_anisotropy", m.subsurface_anisotropy, d.subsurface_anisotropy, f);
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
        p.emit("mat", format!("mat {}", name(&m.name)), kv);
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

    for o in &s.objects {
        let mut kv: Kv = vec![];
        match &o.kind {
            ObjKind::Empty | ObjKind::Mesh(_) => {
                if let ObjKind::Mesh(mi) = &o.kind {
                    kv.push(("mesh".into(), p.n(mi.mesh)));
                    if !o.mats.is_empty() {
                        let m: Vec<String> = o.mats.iter().map(|i| p.n(*i)).collect();
                        kv.push(("mat".into(), m.join(",")));
                    }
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
                nd!(kv, "size", l.size, d.size, |v: &[f32; 2]| nums(v));
                nd!(kv, "spread", l.spread, d.spread, |v: &f32| fmt_deg(*v));
                nd!(kv, "shadow", l.shadow, d.shadow, |v: &bool| b(*v));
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
                kv.push(("lens".into(), f(&c.lens)));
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
                nd!(kv, "clip", c.clip, d.clip, |v: &[f32; 2]| format!(
                    "{}..{}",
                    fmt_f32(v[0]),
                    fmt_f32(v[1])
                ));
                if let Some(dof) = &c.dof {
                    let dd = Dof::default();
                    kv.push(("fstop".into(), f(&dof.fstop)));
                    nd!(kv, "focus", dof.focus, dd.focus, f);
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
        for t in &c.tracks {
            let interp = format!("{:?}", t.interp).to_lowercase();
            let mut line = format!(
                "track {} {}.{} {}",
                name(&c.name),
                p.n(t.target),
                t.prop.key(),
                interp
            );
            let w = t.width();
            let per = if t.interp == Interp::Cubic { 3 } else { 1 };
            let vf = |v: &[f32]| {
                if t.prop == Prop::Rot {
                    degs(v)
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
            p.out.push_str(&line);
            p.out.push('\n');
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
    p.out += &crate::parse::particles::print(s);
    p.out += &crate::code::print(s);
    let _ = p.s;
    p.out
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
