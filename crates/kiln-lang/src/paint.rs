//! `paint <name> stroke|splat|dirt|stamp on=<obj> ...` lines: paint on a mesh, placed by points on the object
//! (`kiln_ir::paint`).
//!
//! ```
//! let src = "kiln 1\nscene s\nmesh c cube\nobj Box mesh=c\npaint tag stroke on=Box at=-0.6,-1,0.2,0.7,-1,0.5 r=0.08 color=1,0.8,0\n\
//!     paint mud dirt on=Box low=0.5\n";
//! let s = kiln_lang::parse(src).unwrap();
//! assert_eq!((s.objects[0].paint.len(), s.objects[0].paint[0].at.len()), (2, 2));
//! let t = kiln_lang::print(&s);
//! assert!(t.contains("\npaint tag stroke on=Box at=-0.6,-1,0.2,0.7,-1,0.5 r=0.08 color=1,0.8,0\n"), "{t}");
//! assert_eq!(kiln_lang::parse(&t).unwrap(), s);
//! ```
use super::*;
use crate::num::fmt_f32;
use crate::print::name as pname;
use kiln_ir::paint::{Paint, PaintKind};

/// Object, line and paint: attached by [`finish`], because a line may stand before its `obj`.
pub(super) type Acc = Vec<(Id, usize, Paint)>;

const HINT: &str = "paint <name> stroke|splat|dirt|stamp on=<obj> at=x,y,z,x,y,z r=0.05 color=#c22";

pub(super) fn line(st: &St, names: &Names, acc: &mut Acc, errs: &mut Vec<Error>) {
    let Some(name) = need_name(st, errs) else { return };
    let word = st.pos.get(1).map(|t| t.text.as_str());
    let Some(kind) = word.and_then(PaintKind::of) else {
        let col = st.pos.get(1).map_or(st.kw_col, |t| t.col);
        let m = format!("paint {name}: expected stroke, splat, dirt or stamp, got '{}'", word.unwrap_or("nothing"));
        return errs.push(Error::new(st.no, col, m, HINT));
    };
    if acc.iter().any(|(_, _, p)| p.name == name) {
        return errs.push(Error::new(st.no, st.pos[0].col, format!("there are two paint lines '{name}'"), "every paint line has its own name"));
    }
    extra_pos(st, 2, errs, HINT);
    let (dirt, splat, stamp) = (kind == PaintKind::Dirt, kind == PaintKind::Splat, kind == PaintKind::Stamp);
    let mut c = C::new(st, names, errs);
    let on = c.rf("on", Kind::Object);
    let d = Paint::new(&name, kind);
    let mut num = |k: &str, lo: f32, hi: f32, d: f32| phys::within(&mut c, k, lo, hi).unwrap_or(d);
    let mut p = Paint {
        alpha: num("alpha", 0.0, 1.0, d.alpha),
        rough: num("rough", 0.0, 1.0, d.rough),
        metal: num("metal", 0.0, 1.0, d.metal),
        soft: num("soft", 0.0, 1.0, d.soft),
        r: if stamp { d.r } else { num("r", 1e-5, 1e4, d.r) },
        ..d.clone()
    };
    if dirt {
        p.amount = num("amount", 0.0, 1.0, d.amount);
        p.size = num("size", 0.0, 1e4, d.size);
        p.gaps = num("gaps", 0.0, 1.0, d.gaps);
        p.low = num("low", 0.0, 1e4, d.low);
    } else if stamp {
        p.size = num("size", 1e-4, 1e4, d.size);
        p.turn = num("turn", -360.0, 360.0, d.turn);
    } else {
        p.ragged = num("ragged", 0.0, 1.0, d.ragged);
    }
    if splat {
        p.drip = num("drip", 0.0, 1e4, d.drip);
        p.drops = c.int("drops").map_or(d.drops, |v| v.clamp(0, 200) as u32);
    }
    if stamp {
        p.tex = c.text("tex").map(|s| kiln_ir::AssetRef::parse(&s));
        if p.tex.is_none() {
            c.errs.push(Error::new(st.no, st.kw_col, format!("paint {name}: which picture? tex= is missing"), "tex=\"poster.png\"; transparent parts of a PNG or WebP stay bare"));
        }
    }
    if let Some(v) = c.col("color") {
        p.color = [v[0], v[1], v[2]];
    }
    p.seed = c.int("seed").map_or(0, |v| v as u32);
    let at = c.nums("at");
    match at.as_deref() {
        None if !dirt => {
            c.errs.push(Error::new(st.no, st.kw_col, format!("paint {name}: where? at= is missing"), "at=x,y,z points on the object, metres from its origin"));
        }
        Some(v) if v.is_empty() || v.len() % 3 != 0 || v.len() > 3 * 256 => {
            let m = format!("at= has {} numbers; it takes x,y,z for each point", v.len());
            c.errs.push(Error::new(st.no, st.kw_col, m, "at=x,y,z or at=x,y,z,x,y,z,... (256 points at most)"));
        }
        v => p.at = v.unwrap_or_default().as_chunks::<3>().0.to_vec(),
    }
    if on.is_none() && !st.kv.iter().any(|(k, _)| k.text == "on") {
        c.errs.push(Error::new(st.no, st.kw_col, format!("paint {name}: on what? on= is missing"), HINT));
    }
    c.done(match kind {
        PaintKind::Stroke => "a stroke takes at r color alpha rough metal soft ragged seed",
        PaintKind::Splat => "a splat takes at r color alpha rough metal soft ragged drops drip seed",
        PaintKind::Stamp => "a stamp takes tex at size turn color alpha rough metal soft",
        PaintKind::Dirt => "dirt takes amount size gaps low at r color alpha rough metal soft seed",
    });
    if let Some(on) = on {
        acc.push((on, st.no, p));
    }
}

