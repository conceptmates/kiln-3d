//! `move <Cam> <kind> key=value…` lines ([`kiln_ir::moves`]).
use super::*;
use kiln_ir::moves::{Ease, Move, MoveKind, Via};
use std::fmt::Write as _;

const HINT: &str = "move Cam orbit of=Rabbit by=90 frames=0..60";

/// Other words for a move.
fn kind(w: &str) -> Option<MoveKind> {
    use MoveKind::*;
    Some(match w {
        "pushin" | "push_in" => Push,
        "pullout" | "pull_out" | "pullback" => Pull,
        "arc" => Orbit,
        "pedestal" | "boom" | "jib" => Crane,
        "dolly_zoom" | "vertigo" => Dollyzoom,
        "whippan" | "whip_pan" => Whip,
        "rack" | "rackfocus" | "rack_focus" => Focus,
        "lookat" | "look_at" | "track_to" => Look,
        "fly" => Drone,
        "lag" => Spring,
        _ => MoveKind::ALL[MoveKind::NAMES.iter().position(|n| *n == w)?],
    })
}

pub(super) fn line(st: &St, names: &HashMap<(Kind, String), Id>, errs: &mut Vec<Error>) -> Option<(Id, Move, usize)> {
    let (Some(on), Some(k)) = (st.pos.first(), st.pos.get(1)) else {
        errs.push(Error::new(st.no, st.kw_col, "move needs a camera and what it does", HINT));
        return None;
    };
    extra_pos(st, 2, errs, HINT);
    let cam = C::resolve(names, on, st.no, Kind::Object, "cam").map_err(|e| errs.push(e)).ok()?;
    let word = k.text.to_lowercase();
    let Some(kind) = kind(&word) else {
        let near = MoveKind::NAMES.iter().min_by_key(|n| lev(n, &word)).unwrap_or(&"orbit");
        errs.push(Error::new(
            st.no,
            k.col,
            format!("unknown move '{word}'"),
            format!("did you mean {near}? {}", MoveKind::NAMES.join(" ")),
        ));
        return None;
    };
    let mut c = C::new(st, names, errs);
    let mut m = Move::new(kind);
    // to=85 on a zoom is a lens
    if matches!(kind, MoveKind::Zoom | MoveKind::Dollyzoom) && c.kv.get("of").is_some_and(|t| p_num(t, st.no).is_ok()) {
        if let Some(t) = c.kv.remove("of") {
            c.kv.insert("lens".into(), t);
        }
    }
    m.of = c.rf("of", Kind::Object);
    m.by = c.num("by");
    m.rise = c.num("rise");
    m.lens = c.num("lens");
    m.at = c.v3("at");
    m.lag = c.num("lag");
    m.ahead = c.num("ahead");
    m.amount = c.num("amount");
    m.speed = c.num("speed");
    m.bpm = c.num("bpm");
    m.decay = c.num("decay");
    m.seed = c.int("seed").map(|v| v.max(0) as u32);
    m.ease = c.en("ease", &Ease::NAMES).map(|i| Ease::ALL[i]);
    m.frames = c.irange("frames").map(|(a, b)| [a, b]);
    m.hits = c
        .get("hits", |t, no| split(t, ',').iter().map(|p| p_num(p, no)).collect::<Result<Vec<_>, _>>())
        .unwrap_or_default();
    m.via = c
        .get("via", |t, no| {
            split(t, '/')
                .iter()
                .map(|p| match p_vec(p, no, &[3], "via") {
                    Ok(v) => Ok(Via::At([v[0], v[1], v[2]])),
                    Err(e) if p.text.contains(',') => Err(e),
                    Err(_) => C::resolve(names, p, no, Kind::Object, "obj").map(Via::Obj),
                })
                .collect::<Result<Vec<_>, _>>()
        })
        .unwrap_or_default();
    c.done(HINT);
    if !m.complete() {
        let need = kind.needs();
        errs.push(Error::new(
            st.no,
            k.col,
            format!("{} needs {}", kind.name(), need.iter().map(|n| format!("{n}=")).collect::<Vec<_>>().join(" or ")),
            if need == ["via"] { "at least two points: via=0,-4,1/2,-3,1.5/3,0,2, or names of objects" } else { HINT },
        ));
        return None;
    }
    Some((cam, m, st.no))
}

pub(super) fn finish(all: Vec<(Id, Move, usize)>, s: &mut Scene, errs: &mut Vec<Error>) {
    for (id, m, no) in all {
        match s.objects.iter_mut().find(|o| o.id == id).map(|o| &mut o.kind) {
            Some(ObjKind::Camera(c)) => c.moves.push(m),
            _ => errs.push(Error::new(no, 1, "move needs a camera", HINT)),
        }
    }
}

pub(crate) fn print(s: &Scene) -> String {
    use crate::{num::fmt_f32, print::name};
    let mut out = String::new();
    let n = |id: Id| s.object(id).map_or_else(String::new, |o| name(&o.name));
    let v3 = |v: &[f32; 3]| v.map(fmt_f32).join(",");
    for o in &s.objects {
        let ObjKind::Camera(c) = &o.kind else { continue };
        for m in &c.moves {
            let _ = write!(out, "move {} {}", name(&o.name), m.kind.name());
            let mut kv = |k: &str, v: Option<String>| {
                if let Some(v) = v {
                    let _ = write!(out, " {k}={v}");
                }
            };
            let f = |v: Option<f32>| v.map(fmt_f32);
            kv("of", m.of.map(n));
            kv("by", f(m.by));
            kv("rise", f(m.rise));
            kv("lens", f(m.lens));
            kv("at", m.at.as_ref().map(v3));
            let via = m.via.iter().map(|v| match v {
                Via::At(p) => v3(p),
                Via::Obj(id) => n(*id),
            });
            kv("via", (!m.via.is_empty()).then(|| via.collect::<Vec<_>>().join("/")));
            kv("lag", f(m.lag));
            kv("ahead", f(m.ahead));
            kv("amount", f(m.amount));
            kv("speed", f(m.speed));
            let hits = m.hits.iter().map(|h| fmt_f32(*h)).collect::<Vec<_>>().join(",");
            kv("hits", (!m.hits.is_empty()).then_some(hits));
            kv("bpm", f(m.bpm));
            kv("decay", f(m.decay));
            kv("seed", m.seed.map(|v| v.to_string()));
            kv("ease", m.ease.map(|e| format!("{e:?}").to_lowercase()));
            kv("frames", m.frames.map(|[a, b]| format!("{a}..{b}")));
            out.push('\n');
        }
    }
    out
}
