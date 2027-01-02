// SPDX-FileCopyrightText: 2026 Hyperbond Studio Pte. Ltd.
// SPDX-License-Identifier: GPL-2.0-or-later
//! `cam Cam1 like=real.mp4` in an edit: the camera goes to where the real one stood. The scene is drawn, its outlines are laid over
//! those of the film, and the place, the turn and the lens that make them meet become plain numbers and keys ([`kiln_ref::fit`]).
//! What lies elsewhere even then is not the camera's fault: it is told by its name.
use crate::out::ToolError;
use crate::project::Project;
use crate::text::{keyword, kv, quote, tokens, unquote, Stmt};
use kiln_io::seen::{At, Shown};
use kiln_ir::math::{mat4_affine_inverse, mat4_decompose, mat4_mul, quat_to_mat3, Mat4, IDENTITY};
use kiln_ir::{Camera, Id, Kind, ObjKind, Object, Proj, Prop, Scene, SensorFit};
use kiln_lang::keys::{rm_line, Key};
use kiln_oracle::{CamView, RayOpts};
use kiln_ref::fit::{follow, Cam, Fits, Found, Hit, Stage, OVER};
use kiln_ref::way::{keys, mul, spin, Path, V3};
use kiln_ref::Real;
use std::collections::HashSet;
use std::ops::RangeInclusive;
use std::sync::Arc;
use std::time::{Duration, Instant};

const HOW: &str = "cam Cam1 like=real.mp4 shot=2; at=<second> or a..b: the part of the film that the scene shows; hold=lens keeps the lens it has";

/// How long one camera may take, from the first picture on.
const LONG: Duration = Duration::from_secs(if cfg!(debug_assertions) { 240 } else { 40 }); // a test build is several times slower
/// Most of the way in a picture that a camera may be off between two keys.
const LOOSE: f64 = 0.0008;

/// `cam <name> like=<film> [shot=|at=] [hold=lens]` in an edit.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Like {
    pub no: usize,
    pub name: String,
    pub file: String,
    pub at: Option<[f64; 2]>,
    /// Counted from 0.
    pub shot: Option<usize>,
    /// Its lens is known and stays.
    pub held: bool,
}

/// The cameras of an edit that are to be like a film, and its other lines.
pub type Parted = (Vec<Like>, Vec<Stmt>);

/// Takes the cameras that are to be like a film out of an edit; `None` without one. What else their lines say stays there.
///
/// ```
/// use kiln_mcp::{samecam::take, text::statements};
/// let (l, rest) = take(&statements("cam Cam1 pos=0,-6,1.6 like=\"a b.mp4\" shot=2 lens=35 hold=lens; obj A")).unwrap().unwrap();
/// assert!(l[0].name == "Cam1" && l[0].file == "a b.mp4" && l[0].shot == Some(1) && l[0].held);
/// assert_eq!(rest[0].1, "cam Cam1 pos=0,-6,1.6 lens=35");
/// let (l, rest) = take(&statements("cam Cam1 like=real.mp4 at=2..4")).unwrap().unwrap();
/// assert!(l[0].at == Some([2.0, 4.0]) && !l[0].held && rest.is_empty());
/// assert_eq!(take(&statements("cam Cam1 lens=35")).unwrap(), None);
/// assert!(take(&statements("cam like=real.mp4")).is_err() && take(&statements("cam Cam1 like=real.mp4 hold=pos")).is_err());
/// ```
pub fn take(st: &[Stmt]) -> Result<Option<Parted>, ToolError> {
    let of = |l: &str| {
        let t = tokens(l);
        t.first().is_some_and(|w| keyword(&w.text) == "cam") && t.iter().any(|w| kv(&w.text).is_some_and(|k| k.0 == "like"))
    };
    let (mut likes, mut rest) = (vec![], vec![]);
    for (no, l) in st {
        if !l.contains("like") || !of(l) {
            rest.push((*no, l.clone()));
            continue;
        }
        let bad = |m: String| ToolError::new("E_ARG", m, HOW).at(*no, 1);
        let t = tokens(l);
        let Some(name) = t.get(1).filter(|n| kv(&n.text).is_none()) else { return Err(bad("which camera? its name comes first".into())) };
        let mut one = Like { no: *no, name: unquote(&name.text), ..Like::default() };
        let mut left = vec![];
        for w in &t[2..] {
            match kv(&w.text) {
                Some(("like", v)) => one.file = unquote(v),
                Some(("at", v)) => one.at = At::parse(&unquote(v)).map_err(bad)?.0.map(|(a, b)| [a, b]),
                Some(("shot", v)) if v.parse::<usize>().is_ok_and(|n| n > 0) => one.shot = v.parse::<usize>().ok().map(|n| n - 1),
                Some(("hold", "lens")) => one.held = true,
                Some(("hold", v)) => return Err(bad(format!("hold={v}: only the lens can be held"))),
                _ => left.push(w.text.clone()),
            }
        }
        if one.file.is_empty() {
            return Err(bad("like= a real film or photo".into()));
        }
        if !left.is_empty() {
            rest.push((*no, format!("cam {} {}", quote(&one.name), left.join(" "))));
        }
        likes.push(one);
    }
    Ok((!likes.is_empty()).then_some((likes, rest)))
}

