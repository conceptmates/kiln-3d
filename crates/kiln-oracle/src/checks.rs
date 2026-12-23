//! The checks: support and intersections, framing and occlusion, exposure, animation extents.
use crate::bvh::{tri_tri, Aabb, V3};
use crate::camera::CamView;
use crate::geo::{xform, Anim, Geo, RayOpts};
use kiln_ir::*;

/// Contact tolerance, m: gaps and penetrations within this count as touching.
pub const TOL: f32 = 0.002;

/// What an object rests on.
#[derive(Clone, Debug, PartialEq)]
pub enum Support {
    /// Touching the surfaces below (within [`TOL`]).
    On(Vec<usize>),
    /// Gap (m) above the surface below.
    Floats(usize, f32),
    /// Depth (m) below the top of the surface it sinks into.
    Sunk(usize, f32),
    /// Nothing below.
    Nothing,
    /// Not held from below, but touching (within [`TOL`]) or set into a surface on its side or
    /// above it: hung on a wall or from a ceiling. The side of the object facing it: `+x`, `-x`,
    /// `+y`, `-y` or `+z`.
    Hangs(usize, &'static str),
}

/// Directions [`support`] looks for a wall or ceiling when nothing holds an object from below.
const SIDES: [(V3, &str); 5] = [
    ([1.0, 0.0, 0.0], "+x"),
    ([-1.0, 0.0, 0.0], "-x"),
    ([0.0, 1.0, 0.0], "+y"),
    ([0.0, -1.0, 0.0], "-y"),
    ([0.0, 0.0, 1.0], "+z"),
];

/// The vertices within `band` of the extreme along `d` (at most `max`, evenly spread).
fn side_band(v: &[V3], d: V3, band: f32, max: usize) -> Vec<V3> {
    let dot = |p: &V3| p[0] * d[0] + p[1] * d[1] + p[2] * d[2];
    let top = v.iter().map(dot).fold(f32::MIN, f32::max);
    let mut s: Vec<V3> = v.iter().copied().filter(|p| dot(p) >= top - band).collect();
    s.sort_by(|x, y| {
        x[0].total_cmp(&y[0])
            .then(x[1].total_cmp(&y[1]))
            .then(x[2].total_cmp(&y[2]))
    });
    let step = (s.len() / max).max(1);
    s.into_iter().step_by(step).take(max).collect()
}

/// The surface instance `i` hangs on: the nearest one along +-x, +-y or +z from its outermost
/// vertices on that side (rays start inside it, so a part set into a wall counts), when within
/// [`TOL`]. A side surface counts only when it reaches lower than the object.
fn hung(geo: &Geo, i: usize) -> Option<(usize, &'static str)> {
    let a = &geo.insts[i];
    let verts = a.world_verts(1);
    let size = a.bb.size();
    let opts = RayOpts {
        skip: Some(i),
        opaque_only: false,
        front_only: true,
        seen_only: true,
    };
    let mut best: Option<(f32, usize, &'static str)> = None;
    for (d, side) in SIDES {
        let ext = size[0] * d[0].abs() + size[1] * d[1].abs() + size[2] * d[2].abs();
        let deep = (ext * 0.5).max(TOL * 2.0);
        let band = (ext * 0.02).max(0.001);
        for v in side_band(&verts, d, band, 64) {
            let o = [v[0] - d[0] * deep, v[1] - d[1] * deep, v[2] - d[2] * deep];
            if let Some((j, t)) = geo.ray(o, d, 1e4, opts) {
                // a wall it hangs on reaches lower than it; one it only stands beside (a floor
                // meeting a wall) does not
                if d[2] == 0.0 && geo.insts[j].bb.min[2] >= a.bb.min[2] - TOL {
                    continue;
                }
                let gap = t - deep;
                if best.is_none_or(|b| gap < b.0) {
                    best = Some((gap, j, side));
                }
            }
        }
    }
    best.filter(|b| b.0 <= TOL).map(|b| (b.1, b.2))
}

fn low_band(v: Vec<V3>, z: f32, band: f32, top: bool, max: usize) -> Vec<V3> {
    let mut v: Vec<V3> = v
        .into_iter()
        .filter(|p| {
            if top {
                p[2] >= z - band
            } else {
                p[2] <= z + band
            }
        })
        .collect();
    v.sort_by(|x, y| x[2].total_cmp(&y[2]).then(x[0].total_cmp(&y[0])));
    if top {
        v.reverse();
    }
    let step = (v.len() / max).max(1);
    v.into_iter().step_by(step).take(max).collect()
}

/// Support of instance `i`, from vertical rays: down from its lowest vertices to the up-facing
/// surfaces of other instances, and up from the top vertices of instances below its footprint
/// (legs under a table top) to its down-facing surfaces. The smallest gap wins; negative = sunk.
/// Penetrations deeper than half its height are intersections, not support. When nothing holds
/// it from below (it floats, or nothing is below), a surface it touches on a side or above makes
/// it [`Support::Hangs`] (a frame on a wall, a lamp from a ceiling).
///
/// ```
/// let s = kiln_lang::parse("kiln 1\nscene s\nmesh box cube size=1\nobj Floor mesh=box pos=0,0,-0.5 scale=10,10,1\nobj Wall mesh=box pos=0,2,1.5 scale=10,1,3\nobj Frame mesh=box pos=0,1.45,1.5 scale=0.6,0.1,0.4\nobj Off mesh=box pos=2,1.4,1.5 scale=0.6,0.1,0.4\n").unwrap();
/// let g = kiln_oracle::Geo::build(&s, &kiln_oracle::Anim::default(), &mut kiln_oracle::MeshCache::new("."), 0);
/// assert_eq!(kiln_oracle::support(&g, 2), kiln_oracle::Support::Hangs(1, "+y"));
/// assert!(matches!(kiln_oracle::support(&g, 3), kiln_oracle::Support::Floats(0, _))); // 5 cm off the wall
/// // a floor that meets the wall (nothing below it) does not hang on it
/// let s = kiln_lang::parse("kiln 1\nscene s\nmesh box cube size=1\nobj Floor mesh=box pos=0,0,0.5 scale=4,3,1\nobj Wall mesh=box pos=0,2,1.5 scale=4,1,3\n").unwrap();
/// let g = kiln_oracle::Geo::build(&s, &kiln_oracle::Anim::default(), &mut kiln_oracle::MeshCache::new("."), 0);
/// assert_eq!(kiln_oracle::support(&g, 0), kiln_oracle::Support::Nothing);
/// ```
///
/// ```
/// let s = kiln_lang::parse("kiln 1\nscene s\nmesh box cube size=1\nobj Floor mesh=box pos=0,0,-0.5\nobj A mesh=box pos=0,0,0.7\n").unwrap();
/// let g = kiln_oracle::Geo::build(&s, &kiln_oracle::Anim::default(), &mut kiln_oracle::MeshCache::new("."), 0);
/// match kiln_oracle::support(&g, 1) { kiln_oracle::Support::Floats(0, gap) => assert!((gap - 0.2).abs() < 1e-4), x => panic!("{x:?}") }
/// ```
pub fn support(geo: &Geo, i: usize) -> Support {
    let s = support_below(geo, i);
    if matches!(s, Support::Floats(..) | Support::Nothing) && !geo.insts[i].bb.is_empty() {
        if let Some((j, side)) = hung(geo, i) {
            return Support::Hangs(j, side);
        }
    }
    s
}

fn support_below(geo: &Geo, i: usize) -> Support {
    let a = &geo.insts[i];
    if a.bb.is_empty() {
        return Support::Nothing;
    }
    let h = a.bb.size()[2];
    let deep = (h * 0.5).max(TOL * 2.0);
    let band = (h * 0.02).max(0.001);
    let mut gaps: Vec<(f32, usize)> = vec![];
    // down from A's lowest vertices, starting `deep` above each one: a hit is then never
    // deeper than allowed, and back faces of overlapping objects are passed through
    let down = RayOpts {
        skip: Some(i),
        opaque_only: false,
        front_only: true,
        seen_only: true,
    };
    for v in low_band(a.world_verts(1), a.bb.min[2], band, false, 64) {
        let o = [v[0], v[1], v[2] + deep];
        if let Some((j, t)) = geo.ray(o, [0.0, 0.0, -1.0], 1e4, down) {
            gaps.push((v[2] - (o[2] - t), j));
        }
    }
    // up from the top vertices of instances under A's footprint
    let foot = crate::bvh::Aabb {
        min: [a.bb.min[0], a.bb.min[1], a.bb.min[2] - 1e3],
        max: [a.bb.max[0], a.bb.max[1], a.bb.min[2] + deep],
    };
    let up = RayOpts {
        front_only: true,
        ..Default::default()
    };
    for j in geo.near(&foot) {
        let b = &geo.insts[j];
        if j == i || b.unseen || b.bb.max[2] > a.bb.min[2] + deep {
            continue;
        }
        let bb = (b.bb.size()[2] * 0.02).max(0.001);
        let inside = |p: &V3| {
            p[0] >= a.bb.min[0] && p[0] <= a.bb.max[0] && p[1] >= a.bb.min[1] && p[1] <= a.bb.max[1]
        };
        // only the top of it, where it is over the footprint: a wood has thousands of big trees
        let top = Aabb {
            min: [foot.min[0], foot.min[1], b.bb.max[2] - bb],
            max: [foot.max[0], foot.max[1], b.bb.max[2]],
        };
        let tops: Vec<V3> = b.verts_near(&top).into_iter().filter(inside).collect();
        for v in low_band(tops, b.bb.max[2], bb, true, 64) {
            let o = [v[0], v[1], v[2] - 1e-3];
            if let Some(t) = a.ray(o, [0.0, 0.0, 1.0], 1e4, up) {
                gaps.push((o[2] + t - v[2], j));
            }
        }
    }
    let Some(&(g, j)) = gaps
        .iter()
        .min_by(|x, y| x.0.total_cmp(&y.0).then(x.1.cmp(&y.1)))
    else {
        return Support::Nothing;
    };
    if g.abs() <= TOL {
        let mut on: Vec<usize> = gaps
            .iter()
            .filter(|(x, _)| x.abs() <= TOL)
            .map(|(_, j)| *j)
            .collect();
        on.sort_unstable();
        on.dedup();
        Support::On(on)
    } else if g > 0.0 {
        Support::Floats(j, g)
    } else {
        Support::Sunk(j, -g)
    }
}

/// Instances whose surfaces cross instance `i`'s by more than 0.1 mm, with the depth of their
/// world-bounds overlap (smallest axis, m).
///
/// ```
/// let s = kiln_lang::parse("kiln 1\nscene s\nmesh box cube size=1\nobj A mesh=box\nobj B mesh=box pos=0.9,0,0\nobj C mesh=box pos=1,0,1\n").unwrap();
/// let g = kiln_oracle::Geo::build(&s, &kiln_oracle::Anim::default(), &mut kiln_oracle::MeshCache::new("."), 0);
/// let hits = kiln_oracle::intersections(&g, 0);
/// assert_eq!(hits.len(), 1);
/// assert!((hits[0].1 - 0.1).abs() < 1e-5);
/// ```
pub fn intersections(geo: &Geo, i: usize) -> Vec<(usize, f32)> {
    let a = &geo.insts[i];
    let (mut out, mut near, mut cand) = (vec![], vec![], vec![]);
    for j in geo.near(&a.bb) {
        let b = &geo.insts[j];
        if j == i || b.unseen {
            continue;
        }
        let ov = a.bb.overlap(&b.bb);
        if ov.iter().any(|&x| x <= 1e-4) {
            continue;
        }
        // A's triangles into B's mesh space, tested against B's nearby triangles
        let m = kiln_ir::math::mat4_mul(&b.inv, &a.m);
        // 0.1 mm in B's mesh units
        let bs = {
            let c = |k: usize| {
                (b.m[0][k] * b.m[0][k] + b.m[1][k] * b.m[1][k] + b.m[2][k] * b.m[2][k]).sqrt()
            };
            ((c(0) + c(1) + c(2)) / 3.0).max(1e-9) as f32
        };
        let eps = 1e-4 / bs;
        // only A's triangles near B: a ground has a million of them and thousands of things on it
        near.clear();
        a.mesh.bvh().query(&b.bb.transform(&a.inv), &mut |k| near.push(k));
        let hit = near.iter().any(|&k| {
            let t = a.mesh.tris[k].map(|p| xform(&m, p));
            cand.clear();
            b.mesh.bvh().query(&Aabb::of(&t), &mut |k| cand.push(k));
            cand.iter().any(|&k| tri_tri(&t, &b.mesh.tris[k], eps))
        });
        if hit {
            out.push((j, ov[0].min(ov[1]).min(ov[2])));
        }
    }
    out
}

/// Framing and visibility of one object through a camera.
#[derive(Clone, Debug, PartialEq)]
pub struct Framing {
    /// Projected bounds `[u0, v0, u1, v1]` (0..1 = frame; may extend past it).
    pub rect: [f64; 4],
    /// Some vertices are behind the camera.
    pub behind: bool,
    /// No vertex in front of the camera, or `camera=off`.
    pub hidden: bool,
    /// % of the projected bounds outside the frame, and which edges (`L R T B`).
    pub cut: f64,
    pub edges: String,
    /// Visible silhouette, % of the frame area.
    pub frame_pct: f64,
    /// Visible share of the in-frame silhouette, %.
    pub vis_pct: f64,
    /// Instance hiding most of the occluded part.
    pub occluder: Option<usize>,
    /// Silhouette centre, % of frame (x from left, y from top).
    pub center: [f64; 2],
    /// Camera to bounds centre, m.
    pub dist: f64,
    /// Visible sample points `(u, v)`, for per-object exposure.
    pub samples: Vec<(f64, f64)>,
}

/// Framing of instance `i`: projected vertices give the bounds and cut-off; a sample grid of rays
/// over the in-frame bounds gives the silhouette, the visible share and the occluder.
///
/// ```
/// let s = kiln_lang::parse("kiln 1\nscene s\nrender res=100x100\nmesh box cube size=1\nobj A mesh=box\ncam C lens=50 sensor=36 pos=0,-10,0 rot=90,0,0\n").unwrap();
/// let a = kiln_oracle::Anim::default();
/// let g = kiln_oracle::Geo::build(&s, &a, &mut kiln_oracle::MeshCache::new("."), 0);
/// let c = kiln_oracle::CamView::active(&s, &a, &g.world, 0).unwrap();
/// let f = kiln_oracle::framing(&g, &c, 0);
/// assert!((f.center[0] - 50.0).abs() < 1.0 && f.vis_pct == 100.0 && f.cut == 0.0);
/// // a floor that reaches behind the camera fills the lower half
/// let s = kiln_lang::parse("kiln 1\nscene s\nrender res=100x100\nmesh g plane size=40\nobj Floor mesh=g\ncam C pos=0,-6,1 rot=90,0,0\n").unwrap();
/// let g = kiln_oracle::Geo::build(&s, &a, &mut kiln_oracle::MeshCache::new("."), 0);
/// let c = kiln_oracle::CamView::active(&s, &a, &g.world, 0).unwrap();
/// let f = kiln_oracle::framing(&g, &c, 0);
/// assert!(f.behind && f.cut < 99.95 && (35.0..50.0).contains(&f.frame_pct), "{f:?}");
/// // what clip= cuts away hides nothing
/// let s = kiln_lang::parse("kiln 1\nscene s\nmesh box cube size=1\nobj A mesh=box\nobj Wall mesh=box pos=0,-5,0 scale=4,0.1,4\ncam C pos=0,-10,0 rot=90,0,0 clip=6,100\n").unwrap();
/// let g = kiln_oracle::Geo::build(&s, &a, &mut kiln_oracle::MeshCache::new("."), 0);
/// let c = kiln_oracle::CamView::active(&s, &a, &g.world, 0).unwrap();
/// assert_eq!(kiln_oracle::framing(&g, &c, 0).vis_pct, 100.0);
/// // what the camera does not see hides nothing, holds nothing, and is not in the picture
/// let s = kiln_lang::parse("kiln 1\nscene s\nmesh box cube size=1\nobj A mesh=box\nobj Wall mesh=box pos=0,-5,0 scale=4,0.1,4 camera=off\nobj Under mesh=box pos=0,0,-1.2 camera=off\ncam C pos=0,-10,0 rot=90,0,0\n").unwrap();
/// let g = kiln_oracle::Geo::build(&s, &a, &mut kiln_oracle::MeshCache::new("."), 0);
/// let c = kiln_oracle::CamView::active(&s, &a, &g.world, 0).unwrap();
/// assert_eq!(kiln_oracle::framing(&g, &c, 0).vis_pct, 100.0);
/// assert!(kiln_oracle::framing(&g, &c, 1).hidden && kiln_oracle::support(&g, 0) == kiln_oracle::Support::Nothing);
/// ```
pub fn framing(geo: &Geo, cam: &CamView, i: usize) -> Framing {
    let a = &geo.insts[i];
    let n = a.mesh.verts.len();
    let step = (n / 20_000).max(1);
    let (mut u0, mut v0, mut u1, mut v1) = (f64::MAX, f64::MAX, f64::MIN, f64::MIN);
    let mut behind = false;
    let mut any = false;
    for p in a.world_verts(step) {
        match cam.project(p) {
            Some((u, v, _)) => {
                any = true;
                u0 = u0.min(u);
                v0 = v0.min(v);
                u1 = u1.max(u);
                v1 = v1.max(v);
            }
            None => behind = true,
        }
    }
    let c = a.bb.center();
    let cp = cam.pos();
    let dist =
        (((c[0] - cp[0]).powi(2) + (c[1] - cp[1]).powi(2) + (c[2] - cp[2]).powi(2)) as f64).sqrt();
    let mut f = Framing {
        rect: [u0, v0, u1, v1],
        behind,
        hidden: !any,
        cut: 0.0,
        edges: String::new(),
        frame_pct: 0.0,
        vis_pct: 0.0,
        occluder: None,
        center: [0.0; 2],
        dist,
        samples: vec![],
    };
    f.hidden |= a.unseen;
    if f.hidden {
        return f;
    }
    let area = ((u1 - u0) * (v1 - v0)).max(1e-12);
    let (cu0, cv0, cu1, cv1) = (u0.max(0.0), v0.max(0.0), u1.min(1.0), v1.min(1.0));
    let inside = ((cu1 - cu0).max(0.0) * (cv1 - cv0).max(0.0)).min(area);
    f.cut = (1.0 - inside / area) * 100.0;
    for (e, cond) in [
        ("L", u0 < 0.0),
        ("R", u1 > 1.0),
        ("T", v0 < 0.0),
        ("B", v1 > 1.0),
    ] {
        if cond {
            f.edges.push_str(e);
        }
    }
    f.center = [(u0 + u1) * 50.0, (v0 + v1) * 50.0];
    // a floor that starts behind the camera: its points in front say nothing about where it shows, so look everywhere
    let (cu0, cv0, cu1, cv1) = if behind { (0.0, 0.0, 1.0, 1.0) } else { (cu0, cv0, cu1, cv1) };
    if inside <= 0.0 && !behind {
        return f;
    }
    // sample grid over the in-frame bounds: about one sample per 1/160 of the frame width,
    // 12..32 per side
    let aspect = cam.res[0] as f64 / cam.res[1] as f64;
    let sw = (((cu1 - cu0) * 160.0).round() as usize).clamp(12, 32);
    let sh = (((cv1 - cv0) * 160.0 / aspect).round() as usize).clamp(12, 32);
    let (mut own, mut vis) = (0usize, 0usize);
    let (mut su, mut sv) = (0.0, 0.0);
    let mut occ: std::collections::HashMap<usize, usize> = Default::default();
    for y in 0..sh {
        for x in 0..sw {
            let u = cu0 + (cu1 - cu0) * (x as f64 + 0.5) / sw as f64;
            let v = cv0 + (cv1 - cv0) * (y as f64 + 0.5) / sh as f64;
            let (o, d) = cam.ray_in(u, v);
            let Some(t) = a.ray(o, d, f32::MAX, RayOpts::default()) else {
                continue;
            };
            own += 1;
            su += u;
            sv += v;
            let occ_opts = RayOpts {
                skip: Some(i),
                opaque_only: true,
                front_only: false,
                seen_only: true,
            };
            match geo.ray(o, d, t * (1.0 - 1e-5), occ_opts) {
                Some((j, _)) => *occ.entry(j).or_default() += 1,
                None => {
                    vis += 1;
                    f.samples.push((u, v));
                }
            }
        }
    }
    let cell = (cu1 - cu0) * (cv1 - cv0) / (sw * sh) as f64;
    f.frame_pct = vis as f64 * cell * 100.0;
    if own > 0 {
        f.cut = if behind { f.cut.min(99.9) } else { f.cut };
        f.vis_pct = vis as f64 * 100.0 / own as f64;
        f.center = [su * 100.0 / own as f64, sv * 100.0 / own as f64];
    }
    f.occluder = occ
        .into_iter()
        .max_by_key(|&(j, n)| (n, usize::MAX - j))
        .map(|(j, _)| j);
    f
}

/// A display-referred RGBA8 frame (what the viewer sees).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Image {
    pub w: u32,
    pub h: u32,
    pub rgba: Vec<u8>,
}

/// Luma statistics of a frame (Rec.709 weights on display values, 0..1).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Exposure {
    pub mean: f64,
    pub p5: f64,
    pub p50: f64,
    pub p95: f64,
    /// % of pixels with a channel at 254 or 255.
    pub clip: f64,
    /// % of pixels with luma <= 2/255.
    pub crush: f64,
    pub n: usize,
}

