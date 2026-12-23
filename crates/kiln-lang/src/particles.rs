//! Particle lines (kiln-phys simulates them; see `docs/PARTICLES.md`).
//!
//! ```text
//! particles Rain from=box area=20,20,0.1 rate=2000 life=2 vel=0,0,-9 draw=streak size=0.004 hit=die
//! force Rain turbulence strength=0.5 scale=2
//! rule Rain opacity = 0.4*(1-age)
//! ```
//!
//! A name no `obj` line declares becomes an empty object, which `pos=`, `rot=` and `parent=` here can place.
//!
//! ```
//! let src = "kiln 1\nscene s\nobj F\nparticles P from=disc area=0.5 rate=100..200 life=1..2 color=#f00,#ff8800 hit=bounce\nforce P attract to=F strength=-2\nrule P vel += curl(pos*2)*0.3  # swirl\n";
//! let s = kiln_lang::parse(src).unwrap();
//! let t = kiln_lang::print(&s);
//! assert!(t.contains("\nparticles P from=disc area=0.5 rate=100..200 life=1..2 hit=bounce color=#ff0000,#ff8800\nforce P attract to=F strength=-2\nrule P vel += curl(pos*2)*0.3\n"), "{t}");
//! assert_eq!(kiln_lang::parse(&t).unwrap(), s);
//! let t = kiln_lang::print(&kiln_lang::parse("kiln 1\nscene s\nparticles P pos=0,0,2 rate=9\n").unwrap());
//! assert!(t.contains("\nobj P pos=0,0,2\n") && t.contains("\nparticles P rate=9\n"), "{t}");
//! let e = kiln_lang::parse("kiln 1\nscene s\nobj P\nparticles P pos=1,0,0 rate=9\n").unwrap_err();
//! assert!(e[0].to_string().contains("belong on the obj line"), "{}", e[0]);
//! let e = kiln_lang::parse("kiln 1\nscene s\nparticles P rate=9\nrule P size = 0.02*(1-agee)\n").unwrap_err();
//! assert!(e[0].to_string().starts_with("4:23: unknown name 'agee'"), "{}", e[0]);
//! ```
use super::*;
use crate::print::name as pname;
use kiln_ir::particles::*;

/// Names a source can start with.
pub(crate) const SOURCES: &str =
    "point | line | box | sphere | disc | mesh:Obj | volume:Obj | group:Obj/name | each:Sys | birth:Sys | death:Sys | hit:Sys";

pub(super) type Acc = Vec<(Id, usize, Particles, Vec<usize>)>;

fn span(t: &Tok, no: usize) -> Result<Span, Error> {
    if let Some((a, b)) = t.text.split_once("..") {
        let p = |s: &str| {
            p_num(
                &Tok {
                    text: s.into(),
                    col: t.col,
                },
                no,
            )
        };
        let v = [p(a)?, p(b)?];
        return Ok([v[0].min(v[1]), v[0].max(v[1])]);
    }
    p_num(t, no).map(|v| [v; 2])
}

fn sp(c: &mut C, k: &str, lo: f32, hi: f32, d: Span) -> Span {
    c.get(k, |t, no| {
        let v = span(t, no)?;
        if v[0] >= lo && v[1] <= hi {
            return Ok(v);
        }
        Err(Error::new(
            no,
            t.col,
            format!("{k}={} is out of range", t.text),
            if hi == f32::MAX {
                format!("{k} is at least {lo}")
            } else {
                format!("{k} is {lo}..{hi}")
            },
        ))
    })
    .unwrap_or(d)
}

/// `#f80` as `#ff8800`.
fn long_hex(s: &str) -> String {
    match s.strip_prefix('#') {
        Some(h) if h.len() == 3 => h.chars().fold("#".into(), |s, c| format!("{s}{c}{c}")),
        _ => s.into(),
    }
}

