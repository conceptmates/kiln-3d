//! Physics lines (kiln-phys simulates them; see `docs/PHYSICS.md`).
//!
//! ```text
//! physics gravity=0,0,-9.81 substeps=10 frames=0..120 wind=1,0,0 gust=0.3   # optional
//! body Ball active shape=sphere mass=0.6 bounce=0.7 vel=0,1,0
//! body Floor passive
//! cloth Throw cotton pin=top/8 detail=0.02
//! joint Door hinge to=Frame at=0,0,1 axis=0,0,1 limits=-90..90
//! ```
//!
//! ```
//! let src = "kiln 1\nscene s\nmesh c cube\nobj A mesh=c pos=0,0,3\nobj F mesh=c\nphysics substeps=20\nbody F passive\nbody A mass=2 spin=0,0,90\njoint A hinge to=F limits=-45..45\n";
//! let s = kiln_lang::parse(src).unwrap();
//! let b = s.objects[0].phys.as_ref().unwrap().body.as_ref().unwrap();
//! assert_eq!((b.mass, b.spin[2]), (Some(2.0), 90f32.to_radians()));
//! let t = kiln_lang::print(&s);
//! assert!(t.contains("\nphysics substeps=20\nbody A active mass=2 spin=0,0,90\nbody F passive\njoint A hinge to=F limits=-45..45\n"), "{t}");
//! assert_eq!(kiln_lang::parse(&t).unwrap(), s);
//! let e = kiln_lang::parse("kiln 1\nscene s\nobj A\nbody A bouncy\n").unwrap_err();
//! assert!(e[0].to_string().starts_with("4:8: bad body type 'bouncy'"), "{}", e[0]);
//! ```
use super::*;
use crate::print::name as pname;
use kiln_ir::phys::*;

/// Object a line is about.
fn target(st: &St, names: &Names, errs: &mut Vec<Error>) -> Option<Id> {
    need_name(st, errs)?;
    match C::resolve(names, &st.pos[0], st.no, Kind::Object, "obj") {
        Ok(id) => Some(id),
        Err(e) => {
            errs.push(e);
            None
        }
    }
}

/// The bare word after the name, one of `opts`.
fn word(st: &St, what: &str, opts: &[&str], errs: &mut Vec<Error>) -> Option<usize> {
    let t = st.pos.get(1)?;
    let i = opts.iter().position(|o| *o == t.text.to_lowercase());
    if i.is_none() {
        errs.push(Error::new(
            st.no,
            t.col,
            format!("bad {what} '{}'", t.text),
            suggest(&t.text, opts.iter().copied()),
        ));
    }
    i
}

/// A value that must lie in `lo..=hi`.
pub(super) fn within(c: &mut C, k: &str, lo: f32, hi: f32) -> Option<f32> {
    c.get(k, |t, no| {
        let v = p_num(t, no)?;
        if v >= lo && v <= hi {
            return Ok(v);
        }
        let want = if hi == f32::MAX {
            format!("{k} is at least {lo}")
        } else {
            format!("{k} is {lo}..{hi}")
        };
        Err(Error::new(
            no,
            t.col,
            format!("{k}={v} is out of range"),
            want,
        ))
    })
}

fn slot<'a>(
    st: &St,
    s: &mut Vec<(Id, usize, Phys)>,
    id: Id,
    errs: &'a mut Vec<Error>,
) -> (usize, &'a mut Vec<Error>) {
    let i = s.iter().position(|x| x.0 == id).unwrap_or_else(|| {
        s.push((id, st.no, Phys::default()));
        s.len() - 1
    });
    (i, errs)
}

/// Parsed lines, put on their objects by [`finish`].
pub(super) type Acc = Vec<(Id, usize, Phys)>;