/// Exposure of a whole frame, or of the pixels under `points` (`(u, v)` in 0..1).
///
/// ```
/// let img = kiln_oracle::Image { w: 2, h: 1, rgba: vec![255, 255, 255, 255, 0, 0, 0, 255] };
/// let e = kiln_oracle::exposure(&img, None);
/// assert_eq!((e.clip, e.crush), (50.0, 50.0));
/// assert!((e.mean - 0.5).abs() < 1e-9);
/// ```
pub fn exposure(img: &Image, points: Option<&[(f64, f64)]>) -> Exposure {
    let mut hist = [0usize; 256];
    let (mut sum, mut clip, mut crush, mut n) = (0f64, 0usize, 0usize, 0usize);
    let mut px = |k: usize| {
        let p = &img.rgba[k * 4..k * 4 + 4];
        let y = (0.2126 * p[0] as f64 + 0.7152 * p[1] as f64 + 0.0722 * p[2] as f64) / 255.0;
        hist[(y * 255.0).round().clamp(0.0, 255.0) as usize] += 1;
        sum += y;
        n += 1;
        if p[0] >= 254 || p[1] >= 254 || p[2] >= 254 {
            clip += 1;
        }
        if y <= 2.0 / 255.0 {
            crush += 1;
        }
    };
    let total = (img.w * img.h) as usize;
    match points {
        None => (0..total.min(img.rgba.len() / 4)).for_each(&mut px),
        Some(pts) => {
            for &(u, v) in pts {
                let x = ((u * img.w as f64) as u32).min(img.w.saturating_sub(1));
                let y = ((v * img.h as f64) as u32).min(img.h.saturating_sub(1));
                px((y * img.w + x) as usize);
            }
        }
    }
    let pct = |q: f64| {
        let target = (q * n as f64).ceil().max(1.0) as usize;
        let mut acc = 0;
        for (b, c) in hist.iter().enumerate() {
            acc += c;
            if acc >= target {
                return b as f64 / 255.0;
            }
        }
        1.0
    };
    let d = n.max(1) as f64;
    Exposure {
        mean: sum / d,
        p5: pct(0.05),
        p50: pct(0.5),
        p95: pct(0.95),
        clip: clip as f64 * 100.0 / d,
        crush: crush as f64 * 100.0 / d,
        n,
    }
}