fn source(c: &mut C) -> Option<Source> {
    let names = c.names;
    c.get("from", |t, no| {
        let (k, arg) = t.text.split_once(':').unwrap_or((&t.text, ""));
        let bad = || Error::new(no, t.col, format!("bad source '{}'", t.text), SOURCES);
        let plain = match k {
            "point" => Some(Source::Point),
            "line" => Some(Source::Line),
            "box" => Some(Source::Box),
            "sphere" => Some(Source::Sphere),
            "disc" => Some(Source::Disc),
            _ => None,
        };
        if let (Some(s), "") = (&plain, arg) {
            return Ok(s.clone());
        }
        if plain.is_some() || arg.is_empty() {
            return Err(bad());
        }
        let (obj, group) = match k {
            "group" => arg.rsplit_once('/').ok_or_else(bad)?,
            _ => (arg, ""),
        };
        let tok = Tok {
            text: obj.into(),
            col: t.col + k.len() + 1,
        };
        let id = C::resolve(names, &tok, no, Kind::Object, "obj")?;
        Ok(match k {
            "mesh" => Source::Mesh(id),
            "volume" => Source::Volume(id),
            "group" => Source::Group(id, group.into()),
            "each" => Source::Each(id),
            "birth" => Source::Birth(id),
            "death" => Source::Death(id),
            "hit" => Source::Hit(id),
            _ => return Err(bad()),
        })
    })
}

/// `st.pos[0]` is an object; `raw` = the whole line; `made` = the object, when this line is what makes it.
pub(super) fn line(
    st: &St,
    raw: &str,
    names: &Names,
    made: Option<&mut Object>,
    acc: &mut Acc,
    errs: &mut Vec<Error>,
) {
    if need_name(st, errs).is_none() {
        return;
    }
    let id = match C::resolve(names, &st.pos[0], st.no, Kind::Object, "obj") {
        Ok(i) => i,
        Err(e) => return errs.push(e),
    };
    let at = acc.iter().position(|a| a.0 == id);
    if st.kw == "particles" {
        if at.is_some() {
            return errs.push(Error::new(
                st.no,
                st.kw_col,
                format!("second particles line for '{}'", st.pos[0].text),
                "merge it into the first one, or use another name",
            ));
        }
        extra_pos(st, 1, errs, "particles <name> from=box rate=100 life=2 ...");
        let p = system(st, names, made, errs);
        return acc.push((id, st.no, p, vec![]));
    }
    let Some(at) = at else {
        return errs.push(Error::new(
            st.no,
            st.kw_col,
            format!(
                "{} for '{}', which has no particles line above it",
                st.kw, st.pos[0].text
            ),
            format!("particles {} rate=100 life=2", st.pos[0].text),
        ));
    };
    if st.kw == "force" {
        if let Some(f) = force(st, names, errs) {
            acc[at].2.forces.push(f);
        }
        return;
    }
    // rule: the text after the name, as written
    let skip = st.pos[0].col - 1 + st.pos[0].text.chars().count();
    let rest: String = raw.chars().skip(skip).collect();
    let text = kiln_ir::expr::strip_comment(&rest).trim_end();
    let lead = text.len() - text.trim_start().len();
    let p = &mut acc[at].2;
    p.rules.push(text.trim().to_string());
    if let Err((_, e)) = p.programs() {
        p.rules.pop();
        errs.push(Error::new(st.no, skip + lead + e.col, e.msg, e.hint));
    }
}

