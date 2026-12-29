//! Water lines (kiln-water makes the surface; see `docs/WATER.md`).
//!
//! ```text
//! water Sea wind=8 dir=90 color=tropical
//! wave Sea height=6 peel=9 at=0,40
//! ```
//!
//! ```
//! let src = "kiln 1\nscene s\nwater Sea wind=9 dir=90 color=ocean\nwave Sea height=6 peel=-9 at=0,40\n";
//! let s = kiln_lang::parse(src).unwrap();
//! let t = kiln_lang::print(&s);
//! assert!(t.contains("\nwater Sea wind=9 dir=90 color=ocean\nwave Sea height=6 peel=-9 at=0,40\n"), "{t}");
//! assert_eq!(kiln_lang::parse(&t).unwrap(), s);
//! let src = "kiln 1\nscene s\nmesh box cube\nobj Board mesh=box\nwater Sea\nwave Sea\nfloat Board on=Sea ahead=9 up=0:0.3,40:0.7 wide=0.5 wake=2\n";
//! let s = kiln_lang::parse(src).unwrap();
//! assert!(kiln_lang::print(&s).contains("\nfloat Board on=Sea wave=1 ahead=9 up=0:0.3,40:0.7 wide=0.5 wake=2\n"), "{}", kiln_lang::print(&s));
//! assert_eq!(kiln_lang::parse(&kiln_lang::print(&s)).unwrap(), s);
//! let e = kiln_lang::parse("kiln 1\nscene s\nwave Sea height=6\n").unwrap_err();
//! assert!(e[0].hint.contains("water Sea"), "{}", e[0]);
//! let e = kiln_lang::parse("kiln 1\nscene s\nwater Sea wind=-3\n").unwrap_err();
//! assert!(e[0].to_string().contains("wind=-3 is out of range"), "{}", e[0]);
//! ```
use super::*;
use crate::print::name as pname;
use kiln_ir::water::{Clear, Float, Keys, Water, Wave};

pub(super) type Acc = Vec<(Id, usize, Water)>;

/// A number within limits.
fn within(c: &mut C, k: &str, lo: f32, hi: f32) -> Option<f32> {
    c.get(k, |t, no| {
        let v = p_num(t, no)?;
        if (lo..=hi).contains(&v) {
            return Ok(v);
        }
        Err(Error::new(
            no,
            t.col,
            format!("{k}={} is out of range", t.text),
            format!("{k} is {lo}..{hi}"),
        ))
    })
}

/// `0.4`, or values at frames: `0:0.3,40:0.7`.
fn keys(c: &mut C, k: &str, lo: f32, hi: f32) -> Option<Keys> {
    c.get(k, |t, no| {
        let mut out: Keys = vec![];
        for p in split(t, ',') {
            let kv = split(&p, ':');
            let (f, v) = match kv.as_slice() {
                [v] => (0.0, p_num(v, no)?),
                [f, v] => (p_num(f, no)?, p_num(v, no)?),
                _ => (f32::NAN, 0.0),
            };
            if !(lo..=hi).contains(&v) || f.is_nan() || out.last().is_some_and(|l| l[0] >= f) {
                return Err(Error::new(
                    no,
                    p.col,
                    format!("bad {k} '{}'", p.text),
                    format!("{k}={lo}..{hi}, or values at rising frames: {k}=0:{lo},40:{hi}"),
                ));
            }
            out.push([f, v]);
        }
        Ok(out)
    })
}

/// `float <object> on=<sea>`: the object lies on the water.
fn float(st: &St, names: &Names, acc: &mut Acc, errs: &mut Vec<Error>) {
    const HOW: &str = "float Boat on=Sea, or on a big wave: float Board on=Sea ahead=9 up=0.4";
    let Some(first) = st.pos.first() else {
        return errs.push(Error::new(st.no, st.kw_col, "float needs an object", HOW));
    };
    let obj = match C::resolve(names, first, st.no, Kind::Object, "obj") {
        Ok(i) => i,
        Err(e) => return errs.push(e),
    };
    extra_pos(st, 1, errs, HOW);
    let mut c = C::new(st, names, errs);
    let on = c.rf("on", Kind::Object);
    let d = Float::default();
    // a place on a wave means a wave
    let rides = c.has("ahead") || c.has("up") || c.has("wave");
    let wave = c.int("wave");
    let f = Float {
        obj,
        wave: rides.then(|| wave.unwrap_or(1).max(1) as u32 - 1),
        ahead: keys(&mut c, "ahead", -200.0, 200.0).unwrap_or(d.ahead),
        up: keys(&mut c, "up", 0.0, 1.0).unwrap_or(d.up),
        lift: c.num("lift").unwrap_or(d.lift),
        tilt: within(&mut c, "tilt", 0.0, 1.0).unwrap_or(d.tilt),
        turn: c.ang("turn").unwrap_or(d.turn),
        size: within(&mut c, "size", 0.05, 500.0).unwrap_or(d.size),
        wide: within(&mut c, "wide", 0.02, 200.0),
        wake: within(&mut c, "wake", 0.0, 3.0).unwrap_or(d.wake),
        keyed: false,
    };
    c.done(HOW);
    let all = acc.len();
    let sea = match on {
        Some(on) => acc.iter_mut().find(|a| a.0 == on),
        // the only one above the line, or the only one there is
        None => {
            let above = acc.iter().filter(|a| a.1 < st.no).count();
            acc.first_mut().filter(|_| above == 1 || all == 1)
        }
    };
    let Some((_, _, sea)) = sea else {
        return errs.push(Error::new(
            st.no,
            st.kw_col,
            "float needs a sea",
            HOW,
        ));
    };
    if let Some(w) = f.wave.filter(|w| *w as usize >= sea.waves.len()) {
        return errs.push(Error::new(
            st.no,
            st.kw_col,
            format!("this sea has {} big waves, not {}", sea.waves.len(), w + 1),
            "give it a wave line: wave Sea height=5; without ahead= up= wave= it floats where it is",
        ));
    }
    if sea.floats.iter().any(|g| g.obj == obj) {
        return errs.push(Error::new(
            st.no,
            st.kw_col,
            "it floats already",
            "one float line for each object",
        ));
    }
    sea.floats.push(f);
}

