//! `move <Cam or thing> <kind> key=value…` lines ([`kiln_ir::moves`]).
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
        errs.push(Error::new(st.no, st.kw_col, "move needs a name and what it does", HINT));
        return None;
    };
    extra_pos(st, 2, errs, HINT);
    // `Rig.bone`: a bone of it, unless an object has that name
    let full = unquote(on, st.no).map_err(|e| errs.push(e)).ok()?;
    let of = |n: &str| names.get(&(Kind::Object, n.to_string())).copied();
    let part = if of(&full).is_none() { crate::rig::split(&full, |n| of(n).is_some()) } else { None };
    let (who, bone) = match part.and_then(|(a, b)| Some((of(a)?, b.to_string()))) {
        Some((a, b)) => (a, Some(b)),
        None => (C::resolve(names, on, st.no, Kind::Object, "obj").map_err(|e| errs.push(e)).ok()?, None),
    };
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
    m.bone = bone;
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
    Some((who, m, st.no))
}

pub(super) fn finish(all: Vec<(Id, Move, usize)>, s: &mut Scene, errs: &mut Vec<Error>) {
    let at: HashMap<Id, usize> = s.objects.iter().enumerate().map(|(i, o)| (o.id, i)).collect();
    let lines: Vec<(Id, usize)> = all.iter().map(|(id, _, no)| (*id, *no)).collect();
    for (id, m, no) in all {
        let Some(o) = at.get(&id).map(|i| &mut s.objects[*i]) else { continue };
        if !matches!(o.kind, ObjKind::Camera(_)) && matches!(m.kind, MoveKind::Zoom | MoveKind::Dollyzoom | MoveKind::Focus) {
            errs.push(Error::new(no, 1, format!("{} has no lens", o.name), format!("{} is for cameras", m.kind.name())));
            continue;
        }
        if let Some(b) = &m.bone {
            let (bones, q) = (crate::rig::bone_names(&o.rig), crate::print::name(&format!("{}.{b}", o.name)));
            let why = if !bones.contains(b) {
                (format!("no bone '{b}' in {}", o.name), crate::parse::suggest(b, bones.iter().map(String::as_str)))
            } else if m.kind != MoveKind::Spring {
                (format!("{} is not for a bone", m.kind.name()), format!("move {q} spring, or key it: pose {q} frame=0 rot=0,0,0"))
            } else {
                o.moves.push(m);
                continue;
            };
            errs.push(Error::new(no, 1, why.0, why.1));
            continue;
        }
        if m.kind.legs() || m.kind == MoveKind::Flap {
            if let Some((msg, hint)) = if m.kind.legs() { no_legs(s, id, &m) } else { no_wings(s, id) } {
                errs.push(Error::new(no, 1, msg, hint));
                continue;
            }
        }
        if let Some(o) = at.get(&id).map(|i| &mut s.objects[*i]) {
            o.moves.push(m);
        }
    }
    // things get their keys before the physics and before the cameras, so they cannot wait for either
    let s = &*s;
    let get = |id: Id| at.get(&id).map(|i| &s.objects[*i]);
    // it and what it hangs on
    let chain = |id: Id| std::iter::successors(get(id), |o| o.parent.and_then(get)).take(s.objects.len());
    let camera = |o: &Object| matches!(o.kind, ObjKind::Camera(_));
    let travels = |o: &&Object| matches!(&o.kind, ObjKind::Camera(c) if c.shot.is_some() || !o.moves.is_empty());
    let falls = |o: &&Object| o.phys.as_ref().and_then(|p| p.body.as_ref()).is_some_and(|b| b.kind.falls());
    let names = |o: &Object| o.moves.iter().flat_map(|m| m.names()).collect::<Vec<Id>>();
    let (mut told, mut round) = (std::collections::HashSet::new(), false);
    for (id, no) in lines {
        let Some(o) = get(id).filter(|o| !camera(o) && told.insert(o.id)) else { continue };
        if chain(id).any(|x| falls(&x)) {
            errs.push(Error::new(no, 1, format!("physics moves {}", o.name), format!("body {} animated: it pushes the others and goes where its move says", crate::print::name(&o.name))));
            continue;
        }
        for t in names(o).into_iter().filter_map(get) {
            if let Some(x) = chain(t.id).find(falls) {
                errs.push(Error::new(no, 1, format!("physics moves {}, and it runs after the moves of things", x.name), "name something that has keys or stands still"));
            }
        }
        for x in names(o).into_iter().flat_map(chain).chain(chain(id)).filter(travels) {
            errs.push(Error::new(no, 1, format!("{} is a camera that travels, and cameras go last", x.name), format!("move {} first and let the camera follow it", crate::print::name(&o.name))));
        }
        // round in a circle: each waits for the other, one of them is told
        let (mut todo, mut seen) = (if round { vec![] } else { vec![id] }, std::collections::HashSet::new());
        while let Some(x) = todo.pop() {
            let next = get(x).into_iter().flat_map(|y| names(y).into_iter().chain(y.parent));
            for y in next {
                if y == id {
                    errs.push(Error::new(no, 1, format!("{} waits for its own move", o.name), "two things cannot follow each other; key one of them"));
                    round = true;
                    todo.clear();
                    break;
                }
                if seen.insert(y) {
                    todo.push(y);
                }
            }
        }
    }
}

