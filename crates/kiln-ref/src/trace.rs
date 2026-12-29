// SPDX-FileCopyrightText: 2026 Hyperbond Studio Pte. Ltd.
// SPDX-License-Identifier: GPL-2.0-or-later
//! `kiln ref <film> trace`: a drawn film (anime, a cartoon, a logo) as a scene. Every new picture is taken apart into its areas, each with
//! its own outline, its colours and how far away each of its points is, before a camera with the film's lens.
mod areas;
mod behind;
mod glb;
mod paint;
mod shape;

use crate::eye::{self, Eye, Raw};
use crate::frames::{Film, Labs, Want};
use crate::scan::Scan;
use crate::sheet::{self, Page};
use crate::tell::Shot;
use crate::{known, told, Answer, Ask, Fact, State};
use areas::{apart, each, Areas, Pic, C3};
use glb::Body;
use kiln_depth::{Nets, Rgb, Sight};
use kiln_io::seen::Shown;
use rayon::prelude::*;
use std::fmt::Write as _;
use std::ops::Range;
use std::path::Path;
use std::time::Instant;

/// Longer side of the pictures that are taken apart.
const SIDE: usize = 1920;
/// Drawings at most, and how many at the same time.
const MOST: usize = 400;
const ABREAST: usize = 6;
/// The depth network is asked again when this part of the picture is another one.
const MOVED: f32 = 0.02;
/// What an area shows for each pixel of its border to stay by itself, squares of Lab, and how many there may be.
const KEEP: f64 = 100.0;
const AREAS: usize = 6000;

/// One drawing and the frames that show it.
struct Drawing {
    shot: usize,
    frames: Range<usize>,
    body: Body,
    areas: usize,
    /// What it looks like, how far off it is and which part looks the same.
    ours: Shown,
    real: Shown,
    off: f32,
    same: f32,
}

/// Means of 4 x 4 pixels.
fn small(s: &Shown) -> Vec<C3> {
    each(s.w / 4, s.h / 4, |x, y| {
        let mut c = [0.0; 3];
        for v in 4 * y..4 * y + 4 {
            for p in &s.px[v * s.w + 4 * x..][..4] {
                (0..3).for_each(|k| c[k] += f32::from(p[k]) / 16.0);
            }
        }
        c
    })
}

/// Whether two pictures are two drawings. What packing a film does to one that is held changes 3 of 10000 places by 14 steps of 255 and
/// none by 20; the least that moved changed 94.
fn other(a: &[C3], b: &[C3]) -> bool {
    let more = |than: f32| a.iter().zip(b).filter(|(a, b)| apart(**a, **b) > than * than).count();
    more(14.0) * 2000 > a.len() || more(20.0) * 10000 > a.len()
}

/// A strip narrower than this many pixels is an outline, and so far from it stands what it goes round, in points of [`Near`].
const THIN: usize = 8;
const ROUND: usize = 3;
/// So many times nearer than what is behind it is a thing that stands before it.
const BEFORE: f32 = 1.1;

/// How near everything in a picture is: one divided by the metres, for every [`shape::COARSE`] of its pixels.
struct Near {
    all: Vec<f32>,
    /// The same, but where one thing stands before another the distance of the front one.
    front: Vec<f32>,
    /// Which areas are outlines: they belong to what they go round, not to the sky behind it.
    thin: Vec<bool>,
}

impl Near {
    fn of(all: Vec<f32>, a: &Areas, p: &Pic) -> Near {
        let [w, h] = [p.w, p.h].map(|n| n.div_ceil(shape::COARSE));
        let front = each(w, h, |x, y| {
            let (mut lo, mut hi) = (f32::MAX, 0.0f32);
            for v in y.saturating_sub(ROUND)..(y + ROUND + 1).min(h) {
                for q in &all[v * w..][x.saturating_sub(ROUND)..(x + ROUND + 1).min(w)] {
                    (lo, hi) = (lo.min(*q), hi.max(*q));
                }
            }
            if hi > BEFORE * lo { hi } else { all[y * w + x] }
        });
        // an area and the pixels of its border: a strip has two of them for its width
        let mut size = vec![[0usize; 2]; a.n];
        for (i, k) in a.of.iter().enumerate() {
            let (x, y) = (i % p.w, i / p.w);
            let edge = x + 1 < p.w && a.of[i + 1] != *k || x > 0 && a.of[i - 1] != *k || y + 1 < p.h && a.of[i + p.w] != *k || y > 0 && a.of[i - p.w] != *k;
            let s = &mut size[*k as usize];
            *s = [s[0] + 1, s[1] + usize::from(edge)];
        }
        Near { all, front, thin: size.iter().map(|s| 2 * s[0] < THIN * s[1]).collect() }
    }

    /// What counts for this area.
    fn area(&self, k: u32) -> &[f32] {
        if self.thin[k as usize] { &self.front } else { &self.all }
    }
}