fn system(st: &St, names: &Names, made: Option<&mut Object>, errs: &mut Vec<Error>) -> Particles {
    const M: f32 = f32::MAX;
    let d = Particles::default();
    let mut c = C::new(st, names, errs);
    c.off("parent", Kind::Object);
    c.off("mat", Kind::Material);
    let place = (c.v3("pos"), c.ang3("rot"), c.rf("parent", Kind::Object));
    match made {
        Some(o) => {
            o.xf.pos = place.0.unwrap_or(o.xf.pos);
            o.xf.rot = place.1.unwrap_or(o.xf.rot);
            o.parent = place.2;
        }
        None if place != (None, None, None) => c.errs.push(Error::new(
            st.no,
            st.kw_col,
            format!(
                "pos=, rot= and parent= belong on the obj line of '{}'",
                st.pos[0].text
            ),
            "a particles line places an object only when it makes it",
        )),
        None => {}
    }
    let pos = |c: &mut C, k: &str, d: f32| sp(c, k, 0.0, M, [d; 2])[0];
    let deg = |v: Span| v.map(|x| deg_to_rad(x as f64));
    let from = source(&mut c);
    // a bad source is reported once
    let known = from.is_some() || !st.kv.iter().any(|(k, _)| k.text == "from");
    let from = from.unwrap_or(d.from.clone());
    let area = c.nums("area").map(|v| match v[..] {
        [a] => [a.abs(); 3],
        [a, b] => [a.abs(), b.abs(), 0.0],
        _ => [v[0].abs(), v[1].abs(), v[2].abs()],
    });
    let sub = matches!(from, Source::Birth(_) | Source::Death(_) | Source::Hit(_));
    let burst = c.get("burst", |t, no| {
        split(t, ',')
            .iter()
            .map(|b| {
                let (f, n) = b.text.split_once(':').unwrap_or(("", &b.text));
                let tok = |s: &str| Tok {
                    text: s.into(),
                    col: b.col,
                };
                let f = if f.is_empty() {
                    i32::MIN
                } else {
                    p_num(&tok(f), no)? as i32
                };
                Ok((f, span(&tok(n), no)?.map(|v| v.max(0.0).round())))
            })
            .collect::<Result<Vec<_>, Error>>()
    });
    let draw = c.en("draw", &Draw::NAMES).map(|i| Draw::ALL[i]);
    let args = c.json("args");
    let code = c.text("code").map(|op| kiln_ir::particles::Code {
        op,
        args: args
            .as_ref()
            .and_then(|a| serde_json::to_string(a).ok())
            .unwrap_or("{}".into()),
    });
    let stray = args.is_some() && code.is_none();
    let inst = c.rfs("inst", Kind::Object).unwrap_or_default();
    let color = c.get("color", |t, no| {
        split(t, ',')
            .iter()
            .map(|h| match hex_to_linear(&long_hex(&h.text)) {
                Some([r, g, b, _]) => Ok([r, g, b]),
                None => Err(Error::new(
                    no,
                    h.col,
                    format!("bad colour '{}'", h.text),
                    "color=#ff8800 or a list to pick from",
                )),
            })
            .collect::<Result<Vec<_>, Error>>()
    });
    let p = Particles {
        from,
        area: area.unwrap_or(d.area),
        rate: sp(&mut c, "rate", 0.0, 1e8, d.rate),
        count: sp(&mut c, "count", 0.0, 1e6, d.count),
        burst: burst.unwrap_or_default(),
        frames: c.irange("frames").map(|(a, b)| [a, b]),
        warm: pos(&mut c, "warm", 0.0).min(600.0),
        life: sp(&mut c, "life", 1e-3, 1e6, d.life),
        max: c.int("max").map_or(d.max, |v| v.clamp(1, 4_000_000) as u32),
        seed: c.int("seed").map_or(0, |v| v as u32),
        vel: c.v3("vel").unwrap_or(d.vel),
        speed: sp(&mut c, "speed", -1e5, 1e5, d.speed),
        spread: deg(sp(&mut c, "spread", 0.0, 180.0, [0.0; 2]))[1],
        inherit: sp(&mut c, "inherit", -100.0, 100.0, [0.0; 2])[0],
        gravity: sp(&mut c, "gravity", -100.0, 100.0, [1.0; 2])[0],
        drag: sp(&mut c, "drag", 0.0, 1e5, d.drag),
        wind: sp(&mut c, "wind", -100.0, 100.0, [1.0; 2])[0],
        max_speed: pos(&mut c, "max_speed", 0.0),
        spin: deg(sp(&mut c, "spin", -1e6, 1e6, d.spin)),
        hit: c.en("hit", &OnHit::NAMES).map_or(d.hit, |i| OnHit::ALL[i]),
        bounce: sp(&mut c, "bounce", 0.0, 1.0, [d.bounce; 2])[0],
        friction: sp(&mut c, "friction", 0.0, 100.0, [d.friction; 2])[0],
        steps: c.int("steps").map_or(d.steps, |v| v.clamp(1, 100) as u32),
        draw: draw.unwrap_or(if inst.is_empty() { d.draw } else { Draw::Inst }),
        size: sp(
            &mut c,
            "size",
            0.0,
            1e5,
            if inst.is_empty() { d.size } else { [1.0; 2] },
        ),
        align: c
            .en("align", &Align::NAMES)
            .map_or(d.align, |i| Align::ALL[i]),
        stretch: pos(&mut c, "stretch", d.stretch),
        trail: pos(&mut c, "trail", d.trail),
        color: color.unwrap_or_default(),
        glow: sp(&mut c, "glow", 0.0, 1e7, d.glow),
        lights: c.int("lights").map(|v| v.clamp(0, 16) as u32),
        opacity: sp(&mut c, "opacity", 0.0, 1.0, d.opacity),
        fade: c
            .v2("fade")
            .map_or(d.fade, |v| v.map(|x| x.clamp(0.0, 1.0))),
        flip: c.get("flip", |t, no| {
            let bad = || {
                Error::new(
                    no,
                    t.col,
                    format!("bad flipbook '{}'", t.text),
                    "flip=4x4 (once over the life) or flip=4x4@12 (pictures per second)",
                )
            };
            let (g, f) = t.text.split_once('@').unwrap_or((&t.text, "0"));
            let (a, b) = g.split_once('x').ok_or_else(bad)?;
            match (a.parse::<u16>(), b.parse::<u16>(), f.parse::<f32>()) {
                (Ok(a @ 1..), Ok(b @ 1..), Ok(f)) if f >= 0.0 && f.is_finite() => {
                    Ok([a as f32, b as f32, f])
                }
                _ => Err(bad()),
            }
        }),
        soft: c.boolean("soft").unwrap_or(d.soft),
        code,
        mat: c.rf("mat", Kind::Material),
        inst,
        forces: vec![],
        rules: vec![],
    };
    let mut bad = |m: String, h: &str| c.errs.push(Error::new(st.no, st.kw_col, m, h.to_string()));
    if (p.draw == Draw::Inst) != !p.inst.is_empty() {
        bad(
            "draw=inst and inst= go together".into(),
            "inst=Leaf,Leaf2 names the objects to copy",
        );
    }
    if p.frames.is_some_and(|f| f[1] < f[0]) {
        bad("frames end before they start".into(), "frames=0..48");
    }
    if sub && (p.rate != [0.0; 2] || !p.burst.is_empty()) {
        bad(
            "this source gives count= particles per event, not rate= or burst=".into(),
            "from=hit:Rain count=4, or from=each:Rocket rate=60",
        );
    }
    if known && !sub && p.count != d.count {
        bad(
            "count= is for from=birth:, death: and hit:".into(),
            "rate=100 per second, or burst=0:200",
        );
    }
    if stray {
        bad(
            "args= is for code=".into(),
            "code=swirl.step args={\"arms\":3}",
        );
    }
    if known && !sub && p.rate[1] == 0.0 && p.burst.is_empty() && p.code.is_none() {
        bad(
            "nothing is emitted".into(),
            "rate=100 per second, or burst=0:200 (frame:count)",
        );
    }
    if matches!(p.from, Source::Each(_)) && !p.burst.is_empty() {
        bad(
            "from=each: takes rate=, not burst=".into(),
            "from=birth:Sys count=20",
        );
    }
    c.done("");
    p
}

