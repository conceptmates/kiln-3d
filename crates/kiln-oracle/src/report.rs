//! Compact text for every check: one `key=value` token group per fact, metres to the millimetre,
//! percentages to 0.1. Deterministic.
use crate::bvh::{Aabb, V3};
use crate::camera::CamView;
use crate::checks::{Exposure, Framing, Motion, Support};
use crate::geo::Geo;

/// Where a light points, for `inspect`: its unit aim (the direction light travels), the side it
/// comes from (front = -Y) and its height in degrees above the horizon (negative: from below).
///
/// ```
/// assert_eq!(kiln_oracle::report::aim([0.0, 1.0, -1.0]), "aim=0,0.707,-0.707 from front 45° up");
/// assert_eq!(kiln_oracle::report::aim([-1.0, 0.0, 0.0]), "aim=-1,0,0 from right 0° up");
/// assert_eq!(kiln_oracle::report::aim([0.0, 0.0, -2.0]), "aim=0,0,-1 from above");
/// ```
pub fn aim(d: V3) -> String {
    let l = (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt().max(1e-9);
    let d = [d[0] / l, d[1] / l, d[2] / l];
    let from = if d[0].hypot(d[1]) < 0.05 {
        if d[2] < 0.0 { "above" } else { "below" }.to_string()
    } else {
        const SIDE: [&str; 8] = [
            "front",
            "front-right",
            "right",
            "back-right",
            "back",
            "back-left",
            "left",
            "front-left",
        ];
        // the side the light comes from: -aim, with 0 deg at -Y (front), 90 at +X (right)
        let a = (-d[0]).atan2(d[1]).to_degrees().rem_euclid(360.0);
        let side = SIDE[((a + 22.5) / 45.0) as usize % 8];
        format!("{side} {}° up", num((-d[2] as f64).asin().to_degrees(), 0))
    };
    format!("aim={} from {from}", v3(d))
}

/// Shortest decimal with at most `dp` places (`-0` prints as `0`).
///
/// ```
/// assert_eq!(kiln_oracle::report::num(0.12049, 3), "0.12");
/// assert_eq!(kiln_oracle::report::num(-0.0001, 3), "0");
/// assert_eq!(kiln_oracle::report::num(2.0, 3), "2");
/// ```
pub fn num(x: f64, dp: usize) -> String {
    let s = format!("{x:.dp$}");
    let s = if s.contains('.') {
        s.trim_end_matches('0').trim_end_matches('.').to_string()
    } else {
        s
    };
    if s == "-0" {
        "0".into()
    } else {
        s
    }
}

/// `x,y,z` in mm precision.
///
/// ```
/// assert_eq!(kiln_oracle::report::v3([0.1, -0.25, 1.0]), "0.1,-0.25,1");
/// ```
pub fn v3(v: V3) -> String {
    format!(
        "{},{},{}",
        num(v[0] as f64, 3),
        num(v[1] as f64, 3),
        num(v[2] as f64, 3)
    )
}

/// `bb=min..max size=x,y,z`.
///
/// ```
/// let b = kiln_oracle::Aabb::of(&[[0.0; 3], [1.0, 2.0, 0.5]]);
/// assert_eq!(kiln_oracle::report::bbox(&b), "bb=0,0,0..1,2,0.5 size=1,2,0.5");
/// ```
pub fn bbox(b: &Aabb) -> String {
    if b.is_empty() {
        return "bb=empty".into();
    }
    format!("bb={}..{} size={}", v3(b.min), v3(b.max), v3(b.size()))
}

fn name(geo: &Geo, j: usize) -> &str {
    &geo.insts[j].name
}

/// `on X` (`on A,B,+2`) / `floats 0.012 above X` / `sunk 0.01 into X` / `nothing below` /
/// `hangs on Wall (+y)` (touching a wall or ceiling on that side, nothing below holding it).
///
/// ```
/// let s = kiln_lang::parse("kiln 1\nscene s\nmesh box cube size=1\nobj Floor mesh=box pos=0,0,-0.5\nobj A mesh=box pos=0,0,0.5\n").unwrap();
/// let g = kiln_oracle::Geo::build(&s, &kiln_oracle::Anim::default(), &mut kiln_oracle::MeshCache::new("."), 0);
/// assert_eq!(kiln_oracle::report::support(&g, kiln_oracle::support(&g, 1)), "on Floor");
/// ```
pub fn support(geo: &Geo, s: Support) -> String {
    match s {
        Support::On(js) => {
            let v: Vec<&str> = js.iter().take(2).map(|j| name(geo, *j)).collect();
            let more = if js.len() > 2 {
                format!(",+{}", js.len() - 2)
            } else {
                String::new()
            };
            format!("on {}{more}", v.join(","))
        }
        Support::Floats(j, g) => format!("floats {} above {}", num(g as f64, 3), name(geo, j)),
        Support::Sunk(j, d) => format!("sunk {} into {}", num(d as f64, 3), name(geo, j)),
        Support::Nothing => "nothing below".into(),
        Support::Hangs(j, side) => format!("hangs on {} ({side})", name(geo, j)),
    }
}

/// `hits A(0.012),B(0.003)` (bounds-overlap depth) or empty.
///
/// ```
/// let s = kiln_lang::parse("kiln 1\nscene s\nmesh box cube size=1\nobj A mesh=box\nobj B mesh=box pos=0.9,0,0\n").unwrap();
/// let g = kiln_oracle::Geo::build(&s, &kiln_oracle::Anim::default(), &mut kiln_oracle::MeshCache::new("."), 0);
/// assert_eq!(kiln_oracle::report::hits(&g, &kiln_oracle::intersections(&g, 0)), "hits B(0.1)");
/// ```
pub fn hits(geo: &Geo, h: &[(usize, f32)]) -> String {
    if h.is_empty() {
        return String::new();
    }
    let v: Vec<String> = h
        .iter()
        .take(6)
        .map(|(j, d)| format!("{}({})", name(geo, *j), num(*d as f64, 3)))
        .collect();
    let more = if h.len() > 6 {
        format!(",+{}", h.len() - 6)
    } else {
        String::new()
    };
    format!("hits {}{more}", v.join(","))
}

/// `frame=4.1% c=31,48 vis=100% dist=3.9` (+ `occ=X`, `cut=12%LT`, `partly behind cam`).
///
/// ```
/// let f = kiln_oracle::Framing { rect: [0.4, 0.4, 0.6, 0.6], behind: false, hidden: false, cut: 0.0, edges: String::new(), frame_pct: 3.14, vis_pct: 100.0, occluder: None, center: [50.0, 50.0], dist: 4.0, samples: vec![] };
/// let s = kiln_ir::Scene::new("s");
/// let g = kiln_oracle::Geo::build(&s, &kiln_oracle::Anim::default(), &mut kiln_oracle::MeshCache::new("."), 0);
/// assert_eq!(kiln_oracle::report::framing(&g, &f), "frame=3.1% c=50,50 vis=100% dist=4");
/// ```
pub fn framing(geo: &Geo, f: &Framing) -> String {
    if f.hidden {
        return "behind cam".into();
    }
    if f.cut >= 99.95 {
        return format!("out of frame ({})", f.edges);
    }
    let mut s = format!(
        "frame={}% c={},{} vis={}%",
        num(f.frame_pct, 1),
        num(f.center[0], 0),
        num(f.center[1], 0),
        num(f.vis_pct, 0)
    );
    if let Some(j) = f.occluder.filter(|_| f.vis_pct < 99.5) {
        s += &format!(" occ={}", name(geo, j));
    }
    if f.cut > 0.05 {
        s += &format!(" cut={}%{}", num(f.cut, 0), f.edges);
    }
    if f.behind {
        s += " partly behind cam";
    }
    s += &format!(" dist={}", num(f.dist, 2));
    s
}

/// `luma mean=0.41 p5=0.06 p50=0.38 p95=0.83 clip=0.2% crush=0.8%`.
///
/// ```
/// let e = kiln_oracle::Exposure { mean: 0.5, p5: 0.1, p50: 0.5, p95: 0.9, clip: 0.0, crush: 0.26, n: 4 };
/// assert_eq!(kiln_oracle::report::exposure(&e), "luma mean=0.5 p5=0.1 p50=0.5 p95=0.9 clip=0% crush=0.3%");
/// ```
pub fn exposure(e: &Exposure) -> String {
    format!(
        "luma mean={} p5={} p50={} p95={} clip={}% crush={}%",
        num(e.mean, 2),
        num(e.p5, 2),
        num(e.p50, 2),
        num(e.p95, 2),
        num(e.clip, 1),
        num(e.crush, 1)
    )
}

/// `anim pos,quat keys 0..59 (2) moves 0..59 path=1.23 span=x,y,z turns 34 rot y=-30..4
/// scale=0.01..1.06` or `static`. Turns, rotation axes and scale appear only when they change.
///
/// ```
/// let mut m = kiln_oracle::Motion { keys: None, path: 0.0, span: kiln_oracle::Aabb::EMPTY, moving: None, turn: 0.0, rot: [[90.0; 2], [0.0; 2], [0.0; 2]], scale: [1.0; 2] };
/// assert_eq!(kiln_oracle::report::motion(&m), "static");
/// (m.turn, m.rot[1], m.scale) = (34.0, [-30.0, 4.0], [0.01, 1.06]);
/// assert_eq!(kiln_oracle::report::motion(&m), "turns 34 rot y=-30..4 scale=0.01..1.06");
/// ```
pub fn motion(m: &Motion) -> String {
    let mut s = String::new();
    if let Some((a, b, n, props)) = &m.keys {
        let p: Vec<&str> = props.iter().map(|p| p.key()).collect();
        s = format!(
            "anim {} keys {}..{} ({n})",
            p.join(","),
            num(*a as f64, 2),
            num(*b as f64, 2)
        );
    }
    if let Some((a, b)) = m.moving {
        if !s.is_empty() {
            s.push(' ');
        }
        s += &format!(
            "moves {a}..{b} path={} span={}",
            num(m.path, 3),
            v3(m.span.size())
        );
    }
    let mut extra = vec![];
    if m.turn >= 0.5 {
        let axes: Vec<String> = (0..3)
            .filter(|&i| m.rot[i][1] - m.rot[i][0] >= 0.5)
            .map(|i| {
                format!(
                    "{}={}..{}",
                    ["x", "y", "z"][i],
                    num(m.rot[i][0], 0),
                    num(m.rot[i][1], 0)
                )
            })
            .collect();
        extra.push(format!("turns {}", num(m.turn, 0)));
        if !axes.is_empty() {
            extra.push(format!("rot {}", axes.join(" ")));
        }
    }
    if m.scale[1] - m.scale[0] >= 0.005 {
        extra.push(format!(
            "scale={}..{}",
            num(m.scale[0], 2),
            num(m.scale[1], 2)
        ));
    }
    for e in extra {
        if !s.is_empty() {
            s.push(' ');
        }
        s += &e;
    }
    if s.is_empty() {
        s = "static".into();
    }
    s
}

/// `cam Camera 50mm focus=4.34 1920x1080`.
///
/// ```
/// let s = kiln_lang::parse("kiln 1\nscene s\ncam C lens=35\n").unwrap();
/// let a = kiln_oracle::Anim::default();
/// let c = kiln_oracle::CamView::active(&s, &a, &a.pose(&s, 0.0), 0).unwrap();
/// assert_eq!(kiln_oracle::report::camera(&c), "cam C 35mm 1920x1080");
/// ```
pub fn camera(c: &CamView) -> String {
    let mut s = if c.ortho {
        format!("cam {} ortho", c.name)
    } else {
        format!("cam {} {}mm", c.name, num(c.lens as f64, 1))
    };
    if let Some(f) = c.focus {
        s += &format!(" focus={}", num(f as f64, 2));
    }
    s + &format!(" {}x{}", c.res[0], c.res[1])
}