/// Which moment of the film each of our frames shows.
#[derive(Clone, Debug, PartialEq)]
struct Span {
    ours: RangeInclusive<i32>,
    /// One of ours, the film's beside it, and how many of the film's go by in one of ours.
    at: (i32, f64),
    step: f64,
}

/// What a film is made of, as far as [`Span`] asks.
struct Reel {
    /// 0: one picture.
    fps: f64,
    /// First frame of each shot, and the one after its last.
    shots: Vec<(usize, usize)>,
}

impl Span {
    /// `cam`: our camera.
    fn of(l: &Like, s: &Scene, cam: Id, reel: &Reel) -> Result<Span, String> {
        let t = &s.timeline;
        let mine: Vec<[i32; 2]> = t.shots.iter().filter(|c| c.camera == Some(cam)).map(|c| [c.start, c.end]).collect();
        let [from, to] = match mine[..] {
            [] => [t.start, t.end.max(t.start)],
            [c] => c,
            _ => return Err(format!("{} films {} shots of the scene: each needs a camera of its own", l.name, mine.len())),
        };
        if reel.fps == 0.0 {
            return Ok(Span { ours: from..=from, at: (from, 0.0), step: 0.0 });
        }
        let step = reel.fps / f64::from(t.fps).max(1.0);
        let (first, end) = (reel.shots.first().map_or(0, |r| r.0), reel.shots.last().map_or(1, |r| r.1));
        // as long as the whole film: then each moment of ours is that moment of the film
        let whole = f64::from(t.end - t.start + 1) * step + 2.0 >= (end - first) as f64;
        let start = (t.start, first as f64);
        let middle = (start.1 + f64::from(from.midpoint(to) - t.start) * step).max(0.0) as usize;
        let ((a, b), at) = match (l.at, l.shot) {
            (Some([x, y]), _) => {
                let a = ((x * reel.fps).round() as usize).clamp(first, end - 1);
                let b = ((y * reel.fps).round() as usize).clamp(a + 1, end);
                let of = |f: i32| start.1 + f64::from(f - t.start) * step;
                ((a, b), if whole && of(from) < b as f64 && of(to) >= a as f64 { start } else { (from, a as f64) })
            }
            (_, Some(n)) => {
                let r = *reel.shots.get(n).ok_or(format!("shot={}: {} has {}", n + 1, l.file, reel.shots.len()))?;
                (r, if whole && (r.0..r.1).contains(&middle) { start } else { (from, r.0 as f64) })
            }
            _ if reel.shots.len() == 1 => ((first, end), if whole { start } else { (from, first as f64) }),
            _ => match reel.shots.iter().find(|r| whole && (r.0..r.1).contains(&middle)) {
                Some(r) => (*r, start),
                None => return Err(format!("{} has {} shots: which of them does {} show? shot=<n>", l.file, reel.shots.len(), l.name)),
            },
        };
        let mut span = Span { ours: from..=from, at, step };
        let there: Vec<i32> = (from..=to).filter(|f| (a..b).contains(&span.real(*f))).collect();
        let (Some(from), Some(to)) = (there.first(), there.last()) else { return Err(format!("{} shows nothing of that part of {}", l.name, l.file)) };
        span.ours = *from..=*to;
        Ok(span)
    }

    fn real(&self, f: i32) -> usize {
        (self.at.1 + f64::from(f - self.at.0) * self.step).round().max(0.0) as usize
    }

    /// Our frame beside this one of the film.
    fn mine(&self, real: usize) -> i32 {
        if self.step == 0.0 {
            return *self.ours.start();
        }
        (self.at.0 + ((real as f64 - self.at.1) / self.step).round() as i32).clamp(*self.ours.start(), *self.ours.end())
    }
}

/// Millimetres of a camera whose picture, `aspect` times as wide as it is high, is twice `half` wide a metre ahead.
fn lens(c: &Camera, aspect: f64, half: f64) -> f64 {
    let sensor = f64::from(if c.fit == SensorFit::Vertical { c.sensor_height } else { c.sensor });
    let half = if kiln_io::conv::fits_width(c.fit, aspect as f32) { half } else { half / aspect };
    sensor / 2.0 / half
}

/// `part`: how much of its width the film's picture covers.
fn seen(v: &CamView, part: f64) -> Cam {
    let axis: [V3; 3] = std::array::from_fn(|k| {
        let a = [0, 1, 2].map(|i| v.m[i][k]);
        let n = a.iter().map(|x| x * x).sum::<f64>().sqrt().max(1e-12);
        a.map(|x| x / n)
    });
    Cam { pos: [0, 1, 2].map(|i| v.m[i][3]), turn: std::array::from_fn(|i| std::array::from_fn(|k| axis[k][i])), half: v.half[0] * part }
}