/// [`Near::all`] as an eye sees it; without one 3 m.
fn nearness(p: &Pic, eye: Option<&Eye>) -> Vec<f32> {
    let [w, h] = [p.w, p.h].map(|n| n.div_ceil(shape::COARSE));
    let Some(e) = eye else { return vec![1.0 / 3.0; w * h] };
    let d = &e.deep;
    let far = d.z.iter().copied().filter(|z| z.is_finite()).fold(0.0, f32::max);
    let sky = if far > 0.0 { 1.5 * far } else { 1.0 };
    let one = |x: usize, y: usize| Some(d.z[y * d.w + x]).filter(|z| z.is_finite()).unwrap_or(sky).recip();
    let at = |i: usize, n: usize, m: usize| {
        let v = ((i as f32 + 0.5) * m as f32 / n as f32 - 0.5).clamp(0.0, (m - 1) as f32);
        (v as usize, (v as usize + 1).min(m - 1), v.fract())
    };
    each(w, h, |x, y| {
        let ((x0, x1, fx), (y0, y1, fy)) = (at(x, w, d.w), at(y, h, d.h));
        let q = (one(x0, y0) * (1.0 - fx) + one(x1, y0) * fx) * (1.0 - fy) + (one(x0, y1) * (1.0 - fx) + one(x1, y1) * fx) * fy;
        (q / e.metres).min(20.0)
    })
}

/// Lowest first: what is far, and of what is about as far the larger area.
fn placed(a: &Areas, p: &Pic, near: &Near) -> Vec<u32> {
    let mut size = vec![0usize; a.n];
    let mut all: Vec<Vec<f32>> = vec![vec![]; a.n];
    for (i, area) in a.of.iter().enumerate() {
        let (k, x, y) = (*area as usize, i % p.w, i / p.w);
        if size[k] == 0 || x % 3 == 0 && y % 3 == 0 {
            all[k].push(near.area(*area)[y / shape::COARSE * p.w.div_ceil(shape::COARSE) + x / shape::COARSE]);
        }
        size[k] += 1;
    }
    // 3 % nearer counts as much as a third of the size
    let high: Vec<f32> = all.into_iter().zip(&size).map(|(v, n)| (*n as f32).ln() - eye::middle(v).unwrap_or(1.0).ln() / 0.027).collect();
    let mut order: Vec<u32> = (0..a.n as u32).collect();
    order.sort_by(|a, b| high[*b as usize].total_cmp(&high[*a as usize]).then(a.cmp(b)));
    order
}

/// What the depth network says of one drawing, in the metres of the picture `key` of the same part of the shot: its own numbers are only
/// good as proportions.
fn deep(nets: &Nets, key: &Eye, sight: &Sight, p: &Shown, mm: f32) -> Result<Eye, String> {
    let depth = nets.depth(Rgb { w: p.w, h: p.h, px: &p.px })?;
    let mut e = Eye::of(&Raw { depth, sight: sight.clone() }, p, mm)?;
    let same = key.deep.z.iter().zip(&e.deep.z).map(|(a, b)| a * key.metres / b).filter(|k| k.is_finite()).collect();
    e.metres = eye::middle(same).unwrap_or(key.metres);
    Ok(e)
}

/// Takes one drawing apart. `all`: the frames that show it, the best first; `lens`: pixels.
fn drawn(all: &[Shown], eye: Option<&Eye>, lens: f64, labs: &Labs) -> (Body, usize, Shown, f32, f32) {
    let p = Pic::of(all);
    let a = Areas::of(&p, labs, KEEP, AREAS);
    let near = Near::of(nearness(&p, eye), &a, &p);
    let order = placed(&a, &p, &near);
    let (pieces, canvas) = shape::draw(&p, &a, &order, &near, labs);
    let mut b = Body::default();
    for q in &pieces {
        let (b, first) = b.room(q.at.len());
        b.at.extend(q.at.iter().zip(&q.near).map(|(p2, q)| {
            let d = 1.0 / f64::from(*q);
            [(p2[0] - p.w as f64 / 2.0) * d / lens, d, (p.h as f64 / 2.0 - p2[1]) * d / lens].map(|x| x as f32)
        }));
        b.color.extend(q.color.iter().map(|c| {
            let l = c.map(|x| (x * 65535.0).round() as u16);
            [l[0], l[1], l[2], u16::MAX]
        }));
        b.tri.extend(q.tri.iter().map(|t| [first + t[0], first + t[2], first + t[1]]));
    }
    let e = shape::EDGE;
    let light = |x: usize, y: usize| canvas.color[(y + e) * (p.w + 2 * e) + x + e];
    let ours = Shown { w: p.w, h: p.h, px: each(p.w, p.h, |x, y| light(x, y).map(|l| shape::shown(l).round() as u8)) };
    let off: Vec<f32> = each(p.w, p.h, |x, y| apart(labs.of(ours.px[y * p.w + x]), labs.at(p.seen[y * p.w + x])).sqrt());
    let n = off.len() as f32;
    let same = off.iter().filter(|x| **x < 5.0).count() as f32 / n;
    (b, a.n, ours, off.iter().sum::<f32>() / n, same)
}

