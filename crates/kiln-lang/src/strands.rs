//! `strands <obj> ...` lines: fur, hair, whiskers and grass grown on a mesh (`kiln_ir::strands`).
//!
//! ```
//! let src = "kiln 1\nscene s\nmat fur base=0.4,0.25,0.12 rough=0.35\nmesh b sphere\nobj Body mesh=b\nstrands Body count=60000 length=0.03 width=0.0003 mat=fur clump=0.6 root=0.4 tip=1.3\nstrands Body count=24 length=0.12 near=0,-1,0,0.2\n";
//! let s = kiln_lang::parse(src).unwrap();
//! assert_eq!((s.objects[0].strands.len(), s.objects[0].strands[0].count), (2, 60000));
//! let t = kiln_lang::print(&s);
//! assert!(t.contains("\nstrands Body count=60000 length=0.03 width=0.0003 mat=fur clump=0.6 root=0.4 tip=1.3\n"), "{t}");
//! assert_eq!(kiln_lang::parse(&t).unwrap(), s);
//! ```
use super::*;
use crate::num::fmt_f32;
use crate::print::{name as pname, quote};
use kiln_ir::strands::{Strands, MAX_TRIS};

/// Most strands one line may ask for: 1.2 KB of GPU memory each, so 2.5 M is 3 GB.
const MAX: i64 = 2_500_000;

/// Object, line and strands: attached by [`finish`], because a line may stand before its `obj`.
pub(super) type Acc = Vec<(Id, usize, Strands)>;

pub(super) fn line(st: &St, names: &Names, acc: &mut Acc, errs: &mut Vec<Error>) {
    if need_name(st, errs).is_none() {
        return;
    }
    let id = match C::resolve(names, &st.pos[0], st.no, Kind::Object, "obj") {
        Ok(id) => id,
        Err(e) => return errs.push(e),
    };
    extra_pos(st, 1, errs, "strands <obj> count=20000 length=0.05 width=0.0005 ...");
    let mut c = C::new(st, names, errs);
    let d = Strands::default();
    let idle = ["length", "up", "lean", "droop"].into_iter().find(|k| c.has("guides") && c.has(k));
    let mut num = |k: &str, lo: f32, hi: f32, d: f32| phys::within(&mut c, k, lo, hi).unwrap_or(d);
    let mut x = Strands {
        length: num("length", 1e-5, 1e4, d.length),
        width: num("width", 1e-7, 1e3, d.width),
        length_random: num("random", 0.0, 1.0, d.length_random),
        up: num("up", 0.0, 1.0, d.up),
        spread: num("spread", 0.0, 4.0, d.spread),
        droop: num("droop", 0.0, 10.0, d.droop),
        frizz: num("frizz", 0.0, 1.0, d.frizz),
        curl: num("curl", 0.0, 1e3, d.curl),
        turns: num("turns", 0.0, 100.0, d.turns),
        clump: num("clump", 0.0, 1.0, d.clump),
        clump_size: num("clump_size", 0.0, 1e4, d.clump_size),
        guard: num("guard", 0.0, 1.0, d.guard),
        root: num("root", 0.0, 10.0, d.root),
        tip: num("tip", 0.0, 10.0, d.tip),
        vary: num("vary", 0.0, 1.0, d.vary),
        flat_only: num("ground", 0.0, 1.0, d.flat_only),
        ..d.clone()
    };
    let mut whole = |k: &str, lo: i64, hi: i64, d: u32| {
        let v = c.get(k, |t, no| match p_int(t, no)? {
            v if (lo..=hi).contains(&v) => Ok(v as u32),
            v => Err(Error::new(no, t.col, format!("{k}={v} is out of range"), format!("{k} is {lo}..{hi}"))),
        });
        v.unwrap_or(d)
    };
    x.count = whole("count", 1, MAX, d.count);
    x.segs = whole("segs", 2, 15, d.segs);
    c.off("mat", Kind::Material);
    x.mat = c.rf("mat", Kind::Material);
    x.blade = c.boolean("blade").unwrap_or(false);
    // a `tex` line's name stands for its generated file
    x.map = c.text("map").map(|n| match names.contains_key(&(Kind::Texture, n.clone())) {
        true => AssetRef::parse(&format!("tex/{n}.png")),
        false => AssetRef::parse(&n),
    });
    x.guides = c.text("guides").map(|n| AssetRef::parse(&n));
    if let Some(k) = idle {
        let hint = "with guides= leave out length= up= lean= droop=; random= cuts strands shorter, spread= tilts them";
        c.errs.push(Error::new(st.no, st.kw_col, format!("{k}= does nothing here: the guides bring length and direction"), hint));
    }
    x.lean = c.v3("lean").unwrap_or(d.lean);
    x.seed = c.int("seed").map_or(0, |v| v as u32);
    if let Some(v) = c.nums("near") {
        match v[..] {
            [a, b, z, r] if r > 0.0 => x.near = Some([a, b, z, r]),
            _ => c.errs.push(Error::new(st.no, st.kw_col, "near= takes a point and a radius", "near=x,y,z,radius in metres from the object's origin, along its axes (its scale counted)")),
        }
    }
    c.done("");
    acc.push((id, st.no, x));
}

