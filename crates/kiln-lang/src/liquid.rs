//! `liquid` lines: water, milk, oil or honey that pours and fills (`kiln_ir::liquid`).
//!
//! A name no `obj` line declares becomes an empty object, which `pos=` here places.
//!
//! ```
//! let src = "kiln 1\nscene s\nmesh m cube\nobj Glass mesh=m\nliquid Milk pos=0,0,0.3 what=milk pour=0.25 time=0.5,3 around=Glass\n";
//! let s = kiln_lang::parse(src).unwrap();
//! let t = kiln_lang::print(&s);
//! assert!(t.contains("\nobj Milk pos=0,0,0.3\n") && t.contains("\nliquid Milk what=milk pour=0.25 time=0.5,3 around=Glass\n"), "{t}");
//! assert_eq!(kiln_lang::parse(&t).unwrap(), s);
//! let e = kiln_lang::parse("kiln 1\nscene s\nliquid F what=beer\n").unwrap_err();
//! assert!(e[0].to_string().contains("water | milk | oil | honey"), "{}", e[0]);
//! ```
use super::*;
use crate::num::fmt_f32;
use crate::print::name as pname;
use kiln_ir::liquid::{Liquid, What};

/// `inspect what=help sel=liquid`. The lines after `e.g.` are a whole scene.
///
/// ```
/// let eg = kiln_lang::LIQUID_HELP.split_once("e.g.\n").unwrap().1;
/// let s = kiln_lang::parse(&format!("kiln 1\nscene s\n{eg}")).unwrap();
/// assert_eq!(s.objects.iter().filter(|o| o.phys.is_some()).count(), 1);
/// ```
pub const HELP: &str = "\
liquid <name>: water, milk, oil or honey that pours, fills what stands in its way, splashes and comes to rest; fast and pt draw it, Blender and glTF do not
what=water|milk|oil|honey: its look and how thick it flows (mat= another material, thick= other m2/s: water 1e-6, oil 8e-5, honey 3.5e-3)
pour=0.2 litres out of a round opening at pos= (or where the obj line of that name stands), radius=0.006 m, dir=0,0,-1, time=0,2 from and to, in seconds after the first frame. It comes as fast as that takes: 0.2 l in 2 s through 6 mm are 0.9 m/s
in=Jug fill=0.7: lies in an open vessel at the first frame (1 = as much as it holds); tilt the vessel (track, move, body) and it pours out
around=A,B what it meets; without it every visible mesh in its box. Things may be thin, thick or moving. A vessel needs an inside: walls and a bottom (geo lathe), a plain cylinder is solid
drops=12000 how fine it is (1000..100000: more is smoother and slower), size=1.5,1.5,1.5 the box in m around where it starts: what leaves it is gone
Ordinary clear glass (transmission=1 rough=0) works in fast and pt. The first render says how long the simulation took; it is kept
e.g.
mat Clear transmission=1 rough=0 ior=1.45
obj Glass mat=Clear
geo Glass lathe path=\"0,0 0.034,0 0.038,0.12 0.0355,0.12 0.032,0.006 0,0.006\" sides=48
liquid Water pos=0,0,0.22 pour=0.25 time=0,2
";

/// Object, line and what it does: attached by [`finish`], because a line may stand before its `obj`.
pub(super) type Acc = Vec<(Id, usize, Liquid)>;