/// The answer to `trace`. Whether the networks were asked: then the scan is worth keeping.
pub fn run(a: &Ask, film: &Path, scan: &mut Scan, state: &State, name: &str, say: &(dyn Fn(&str) + Sync)) -> Result<(Answer, bool), String> {
    let begin = Instant::now();
    let shots = scan.shots();
    if let Some(n) = a.shot.filter(|n| *n >= shots.len()) {
        return Err(format!("shot={}: the film has {} shots", n + 1, shots.len()));
    }
    let keys = scan.keys(film, 0..scan.parts.len())?;
    let nets = (!a.flat).then(|| eye::nets(say)).transpose()?;
    let blind = nets.is_some() && scan.parts.iter().any(|p| p.raw.is_none());
    if let Some(nets) = nets.as_ref().filter(|_| blind) {
        scan.ask(nets, &keys, say)?;
    }
    let scan = &*scan;
    let facts: Vec<Fact> = told(state).iter().filter_map(|f| Fact::parse(f).ok()).collect();
    let stretch = a.at.map(|t| t.map(|t| (t * scan.fps).round() as usize)).map(|[a, b]| a..b.max(a + 1));
    let labs = Labs::default();
    let [w, h] = scan.size(SIDE);
    let mut all: Vec<Drawing> = vec![];
    let mut cams = vec![];
    for (n, r) in shots.iter().enumerate().filter(|(n, _)| a.shot.is_none_or(|s| s == *n)) {
        let (from, to) = (scan.parts[r.start].a, scan.parts[r.end - 1].b);
        let run = stretch.as_ref().map_or(from..to, |s| s.start.max(from)..s.end.min(to));
        if run.is_empty() {
            continue;
        }
        let shot = Shot::of(scan, r.clone(), &keys[r.clone()], known(&facts, n)).ok();
        let mm = shot.as_ref().map_or(35.0, |s| f64::from(s.lens));
        let lens = mm * w.max(h) as f64 / 36.0;
        cams.push((n, mm, run.clone()));
        let mut last: Option<(usize, Vec<C3>, Eye)> = None;
        let mut eye = |f: usize, p: &Shown| -> Result<Option<Eye>, String> {
            let k = (0..r.len()).rev().find(|k| scan.parts[r.start + k].a <= f).unwrap_or(0);
            let (Some(nets), Some(s), Some(raw)) = (&nets, &shot, &scan.parts[r.start + k].raw) else { return Ok(None) };
            let now = small(p);
            let moved = |old: &[C3]| old.iter().zip(&now).filter(|(a, b)| apart(**a, **b) > 14.0 * 14.0).count() as f32 / now.len() as f32;
            if last.as_ref().is_none_or(|l| l.0 != k || moved(&l.1) > MOVED) {
                last = Some((k, now, deep(nets, &s.eyes[k], &raw.sight, p, s.lens)?));
            }
            Ok(last.as_ref().map(|l| l.2.clone()))
        };
        // one moment is seen best with the frames around it
        let (first, last) = if run.len() == 1 { (run.start.saturating_sub(2).max(from), (run.end + 2).min(to)) } else { (run.start, run.end) };
        let mut reel = scan.film.then(|| Film::open(film, &Want { fps: scan.fps, first, count: last - first, keep: scan.keep, size: [w, h] })).transpose()?;
        let mut one = (!scan.film).then(|| scan.frame(film, 0, SIDE)).transpose()?;
        let mut open: Option<(usize, Vec<C3>, Vec<Shown>)> = None;
        let mut frame = first;
        let mut wait: Vec<(Range<usize>, Vec<Shown>)> = vec![];
        let mut ready: Vec<(Range<usize>, Vec<Shown>, Option<Eye>)> = vec![];
        loop {
            let s = reel.as_mut().map_or_else(|| one.take(), |f| f.next(1).pop());
            let done = s.is_none();
            let new = s.as_ref().map(small);
            if let Some((_, _, shows)) = open.as_mut().filter(|o| new.as_ref().is_some_and(|n| !other(&o.1, n))) {
                if shows.len() < 5 {
                    shows.extend(s);
                }
            } else {
                if let Some((f, _, shows)) = open.take() {
                    // only what was asked for
                    if f < run.end && frame > run.start {
                        wait.push((f.max(run.start)..frame.min(run.end), shows));
                    }
                }
                open = s.zip(new).map(|(s, n)| (frame, n, vec![s]));
            }
            while wait.len() >= ABREAST || done && !(wait.is_empty() && ready.is_empty()) {
                // while some are taken apart the network looks at the next ones
                let (now, next) = (std::mem::take(&mut ready), std::mem::take(&mut wait));
                let (got, eyes) = rayon::join(
                    || now.into_par_iter().map(|(frames, shows, eye)| {
                        let (body, areas, ours, off, same) = drawn(&shows, eye.as_ref(), lens, &labs);
                        Drawing { shot: n, frames, body, areas, ours, real: shows.into_iter().next().unwrap_or(Shown { w: 0, h: 0, px: vec![] }), off, same }
                    }).collect::<Vec<_>>(),
                    || next.iter().map(|(frames, shows)| eye(frames.start, &shows[0])).collect::<Result<Vec<_>, _>>(),
                );
                ready = next.into_iter().zip(eyes?).map(|((frames, shows), eye)| (frames, shows, eye)).collect();
                all.extend(got);
                if let Some(d) = all.last() {
                    say(&format!("{} drawings, up to {:.2} s", all.len(), d.frames.end as f64 / scan.fps));
                }
                if all.len() > MOST {
                    return Err(format!("this has more than {MOST} drawings: one shot at a time, shot=<n> trace, or a stretch, at=<second>..<second> trace"));
                }
            }
            if done {
                break;
            }
            frame += 1;
        }
    }
    if all.is_empty() {
        return Err("there is no picture at that moment".into());
    }
    for (i, d) in all.iter_mut().enumerate() {
        d.body.name = format!("D{}", i + 1);
    }
    let bodies: Vec<Body> = all.iter_mut().map(|d| std::mem::take(&mut d.body)).collect();
    let file = glb::glb(&bodies);
    // a scene that somebody builds in stays, and so does what it draws from
    let to = (1..).map(|k| if k == 1 { "drawn".to_string() } else { format!("drawn{k}") }).find(|n| !state.built(&format!("{n}.kiln"))).unwrap_or_default();
    state.write(&format!("{to}.glb"), &file)?;
    let ([rw, rh], end) = (scan.size(usize::MAX), all.last().map_or(1, |d| d.frames.end));
    let mut t = format!(
        "kiln 1\n# {}, drawn after its pictures by `kiln ref trace`: every new picture is an object D<n>, a relief of its coloured areas\n\
         scene drawn\ntimeline fps={} frames={}..{}\nrender mode=fast res={rw}x{rh} samples=16 view=Standard exposure=0\nworld color=0,0,0 strength=0\nmat Drawn base=1,1,1 vcol=true unlit=true\n",
        a.file,
        (scan.fps * 1000.0).round() / 1000.0,
        all[0].frames.start,
        end - 1
    );
    for b in &bodies {
        let _ = writeln!(t, "mesh {0} from \"{to}.glb#{0}\" mat=Drawn\nobj {0} mesh={0}", b.name);
    }
    for (n, mm, run) in &cams {
        let _ = writeln!(t, "cam Shot{0} lens={mm:.1} sensor=36 rot=90,0,0\nshot s{0} frames={1}..{2} cam=Shot{0}", n + 1, run.start, run.end - 1);
    }
    if all.len() > 1 {
        t += "clip go\n";
        for (d, b) in all.iter().zip(&bodies) {
            let _ = write!(t, "track go {}.vis step", b.name);
            if d.frames.start > all[0].frames.start {
                let _ = write!(t, " {}:0", all[0].frames.start);
            }
            let _ = writeln!(t, " {}:1 {}:0", d.frames.start, d.frames.end);
        }
    }
    state.scene(&format!("{to}.kiln"), t.as_bytes())?;
    let mut rows: Vec<(String, Vec<Page>)> = vec![];
    for d in crate::spread(0, all.len(), 4).into_iter().map(|i| &all[i]) {
        let title = format!("SHOT {} AT {:.2} S: REAL | DRAWN, {:.1} OFF, {:.0}% THE SAME", d.shot + 1, d.frames.start as f64 / scan.fps, d.off, d.same * 100.0);
        rows.push((title, vec![sheet::picture(&d.real, 760, 760 * h / w), sheet::picture(&d.ours, 760, 760 * h / w)]));
    }
    let pages = sheet::pages(&rows);
    let mut first = vec![];
    for (i, p) in pages.iter().enumerate() {
        let b = p.jpeg(88)?;
        state.write(&if i == 0 { format!("{to}.jpg") } else { format!("{to}_{}.jpg", i + 1) }, &b)?;
        if i == 0 {
            first = b;
        }
    }
    let n = all.len() as f32;
    let (off, same) = (all.iter().map(|d| d.off).sum::<f32>() / n, all.iter().map(|d| d.same).sum::<f32>() / n);
    let parts = || bodies.iter().flat_map(|b| &b.parts);
    let many: usize = parts().map(|p| p.tri.len()).sum();
    let near = parts().flat_map(|p| &p.at).map(|p| p[1]).fold(f32::INFINITY, f32::min);
    let mut text = format!(
        "{}: {} {name}/{to}.kiln, {}: about {} coloured areas with their real outlines, {}; {}. Colours {off:.1} off, {:.0}% look the same: {name}/{to}.jpg (real | ours). {:.1} million triangles, {:.0} MB, {:.0} s\n",
        a.file,
        match (all.len(), a.flat) {
            (1, true) => "the picture lies flat in".into(),
            (1, false) => "the picture stands in 3D in".into(),
            (n, true) => format!("all {n} different pictures lie flat in"),
            (n, false) => format!("all {n} different pictures stand in 3D in"),
        },
        if all.len() == 1 { "the object D1" } else { "each an object D<n>" },
        all.iter().map(|d| d.areas).sum::<usize>() / all.len(),
        if a.flat { "all 3 m away (without depth=off each stands as far away as it is)" } else { "every point as far away as it is, a nose before its cheeks, a thing before what is behind it" },
        if cams.len() == 1 { "the camera has the lens of the real one".into() } else { format!("{} cameras, cut as the film", cams.len()) },
        same * 100.0,
        many as f64 / 1e6,
        file.len() as f64 / 1e6,
        begin.elapsed().as_secs_f32()
    );
    let _ = writeln!(text, "Keep these faces and colours: built by eye they came out ten times as far off in our tests. What is wanted besides goes into that scene; the camera is at 0,0,0 and looks along +Y, nothing is nearer than {near:.1} m.");
    if !a.flat {
        let _ = writeln!(text, "A camera may go round it by about 10 degrees; what the film never shows is a soft background there. Figures move as in the film, not in other ways. Its grain is left out.");
    }
    if to != "drawn" {
        let _ = writeln!(text, "The scene before it was changed by somebody: it stays as it is.");
    }
    let ours = if scan.film { "mine.mp4" } else { "mine.png" };
    let beside = Path::new(name).parent().map_or(ours.into(), |p| p.join(ours).display().to_string());
    let _ = write!(text, "next: scene open={name}/{to}.kiln, render out=../{ours} (shell: kiln render {name}/{to}.kiln -o {beside}), then kiln ref {} vs={beside}", a.file);
    Ok((Answer { text, sheet: first }, blind))
}