/// `st.pos[0]` names the sea; the first `water` line with a new name makes it.
pub(super) fn line(st: &St, names: &Names, acc: &mut Acc, errs: &mut Vec<Error>) {
    if st.kw == "float" {
        return float(st, names, acc, errs);
    }
    let Some(n) = need_name(st, errs) else { return };
    let id = match C::resolve(names, &st.pos[0], st.no, Kind::Object, "obj") {
        Ok(i) => i,
        Err(e) => {
            return errs.push(if st.kw == "wave" {
                Error::new(
                    st.no,
                    st.kw_col,
                    format!("no sea called '{n}'"),
                    format!("water {n} wind=8, then wave {n} height=5"),
                )
            } else {
                e
            })
        }
    };
    let at = acc.iter().position(|a| a.0 == id);
    if st.kw == "wave" {
        extra_pos(st, 1, errs, "wave <sea> height=5 peel=9 ...");
        let Some(at) = at else {
            return errs.push(Error::new(
                st.no,
                st.kw_col,
                format!("'{n}' has no water line above it"),
                format!("water {n} wind=8"),
            ));
        };
        let mut c = C::new(st, names, errs);
        let d = Wave::default();
        let w = Wave {
            height: within(&mut c, "height", 0.1, 40.0).unwrap_or(d.height),
            speed: within(&mut c, "speed", 0.0, 60.0).filter(|v| *v > 0.0),
            dir: c.ang("dir"),
            peel: within(&mut c, "peel", -60.0, 60.0).unwrap_or(d.peel),
            tube: within(&mut c, "tube", 0.0, 1.0).unwrap_or(d.tube),
            at: c.v2("at").unwrap_or(d.at),
            time: c.num("time").unwrap_or(d.time),
            width: within(&mut c, "width", 1.0, 20_000.0).unwrap_or(d.width),
            foam: within(&mut c, "foam", 0.0, 3.0).unwrap_or(d.foam),
            spray: within(&mut c, "spray", 0.0, 3.0).unwrap_or(d.spray),
            seed: c.int("seed").map_or(0, |v| v as u32),
        };
        c.done("");
        return acc[at].2.waves.push(w);
    }
    if at.is_some() {
        return errs.push(Error::new(
            st.no,
            st.kw_col,
            format!("second water line for '{n}'"),
            "merge it into the first one, or use another name",
        ));
    }
    extra_pos(st, 1, errs, "water <name> wind=8 dir=90 ...");
    let mut c = C::new(st, names, errs);
    let d = Water::default();
    let w = Water {
        wind: within(&mut c, "wind", 0.5, 40.0).unwrap_or(d.wind),
        dir: c.ang("dir").unwrap_or(d.dir),
        fetch: within(&mut c, "fetch", 0.05, 5000.0).unwrap_or(d.fetch),
        depth: within(&mut c, "depth", 0.1, 10_000.0).unwrap_or(d.depth),
        chop: within(&mut c, "chop", 0.0, 2.0).unwrap_or(d.chop),
        level: c.num("level").unwrap_or(d.level),
        color: c
            .en("color", &Clear::NAMES)
            .map_or(d.color, |i| Clear::ALL[i]),
        absorb: c.v3("absorb").map(|v| v.map(|x| x.max(0.0))),
        scatter: c.v3("scatter").map(|v| v.map(|x| x.max(0.0))),
        detail: within(&mut c, "detail", 0.1, 3.0).unwrap_or(d.detail),
        seed: c.int("seed").map_or(0, |v| v as u32),
        waves: vec![],
        floats: vec![],
    };
    c.done("");
    acc.push((id, st.no, w));
}