fn force(st: &St, names: &Names, errs: &mut Vec<Error>) -> Option<Force> {
    let Some(kind) = st
        .pos
        .get(1)
        .and_then(|t| {
            ForceKind::NAMES
                .iter()
                .position(|n| *n == t.text.to_lowercase())
        })
        .map(|i| ForceKind::ALL[i])
    else {
        let t = st.pos.get(1);
        errs.push(Error::new(
            st.no,
            t.map_or(st.kw_col, |t| t.col),
            t.map_or("force needs a type".into(), |t| {
                format!("bad force type '{}'", t.text)
            }),
            ForceKind::NAMES.join(" | "),
        ));
        return None;
    };
    extra_pos(st, 2, errs, "force <system> <type> key=value ...");
    let mut c = C::new(st, names, errs);
    let d = Force::new(kind);
    let one = |c: &mut C, k: &str, lo: f32, d: f32| sp(c, k, lo, f32::MAX, [d; 2])[0];
    use ForceKind::*;
    let mut f = d.clone();
    if kind != Turbulence && kind != Flock && kind != Path {
        f.to = c.rf("to", Kind::Object);
        f.at = c.v3("at").unwrap_or(d.at);
    }
    if matches!(kind, Vortex | Orbit) {
        f.axis = c.v3("axis").unwrap_or(d.axis);
        if f.axis == [0.0; 3] {
            c.errs.push(Error::new(
                st.no,
                1,
                "the axis has no direction",
                "axis=0,0,1",
            ));
        }
    }
    if matches!(kind, Path | Attract) {
        let v = c.nums("along").unwrap_or_default();
        if (kind == Path && v.is_empty()) || !v.len().is_multiple_of(3) || v.len() == 3 {
            c.errs.push(Error::new(
                st.no,
                st.kw_col,
                "along= needs two or more points",
                "along=0,0,0,1,0,2,3,1,2 (x,y,z after x,y,z)",
            ));
        }
        f.along = v.as_chunks::<3>().0.to_vec();
    }
    f.strength = one(&mut c, "strength", f32::MIN, d.strength);
    if kind != Path {
        f.radius = one(&mut c, "radius", 0.0, d.radius);
    }
    if kind == Turbulence {
        f.scale = one(&mut c, "scale", 1e-4, d.scale);
    }
    if matches!(kind, Turbulence | Orbit | Path | Flock) {
        f.speed = one(&mut c, "speed", f32::MIN, d.speed);
    }
    if kind == Flock {
        f.flock = ["align", "cohere", "separate"]
            .map(|k| k)
            .into_iter()
            .zip(d.flock)
            .map(|(k, d)| one(&mut c, k, 0.0, d))
            .collect::<Vec<_>>()
            .try_into()
            .unwrap_or(d.flock);
    }
    c.done(&format!("not a key of {}", kind.name()));
    Some(f)
}