#[cfg(test)]
mod tests {
    use super::*;
    use kiln_curves::flat;

    const W: usize = 320;
    const H: usize = 180;

    fn oval(p: [f32; 2], at: [f32; 2], r: [f32; 2]) -> bool {
        ((p[0] - at[0]) / r[0]).powi(2) + ((p[1] - at[1]) / r[1]).powi(2) < 1.0
    }

    /// A drawn head before a sky: hair, eyes, brows and a mouth as lines, and a nose of a line that is only a little darker than the skin.
    fn head(x: f32, y: f32) -> C3 {
        let p = [x, y];
        let line = |x0: f32, x1: f32, at: f32, wide: f32| x > x0 && x < x1 && (y - at).abs() < wide / 2.0;
        if !oval(p, [160.0, 95.0], [66.0, 80.0]) {
            return [110.0 + y / 4.0, 170.0 + y / 6.0, 230.0];
        }
        // its outline
        if !oval(p, [160.0, 95.0], [62.0, 76.0]) {
            return [30.0, 20.0, 40.0];
        }
        let eye = [135.0, 185.0].into_iter().find(|c| oval(p, [*c, 95.0], [11.0, 7.0]));
        match eye {
            _ if y < 62.0 => [60.0, 40.0, 70.0],
            Some(c) if oval(p, [c, 95.0], [5.0, 5.0]) => [40.0, 60.0, 120.0],
            Some(_) => [250.0, 250.0, 250.0],
            None if line(120.0, 150.0, 80.0, 2.0) || line(170.0, 200.0, 80.0, 2.0) => [90.0, 50.0, 50.0],
            None if line(140.0, 180.0, 136.0, 1.6) => [170.0, 90.0, 90.0],
            None if y > 100.0 && y < 118.0 && (x - 160.0).abs() < 0.8 => [222.0, 172.0, 152.0],
            None => [252.0 - x / 20.0, 220.0 - x / 16.0, 200.0 - x / 16.0],
        }
    }