pub(super) fn line(st: &St, names: &Names, s: &mut Scene, acc: &mut Acc, errs: &mut Vec<Error>) {
    const TINY: f32 = 1e-9;
    if st.kw == "physics" {
        extra_pos(st, 0, errs, "physics gravity=0,0,-9.81 substeps=10");
        let mut c = C::new(st, names, errs);
        let d = Physics::default();
        s.physics = Some(Physics {
            gravity: c.v3("gravity").unwrap_or(d.gravity),
            substeps: within(&mut c, "substeps", 1.0, 1000.0).map_or(d.substeps, |v| v as u32),
            frames: c.irange("frames").map(|(a, b)| [a, b]),
            wind: c.v3("wind").unwrap_or(d.wind),
            gust: within(&mut c, "gust", 0.0, 10.0).unwrap_or(d.gust),
            seed: within(&mut c, "seed", 0.0, 1e9).map_or(d.seed, |v| v as u32),
        });
        if s.physics
            .as_ref()
            .and_then(|p| p.frames)
            .is_some_and(|f| f[1] < f[0])
        {
            errs.push(Error::new(
                st.no,
                1,
                "physics frames end before they start",
                "frames=0..120",
            ));
        }
        if s.physics.as_ref() == Some(&d) {
            s.physics = None;
        }
        return;
    }
    let Some(id) = target(st, names, errs) else {
        return;
    };
    let (i, errs) = slot(st, acc, id, errs);
    let twice = |errs: &mut Vec<Error>| {
        errs.push(Error::new(
            st.no,
            st.kw_col,
            format!("second {} line for '{}'", st.kw, st.pos[0].text),
            "merge it into the first one",
        ))
    };
    match st.kw.as_str() {
        "body" => {
            let kinds = [BodyKind::Active, BodyKind::Passive, BodyKind::Animated, BodyKind::Soft];
            let kind = word(st, "body type", &BodyKind::NAMES, errs).map_or(kinds[0], |i| kinds[i]);
            extra_pos(
                st,
                2,
                errs,
                "body <obj> active|passive|animated|soft key=value ...",
            );
            let mut c = C::new(st, names, errs);
            let d = Body::default();
            let shapes = [
                BodyShape::Auto,
                BodyShape::Box,
                BodyShape::Sphere,
                BodyShape::Capsule,
                BodyShape::Cylinder,
                BodyShape::Hull,
                BodyShape::Mesh,
            ];
            let b = Body {
                kind,
                shape: c
                    .en("shape", &BodyShape::NAMES)
                    .map_or(d.shape, |i| shapes[i]),
                mass: within(&mut c, "mass", TINY, f32::MAX),
                density: within(&mut c, "density", TINY, f32::MAX).unwrap_or(d.density),
                friction: within(&mut c, "friction", 0.0, 100.0).unwrap_or(d.friction),
                bounce: within(&mut c, "bounce", 0.0, 1.0).unwrap_or(d.bounce),
                damping: c.v2("damping").unwrap_or(d.damping).map(|v| v.max(0.0)),
                vel: c.v3("vel").unwrap_or(d.vel),
                spin: c.ang3("spin").unwrap_or(d.spin),
                start: c.int("start").map(|v| v as i32),
                stiffness: within(&mut c, "stiffness", 1.0, 1e9),
                detail: within(&mut c, "detail", 1e-4, f32::MAX),
            };
            let not = match kind {
                BodyKind::Soft => &["shape", "bounce"][..],
                _ => &["stiffness", "detail"],
            };
            if let Some((t, _)) = st.kv.iter().find(|(t, _)| not.contains(&t.text.as_str())) {
                let hint = "stiffness= and detail= are for a soft body, shape= and bounce= for the others";
                let msg = format!("'{}' has no effect on a body that is {}", t.text, kind.name());
                c.errs.push(Error::new(st.no, t.col, msg, hint));
            }
            if !matches!(kind, BodyKind::Active | BodyKind::Soft) {
                for k in ["mass", "density", "vel", "spin", "start", "damping"] {
                    if let Some((t, _)) = st.kv.iter().find(|(t, _)| t.text == k) {
                        c.errs.push(Error::new(
                            st.no,
                            t.col,
                            format!("'{k}' has no effect on a body that is {}", kind.name()),
                            "only an active body is moved by the simulation",
                        ));
                    }
                }
            }
            c.done("");
            if acc[i].2.body.replace(b).is_some() {
                twice(errs);
            }
        }
        "cloth" => {
            let fabrics = [Fabric::Cotton, Fabric::Silk, Fabric::Linen, Fabric::Leather];
            let fabric =
                word(st, "fabric", &Fabric::NAMES, errs).map_or(fabrics[0], |i| fabrics[i]);
            extra_pos(
                st,
                2,
                errs,
                "cloth <obj> cotton|silk|linen|leather key=value ...",
            );
            let mut c = C::new(st, names, errs);
            let pin_col = c.kv.get("pin").map(|t| t.col);
            let cl = Cloth {
                fabric,
                pin: c.words("pin").unwrap_or_default(),
                detail: within(&mut c, "detail", 1e-4, 100.0),
                density: within(&mut c, "density", TINY, f32::MAX),
                stretch: within(&mut c, "stretch", TINY, f32::MAX),
                shear: within(&mut c, "shear", 0.0, f32::MAX),
                bend: within(&mut c, "bend", 0.0, f32::MAX),
                thickness: within(&mut c, "thickness", 1e-5, 1.0),
                friction: within(&mut c, "friction", 0.0, 100.0),
                damping: within(&mut c, "damping", 0.0, f32::MAX),
                substeps: within(&mut c, "substeps", 1.0, 10000.0).map(|v| v as u32),
                no_self: !c.boolean("self").unwrap_or(true),
            };
            for p in &cl.pin {
                if let Err((m, h)) = check_pin(p, names) {
                    c.errs.push(Error::new(st.no, pin_col.unwrap_or(1), m, h));
                }
            }
            c.done("");
            if acc[i].2.cloth.replace(cl).is_some() {
                twice(errs);
            }
        }
        _ => {
            let Some(k) = word(st, "joint type", &JointKind::NAMES, errs) else {
                if st.pos.len() < 2 {
                    errs.push(Error::new(
                        st.no,
                        st.kw_col,
                        "joint needs a type",
                        "joint <obj> fixed|hinge|ball|slider|spring to=<obj> at=x,y,z",
                    ));
                }
                return;
            };
            extra_pos(
                st,
                2,
                errs,
                "joint <obj> hinge to=<obj> at=x,y,z axis=0,0,1",
            );
            let mut c = C::new(st, names, errs);
            let kind = JointKind::ALL[k];
            let d = Joint::new(kind);
            let mut j = Joint {
                to: c.rf("to", Kind::Object),
                at: c.v3("at"),
                collide: c.boolean("collide").unwrap_or(false),
                ..d.clone()
            };
            if matches!(kind, JointKind::Hinge | JointKind::Slider) {
                j.axis = c.v3("axis").unwrap_or(d.axis);
                j.limits = c.nrange("limits").map(|l| {
                    if kind == JointKind::Hinge {
                        l.map(|v| deg_to_rad(v as f64))
                    } else {
                        l
                    }
                });
                if j.axis == [0.0; 3] {
                    c.errs.push(Error::new(
                        st.no,
                        1,
                        "joint axis has no direction",
                        "axis=0,0,1",
                    ));
                }
                if j.limits.is_some_and(|l| l[0] > l[1]) {
                    c.errs.push(Error::new(
                        st.no,
                        1,
                        "joint limits are reversed",
                        "limits=-90..90",
                    ));
                }
            }
            if kind == JointKind::Spring {
                j.at2 = c.v3("at2");
                j.length = within(&mut c, "length", 0.0, f32::MAX);
                j.stiffness = within(&mut c, "stiffness", 0.0, f32::MAX).unwrap_or(d.stiffness);
                j.damping = within(&mut c, "damping", 0.0, f32::MAX).unwrap_or(d.damping);
            }
            if j.to == Some(id) {
                c.errs.push(Error::new(
                    st.no,
                    1,
                    "a joint needs two different bodies",
                    "to=<other obj>, or leave to= out for the world",
                ));
            }
            c.done(&format!("not a key of a {} joint", kind.name()));
            acc[i].2.joints.push(j);
        }
    }
}