/// Put the systems on their objects.
pub(super) fn finish(acc: Acc, s: &mut Scene, errs: &mut Vec<Error>) {
    let sys: HashSet<Id> = acc.iter().map(|a| a.0).collect();
    let parent: HashMap<Id, Id> = acc
        .iter()
        .filter_map(|a| Some((a.0, a.2.from.parent()?)))
        .collect();
    for (id, no, p, _) in acc {
        let mut bad = |m: String, h: &str| errs.push(Error::new(no, 1, m, h.to_string()));
        let name = |i: Id| s.object(i).map(|o| o.name.clone()).unwrap_or_default();
        if let Some(q) = p.from.parent() {
            if !sys.contains(&q) {
                bad(
                    format!("'{}' has no particles line", name(q)),
                    "from=each:, birth:, death: and hit: name another particle system",
                );
            }
            let (mut at, mut n) = (id, 0);
            while let (Some(q), true) = (parent.get(&at), n <= sys.len()) {
                (at, n) = (*q, n + 1);
            }
            if n > sys.len() {
                bad(
                    format!("'{}' is born from itself", name(id)),
                    "a chain of systems needs a first one with rate= or burst=",
                );
            }
        }
        for o in p.inst.iter().filter_map(|i| s.object(*i)).filter(|o| !o.strands.is_empty()) {
            bad(
                format!("inst '{}' has strands, and particles are drawn without them", o.name),
                "scatter it with geo, or copy an obj with the same mesh= and no strands line",
            );
        }
        for i in &p.inst {
            if !s
                .object(*i)
                .is_some_and(|o| matches!(o.kind, ObjKind::Mesh(_)) || o.geo.is_some())
            {
                bad(
                    format!("inst '{}' has no mesh", name(*i)),
                    "inst= names objects with mesh=",
                );
            }
        }
        if let Some(o) = s.object_mut(id) {
            if !matches!(o.kind, ObjKind::Empty) || o.geo.is_some() || o.phys.is_some() {
                errs.push(Error::new(
                    no,
                    1,
                    format!("'{}' already is something else", o.name),
                    format!(
                        "use a new name: particles {}Dust from=mesh:{}",
                        o.name, o.name
                    ),
                ));
                continue;
            }
            o.phys = Some(Box::new(kiln_ir::phys::Phys {
                particles: Some(Box::new(p)),
                ..Default::default()
            }));
        }
    }
}