/// Put the seas on their objects.
pub(super) fn finish(acc: Acc, s: &mut Scene, errs: &mut Vec<Error>) {
    for (id, no, w) in acc {
        if s.object(id).is_none() {
            let name = s.name.clone(); // cannot happen: the first pass makes the object
            errs.push(Error::new(
                no,
                1,
                format!("'{name}' lost a sea"),
                "report this",
            ));
            continue;
        }
        for f in &w.floats {
            let own = s.object(f.obj);
            if own.is_some_and(|o| o.parent.is_some() || f.obj == id) {
                errs.push(Error::new(
                    no,
                    1,
                    format!("'{}' cannot float", own.map_or("", |o| &o.name)),
                    "float its parent instead",
                ));
            }
        }
        let Some(o) = s.object_mut(id) else { continue };
        if !matches!(o.kind, ObjKind::Empty) || o.geo.is_some() || o.phys.is_some() {
            errs.push(Error::new(
                no,
                1,
                format!("'{}' already is something else", o.name),
                format!("use a new name: water {}Sea", o.name),
            ));
            continue;
        }
        o.phys = Some(Box::new(kiln_ir::phys::Phys {
            water: Some(Box::new(w)),
            ..Default::default()
        }));
    }
}

/// The water lines of a scene, canonical.
pub(crate) fn print(s: &Scene) -> String {
    use crate::num::{fmt_deg, fmt_f32};
    let list = |v: &[f32]| v.iter().map(|x| fmt_f32(*x)).collect::<Vec<_>>().join(",");
    let mut t = String::new();
    for o in &s.objects {
        let Some(w) = o.phys.as_ref().and_then(|p| p.water.as_ref()) else {
            continue;
        };
        let d = Water::default();
        t += &format!("water {}", pname(&o.name));
        let mut num = |k: &str, v: f32, d: f32| {
            if v != d {
                t += &format!(" {k}={}", fmt_f32(v));
            }
        };
        num("wind", w.wind, d.wind);
        if w.dir != d.dir {
            t += &format!(" dir={}", fmt_deg(w.dir));
        }
        let mut num = |k: &str, v: f32, d: f32| {
            if v != d {
                t += &format!(" {k}={}", fmt_f32(v));
            }
        };
        num("fetch", w.fetch, d.fetch);
        num("depth", w.depth, d.depth);
        num("chop", w.chop, d.chop);
        num("level", w.level, d.level);
        if w.color != d.color {
            t += &format!(" color={}", Clear::NAMES[w.color as usize]);
        }
        for (k, v) in [("absorb", w.absorb), ("scatter", w.scatter)] {
            if let Some(v) = v {
                t += &format!(" {k}={}", list(&v));
            }
        }
        if w.detail != d.detail {
            t += &format!(" detail={}", fmt_f32(w.detail));
        }
        if w.seed != 0 {
            t += &format!(" seed={}", w.seed);
        }
        t.push('\n');
        for v in &w.waves {
            let d = Wave::default();
            t += &format!("wave {}", pname(&o.name));
            let mut num = |k: &str, v: f32, d: f32| {
                if v != d {
                    t += &format!(" {k}={}", fmt_f32(v));
                }
            };
            num("height", v.height, d.height);
            num("speed", v.speed.unwrap_or(0.0), 0.0);
            if let Some(a) = v.dir {
                t += &format!(" dir={}", fmt_deg(a));
            }
            let mut num = |k: &str, v: f32, d: f32| {
                if v != d {
                    t += &format!(" {k}={}", fmt_f32(v));
                }
            };
            num("peel", v.peel, d.peel);
            num("tube", v.tube, d.tube);
            if v.at != d.at {
                t += &format!(" at={}", list(&v.at));
            }
            let mut num = |k: &str, v: f32, d: f32| {
                if v != d {
                    t += &format!(" {k}={}", fmt_f32(v));
                }
            };
            num("time", v.time, d.time);
            num("width", v.width, d.width);
            num("foam", v.foam, d.foam);
            num("spray", v.spray, d.spray);
            if v.seed != 0 {
                t += &format!(" seed={}", v.seed);
            }
            t.push('\n');
        }
        for f in &w.floats {
            let (d, Some(on)) = (Float::default(), s.object(f.obj)) else {
                continue;
            };
            t += &format!("float {} on={}", pname(&on.name), pname(&o.name));
            if let Some(w) = f.wave {
                t += &format!(" wave={}", w + 1);
            }
            for (k, v, d) in [("ahead", &f.ahead, &d.ahead), ("up", &f.up, &d.up)] {
                match v.as_slice() {
                    _ if v == d => {}
                    [one] => t += &format!(" {k}={}", fmt_f32(one[1])),
                    all => {
                        let all: Vec<_> = all
                            .iter()
                            .map(|k| format!("{}:{}", fmt_f32(k[0]), fmt_f32(k[1])))
                            .collect();
                        t += &format!(" {k}={}", all.join(","));
                    }
                }
            }
            for (k, v, d) in [
                ("lift", f.lift, d.lift),
                ("tilt", f.tilt, d.tilt),
                ("size", f.size, d.size),
                ("wide", f.wide.unwrap_or(0.0), 0.0),
                ("wake", f.wake, d.wake),
            ] {
                if v != d {
                    t += &format!(" {k}={}", fmt_f32(v));
                }
            }
            if f.turn != d.turn {
                t += &format!(" turn={}", fmt_deg(f.turn));
            }
            t.push('\n');
        }
    }
    t
}