/// Place and axes of a camera in the world that `up` leads to.
fn own(c: &Cam, up: &Mat4) -> (V3, [V3; 3]) {
    let mut m = IDENTITY;
    for ((row, turn), pos) in m.iter_mut().zip(&c.turn).zip(c.pos) {
        row[..3].copy_from_slice(turn);
        row[3] = pos;
    }
    let (t, q, _) = mat4_decompose(&mat4_mul(up, &m));
    (t, quat_to_mat3(q))
}

/// The camera `id` in these frames, and the way from the world into the one its numbers count in.
fn stands(pr: &mut Project, s: &Scene, id: Id, frames: impl Iterator<Item = i32>) -> Vec<(CamView, Mat4)> {
    let dir = pr.dir.clone();
    let low = crate::geolower::lowered(s, &dir).0.into_owned();
    let anim = pr.anim(&low);
    let mut few = match crate::riglower::led_cameras(&low) {
        Some(s) => s,
        None => {
            // only what it hangs on has to be posed
            let mut on = HashSet::from([id]);
            let mut at = low.object(id).and_then(|o| o.parent);
            while let Some(p) = at.filter(|p| on.insert(*p)) {
                at = low.object(p).and_then(|o| o.parent);
            }
            let mut s = low;
            s.objects.retain(|o| on.contains(&o.id));
            s
        }
    };
    let Some(o) = few.object(id) else { return vec![] };
    let (name, up) = (o.name.clone(), o.parent);
    few.look_through(&name);
    let mut rigs = Default::default();
    frames
        .filter_map(|f| {
            let posed = crate::riglower::lowered(&few, &dir, &anim, f as f32, &mut rigs).0;
            let at = anim.pose(&posed, f as f32);
            let up = up.and_then(|p| at.get(&p)).and_then(mat4_affine_inverse).unwrap_or(IDENTITY);
            Some((CamView::active(&posed, &anim, &at, f)?, up))
        })
        .collect()
}

/// Draws a frame of a scene in this size.
pub type Draw<'a> = &'a mut dyn FnMut(&Arc<Scene>, i32, [u32; 2]) -> Result<Shown, String>;

/// Without an odd last row and column: the renderers take even sizes.
fn even(s: Shown) -> Shown {
    let (w, h) = (s.w & !1, s.h & !1);
    if (w, h) == (s.w, s.h) {
        return s;
    }
    Shown { w, h, px: s.px.chunks(s.w).take(h).flat_map(|r| &r[..w]).copied().collect() }
}

/// The scene and the film, for [`follow`].
struct Set<'a> {
    pr: &'a mut Project,
    s: &'a Scene,
    draw: Draw<'a>,
    film: &'a Real,
    span: Span,
    /// The camera in each frame of the span.
    cams: Vec<Cam>,
    /// The same scene with a camera of its own in the place of ours, and nothing that hides an outline.
    bare: Scene,
    eye: Id,
    size: [u32; 2],
    /// What hangs on the camera.
    hang: HashSet<Id>,
    last: Option<(i32, Cam, Shown)>,
    shown: Option<(i32, Shown)>,
}

impl Stage for Set<'_> {
    fn cam(&self, frame: i32) -> Cam {
        self.cams[((frame - self.span.ours.start()).max(0) as usize).min(self.cams.len() - 1)]
    }

    fn real(&mut self, frame: i32) -> Result<Shown, String> {
        if let Some((_, s)) = self.shown.as_ref().filter(|s| s.0 == frame) {
            return Ok(s.clone());
        }
        let s = even(self.film.frame(self.span.real(frame))?);
        self.shown = Some((frame, s.clone()));
        Ok(s)
    }

    fn draw(&mut self, frame: i32, cam: &Cam) -> Result<Shown, String> {
        if let Some((.., s)) = self.last.as_ref().filter(|l| l.0 == frame && l.1 == *cam) {
            return Ok(s.clone());
        }
        let mut s = self.bare.clone();
        let (_, turn) = own(cam, &IDENTITY);
        let aspect = f64::from(self.size[0]) / f64::from(self.size[1]);
        if let Some(o) = s.object_mut(self.eye) {
            o.xf.pos = cam.pos.map(|x| x as f32);
            o.xf.rot = kiln_ir::math::mat3_to_euler(&turn).map(|x| x as f32);
            if let ObjKind::Camera(c) = &mut o.kind {
                c.lens = lens(c, aspect, cam.half) as f32;
            }
        }
        let shown = (self.draw)(&Arc::new(s), frame, self.size)?;
        self.last = Some((frame, *cam, shown.clone()));
        Ok(shown)
    }

    fn hits(&mut self, frame: i32, o: V3, ways: &[V3]) -> Vec<Option<Hit>> {
        let geo = self.pr.geo(self.s, frame);
        let from = o.map(|x| x as f32);
        let one = |w: &V3| {
            let n = w.iter().map(|x| x * x).sum::<f64>().sqrt();
            let (i, t) = geo.ray(from, w.map(|x| (x / n) as f32), 1e7, RayOpts::SEEN)?;
            Some(Hit { far: f64::from(t) / n, thing: (!self.hang.contains(&geo.insts[i].id)).then_some(i) })
        };
        ways.iter().map(one).collect()
    }

    fn carries(&self) -> bool {
        self.hang.len() > 1
    }
}