/// A warning when a frame is mostly black, blown out, very dark or flat (one tone), with the %
/// of pixels; `None` for a usable frame. Agent test v4 toon: a 3 m line-art radius inked the
/// whole frame black and the agent only saw it after a 60-frame final.
///
/// ```
/// use kiln_oracle::{exposure, frame_warning, Image};
/// let px = |v: u8, n: usize| Image { w: n as u32, h: 1, rgba: [v, v, v, 255].repeat(n) };
/// let w = frame_warning(&exposure(&px(0, 10), None)).unwrap();
/// assert!(w.starts_with("frame mostly black: 100% of pixels"), "{w}");
/// assert!(frame_warning(&exposure(&px(255, 10), None)).unwrap().starts_with("frame blown out"));
/// assert!(frame_warning(&exposure(&px(128, 10), None)).unwrap().starts_with("frame flat"));
/// let mut ok = px(40, 5);
/// ok.rgba.extend([200, 200, 200, 255].repeat(5));
/// ok.w = 10;
/// assert_eq!(frame_warning(&exposure(&ok, None)), None);
/// ```
pub fn frame_warning(e: &Exposure) -> Option<String> {
    let m = e.mean;
    if e.crush >= 60.0 {
        Some(format!(
            "frame mostly black: {:.0}% of pixels at luma <1% (mean {m:.2})",
            e.crush
        ))
    } else if e.clip >= 40.0 {
        Some(format!("frame blown out: {:.0}% of pixels clip at 255 (mean {m:.2}); lower light power or exposure", e.clip))
    } else if e.p95 < 0.08 {
        Some(format!(
            "frame very dark: 95% of pixels below luma {:.2} (mean {m:.2})",
            e.p95
        ))
    } else if e.p95 - e.p5 < 0.05 {
        Some(format!(
            "frame flat: 90% of pixels within luma {:.2}..{:.2} (one tone)",
            e.p5, e.p95
        ))
    } else {
        None
    }
}