/// Why object `id` cannot flap, and what to do instead.
fn no_wings(s: &Scene, id: Id) -> Option<(String, String)> {
    let o = s.object(id)?;
    let bones = crate::rig::bone_names(&o.rig);
    if ["upper_arm_L", "upper_arm_R"].iter().all(|n| bones.iter().any(|b| b == n)) {
        return None;
    }
    let on = o.armature.and_then(|a| s.object(a)).filter(|a| !a.rig.is_empty());
    Some(if let Some(a) = on {
        (format!("{} hangs on {}", o.name, a.name), format!("move {} flap", crate::print::name(&a.name)))
    } else if bones.is_empty() && o.extras.contains_key("rig") {
        (format!("{} has no bones yet", o.name), format!("fit {} first", crate::print::name(&o.name)))
    } else {
        let has = if bones.is_empty() { "it has no bones (add part=bird_rig)".to_string() } else { format!("its bones are: {}", bones.join(" ")) };
        (format!("{} has no wings", o.name), format!("they are upper_arm_L, forearm_L, hand_L and the same with _R; {has}"))
    })
}

/// Why object `id` cannot do `m`, a move of legs, and what to do instead.
fn no_legs(s: &Scene, id: Id, m: &Move) -> Option<(String, String)> {
    let o = s.object(id)?;
    let (k, q) = (m.kind.name(), crate::print::name);
    if o.rig.is_empty() {
        let on = o.armature.or(o.parent.filter(|_| o.parent_bone.is_some())).and_then(|a| s.object(a));
        return Some(if let Some(a) = on {
            (format!("{} hangs on {}", o.name, a.name), format!("move {} {k}", q(&a.name)))
        } else if o.extras.contains_key("rig") {
            (format!("{} has no bones yet", o.name), format!("fit {} first", q(&o.name)))
        } else {
            (format!("{} has no legs", o.name), format!("move {} path via=..; {k} is for a figure with bones (add part=biped_rig)", q(&o.name)))
        });
    }
    let bones = crate::rig::bone_names(&o.rig);
    let legs = crate::rig::legs(&bones).len();
    if legs == 0 {
        return Some((format!("{} has no thigh and shin", o.name), format!("thigh_L, shin_L, foot_L and the same with _R; its bones are: {}", bones.join(" "))));
    }
    if legs != 2 && legs != 4 {
        return Some((format!("{} has {legs} legs, and {k} takes two or four", o.name), format!("move {} path via=.. and key its legs", q(&o.name))));
    }
    let bad = |v: Option<f32>, what: &str| v.is_some_and(|v| v.is_nan() || v <= 0.0).then(|| (format!("{k} {what} has to be more than 0"), HINT.to_string()));
    bad(m.speed, "speed= (m/s)")
}

pub(crate) fn print(s: &Scene) -> String {
    use crate::{num::fmt_f32, print::name};
    let mut out = String::new();
    let n = |id: Id| s.object(id).map_or_else(String::new, |o| name(&o.name));
    let v3 = |v: &[f32; 3]| v.map(fmt_f32).join(",");
    for o in &s.objects {
        for m in &o.moves {
            let who = m.bone.as_ref().map_or_else(|| name(&o.name), |b| name(&format!("{}.{b}", o.name)));
            let _ = write!(out, "move {who} {}", m.kind.name());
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