/// As short as it is said, `k` places after the point at most.
fn n(x: f64, k: i32) -> String {
    let k = 10f64.powi(k);
    format!("{}", (x * k).round() / k + 0.0)
}

fn list(v: V3, k: i32) -> String {
    v.map(|x| n(x, k)).join(",")
}

/// The fewest of these places between which straight lines stay as near to all of them as `most`.
fn bends(v: &[f64], most: f64) -> Vec<usize> {
    let (mut out, mut todo) = (vec![0, v.len() - 1], vec![(0, v.len() - 1)]);
    while let Some((a, b)) = todo.pop() {
        let off = |i: usize| (v[i] - v[a] - (v[b] - v[a]) * (i - a) as f64 / (b - a) as f64).abs();
        if let Some(i) = (a + 1..b).max_by(|i, k| off(*i).total_cmp(&off(*k))).filter(|i| off(*i) > most) {
            out.push(i);
            todo.extend([(a, i), (i, b)]);
        }
    }
    out.sort_unstable();
    out.dedup();
    out
}

/// The lines that make this camera of `name`: one in each frame from `first` on. `far`: how far its things are, metres.
fn lines(s: &Scene, name: &str, first: i32, cams: &[(Cam, Mat4)], far: f64) -> (Vec<String>, usize) {
    let Some(o) = s.objects.iter().find(|o| o.name == name) else { return (vec![], 0) };
    let ObjKind::Camera(c) = &o.kind else { return (vec![], 0) };
    let (pos, rot) = cams.iter().map(|(c, up)| own(c, up)).unzip();
    let half = cams[0].0.half;
    let most = [far * 2.0 * half * LOOSE, 2.0 * half.atan().to_degrees() * LOOSE];
    let keys = keys(&Path { pos, rot }, most);
    // a hundredth of what may be seen
    let fine = (2.0 - most[0].log10()).ceil().clamp(3.0, 6.0) as i32;
    let own = |p: Prop| s.clips.iter().filter(|c| c.src.is_none()).find_map(|k| k.tracks.iter().find(|t| t.target == o.id && t.prop == p).map(|t| (k, t)));
    let rows = |c: &kiln_ir::Clip, p: Prop| rm_line(&Key::Track(c.name.clone(), format!("{name}.{}", p.key())));
    let mut out: Vec<String> = [Prop::Pos, Prop::Rot, Prop::Quat].into_iter().filter_map(|p| own(p).map(|(c, _)| rows(c, p))).collect();
    // what its moves do is in the way that was measured
    out.extend((!o.moves.is_empty()).then(|| format!("rm move {}", quote(name))));
    let [w, h] = s.render.res.map(f64::from);
    let mm: Vec<f64> = cams.iter().map(|(k, _)| lens(c, w / h, k.half)).collect();
    let (_, at, turn) = keys[0];
    out.push(format!("cam {} pos={} rot={} lens={}", quote(name), list(at, fine), list(turn, 3), n(mm[0], 2)));
    let track = own(Prop::Lens);
    // how many times as long as ours was: if that changes, it zooms in another way than ours
    let by: Vec<f64> = mm.iter().zip(first..).map(|(mm, f)| mm / track.map_or(1.0, |(_, t)| f64::from(kiln_io::extras::sample(t, f as f32)[0]))).collect();
    let zoom = if by.iter().any(|b| (b / by[0]).ln().abs() > LOOSE) { bends(&mm.iter().map(|x| x.ln()).collect::<Vec<_>>(), 2.0 * LOOSE) } else { vec![] };
    if let Some((k, t)) = track {
        out.push(rows(k, Prop::Lens));
        if zoom.is_empty() {
            // a zoom stays one, all of it longer or shorter
            let vals: Vec<String> = t.values.chunks(t.width()).map(|v| v.iter().map(|x| n(f64::from(*x) * by[0], 3)).collect::<Vec<_>>().join("/")).collect();
            let how = format!("{:?}", t.interp).to_lowercase();
            let at = t.times.iter().zip(vals).map(|(t, v)| format!(" {t}:{v}")).collect::<String>();
            out.push(format!("track {} {}.lens {how}{at}", quote(&k.name), quote(name)));
        }
    }
    // keys of a file stay under those of the scene
    let filed = s.clips.iter().any(|c| c.src.is_some());
    if keys.len() > 1 || filed || !zoom.is_empty() {
        let plain = |c: &&kiln_ir::Clip| c.src.is_none();
        let clip = own(Prop::Pos).or(own(Prop::Rot)).or(own(Prop::Quat)).map(|c| c.0).or(s.clips.iter().filter(plain).find(|c| c.name == "keys"));
        if clip.is_none() {
            out.push("clip keys".into());
        }
        let clip = clip.map_or("keys".into(), |c| quote(&c.name));
        for (p, k) in [("pos", fine), ("rot", 3)] {
            let of = |x: &(usize, V3, V3)| list(if p == "pos" { x.1 } else { x.2 }, k);
            if filed || keys.iter().any(|x| of(x) != of(&keys[0])) {
                let at: String = keys.iter().map(|x| format!(" {}:{}", first + x.0 as i32, of(x))).collect();
                out.push(format!("track {clip} {}.{p} linear{at}", quote(name)));
            }
        }
        if !zoom.is_empty() {
            let at: String = zoom.iter().map(|i| format!(" {}:{}", first + *i as i32, n(mm[*i], 3))).collect();
            out.push(format!("track {clip} {}.lens linear{at}", quote(name)));
        }
    }
    (out, keys.len().max(zoom.len()))
}