/// What the camera frames: the in-frame objects minus the set (objects filling >= 35% of the
/// frame, over 3x the median object size, or holding up something with under half its
/// footprint: floors, walls, sky, table tops), as one screen rectangle. Objects mostly out of
/// frame (cut >= 30%) only count when nothing else is left.
#[derive(Clone, Debug, PartialEq)]
pub struct Subject {
    pub names: Vec<String>,
    /// Union of their projected bounds `[u0, v0, u1, v1]`, 0..1 = frame (may extend past it).
    pub rect: [f64; 4],
    /// Centre offset from the frame centre, % of the frame (+x right, +y down).
    pub off: [f64; 2],
    /// In-frame part of the rectangle, % of the frame area.
    pub fill: f64,
    /// Frame edges the rectangle crosses (`L R T B`), empty when whole.
    pub cut: String,
    /// Camera pitch, degrees (negative: looking down).
    pub pitch: f64,
    /// Where a level view ray crosses the frame, % from the top (negative: above the frame, no
    /// sky or background shows; NaN for orthographic cameras).
    pub horizon: f64,
}

/// The [`Subject`] of `cam`'s view, `None` when nothing but the set is in frame.
pub fn subject(geo: &Geo, cam: &CamView) -> Option<Subject> {
    let size = |i: usize| {
        let b = &geo.insts[i].bb;
        (0..3)
            .map(|k| (b.max[k] - b.min[k]) as f64)
            .fold(0.0, f64::max)
    };
    let fr: Vec<(usize, Framing)> = (0..geo.insts.len())
        .map(|i| (i, framing(geo, cam, i)))
        .filter(|(_, f)| !f.hidden && f.frame_pct > 0.05)
        .collect();
    let mut sizes: Vec<f64> = fr.iter().map(|(i, _)| size(*i)).collect();
    sizes.sort_by(f64::total_cmp);
    let med = *sizes.get(sizes.len() / 2)?;
    let area = |i: usize| {
        let b = &geo.insts[i].bb;
        ((b.max[0] - b.min[0]) * (b.max[1] - b.min[1])).max(1e-6) as f64
    };
    let below: Vec<(usize, Vec<usize>)> = fr
        .iter()
        .map(|(i, _)| {
            let b = match support(geo, *i) {
                Support::On(v) => v,
                Support::Floats(j, _) | Support::Sunk(j, _) => vec![j],
                _ => vec![],
            };
            (*i, b)
        })
        .collect();
    let mut stage = std::collections::HashSet::new();
    for (i, b) in &below {
        stage.extend(b.iter().copied().filter(|&j| area(j) >= 2.0 * area(*i)));
    }
    // what holds up the stage is stage too (table legs under the top)
    loop {
        let more: Vec<usize> = below
            .iter()
            .filter(|(i, _)| stage.contains(i))
            .flat_map(|(_, b)| b.iter().copied())
            .filter(|j| !stage.contains(j))
            .collect();
        if more.is_empty() {
            break;
        }
        stage.extend(more);
    }
    let set: Vec<&(usize, Framing)> = fr
        .iter()
        .filter(|(i, f)| f.frame_pct < 35.0 && size(*i) <= 3.0 * med && !stage.contains(i))
        .collect();
    let whole: Vec<&(usize, Framing)> = set.iter().copied().filter(|(_, f)| f.cut < 30.0).collect();
    let picked = if whole.is_empty() { set } else { whole };
    let ids: Vec<usize> = picked.iter().map(|(i, _)| *i).collect();
    subject_of(geo, cam, &ids)
}