    /// The same as a film shows it: soft edges, and grain that is another one in every frame.
    fn shown_with(grain: u32, paint: fn(f32, f32) -> C3) -> Shown {
        let mut s = grain;
        let px = (0..W * H).map(|i| {
            let mut c = [0.0f32; 3];
            for k in 0..16 {
                let q = paint((i % W) as f32 + ((k % 4) as f32 + 0.5) / 4.0, (i / W) as f32 + ((k / 4) as f32 + 0.5) / 4.0);
                (0..3).for_each(|k| c[k] += q[k] / 16.0);
            }
            c.map(|x| {
                s = s.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                (x + if grain == 0 { 0.0 } else { (s >> 16) as f32 / 65535.0 * 6.0 - 3.0 }).round().clamp(0.0, 255.0) as u8
            })
        });
        Shown { w: W, h: H, px: px.collect() }
    }

    fn at(s: &Shown, x: usize, y: usize) -> [f32; 3] {
        s.px[y * s.w + x].map(f32::from)
    }

    /// One divided by the metres: the sky 3 m away, the head 1 m, its nose nearer.
    fn far() -> Vec<f32> {
        each(W / shape::COARSE, H / shape::COARSE, |x, y| {
            let p = [x, y].map(|v| (v as f32 + 0.5) * shape::COARSE as f32);
            if !oval(p, [160.0, 95.0], [62.0, 76.0]) {
                return 1.0 / 3.0;
            }
            1.0 + 0.1 * (-((p[0] - 160.0).powi(2) + (p[1] - 112.0).powi(2)) / 300.0).exp()
        })
    }