pub(super) fn finish(acc: Acc, s: &mut Scene, errs: &mut Vec<Error>) {
    for (id, no, p) in acc {
        // no object: its own line is broken and has said so
        let Some(o) = s.objects.iter_mut().find(|o| o.id == id) else {
            if errs.is_empty() {
                errs.push(Error::new(no, 1, "paint on an object that is not in the scene", "on= needs an obj line"));
            }
            continue;
        };
        if !matches!(o.kind, ObjKind::Mesh(_)) {
            errs.push(Error::new(no, 1, format!("paint goes on a mesh, '{}' has none", o.name), "on= the object that has the mesh="));
            continue;
        }
        o.paint.push(p);
    }
}

pub(crate) fn print(s: &Scene) -> String {
    let mut t = String::new();
    let list = |v: &[f32]| v.iter().map(|x| fmt_f32(*x)).collect::<Vec<_>>().join(",");
    for o in &s.objects {
        for p in &o.paint {
            let d = Paint::new(&p.name, p.kind);
            t += &format!("paint {} {} on={}", pname(&p.name), p.kind.name(), pname(&o.name));
            if !p.at.is_empty() {
                t += &format!(" at={}", list(p.at.as_flattened()));
            }
            let mut n = |k: &str, v: f32, d: f32| {
                if v != d {
                    t += &format!(" {k}={}", fmt_f32(v));
                }
            };
            n("r", p.r, d.r);
            n("amount", p.amount, d.amount);
            n("size", p.size, d.size);
            n("gaps", p.gaps, d.gaps);
            n("low", p.low, d.low);
            n("turn", p.turn, d.turn);
            n("drops", p.drops as f32, d.drops as f32);
            n("drip", p.drip, d.drip);
            n("alpha", p.alpha, d.alpha);
            n("rough", p.rough, d.rough);
            n("metal", p.metal, d.metal);
            n("soft", p.soft, d.soft);
            n("ragged", p.ragged, d.ragged);
            if let Some(a) = &p.tex {
                t += &format!(" tex={}", crate::print::quote(&a.to_string()));
            }
            if p.color != d.color {
                t += &format!(" color={}", list(&p.color));
            }
            if p.seed != 0 {
                t += &format!(" seed={}", p.seed);
            }
            t.push('\n');
        }
    }
    t
}