/// How far two cameras are from each other: metres, degrees, share of the lens.
fn apart(a: &Cam, b: &Cam) -> [f64; 3] {
    let go = [0, 1, 2].map(|k| a.pos[k] - b.pos[k]);
    // the largest of its axes' turns: small angles stay exact
    let turn = (0..3).map(|k| (0..3).map(|i| (a.turn[i][k] - b.turn[i][k]).powi(2)).sum::<f64>().sqrt()).fold(0.0, f64::max);
    [go.iter().map(|x| x * x).sum::<f64>().sqrt(), 2.0 * (turn / 2.0).min(1.0).asin().to_degrees(), (a.half / b.half - 1.0).abs()]
}

/// The lines that bring the camera of `l` to where the real one stood, and what to say. `s`: the scene as the rest of the edit makes it.
pub fn find(l: &Like, pr: &mut Project, s: &Scene, draw: Draw, say: &(dyn Fn(&str) + Sync)) -> Result<(Vec<Stmt>, String), ToolError> {
    let bad = |m: String, how: &str| ToolError::new("E_LIKE", m, how).at(l.no, 1);
    let name = quote(&l.name);
    let Some(id) = s.index().find(Kind::Object, &l.name) else {
        let how = format!("give it a rough place in the same line: cam {name} pos=0,-6,1.6 look=0,0,1 lens=35 like={}; or take the one in the cams.kiln of `kiln ref`", quote(&l.file));
        return Err(bad(format!("there is no camera {}", l.name), &how));
    };
    let Some(ObjKind::Camera(c)) = s.object(id).map(|o| &o.kind) else { return Err(bad(format!("{} is no camera", l.name), HOW)) };
    if c.proj != Proj::Persp || c.shift != [0.0; 2] {
        return Err(bad(format!("{} is no plain camera", l.name), "like= finds place, turn and lens of a camera without ortho, pano, ray and shift"));
    }
    let film = Real::open(&l.file, &pr.dir.clone(), say).map_err(|e| bad(e, HOW))?;
    let scan = &film.scan;
    let reel = Reel { fps: if scan.film { scan.fps } else { 0.0 }, shots: film.shots() };
    let span = Span::of(l, s, id, &reel).map_err(|e| bad(e, HOW))?;
    // the sharp frame that stands for the shot
    let (a, b) = (span.real(*span.ours.start()), span.real(*span.ours.end()));
    let key = scan.parts.iter().map(|p| p.key).filter(|k| (a..=b).contains(k)).min_by_key(|k| k.abs_diff(a.midpoint(b))).unwrap_or(a.midpoint(b));
    let key = span.mine(key);
    let [w, h] = film.size();
    let [ow, oh] = s.render.res.map(f64::from);
    // the film may lie between bars in our picture
    let part = ((w as f64 / h as f64) / (ow / oh)).min(1.0);
    let all = stands(pr, s, id, span.ours.clone());
    if all.len() != span.ours.clone().count() {
        return Err(bad(format!("{} is not found in every frame", l.name), HOW));
    }
    let cams: Vec<Cam> = all.iter().map(|c| seen(&c.0, part)).collect();
    let i = (key - span.ours.start()) as usize;
    if span.ours.clone().count() == 1 && !still_all(pr, s, id) {
        return Err(bad(format!("{} moves, and that is one moment of the film", l.name), "shot=<n> or at=a..b: the part of the film it moves through"));
    }
    // does it stand where its own numbers say? others are written there, and it is looked at again
    let other = |c: &Cam| Cam { pos: [c.pos[0] + 0.3, c.pos[1] + 0.2, c.pos[2] + 0.1], turn: mul(&spin([0.03, -0.05, 0.04]), &c.turn), half: c.half * 1.1 };
    let others: Vec<(Cam, Mat4)> = cams.iter().zip(&all).map(|(c, a)| (other(&Cam { half: c.half / part, ..*c }), a.1)).collect();
    let put = |t: Vec<String>| t.into_iter().map(|t| (l.no, t)).collect::<Vec<Stmt>>();
    let back = pr.tried(&put(lines(s, &l.name, *span.ours.start(), &others, 1.0).0));
    let there = back.and_then(|b| {
        let id = b.index().find(Kind::Object, &l.name)?;
        stands(pr, &b, id, std::iter::once(key)).pop().map(|c| seen(&c.0, part))
    });
    pr.forget_trial();
    if there.is_none_or(|t| {
        let [go, turn, mm] = apart(&t, &other(&cams[i]));
        go > 0.02 || turn > 0.1 || mm > 0.002
    }) {
        let (at, turn) = own(&cams[i], &IDENTITY);
        let turn = kiln_ir::math::mat3_to_euler(&turn).map(f64::to_degrees);
        let how = format!(
            "give the real one a camera of its own, and its shot: cam {} pos={} rot={} lens={} like={}",
            quote(&format!("{}_real", l.name)), list(at, 3), list(turn, 2), n(lens(c, ow / oh, cams[i].half / part), 1), quote(&l.file)
        );
        return Err(bad(format!("a constraint, shot= or code leads {}, not its own numbers", l.name), &how));
    }
    // a camera of its own: nothing leads it
    let mut bare = s.clone();
    let eye = bare.add_object(Object { kind: ObjKind::Camera(Camera { sensor: c.sensor, sensor_height: c.sensor_height, fit: c.fit, clip: c.clip, clip_set: c.clip_set, ..Camera::default() }), ..Object::new(Id(0), "kiln like") });
    bare.objects.iter_mut().filter(|o| o.parent == Some(id)).for_each(|o| o.parent = Some(eye));
    bare.look_through("kiln like");
    (bare.render.shutter, bare.render.shutter_set, bare.render.comp, bare.render.pct) = (0.0, true, vec![], 100);
    let mut hang = HashSet::from([id]);
    loop {
        let more: Vec<Id> = s.objects.iter().filter(|o| !hang.contains(&o.id) && o.parent.is_some_and(|p| hang.contains(&p))).map(|o| o.id).collect();
        if more.is_empty() {
            break;
        }
        hang.extend(more);
    }
    let mut set = Set { pr, s, draw, film: &film, span: span.clone(), cams, bare, eye, size: [w, h].map(|x| x as u32 & !1), hang, last: None, shown: None };
    let shown = set.real(key).map_err(|e| bad(e, HOW))?;
    set.size = [shown.w as u32, shown.h as u32];
    set.bare.render.res = set.size;
    // the first picture loads the scene: that is not its time
    let start = set.cam(key);
    set.draw(key, &start).map_err(|e| bad(format!("no picture of the scene: {e}"), HOW))?;
    let look = format!("inspect what=ref sel=\"{} vs=<your render>\" image=true shows both", l.file);
    let found = follow(&mut set, span.ours.clone(), key, l.held, Instant::now() + LONG, say).map_err(|e| {
        let how = if e == OVER { "this computer is busy or slow: the same line again when it is free".into() } else { format!("is it that part of the film (shot=, at=)? Else put its large things and the camera about where they are first; {look}") };
        bad(format!("{} at {} s: {e}", l.file, n(span.real(key) as f64 / reel.fps.max(1.0), 2)), &how)
    })?;
    // how far things are, in the middle of all of them
    let grid: Vec<V3> = (0..81).map(|i| found.cams[i64::from(key - span.ours.start()) as usize].1.way([(i % 9) as f64 / 9.0 - 0.44, ((i / 9) as f64 / 9.0 - 0.44) * h as f64 / w as f64])).collect();
    let now = found.cams[i].1;
    let mut far: Vec<f64> = set.hits(key, now.pos, &grid).iter().flatten().map(|h| h.far).collect();
    far.sort_by(f64::total_cmp);
    let far = far.get(far.len() / 2).copied().unwrap_or(10.0);
    let mut is: Vec<(Cam, Mat4)> = found.cams.iter().zip(&all).map(|((_, c), a)| (Cam { half: c.half / part, ..*c }, a.1)).collect();
    // the way it goes before and after this part stays as it was
    let (mut first, last, t) = (*span.ours.start(), *span.ours.end(), &s.timeline);
    if !still_all(set.pr, s, id) {
        let mut own = |frames: std::ops::Range<i32>| stands(set.pr, s, id, frames).into_iter().map(|c| (seen(&c.0, 1.0), c.1)).collect::<Vec<_>>();
        let (before, after) = (own(t.start.min(first)..first), own(last + 1..t.end + 1));
        first -= before.len() as i32;
        is = before.into_iter().chain(is).chain(after).collect();
    }
    let [go, turn, mm] = apart(&now, &start);
    let same = found.others.iter().all(|o| o.1 == o.2) && go < 1e-9 && turn < 1e-6 && mm < 1e-9;
    let (new, many) = if same { (vec![], 0) } else { lines(s, &l.name, first, &is, far) };
    let was = |c: &Cam| lens(c_of(s, id), ow / oh, c.half / part);
    let ends = [&found.cams[0].1, &found.cams[found.cams.len() - 1].1].map(was);
    let text = told(l, &found, &Told { moved: [go, turn], lens: [was(&start), was(&now)], ends, many, lines: &new, key, off: things(&mut set, &found, key), fps: f64::from(s.timeline.fps) });
    Ok((put(new), text))
}