/// `made` = the object, when this line is what makes it.
pub(super) fn line(st: &St, names: &Names, made: Option<&mut Object>, acc: &mut Acc, errs: &mut Vec<Error>) {
    if need_name(st, errs).is_none() {
        return;
    }
    let id = match C::resolve(names, &st.pos[0], st.no, Kind::Object, "obj") {
        Ok(id) => id,
        Err(e) => return errs.push(e),
    };
    extra_pos(st, 1, errs, "liquid <name> pour=0.2 time=0,2 ...");
    let mut c = C::new(st, names, errs);
    let d = Liquid::default();
    match (made, c.v3("pos")) {
        (Some(o), Some(p)) => o.xf.pos = p,
        (None, Some(_)) => c.errs.push(Error::new(
            st.no,
            st.kw_col,
            format!("pos= belongs on the obj line of '{}'", st.pos[0].text),
            "a liquid line places an object only when it makes it",
        )),
        _ => {}
    }
    let what = c.get("what", |t, no| {
        What::ALL.into_iter().find(|w| w.name() == t.text).ok_or_else(|| {
            Error::new(no, t.col, format!("no liquid '{}'", t.text), "water | milk | oil | honey; another look: mat=, another thickness: thick=")
        })
    });
    let held = c.get("in", |t, no| C::resolve(names, t, no, Kind::Object, "obj"));
    let mat = c.get("mat", |t, no| C::resolve(names, t, no, Kind::Material, "mat"));
    let mut num = |k: &str, lo: f32, hi: f32| phys::within(&mut c, k, lo, hi);
    let mut x = Liquid {
        what: what.unwrap_or_default(),
        held,
        mat,
        fill: num("fill", 0.0, 1.0).unwrap_or(d.fill),
        pour: num("pour", 0.0, 1e6).unwrap_or(poured(held)),
        radius: num("radius", 1e-4, 1.0).unwrap_or(d.radius),
        thick: num("thick", 0.0, 10.0),
        ..d.clone()
    };
    x.drops = num("drops", 1000.0, 100000.0).map_or(d.drops, |v| v.round() as u32);
    x.dir = c.v3("dir").unwrap_or(d.dir);
    if x.dir.iter().all(|v| *v == 0.0) {
        c.errs.push(Error::new(st.no, st.kw_col, "dir= has no direction", "dir=0,0,-1 is down"));
    }
    if let Some(v) = c.nums("time") {
        match v[..] {
            [a, b] if a >= 0.0 && b > a => x.time = [a, b],
            _ => c.errs.push(Error::new(st.no, st.kw_col, "time= takes from and to", "time=0.5,3 (seconds after the first frame)")),
        }
    }
    x.size = c.v3("size").unwrap_or(d.size);
    if x.size.iter().any(|v| *v <= 0.0) {
        c.errs.push(Error::new(st.no, st.kw_col, "the box has no room", "size=1.5,1.5,1.5 (metres, around where the liquid starts)"));
    }
    x.around = c.rfs("around", Kind::Object).unwrap_or_default();
    if x.held.is_none() {
        if let Some((t, _)) = st.kv.iter().find(|(t, _)| t.text == "fill") {
            c.errs.push(Error::new(st.no, t.col, "fill= of what?", "in=Jug fill=0.7"));
        }
        if x.pour == 0.0 {
            c.errs.push(Error::new(st.no, st.kw_col, "there is no liquid", "pour=0.2 (litres) or in=Jug"));
        }
    }
    c.done("");
    acc.push((id, st.no, x));
}

/// What `pour=` is when it is not said: nothing more comes to what lies in a vessel.
fn poured(held: Option<Id>) -> f32 {
    if held.is_some() {
        0.0
    } else {
        Liquid::default().pour
    }
}

pub(super) fn finish(acc: Acc, s: &mut Scene, errs: &mut Vec<Error>) {
    let mut seen = HashSet::new();
    for (id, no, x) in acc {
        for i in x.of() {
            if let Some(o) = s.object(i).filter(|o| !matches!(o.kind, ObjKind::Mesh(_)) && o.geo.is_none()) {
                errs.push(Error::new(no, 1, format!("'{}' has no shape", o.name), "in= and around= name objects with a mesh"));
            }
        }
        let Some(o) = s.object_mut(id) else { continue };
        if !seen.insert(id) || !matches!(o.kind, ObjKind::Empty) || o.geo.is_some() || o.phys.is_some() {
            errs.push(Error::new(no, 1, format!("'{}' already is something else", o.name), format!("use a new name: liquid {}Water in={}", o.name, o.name)));
            continue;
        }
        o.phys = Some(Box::new(kiln_ir::phys::Phys { liquid: Some(Box::new(x)), ..Default::default() }));
    }
}

pub(crate) fn print(s: &Scene) -> String {
    let mut t = String::new();
    let d = Liquid::default();
    let list = |v: &[f32]| v.iter().map(|v| fmt_f32(*v)).collect::<Vec<_>>().join(",");
    for o in &s.objects {
        let Some(x) = o.phys.as_ref().and_then(|p| p.liquid.as_ref()) else { continue };
        t += &format!("liquid {}", pname(&o.name));
        if x.what != d.what {
            t += &format!(" what={}", x.what.name());
        }
        if let Some(o) = x.held.and_then(|i| s.object(i)) {
            t += &format!(" in={}", pname(&o.name));
        }
        let mut n = |k: &str, v: f32, d: f32| {
            if v != d {
                t += &format!(" {k}={}", fmt_f32(v));
            }
        };
        n("fill", x.fill, d.fill);
        n("pour", x.pour, poured(x.held));
        n("radius", x.radius, d.radius);
        n("drops", x.drops as f32, d.drops as f32);
        n("thick", x.thick.unwrap_or(-1.0), -1.0);
        for (k, v, d) in [("time", &x.time[..], &d.time[..]), ("dir", &x.dir, &d.dir), ("size", &x.size, &d.size)] {
            if v != d {
                t += &format!(" {k}={}", list(v));
            }
        }
        if let Some(m) = x.mat.and_then(|i| s.materials.iter().find(|m| m.id == i)) {
            t += &format!(" mat={}", pname(&m.name));
        }
        if !x.around.is_empty() {
            let names: Vec<String> = x.around.iter().filter_map(|i| s.object(*i)).map(|o| pname(&o.name)).collect();
            t += &format!(" around={}", names.join(","));
        }
        t.push('\n');
    }
    t
}
