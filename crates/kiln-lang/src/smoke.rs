//! `smoke` lines: smoke and fire in a box of cells (`kiln_ir::smoke`).
//!
//! A name no `obj` line declares becomes an empty object, which `pos=` here places.
//!
//! ```
//! let src = "kiln 1\nscene s\nmesh m cube\nobj Log mesh=m\nsmoke Fire pos=0,0,0.1 from=mesh:Log fire=1 color=0.2 around=Log\n";
//! let s = kiln_lang::parse(src).unwrap();
//! let t = kiln_lang::print(&s);
//! assert!(t.contains("\nobj Fire pos=0,0,0.1\n") && t.contains("\nsmoke Fire from=mesh:Log fire=1 color=0.2,0.2,0.2 around=Log\n"), "{t}");
//! assert_eq!(kiln_lang::parse(&t).unwrap(), s);
//! let e = kiln_lang::parse("kiln 1\nscene s\nsmoke F from=cube\n").unwrap_err();
//! assert!(e[0].to_string().contains("disc | ball | mesh:Obj"), "{}", e[0]);
//! ```
use super::*;
use crate::num::fmt_f32;
use crate::print::{name as pname, quote};
use kiln_ir::smoke::{From, Smoke};

/// `inspect what=help sel=smoke`. The lines after `e.g.` are a whole scene.
///
/// ```
/// let eg = kiln_lang::SMOKE_HELP.split_once("e.g.\n").unwrap().1;
/// let s = kiln_lang::parse(&format!("kiln 1\nscene s\n{eg}")).unwrap();
/// assert_eq!(s.objects.iter().filter(|o| o.phys.is_some()).count(), 2);
/// ```
pub const HELP: &str = "\
smoke <name>: smoke and fire, simulated in a box of cells; fast and pt draw it, Blender and glTF do not. pos= places it (or an obj line of that name, which can move)
from=disc|ball radius=0.2 | from=mesh:Obj: what smokes or burns; size=x,y,z the box in metres, which stands on pos=: leave room, gas that reaches a side is gone; detail=80 cells on its longest side (16..256: twice as many = 8x the cells)
fire=0 smoke only, 1 a camp fire; glow= brightness of the flames, temp=1900 K their colour, lamp=1 how much they light the scene (1 = the real strength, 0 not at all; more is brighter than real: a night picture needs about 10)
soot=1 how much smoke, density=6 how thick, color=0.55 share of light it scatters (0.02 black oil smoke, 0.9 steam), fade=4 s it lasts (0 = stays)
lift=9 pull upwards, speed=x,y,z it comes out with, swirl=0.5 small whirls, flicker=0.6 uneven source, wind=1 share of `physics wind=`, warm=2 s run before the first frame, around=A,B objects it flows around
file=x.vdb or file=x_####.vdb: density and flame from OpenVDB files instead (soot= density= color= glow= temp= still count)
ready made: edit add preset=campfire at=x,y
e.g.
mesh Pot cylinder r=0.12 depth=0.2
obj Pot mesh=Pot pos=0,0,0.1
smoke Steam pos=0,0,0.2 radius=0.09 size=0.8,0.8,1.2 color=0.9 density=3 fade=1.5
smoke Fire pos=1,0,0 fire=1 soot=0.3 size=1.2,1.2,2
";

/// Object, line and what it does: attached by [`finish`], because a line may stand before its `obj`.
pub(super) type Acc = Vec<(Id, usize, Smoke)>;