fn c_of(s: &Scene, id: Id) -> &Camera {
    match s.object(id).map(|o| &o.kind) {
        Some(ObjKind::Camera(c)) => c,
        _ => unreachable!("looked at before"),
    }
}

/// Does the camera stand still as long as the scene lasts?
fn still_all(pr: &mut Project, s: &Scene, id: Id) -> bool {
    let t = &s.timeline;
    let all = stands(pr, s, id, (t.start..=t.end.max(t.start)).step_by(5));
    all.windows(2).all(|v| v[0].0.m == v[1].0.m && v[0].0.half == v[1].0.half)
}

/// What the reply is made of besides [`Found`].
struct Told<'a> {
    /// Metres and degrees.
    moved: [f64; 2],
    /// Millimetres before and now, and now at the first and the last frame.
    lens: [f64; 2],
    ends: [f64; 2],
    /// Keys of its way; 0: nothing had to be changed.
    many: usize,
    lines: &'a [String],
    key: i32,
    off: Vec<String>,
    fps: f64,
}

/// What still lies elsewhere, and the line that brings each there.
fn things(set: &mut Set, found: &Found, key: i32) -> Vec<String> {
    let geo = set.pr.geo(set.s, key);
    let one = |o: &kiln_ref::fit::Off| {
        let i = &geo.insts[o.thing];
        let far = |x: f64, a: &str, b: &str| (x.abs() >= 0.003).then(|| format!("{} % too far {}", n(100.0 * x.abs(), 1), if x > 0.0 { a } else { b }));
        let mut t: Vec<String> = [far(o.by[0], "right", "left"), far(o.by[1], "down", "up")].into_iter().flatten().collect();
        if (o.large - 1.0).abs() >= 0.03 {
            t.push(format!("{:.0} % too {}", 100.0 * (o.large - 1.0).abs(), if o.large > 1.0 { "large or near" } else { "small or far" }));
        }
        let mut t = format!(" {}: {}", i.name, t.join(", "));
        // its numbers count in the world of what it hangs on
        if let Some(own) = set.s.object(i.id).filter(|x| x.name == i.name && x.parent_bone.is_none() && x.phys.is_none()) {
            let up = own.parent.and_then(|p| geo.world.get(&p)).and_then(mat4_affine_inverse).unwrap_or(IDENTITY);
            let go: V3 = std::array::from_fn(|r| (0..3).map(|k| up[r][k] * o.go[k]).sum());
            t += &format!("; obj {} pos+={}", quote(&i.name), list(go, 3));
        } else {
            t += &format!("; it belongs {} m from there", list(o.go, 2));
        }
        t
    };
    found.off.iter().take(4).map(one).collect()
}