pub(super) fn finish(acc: Acc, s: &mut Scene, errs: &mut Vec<Error>) {
    let mut tris = 0u64;
    for (id, no, x) in acc {
        // no object: its own line is broken and has said so
        let Some(o) = s.objects.iter_mut().find(|o| o.id == id) else {
            if errs.is_empty() {
                errs.push(Error::new(no, 1, "strands on an object that is not in the scene", "strands <obj> needs its obj line"));
            }
            continue;
        };
        if !matches!(o.kind, ObjKind::Mesh(_)) {
            errs.push(Error::new(no, 1, format!("strands grow on a mesh, '{}' has none", o.name), "give the obj a mesh="));
            continue;
        }
        // near=, map= and ground= take strands away; how many is known only on the mesh
        if x.near.is_none() && x.map.is_none() && x.flat_only == 0.0 {
            let before = tris;
            tris += x.tris();
            if before <= MAX_TRIS && tris > MAX_TRIS {
                let gb = tris as f64 * 3.0 / MAX_TRIS as f64;
                let m = format!("the strands of this scene need about {gb:.1} GB of GPU memory, 3 GB is the most");
                errs.push(Error::new(no, 1, m, "a smaller count= or fewer segs= (memory: count x (2 x segs - 1))"));
            }
        }
        o.strands.push(x);
    }
}

pub(crate) fn print(s: &Scene) -> String {
    let mut t = String::new();
    let d = Strands::default();
    for o in &s.objects {
        for x in &o.strands {
            t += &format!("strands {} count={}", pname(&o.name), x.count);
            let mut n = |k: &str, v: f32, d: f32| {
                if v != d {
                    t += &format!(" {k}={}", fmt_f32(v));
                }
            };
            n("length", x.length, d.length);
            n("width", x.width, d.width);
            if let Some(m) = x.mat.and_then(|m| s.materials.iter().find(|y| y.id == m)) {
                t += &format!(" mat={}", pname(&m.name));
            }
            if x.blade {
                t += " blade=true";
            }
            if let Some(m) = &x.map {
                t += &format!(" map={}", quote(&m.to_string()));
            }
            if let Some(m) = &x.guides {
                t += &format!(" guides={}", quote(&m.to_string()));
            }
            if x.lean != d.lean {
                t += &format!(" lean={}", x.lean.map(fmt_f32).join(","));
            }
            let mut n = |k: &str, v: f32, d: f32| {
                if v != d {
                    t += &format!(" {k}={}", fmt_f32(v));
                }
            };
            n("segs", x.segs as f32, d.segs as f32);
            n("random", x.length_random, d.length_random);
            n("up", x.up, d.up);
            n("spread", x.spread, d.spread);
            n("droop", x.droop, d.droop);
            n("frizz", x.frizz, d.frizz);
            n("curl", x.curl, d.curl);
            n("turns", x.turns, d.turns);
            n("clump", x.clump, d.clump);
            n("clump_size", x.clump_size, d.clump_size);
            n("guard", x.guard, d.guard);
            n("root", x.root, d.root);
            n("tip", x.tip, d.tip);
            n("vary", x.vary, d.vary);
            n("ground", x.flat_only, d.flat_only);
            if let Some(v) = x.near {
                t += &format!(" near={}", v.map(fmt_f32).join(","));
            }
            if x.seed != 0 {
                t += &format!(" seed={}", x.seed);
            }
            t.push('\n');
        }
    }
    t
}