/// `made` = the object, when this line is what makes it.
pub(super) fn line(st: &St, names: &Names, made: Option<&mut Object>, acc: &mut Acc, errs: &mut Vec<Error>) {
    if need_name(st, errs).is_none() {
        return;
    }
    let id = match C::resolve(names, &st.pos[0], st.no, Kind::Object, "obj") {
        Ok(id) => id,
        Err(e) => return errs.push(e),
    };
    extra_pos(st, 1, errs, "smoke <name> from=disc radius=0.2 fire=1 ...");
    let mut c = C::new(st, names, errs);
    let d = Smoke::default();
    match (made, c.v3("pos")) {
        (Some(o), Some(p)) => o.xf.pos = p,
        (None, Some(_)) => c.errs.push(Error::new(
            st.no,
            st.kw_col,
            format!("pos= belongs on the obj line of '{}'", st.pos[0].text),
            "a smoke line places an object only when it makes it",
        )),
        _ => {}
    }
    let from = c.get("from", |t, no| {
        Ok(match t.text.split_once(':') {
            None if t.text == "disc" => From::Disc,
            None if t.text == "ball" => From::Ball,
            Some(("mesh", n)) => From::Mesh(C::resolve(names, &Tok { text: n.into(), col: t.col + 5 }, no, Kind::Object, "obj")?),
            _ => return Err(Error::new(no, t.col, format!("smoke cannot come from '{}'", t.text), "disc | ball | mesh:Obj")),
        })
    });
    let mut num = |k: &str, lo: f32, hi: f32, d: f32| phys::within(&mut c, k, lo, hi).unwrap_or(d);
    let mut x = Smoke {
        radius: num("radius", 1e-4, 1e4, d.radius),
        fire: num("fire", 0.0, 10.0, d.fire),
        soot: num("soot", 0.0, 10.0, d.soot),
        density: num("density", 0.0, 1e4, d.density),
        glow: num("glow", 0.0, 1e4, d.glow),
        temp: num("temp", 800.0, 12000.0, d.temp),
        lift: num("lift", -100.0, 100.0, d.lift),
        swirl: num("swirl", 0.0, 10.0, d.swirl),
        flicker: num("flicker", 0.0, 1.0, d.flicker),
        fade: num("fade", 0.0, 1e4, d.fade),
        wind: num("wind", -10.0, 10.0, d.wind),
        warm: num("warm", 0.0, 60.0, d.warm),
        lamp: num("lamp", 0.0, 1e3, d.lamp),
        from: from.unwrap_or_default(),
        ..d.clone()
    };
    x.detail = num("detail", 16.0, 256.0, d.detail as f32).round() as u32;
    x.file = c.text("file");
    x.color = c.nums("color").and_then(|v| match v[..] {
        [a] => Some([a; 3]),
        [r, g, b] => Some([r, g, b]),
        _ => {
            c.errs.push(Error::new(st.no, st.kw_col, "color= takes one number or three", "color=0.6 (grey) or color=0.6,0.5,0.4: the share of light the smoke scatters"));
            None
        }
    }).unwrap_or(d.color).map(|v| v.clamp(0.0, 1.0));
    x.size = c.v3("size").unwrap_or(d.size);
    if x.size.iter().any(|v| *v <= 0.0) {
        c.errs.push(Error::new(st.no, st.kw_col, "the box has no room", "size=1.2,1.2,2 (metres, it stands on the object)"));
    }
    x.speed = c.v3("speed").unwrap_or(d.speed);
    x.around = c.rfs("around", Kind::Object).unwrap_or_default();
    if x.file.is_some() {
        for k in ["from", "radius", "size", "detail", "fire", "lift", "swirl", "flicker", "fade", "speed", "wind", "warm", "around"] {
            if let Some((t, _)) = st.kv.iter().find(|(t, _)| t.text == k) {
                c.errs.push(Error::new(st.no, t.col, format!("{k}= does nothing with file="), "a file says itself where its smoke is; soot= density= color= glow= temp= lamp= change its look"));
            }
        }
    }
    c.done("");
    acc.push((id, st.no, x));
}

pub(super) fn finish(acc: Acc, s: &mut Scene, errs: &mut Vec<Error>) {
    let mut seen = HashSet::new();
    for (id, no, x) in acc {
        for i in x.of() {
            if let Some(o) = s.object(i).filter(|o| !matches!(o.kind, ObjKind::Mesh(_)) && o.geo.is_none()) {
                errs.push(Error::new(no, 1, format!("'{}' has no shape", o.name), "from=mesh: and around= name objects with mesh="));
            }
        }
        let Some(o) = s.object_mut(id) else { continue };
        if !seen.insert(id) || !matches!(o.kind, ObjKind::Empty) || o.geo.is_some() || o.phys.is_some() {
            errs.push(Error::new(no, 1, format!("'{}' already is something else", o.name), format!("use a new name: smoke {}Smoke from=mesh:{}", o.name, o.name)));
            continue;
        }
        o.phys = Some(Box::new(kiln_ir::phys::Phys { smoke: Some(Box::new(x)), ..Default::default() }));
    }
}

pub(crate) fn print(s: &Scene) -> String {
    let mut t = String::new();
    let d = Smoke::default();
    let v3 = |v: [f32; 3]| v.map(fmt_f32).join(",");
    for o in &s.objects {
        let Some(x) = o.phys.as_ref().and_then(|p| p.smoke.as_ref()) else { continue };
        t += &format!("smoke {}", pname(&o.name));
        if let Some(f) = &x.file {
            t += &format!(" file={}", quote(f));
        }
        match x.from {
            From::Disc => {}
            From::Ball => t += " from=ball",
            From::Mesh(i) => {
                let n = format!("mesh:{}", s.object(i).map(|o| o.name.clone()).unwrap_or_default());
                let odd = n.contains(|c: char| c.is_whitespace() || "\"=,".contains(c));
                t += &format!(" from={}", if odd { quote(&n) } else { n });
            }
        }
        let mut n = |k: &str, v: f32, d: f32| {
            if v != d {
                t += &format!(" {k}={}", fmt_f32(v));
            }
        };
        n("radius", x.radius, d.radius);
        n("detail", x.detail as f32, d.detail as f32);
        n("fire", x.fire, d.fire);
        n("soot", x.soot, d.soot);
        n("density", x.density, d.density);
        n("glow", x.glow, d.glow);
        n("temp", x.temp, d.temp);
        n("lift", x.lift, d.lift);
        n("swirl", x.swirl, d.swirl);
        n("flicker", x.flicker, d.flicker);
        n("fade", x.fade, d.fade);
        n("wind", x.wind, d.wind);
        n("warm", x.warm, d.warm);
        n("lamp", x.lamp, d.lamp);
        for (k, v, d) in [("size", x.size, d.size), ("color", x.color, d.color), ("speed", x.speed, d.speed)] {
            if v != d {
                t += &format!(" {k}={}", v3(v));
            }
        }
        if !x.around.is_empty() {
            let names: Vec<String> = x.around.iter().filter_map(|i| s.object(*i)).map(|o| pname(&o.name)).collect();
            t += &format!(" around={}", names.join(","));
        }
        t.push('\n');
    }
    t
}