/// The reply.
fn told(l: &Like, f: &Found, t: &Told) -> String {
    let per = |x: f32| format!("{:.0} %", 100.0 * x);
    let wide = |x: f32| format!("{} %", n(100.0 * f64::from(x), 2));
    let is = |a: &Fits| format!("{} of the film's outlines meet, the rest is {} of the width off", per(a.meet), wide(a.miss));
    let mut out = match t.many {
        0 => format!("\ncam {} stands right already like {}: {}", l.name, l.file, is(&f.now)),
        _ => format!("\ncam {} like {}: {} (before: {}, {})", l.name, l.file, is(&f.now), per(f.was.meet), wide(f.was.miss)),
    };
    if t.many > 0 {
        let [deg, m, mm] = f.sure;
        let (lens, to) = if l.held { (format!("held at {} mm", n(t.lens[1], 1)), String::new()) } else { (format!("{} to {} mm", n(t.lens[0], 1), n(t.lens[1], 1)), format!(", {} mm", n(mm * t.lens[1], 2))) };
        let went = if f.held { "stays where it stood".into() } else { format!("went {} m", n(t.moved[0], 2)) };
        out += &format!("\n{went}, turned {} degrees, lens {lens}; sure to {} m, {} degrees{to}", n(t.moved[1], 2), n(m, 3), n(deg, 2));
        if !l.held && mm > 0.1 {
            out += "\n! all that is seen lies about equally far: a longer lens from further off looks the same. If you know the lens: lens=<mm> hold=lens in the same line";
        }
    }
    if !f.others.is_empty() {
        let low = f.others.iter().min_by(|a, b| a.2.meet.total_cmp(&b.2.meet)).filter(|o| o.2.meet < f.now.meet - 0.1);
        let low = low.map_or(String::new(), |o| format!("; least at frame {}: {}", o.0, per(o.2.meet)));
        let was = if t.lines.iter().any(|l| l.starts_with("rm move ")) { " in place of its move lines" } else { "" };
        let way = if t.many > 1 { format!(", its way in {} keys{was}", t.many) } else if t.many == 1 { format!(", it stands still{was}") } else { String::new() };
        let zoom = if (t.ends[1] / t.ends[0]).ln().abs() > 0.01 { format!("; it zooms from {} to {} mm", n(t.ends[0], 1), n(t.ends[1], 1)) } else { String::new() };
        out += &format!("\n{} moments looked at{way}{zoom}{low}", f.others.len() + 1);
    }
    if !f.lost.is_empty() {
        out += &format!("\n! too little in common at frame {}", f.lost.iter().map(i32::to_string).collect::<Vec<_>>().join(", "));
    }
    if f.late {
        out += "\n! the time was over before every moment was looked at: a part of it alone is followed more closely, at=<from>..<to>, then the next one";
    }
    if f.now.meet < 0.5 {
        out += "\n! less than half meets: build the large things first, then the same line again (`undo` takes this back)";
    }
    if t.many > 0 {
        let short = |l: &String| if l.len() > 240 { format!("{} ..", l[..l.floor_char_boundary(200)].rsplit_once(' ').map_or(l.as_str(), |x| x.0)) } else { l.clone() };
        out += &format!("\n{}", t.lines.iter().filter(|l| !l.starts_with("rm ")).map(short).collect::<Vec<_>>().join("\n"));
    }
    if !t.off.is_empty() {
        out += &format!("\nwhat is still elsewhere at frame {} ({} s) is the scene, not the camera:\n{}", t.key, n(f64::from(t.key) / t.fps, 2), t.off.join("\n"));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_way_is_told_by_its_bends() {
        let v: Vec<f64> = (0..24).map(|i| (f64::from(i) - 6.0).clamp(0.0, 12.0) * 0.03 + 3.4).collect();
        assert_eq!(bends(&v, 0.002), [0, 6, 18, 23]);
        assert_eq!((bends(&[1.0], 0.1), bends(&[1.0, 1.0, 1.0], 0.1)), (vec![0], vec![0, 2]));
    }

    fn like(t: &str) -> Like {
        take(&crate::text::statements(t)).unwrap().unwrap().0.remove(0)
    }

    #[test]
    fn each_of_our_frames_has_its_moment_of_the_film() {
        let s = |t: &str| kiln_lang::parse(&format!("kiln 1\nscene s\n{t}\ncam A\ncam B\n")).unwrap();
        let of = |t: &str, say: &str, fps: f64, shots: &[(usize, usize)]| {
            let s = s(t);
            let id = s.index().find(Kind::Object, "B").unwrap();
            Span::of(&like(&format!("cam B like=a.mp4 {say}")), &s, id, &Reel { fps, shots: shots.to_vec() })
        };
        let two = [(0, 50), (50, 120)];
        let film = "timeline fps=24 frames=0..119\nshot a frames=0..49 cam=A\nshot b frames=50..119 cam=B";
        // as long as the film: the same moments, with and without the shot's number
        for say in ["", "shot=2"] {
            let p = of(film, say, 24.0, &two).unwrap();
            assert_eq!((p.ours.clone(), p.real(50), p.real(119), p.mine(80)), (50..=119, 50, 119, 80));
        }
        // one moment of it is ours of the same time, and a stretch too
        let p = of(film, "at=3", 24.0, &two).unwrap();
        assert_eq!((p.ours.clone(), p.real(72)), (72..=72, 72));
        assert_eq!(of(film, "at=3..4", 24.0, &two).unwrap().ours, 72..=95);
        // where another camera is on, it is the moment that is said
        let p = of(film, "at=1", 24.0, &two).unwrap();
        assert_eq!((p.ours.clone(), p.real(50)), (50..=50, 24));
        // a cut of ours that is a little early
        let early = film.replace("49", "46").replace("frames=50", "frames=47");
        assert_eq!(of(&early, "", 24.0, &two).unwrap().ours, 50..=119);
        // one shot alone begins with it; its frames may be others
        let one = "timeline fps=12 frames=1..40";
        let p = of(one, "shot=2", 24.0, &two).unwrap();
        assert_eq!((p.ours.clone(), p.real(1), p.real(11), p.mine(72)), (1..=35, 50, 70, 12));
        let p = of(one, "at=1..2", 24.0, &two).unwrap();
        assert_eq!((p.ours.clone(), p.real(1)), (1..=12, 24));
        assert_eq!(of(one, "at=2.5", 24.0, &two).unwrap().ours, 1..=1);
        assert!(of(one, "", 24.0, &two).unwrap_err().contains("which of them"));
        assert!(of(one, "shot=3", 24.0, &two).unwrap_err().contains("shot=3: a.mp4 has 2"));
        // a photo
        let p = of(one, "", 0.0, &[(0, 1)]).unwrap();
        assert_eq!((p.ours.clone(), p.real(1), p.mine(0)), (1..=1, 0, 1));
        let twice = "timeline fps=24 frames=0..119\nshot a frames=0..49 cam=B\nshot b frames=60..119 cam=B";
        assert!(of(twice, "", 24.0, &two).unwrap_err().contains("films 2 shots"));
    }
}