/// The particle lines of a scene, canonical.
pub(crate) fn print(s: &Scene) -> String {
    use crate::num::{fmt_deg, fmt_f32, linear_to_hex};
    let v3 = |v: &[f32]| v.iter().map(|x| fmt_f32(*x)).collect::<Vec<_>>().join(",");
    let span = |v: Span, f: &dyn Fn(f32) -> String| {
        if v[0] == v[1] {
            f(v[0])
        } else {
            format!("{}..{}", f(v[0]), f(v[1]))
        }
    };
    let ob = |i: Id| s.object(i).map(|o| pname(&o.name)).unwrap_or_default();
    let mut t = String::new();
    for o in &s.objects {
        let Some(p) = o.phys.as_ref().and_then(|p| p.particles.as_ref()) else {
            continue;
        };
        let d = Particles::default();
        let inst = !p.inst.is_empty();
        let mut kv: Vec<(&str, String)> = vec![];
        let raw = |i: Id| s.object(i).map(|o| o.name.clone()).unwrap_or_default();
        let src = match &p.from {
            Source::Point => String::new(),
            Source::Line => "line".into(),
            Source::Box => "box".into(),
            Source::Sphere => "sphere".into(),
            Source::Disc => "disc".into(),
            Source::Mesh(i) => format!("mesh:{}", raw(*i)),
            Source::Volume(i) => format!("volume:{}", raw(*i)),
            Source::Group(i, g) => format!("group:{}/{g}", raw(*i)),
            Source::Each(i) => format!("each:{}", raw(*i)),
            Source::Birth(i) => format!("birth:{}", raw(*i)),
            Source::Death(i) => format!("death:{}", raw(*i)),
            Source::Hit(i) => format!("hit:{}", raw(*i)),
        };
        if !src.is_empty() {
            kv.push((
                "from",
                if src.contains(|c: char| c.is_whitespace() || "\"=,".contains(c)) {
                    crate::print::quote(&src)
                } else {
                    src
                },
            ));
        }
        if p.area != d.area {
            let a = p.area;
            kv.push((
                "area",
                if a[0] == a[1] && a[1] == a[2] {
                    fmt_f32(a[0])
                } else {
                    v3(&a)
                },
            ));
        }
        let mut num = |k: &'static str, v: Span, d: Span| {
            if v != d {
                kv.push((k, span(v, &fmt_f32)));
            }
        };
        num("rate", p.rate, d.rate);
        num("count", p.count, d.count);
        num("warm", [p.warm; 2], [0.0; 2]);
        num("life", p.life, d.life);
        num("speed", p.speed, d.speed);
        num("inherit", [p.inherit; 2], [0.0; 2]);
        num("gravity", [p.gravity; 2], [1.0; 2]);
        num("drag", p.drag, d.drag);
        num("wind", [p.wind; 2], [1.0; 2]);
        num("max_speed", [p.max_speed; 2], [0.0; 2]);
        if p.hit != d.hit {
            kv.push(("hit", OnHit::NAMES[p.hit as usize].into()));
        }
        let mut num = |k: &'static str, v: Span, d: Span| {
            if v != d {
                kv.push((k, span(v, &fmt_f32)));
            }
        };
        num("bounce", [p.bounce; 2], [d.bounce; 2]);
        num("friction", [p.friction; 2], [d.friction; 2]);
        num("size", p.size, if inst { [1.0; 2] } else { d.size });
        num("stretch", [p.stretch; 2], [d.stretch; 2]);
        num("trail", [p.trail; 2], [d.trail; 2]);
        num("glow", p.glow, d.glow);
        num("opacity", p.opacity, d.opacity);
        if !p.burst.is_empty() {
            let b = p.burst.iter().map(|(f, n)| {
                let n = span(*n, &fmt_f32);
                if *f == i32::MIN {
                    n
                } else {
                    format!("{f}:{n}")
                }
            });
            kv.push(("burst", b.collect::<Vec<_>>().join(",")));
        }
        if let Some(f) = p.frames {
            kv.push(("frames", format!("{}..{}", f[0], f[1])));
        }
        if p.max != d.max {
            kv.push(("max", p.max.to_string()));
        }
        if p.seed != 0 {
            kv.push(("seed", p.seed.to_string()));
        }
        if p.vel != d.vel {
            kv.push(("vel", v3(&p.vel)));
        }
        if p.spread != 0.0 {
            kv.push(("spread", fmt_deg(p.spread)));
        }
        if p.spin != d.spin {
            kv.push(("spin", span(p.spin, &fmt_deg)));
        }
        if p.steps != d.steps {
            kv.push(("steps", p.steps.to_string()));
        }
        if p.draw != d.draw && p.draw != Draw::Inst {
            kv.push(("draw", Draw::NAMES[p.draw as usize].into()));
        }
        if inst {
            kv.push((
                "inst",
                p.inst.iter().map(|i| ob(*i)).collect::<Vec<_>>().join(","),
            ));
        }
        if p.align != d.align {
            kv.push(("align", Align::NAMES[p.align as usize].into()));
        }
        if !p.color.is_empty() {
            kv.push((
                "color",
                p.color
                    .iter()
                    .map(|c| linear_to_hex(*c))
                    .collect::<Vec<_>>()
                    .join(","),
            ));
        }
        if p.fade != d.fade {
            kv.push(("fade", v3(&p.fade)));
        }
        if let Some(f) = p.flip {
            kv.push((
                "flip",
                format!(
                    "{}x{}{}",
                    f[0],
                    f[1],
                    if f[2] > 0.0 {
                        format!("@{}", fmt_f32(f[2]))
                    } else {
                        String::new()
                    }
                ),
            ));
        }
        if p.soft {
            kv.push(("soft", "true".into()));
        }
        if let Some(n) = p.lights {
            kv.push(("lights", n.to_string()));
        }
        if let Some(c) = &p.code {
            kv.push(("code", pname(&c.op)));
            if c.args != "{}" {
                kv.push(("args", c.args.clone()));
            }
        }
        if let Some(m) = p.mat.and_then(|m| s.material(m)) {
            kv.push(("mat", pname(&m.name)));
        }
        const ORDER: [&str; 39] = [
            "from",
            "area",
            "rate",
            "count",
            "burst",
            "frames",
            "warm",
            "life",
            "max",
            "seed",
            "vel",
            "speed",
            "spread",
            "inherit",
            "gravity",
            "drag",
            "wind",
            "max_speed",
            "spin",
            "hit",
            "bounce",
            "friction",
            "steps",
            "draw",
            "inst",
            "size",
            "align",
            "stretch",
            "trail",
            "color",
            "glow",
            "lights",
            "opacity",
            "fade",
            "flip",
            "soft",
            "code",
            "args",
            "mat",
        ];
        kv.sort_by_key(|(k, _)| ORDER.iter().position(|o| o == k));
        t += &format!("particles {}", pname(&o.name));
        kv.iter().for_each(|(k, v)| t += &format!(" {k}={v}"));
        t.push('\n');
        for f in &p.forces {
            let d = Force::new(f.kind);
            t += &format!("force {} {}", pname(&o.name), f.kind.name());
            if let Some(i) = f.to {
                t += &format!(" to={}", ob(i));
            }
            if f.at != d.at {
                t += &format!(" at={}", v3(&f.at));
            }
            if f.axis != d.axis {
                t += &format!(" axis={}", v3(&f.axis));
            }
            if !f.along.is_empty() {
                t += &format!(" along={}", v3(f.along.as_flattened()));
            }
            for (k, v, d) in [
                ("strength", f.strength, d.strength),
                ("radius", f.radius, d.radius),
                ("scale", f.scale, d.scale),
                ("speed", f.speed, d.speed),
                ("align", f.flock[0], d.flock[0]),
                ("cohere", f.flock[1], d.flock[1]),
                ("separate", f.flock[2], d.flock[2]),
            ] {
                if v != d {
                    t += &format!(" {k}={}", fmt_f32(v));
                }
            }
            t.push('\n');
        }
        for r in &p.rules {
            t += &format!("rule {} {r}\n", pname(&o.name));
        }
    }
    t
}