    #[test]
    fn a_drawn_face_keeps_its_lines_and_loses_the_grain() {
        let labs = Labs::default();
        let all = [shown_with(7, head), shown_with(8, head), shown_with(9, head)];
        let (_, n, ours, off, same) = drawn(&all, None, 300.0, &labs);
        assert!((8..40).contains(&n), "{n} areas");
        let clean = shown_with(0, head);
        assert!(off < 1.6 && same > 0.98, "{off} off, {same} the same");
        // hair, sky, white of an eye, brow, mouth, and the line of the nose against the skin beside it
        for p in [[160, 40], [20, 20], [127, 95], [135, 95], [135, 80], [160, 136]] {
            let (a, b) = (at(&ours, p[0], p[1]), at(&clean, p[0], p[1]));
            assert!(apart(a, b).sqrt() < 22.0, "{p:?}: {a:?} is {b:?}");
        }
        let nose = |s: &Shown| (102..116).map(|y| at(s, 150, y)[1] - at(s, 160, y).map(|x| x)[1].min(at(s, 159, y)[1])).sum::<f32>() / 14.0;
        assert!(nose(&ours) > 0.5 * nose(&clean), "the nose: {} of {}", nose(&ours), nose(&clean));
        // steps from pixel to pixel where nothing is drawn
        let rough = |s: &Shown| (20..60).map(|x| (at(s, x, 100)[0] - at(s, x + 1, 100)[0]).abs()).sum::<f32>() / 40.0;
        assert!(rough(&all[0]) > 1.5 && rough(&ours) < 0.5, "{} {}", rough(&all[0]), rough(&ours));
    }

    /// The nearest thing at the middle of every pixel: which piece it is, how near and its light. As a camera sees the triangles.
    fn seen(all: &[shape::Piece]) -> Vec<(usize, f32, C3)> {
        let mut out = vec![(usize::MAX, 0.0f32, [0.0f32; 3]); W * H];
        for (n, p) in all.iter().enumerate() {
            for t in &p.tri {
                let [a, b, c] = t.map(|i| p.at[i as usize]);
                let two = flat::area(&[a, b, c]);
                if two.abs() < 1e-9 {
                    continue;
                }
                let range = |k: usize, n: usize| (a[k].min(b[k]).min(c[k]).max(0.0) as usize)..(a[k].max(b[k]).max(c[k]).max(0.0) as usize + 1).min(n);
                for (x, y) in range(1, H).flat_map(|y| range(0, W).map(move |x| (x, y))) {
                    let q = [x as f64 + 0.5, y as f64 + 0.5];
                    let s = [flat::area(&[q, b, c]) / two, flat::area(&[a, q, c]) / two, flat::area(&[a, b, q]) / two].map(|x| x as f32);
                    if s.iter().any(|x| *x < 0.0) {
                        continue;
                    }
                    let near: f32 = (0..3).map(|k| s[k] * p.near[t[k] as usize]).sum();
                    let o = &mut out[y * W + x];
                    if near > o.1 {
                        *o = (n, near, std::array::from_fn(|c| (0..3).map(|k| s[k] * p.color[t[k] as usize][c]).sum()));
                    }
                }
            }
        }
        out
    }