/// The [`Subject`] made of the instances `ids` (an explicit selection), `None` when none of them
/// is in frame.
pub fn subject_of(geo: &Geo, cam: &CamView, ids: &[usize]) -> Option<Subject> {
    let picked: Vec<(usize, Framing)> = ids
        .iter()
        .map(|&i| (i, framing(geo, cam, i)))
        .filter(|(_, f)| !f.hidden && f.frame_pct > 0.0)
        .collect();
    let first = picked.first()?;
    let mut r = first.1.rect;
    for (_, f) in &picked {
        r = [
            r[0].min(f.rect[0]),
            r[1].min(f.rect[1]),
            r[2].max(f.rect[2]),
            r[3].max(f.rect[3]),
        ];
    }
    let cl = |x: f64| x.clamp(0.0, 1.0);
    let fill = (cl(r[2]) - cl(r[0])) * (cl(r[3]) - cl(r[1])) * 100.0;
    let mut cut = String::new();
    for (c, out) in [
        ('L', r[0] < 0.0),
        ('R', r[2] > 1.0),
        ('T', r[1] < 0.0),
        ('B', r[3] > 1.0),
    ] {
        if out {
            cut.push(c);
        }
    }
    let m = &cam.m;
    let fz = -m[2][2];
    let fl = (m[0][2] * m[0][2] + m[1][2] * m[1][2] + fz * fz)
        .sqrt()
        .max(1e-9);
    let pitch = (fz / fl).asin();
    // where the horizon (a level view ray) crosses the frame, % from the top
    let horizon = if cam.ortho {
        f64::NAN
    } else {
        (0.5 - (-pitch).tan() / (2.0 * cam.half[1].max(1e-9)) + cam.shift[1]) * 100.0
    };
    Some(Subject {
        names: picked
            .iter()
            .map(|(i, _)| geo.insts[*i].name.clone())
            .collect(),
        rect: r,
        off: [
            ((r[0] + r[2]) / 2.0 - 0.5) * 100.0,
            ((r[1] + r[3]) / 2.0 - 0.5) * 100.0,
        ],
        fill,
        cut,
        pitch: pitch.to_degrees(),
        horizon,
    })
}