/// Sides a pin can name.
pub(crate) const SIDES: [&str; 7] = ["top", "bottom", "left", "right", "front", "back", "corners"];

fn check_pin(p: &str, names: &Names) -> Result<(), (String, String)> {
    let hint =
        "pin=top | top/8 | corners | @Rod | group:hem (sides: top bottom left right front back)";
    if let Some(o) = p.strip_prefix('@') {
        if names.contains_key(&(Kind::Object, o.to_string())) {
            return Ok(());
        }
        return Err((format!("pin: unknown obj '{o}'"), hint.into()));
    }
    if p.strip_prefix("group:").is_some_and(|g| !g.is_empty()) {
        return Ok(());
    }
    let (side, n) = p.split_once('/').map_or((p, None), |(a, b)| (a, Some(b)));
    if SIDES.contains(&side)
        && n.is_none_or(|n| side != "corners" && n.parse::<u32>().is_ok_and(|n| n > 0))
    {
        return Ok(());
    }
    Err((format!("bad pin '{p}'"), hint.into()))
}

/// Check the lines and put them on their objects.
pub(super) fn finish(acc: Acc, s: &mut Scene, errs: &mut Vec<Error>) {
    let bodies: HashSet<Id> = acc
        .iter()
        .filter(|x| x.2.body.is_some())
        .map(|x| x.0)
        .collect();
    for (id, no, p) in acc {
        let Some(o) = s.objects.iter().find(|o| o.id == id) else {
            continue;
        };
        let name = o.name.clone();
        let mut bad = |m: String, h: &str| errs.push(Error::new(no, 1, m, h.to_string()));
        if matches!(o.kind, ObjKind::Light(_) | ObjKind::Camera(_)) {
            bad(
                format!("physics on '{name}', a light or camera"),
                "parent it to an obj with a body",
            );
        }
        if p.cloth.is_some() && !matches!(o.kind, ObjKind::Mesh(_)) && o.geo.is_none() {
            bad(
                format!("cloth '{name}' has no mesh"),
                "cloth goes on an obj with mesh=",
            );
        }
        if p.cloth.is_some() && p.body.is_some() {
            bad(
                format!("'{name}' is both a body and cloth"),
                "keep one of the two lines",
            );
        }
        if !p.joints.is_empty() && p.body.is_none() {
            bad(
                format!("joint on '{name}', which has no body line"),
                "add `body <obj> active`",
            );
        }
        for t in p.joints.iter().filter_map(|j| j.to) {
            if !bodies.contains(&t) {
                let n = s.object(t).map(|o| o.name.clone()).unwrap_or_default();
                bad(
                    format!("joint {name}: '{n}' has no body line"),
                    "add `body <obj> passive`",
                );
            }
        }
        if let Some(o) = s.object_mut(id) {
            o.phys = Some(Box::new(p));
        }
    }
}