    #[test]
    fn a_face_stands_before_its_sky_and_nothing_shows_through() {
        let labs = Labs::default();
        let s = shown_with(0, head);
        let p = Pic::of(&[Shown { w: W, h: H, px: s.px.clone() }]);
        let a = Areas::of(&p, &labs, KEEP, AREAS);
        // for the network the outline is sky already
        let near = Near::of(far(), &a, &p);
        let line = a.of[95 * W + 96];
        assert!(near.thin[line as usize] && !near.thin[a.of[0] as usize] && !near.thin[a.of[125 * W + 130] as usize]);
        let order = placed(&a, &p, &near);
        assert_eq!(order[0], a.of[0], "the sky lies lowest");
        let (all, _) = shape::draw(&p, &a, &order, &near, &labs);
        assert_eq!(all.len(), a.n + 1, "one for each, and what is behind them");
        let see = seen(&all);
        assert!(see.iter().all(|o| o.0 != usize::MAX), "no holes");
        let off: Vec<f32> = see.iter().zip(&p.seen).map(|(o, c)| apart(labs.at(o.2.map(shape::shown)), labs.at(*c)).sqrt()).collect();
        let good = off.iter().filter(|x| **x < 5.0).count() as f32 / off.len() as f32;
        assert!(good > 0.98, "{good} of the picture as the camera sees it");
        // how far things are
        let z = |x: usize, y: usize| 1.0 / see[y * W + x].1;
        assert!((z(20, 20) - 3.0).abs() < 0.1 && (z(110, 110) - 1.0).abs() < 0.05, "{} {}", z(20, 20), z(110, 110));
        assert!([[95, 95], [96, 95], [224, 95], [160, 17]].iter().all(|p| (z(p[0], p[1]) - 1.0).abs() < 0.1), "its outline goes with the head: {} {}", z(96, 95), z(224, 95));
        assert!(z(160, 112) < 0.95 * z(110, 110), "the nose before the cheek: {} {}", z(160, 112), z(110, 110));
        // seen from the side there is sky behind the head, far away, and beyond the picture too
        let behind = seen(&all[..1]);
        for o in [[160, 95], [110, 60], [200, 160]].map(|[x, y]| behind[y * W + x]) {
            assert!((1.0 / o.1 - 3.0).abs() < 0.1 && o.2[2] > 1.5 * o.2[0], "{o:?}");
        }
        assert!((z(88, 95) - 3.0).abs() < 0.3, "the sky right beside the head: {}", z(88, 95));
        let ends = |k: usize| all[0].at.iter().fold([f64::MAX, f64::MIN], |m, p| [m[0].min(p[k]), m[1].max(p[k])]);
        assert!(ends(0)[0] < -40.0 && ends(0)[1] > W as f64 + 40.0 && ends(1)[0] < -40.0, "{:?} {:?}", ends(0), ends(1));
    }

    #[test]
    fn packing_makes_no_new_drawing_a_moved_mouth_does() {
        fn talks(x: f32, y: f32) -> C3 {
            if oval([x, y], [160.0, 137.0], [16.0, 6.0]) { [120.0, 40.0, 50.0] } else { head(x, y) }
        }
        let small = |n, f| small(&shown_with(n, f));
        assert!(!other(&small(3, head), &small(4, head)));
        assert!(other(&small(3, head), &small(4, talks)));
    }

    #[test]
    fn a_line_goes_round_what_is_dark_and_its_hole() {
        let r = |i: usize| ((i % 64) as f32 - 31.5).hypot((i / 64) as f32 - 31.5);
        let ring: Vec<f32> = (0..64 * 64).map(|i| (20.5 - r(i)).clamp(0.0, 1.0).min((r(i) - 9.5).clamp(0.0, 1.0))).collect();
        let lines = shape::rings(&ring, 64, 64, 0.5);
        let mut size: Vec<f64> = lines.iter().map(|r| flat::area(r)).collect();
        size.sort_by(|a, b| a.abs().total_cmp(&b.abs()));
        let round = |r: f64| std::f64::consts::PI * r * r;
        assert!(size.len() == 2 && (size[0].abs() - round(10.0)).abs() < 4.0 && (size[1].abs() - round(20.0)).abs() < 4.0 && size[0] * size[1] < 0.0, "{size:?}");
        let points = [[32.0, 17.0], [32.0, 47.0], [17.0, 32.0], [32.0, 32.0]];
        let (at, tri) = flat::mesh(&lines, &points[..3]);
        let all: f64 = tri.iter().map(|t| flat::area(&t.map(|i| at[i as usize]))).sum();
        assert!((all - (round(20.0) - round(10.0))).abs() < 6.0, "{all}");
        assert!(tri.iter().all(|t| flat::area(&t.map(|i| at[i as usize])) >= 0.0) && points[..3].iter().all(|p| at.contains(p)));
    }