/// One `subject ...` line plus `!` warnings for extremes: off-centre by over 20% of the frame,
/// under 6% or over 90% filled, cut off, camera pitched over 30 degrees.
///
/// ```
/// let s = kiln_oracle::Subject { names: vec!["Fig".into()], rect: [0.7, 0.2, 0.9, 0.5],
///     off: [30.0, -15.0], fill: 6.0, cut: String::new(), pitch: -38.0, horizon: -20.0 };
/// let t = kiln_oracle::subject_lines(&s);
/// assert!(t.starts_with("subject Fig: c=80,35 off=+30,-15% fill=6% cut=- pitch=-38° horizon=-20%"), "{t}");
/// assert!(t.contains("! horizon above the frame"), "{t}");
/// assert!(t.contains("! subject off-centre"), "{t}");
/// let low = kiln_oracle::subject_lines(&kiln_oracle::Subject { horizon: 6.0, pitch: -14.0, ..s });
/// assert!(low.contains("! horizon 6% from the top: almost all ground"), "{low}");
/// ```
pub fn subject_lines(s: &Subject) -> String {
    let names = match s.names.len() {
        0..=3 => s.names.join(","),
        n => format!("{},{} +{} more", s.names[0], s.names[1], n - 2),
    };
    let c = [
        (s.rect[0] + s.rect[2]) * 50.0,
        (s.rect[1] + s.rect[3]) * 50.0,
    ];
    let mut t = format!(
        "subject {names}: c={:.0},{:.0} off={:+.0},{:+.0}% fill={:.0}% cut={} pitch={:.0}°",
        c[0],
        c[1],
        s.off[0],
        s.off[1],
        s.fill,
        if s.cut.is_empty() { "-" } else { &s.cut },
        s.pitch
    );
    if s.horizon.is_finite() {
        t += &format!(" horizon={:.0}%", s.horizon);
    }
    if s.off[0].abs() > 20.0 || s.off[1].abs() > 20.0 {
        t += &format!(
            "\n! subject off-centre by {:+.0},{:+.0}% of the frame: aim the camera at it",
            s.off[0], s.off[1]
        );
    }
    if s.fill < 6.0 {
        t += &format!(
            "\n! subject small: fills {:.0}% of the frame; move the camera closer or raise lens",
            s.fill
        );
    } else if s.fill > 90.0 {
        t += "\n! subject fills the frame: no room around it; pull the camera back";
    }
    if !s.cut.is_empty() {
        t += &format!("\n! subject cut off at {}", s.cut);
    }
    if s.horizon < 0.0 && s.pitch < -5.0 {
        t += &format!("\n! horizon above the frame ({:.0}%): only ground shows, no sky or background; level the camera (pitch {:.0}°) or lower it", s.horizon, s.pitch);
    } else if s.horizon < 10.0 && s.pitch < -5.0 {
        t += &format!("\n! horizon {:.0}% from the top: almost all ground, little sky or background; level the camera (pitch {:.0}°) or lower it", s.horizon, s.pitch);
    } else if s.pitch < -30.0 {
        t += &format!("\n! camera pitched down {:.0}°: ground fills the frame, little sky; cam rot x 70-85 keeps a horizon", -s.pitch);
    } else if s.pitch > 30.0 {
        t += &format!("\n! camera pitched up {:.0}°", s.pitch);
    }
    t
}