/// The physics lines of a scene, canonical.
pub(crate) fn print(s: &Scene) -> String {
    use crate::num::{fmt_deg, fmt_f32};
    let v3 = |v: &[f32]| v.iter().map(|x| fmt_f32(*x)).collect::<Vec<_>>().join(",");
    let mut t = String::new();
    if let Some(p) = &s.physics {
        let d = Physics::default();
        let mut l = String::from("physics");
        if p.gravity != d.gravity {
            l += &format!(" gravity={}", v3(&p.gravity));
        }
        if p.substeps != d.substeps {
            l += &format!(" substeps={}", p.substeps);
        }
        if let Some(f) = p.frames {
            l += &format!(" frames={}..{}", f[0], f[1]);
        }
        if p.wind != d.wind {
            l += &format!(" wind={}", v3(&p.wind));
        }
        if p.gust != d.gust {
            l += &format!(" gust={}", fmt_f32(p.gust));
        }
        if p.seed != d.seed {
            l += &format!(" seed={}", p.seed);
        }
        t += &l;
        t.push('\n');
    }
    let of = |o: &Object| o.phys.clone().unwrap_or_default();
    for o in &s.objects {
        let Some(b) = of(o).body else { continue };
        let d = Body::default();
        t += &format!("body {} {}", pname(&o.name), b.kind.name());
        if b.shape != d.shape {
            t += &format!(" shape={}", b.shape.name());
        }
        if let Some(m) = b.mass {
            t += &format!(" mass={}", fmt_f32(m));
        }
        for (k, v, d) in [
            ("density", b.density, d.density),
            ("friction", b.friction, d.friction),
            ("bounce", b.bounce, d.bounce),
        ] {
            if v != d {
                t += &format!(" {k}={}", fmt_f32(v));
            }
        }
        if b.damping != d.damping {
            t += &format!(" damping={}", v3(&b.damping));
        }
        if b.vel != d.vel {
            t += &format!(" vel={}", v3(&b.vel));
        }
        if b.spin != d.spin {
            t += &format!(" spin={}", b.spin.map(fmt_deg).join(","));
        }
        if let Some(f) = b.start {
            t += &format!(" start={f}");
        }
        for (k, v) in [("stiffness", b.stiffness), ("detail", b.detail)] {
            if let Some(v) = v {
                t += &format!(" {k}={}", fmt_f32(v));
            }
        }
        t.push('\n');
    }
    for o in &s.objects {
        let Some(c) = of(o).cloth else { continue };
        t += &format!("cloth {} {}", pname(&o.name), c.fabric.name());
        if !c.pin.is_empty() {
            let w = |p: &String| {
                if p.chars()
                    .all(|c| c.is_ascii_alphanumeric() || "_.-@/:".contains(c))
                {
                    p.clone()
                } else {
                    crate::print::quote(p)
                }
            };
            t += &format!(" pin={}", c.pin.iter().map(w).collect::<Vec<_>>().join(","));
        }
        for (k, v) in [
            ("detail", c.detail),
            ("density", c.density),
            ("stretch", c.stretch),
            ("shear", c.shear),
            ("bend", c.bend),
            ("thickness", c.thickness),
            ("friction", c.friction),
            ("damping", c.damping),
        ] {
            if let Some(v) = v {
                t += &format!(" {k}={}", fmt_f32(v));
            }
        }
        if let Some(n) = c.substeps {
            t += &format!(" substeps={n}");
        }
        if c.no_self {
            t += " self=false";
        }
        t.push('\n');
    }
    for o in &s.objects {
        for j in of(o).joints {
            let d = Joint::new(j.kind);
            t += &format!("joint {} {}", pname(&o.name), j.kind.name());
            if let Some(n) = j.to.and_then(|i| s.object(i)) {
                t += &format!(" to={}", pname(&n.name));
            }
            if let Some(a) = j.at {
                t += &format!(" at={}", v3(&a));
            }
            if let Some(a) = j.at2 {
                t += &format!(" at2={}", v3(&a));
            }
            if j.axis != d.axis {
                t += &format!(" axis={}", v3(&j.axis));
            }
            if let Some(l) = j.limits {
                let f = if j.kind == JointKind::Hinge {
                    fmt_deg
                } else {
                    fmt_f32
                };
                t += &format!(" limits={}..{}", f(l[0]), f(l[1]));
            }
            if let Some(l) = j.length {
                t += &format!(" length={}", fmt_f32(l));
            }
            if j.stiffness != d.stiffness {
                t += &format!(" stiffness={}", fmt_f32(j.stiffness));
            }
            if j.damping != d.damping {
                t += &format!(" damping={}", fmt_f32(j.damping));
            }
            if j.collide {
                t += " collide=true";
            }
            t.push('\n');
        }
    }
    t
}