    #[test]
    fn the_file_reads_back_with_short_and_with_long_numbers() {
        let dir = std::env::temp_dir().join(format!("kiln-ref-glb-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut all = [Body { name: "D1".into(), ..Default::default() }, Body { name: "D2".into(), ..Default::default() }];
        // areas of so many corners each, the last of them more than 16 bits can name
        for (b, sizes) in all.iter_mut().zip([&[40_000usize, 25_535, 3][..], &[5, 70_000]]) {
            for (n, size) in sizes.iter().enumerate() {
                let (p, first) = b.room(*size);
                p.at.extend((0..*size).map(|i| [i as f32 * 0.001, n as f32 + 1.0, (i % 7) as f32]));
                p.color.extend((0..*size).map(|i| [i as u16, 65535, 0, 65535]));
                p.tri.extend([[first, first + 1, first + *size as u32 - 1]]);
            }
        }
        assert_eq!(all.iter().map(|b| b.parts.iter().map(|p| p.at.len()).collect::<Vec<_>>()).collect::<Vec<_>>(), [vec![65_535, 3], vec![5, 70_000]]);
        std::fs::write(dir.join("drawn.glb"), glb::glb(&all)).unwrap();
        let mut files = kiln_io::glb::Assets::new(&dir);
        for b in &all {
            let m = kiln_io::load::mesh_data(&mut files, &kiln_ir::AssetRef::parse(&format!("drawn.glb#{}", b.name))).unwrap();
            assert_eq!(m.prims.len(), b.parts.len());
            for (m, p) in m.prims.iter().zip(&b.parts) {
                assert_eq!((&m.indices[..], m.positions.len()), (p.tri.as_flattened(), p.at.len()));
                assert!(m.positions.iter().zip(&p.at).all(|(a, b)| a == b), "{:?} {:?}", m.positions[1], p.at[1]);
            }
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_drawn_film_becomes_a_scene_that_nobody_loses() {
        let d = std::env::temp_dir().join(format!("kiln-ref-trace-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        // a sun that moves on every fourth frame
        let sun = |on: u32, off: u32| format!("if(lt(hypot(X-120-12*floor(N/4),Y-90),50),{on},{off})");
        let from = format!("color=black:s=320x180:r=24:d=0.5,format=gbrp,geq=r='{}':g='{}':b='{}'", sun(240, 60), sun(190, 90), sun(80, 150));
        let film = |a: &[&str], to: &str| std::process::Command::new("ffmpeg").args(["-v", "error", "-nostdin", "-y", "-f", "lavfi"]).args(a).arg(d.join(to)).status().unwrap().success();
        assert!(film(&["-i", &from, "-c:v", "mpeg4", "-q:v", "2", "-pix_fmt", "yuv420p"], "sun.mp4"));
        assert!(film(&["-i", "sine=d=0.5", "-i", &d.join("sun.mp4").to_string_lossy(), "-c:v", "copy"], "loud.mp4"));
        let go = |t: &str| crate::run(&Ask::parse(&t.split(' ').map(String::from).collect::<Vec<_>>()).unwrap(), &d, &|_| ()).map(|a| a.text);
        let t = go("sun.mp4 depth=off trace").unwrap();
        assert!(t.starts_with("sun.mp4: all 3 different pictures lie flat in sun_ref/drawn.kiln, each an object D<n>") && t.contains("vs=mine.mp4"), "{t}");
        let read = |n: &str| std::fs::read_to_string(d.join("sun_ref").join(n)).unwrap();
        let s = kiln_lang::parse(&read("drawn.kiln")).unwrap();
        assert_eq!((s.objects.len(), s.timeline.start, s.timeline.end, s.is_drawn()), (4, 0, 11, true), "three pictures and a camera");
        assert!(["D1.vis step 0:1 4:0", "D2.vis step 0:0 4:1 8:0", "D3.vis step 0:0 8:1 12:0"].iter().all(|k| read("drawn.kiln").contains(k)), "{}", read("drawn.kiln"));
        // whoever asks needs no second way to learn whether it has sound
        for (f, says) in [("sun.mp4", ", 1 shot, no sound -> sun_ref/"), ("loud.mp4", ", 1 shot, with sound -> loud_ref/")] {
            let t = go(&format!("{f} depth=off")).unwrap();
            assert!(t.starts_with(&format!("{f} 320x180, 0.50 s at 24 a second{says}")), "{t}");
        }
        // the same again takes its place; once somebody builds in it, it stays
        let t = go("sun.mp4 depth=off at=0..0.1 trace").unwrap();
        assert!(t.starts_with("sun.mp4: the picture lies flat in sun_ref/drawn.kiln, the object D1: about "), "{t}");
        assert!(go("sun.mp4 depth=off trace").unwrap().contains("sun_ref/drawn.kiln"));
        let theirs = read("drawn.kiln") + "obj Tree\n";
        std::fs::write(d.join("sun_ref/drawn.kiln"), &theirs).unwrap();
        let t = go("sun.mp4 depth=off trace").unwrap();
        assert!(t.contains("sun_ref/drawn2.kiln") && t.contains("stays as it is"), "{t}");
        assert!(read("drawn.kiln") == theirs && read("drawn2.kiln").contains("drawn2.glb#D3"));
        assert!(Ask::parse(&["a.mp4".into(), "trace".into(), "vs=b.mp4".into()]).unwrap_err().contains("first kiln ref a.mp4 trace"));
        std::fs::remove_dir_all(&d).unwrap();
    }
}