/// Animation extents of one object over the timeline.
#[derive(Clone, Debug, PartialEq)]
pub struct Motion {
    /// Directly animated properties and key range (frames) and max key count; `None` when only
    /// inherited.
    pub keys: Option<(f32, f32, usize, Vec<Prop>)>,
    /// Origin path length (m) over the timeline.
    pub path: f64,
    /// Origin extent over the timeline.
    pub span: Aabb,
    /// Frames where the origin moves (first..last), if it moves.
    pub moving: Option<(i32, i32)>,
    /// Total world rotation over the timeline (degrees, summed frame to frame).
    pub turn: f64,
    /// World XYZ euler range per axis (degrees, unwrapped frame to frame): `[min, max]`.
    pub rot: [[f64; 2]; 3],
    /// Largest-axis world scale range: `[min, max]`.
    pub scale: [f64; 2],
}

/// Motion of object `id` sampled every frame of the timeline (at most 240 samples).
///
/// ```
/// use kiln_ir::*;
/// let mut s = Scene::new("s");
/// let id = s.add_object(Object::new(Id(0), "A"));
/// let mut a = kiln_oracle::Anim::default();
/// a.tracks.insert(id, vec![Track { target: id, prop: Prop::Pos, interp: Interp::Linear, times: vec![0.0, 10.0], values: vec![0.0, 0.0, 0.0, 1.0, 0.0, 0.0] }]);
/// let m = kiln_oracle::motion(&s, &a, id);
/// assert!((m.path - 1.0).abs() < 1e-6 && m.moving == Some((0, 10)));
/// a.tracks.insert(id, vec![Track { target: id, prop: Prop::Rot, interp: Interp::Linear, times: vec![0.0, 10.0], values: vec![0.0, -0.5236, 0.0, 0.0, 0.0698, 0.0] }]);
/// let m = kiln_oracle::motion(&s, &a, id);
/// assert!((m.turn - 34.0).abs() < 0.5 && (m.rot[1][0] + 30.0).abs() < 0.1 && (m.rot[1][1] - 4.0).abs() < 0.1);
/// ```
pub fn motion(s: &Scene, anim: &Anim, id: Id) -> Motion {
    let (a, b) = (s.timeline.start, s.timeline.end.max(s.timeline.start));
    let step = ((b - a) as usize / 240 + 1) as i32;
    let mut prev: Option<V3> = None;
    let mut path = 0f64;
    let mut span = Aabb::EMPTY;
    let mut moving: Option<(i32, i32)> = None;
    let (mut turn, mut prev_q, mut eul) = (0f64, None::<math::Quat>, None::<[f64; 3]>);
    let mut rot = [[f64::MAX, f64::MIN]; 3];
    let mut scale = [f64::MAX, f64::MIN];
    let mut f = a;
    while f <= b {
        let w = anim.pose(s, f as f32);
        if let Some(m) = w.get(&id) {
            let (_, q, sc) = math::mat4_decompose(m);
            let mut e = math::quat_to_euler(q).map(f64::to_degrees);
            if let Some(pe) = eul {
                for i in 0..3 {
                    e[i] = pe[i] + (e[i] - pe[i] + 540.0).rem_euclid(360.0) - 180.0;
                }
            }
            if let Some(pq) = prev_q {
                let d: f64 = (0..4).map(|i| pq[i] * q[i]).sum();
                turn += 2.0 * d.abs().min(1.0).acos().to_degrees();
            }
            (prev_q, eul) = (Some(q), Some(e));
            for i in 0..3 {
                rot[i] = [rot[i][0].min(e[i]), rot[i][1].max(e[i])];
            }
            let s = sc[0].max(sc[1]).max(sc[2]);
            scale = [scale[0].min(s), scale[1].max(s)];
            let p = [m[0][3] as f32, m[1][3] as f32, m[2][3] as f32];
            span.grow(p);
            if let Some(q) = prev {
                let d = (((p[0] - q[0]).powi(2) + (p[1] - q[1]).powi(2) + (p[2] - q[2]).powi(2))
                    as f64)
                    .sqrt();
                if d > 1e-6 {
                    path += d;
                    moving = Some((moving.map_or(f - step, |m| m.0), f));
                }
            }
            prev = Some(p);
        }
        f += step;
    }
    if eul.is_none() {
        (rot, scale) = ([[0.0; 2]; 3], [1.0; 2]);
    }
    Motion {
        keys: anim.keys(id),
        path,
        span,
        moving,
        turn,
        rot,
        scale,
    }
}
