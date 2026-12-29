// SPDX-FileCopyrightText: 2026 Hyperbond Studio Pte. Ltd.
// SPDX-License-Identifier: GPL-2.0-or-later
//! What a scan says once lens and metres are set: the camera of each shot, as a scene file, as a page of numbers and as a line.
use crate::eye::{fov, middle, Eye, HELD};
use crate::frames::{self, SIDE};
use crate::glass;
use crate::scan::Scan;
use crate::sheet::short;
use crate::walk::{walk, Walk};
use crate::way::{chain, first_up, keys, path, said, turned, Go, Path, Step, V3};
use kiln_io::seen::{lean, place, Look, Shown};
use rayon::prelude::*;
use std::fmt::Write;
use std::ops::Range;

/// What somebody knows about a shot.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Known {
    pub lens: Option<f32>,
    pub high: Option<f32>,
    /// Two places from 0 to 1 in the picture of one of its parts, the metres between them, and which part.
    pub size: Option<([f32; 5], usize)>,
}

/// The camera of one shot.
#[derive(Clone, Debug)]
pub struct Shot {
    /// Its parts in the scan.
    pub parts: Range<usize>,
    /// Millimetres as on a 35 mm camera, and which part of them they may be off; 0 when they are known.
    pub lens: f32,
    pub off: f32,
    /// What each part shows.
    pub eyes: Vec<Eye>,
    /// Where the camera is in each frame.
    pub path: Path,
    /// As much of it as a scene needs: frame of the shot, place, turn in degrees.
    pub keys: Vec<(usize, V3, V3)>,
    /// How it moves; empty when it stands.
    pub goes: String,
    /// The picture does not move as one, so its movement is not told.
    pub lost: bool,
}

/// Most of the way in a picture that a camera may be off between two keys.
const LOOSE: f64 = 0.0015;

impl Shot {
    /// `seen`: the pictures of these parts.
    pub fn of(scan: &Scan, parts: Range<usize>, seen: &[Shown], known: Known) -> Result<Shot, String> {
        let part = &scan.parts[parts.clone()];
        let raw = part.iter().map(|p| p.raw.as_ref().ok_or("a shot was not looked at")).collect::<Result<Vec<_>, _>>()?;
        let (w, h) = (seen[0].w, seen[0].h);
        let mut all: Vec<[f32; 2]> = raw.iter().map(|r| r.lens(w, h)).collect();
        all.sort_by(|a, b| a[0].total_cmp(&b[0]));
        let [guess, off] = all[(all.len() - 1) / 2];
        let (lens, off) = known.lens.map_or((guess, off), |l| (l, 0.0));
        let mut eyes = raw.par_iter().zip(seen).map(|(r, s)| Eye::of(r, s, lens)).collect::<Result<Vec<_>, _>>()?;
        let mut high = known.high.unwrap_or(HELD);
        // the part that gives the metres: where somebody measured, else where most ground is seen
        let ground = |k: usize| eyes[k].floor.map_or(0.0, |f| f.share);
        let mut base = (0..eyes.len()).rev().max_by(|a, b| ground(*a).total_cmp(&ground(*b))).unwrap_or(0);
        let measured = known.size.filter(|s| s.1 < eyes.len());
        if let Some((v, k)) = measured {
            eyes[k].size([v[0], v[1], v[2], v[3]], v[4])?;
            base = k;
            if eyes[k].floor.is_some() {
                high = eyes[k].high();
            }
        }
        // what stands on ground is as large as the height of the camera makes it
        for e in &mut eyes {
            if let Some(f) = e.floor {
                e.metres = high / f.high as f32;
            }
        }
        let start = part[0].a;
        let size = scan.size(SIDE);
        let walks: Vec<Walk> = part
            .par_iter()
            .zip(&eyes)
            .enumerate()
            .map(|(k, (p, e))| {
                let (a, b) = (p.a - scan.first, p.b - scan.first);
                let steps: Vec<Step> = scan.frames[a..b].iter().map(|f| f.step).collect();
                walk(&scan.pairs[a..b + usize::from(k + 1 < part.len())], &steps, p.key - p.a, e, size)
            })
            .collect();
        // two parts of a shot see the same points where one goes over into the other: that gives the metres of one without ground, and
        // of one whose camera is much higher or lower by now
        let mut carry = |from: usize, to: usize| {
            let (a, b) = (&walks[from.min(to)].ends[1], &walks[from.max(to)].ends[0]);
            let both: Vec<f32> = a.iter().zip(b).filter_map(|(a, b)| a.zip(*b)).filter(|(a, b)| *a > 0.0 && *b > 0.0).map(|(a, b)| (b / a) as f32).collect();
            let Some(k) = (both.len() >= 12).then(|| middle(both)).flatten() else { return };
            let metres = eyes[from].metres * if from < to { k } else { 1.0 / k };
            if measured.is_some() || eyes[to].floor.is_none() || !(0.75..1.33).contains(&(eyes[to].metres / metres)) {
                (eyes[to].metres, eyes[to].guess) = (metres, eyes[from].guess);
            }
        };
        (base + 1..part.len()).for_each(|k| carry(k - 1, k));
        (0..base).rev().for_each(|k| carry(k + 1, k));
        let mut goes: Vec<Go> = walks.iter().zip(&eyes).flat_map(|(w, e)| w.goes.iter().map(|g| Go { go: g.go.map(|x| x * f64::from(e.metres)), ..*g })).collect();
        let one = goes.iter().skip(1).filter(|g| g.share > 0.5).count();
        let lost = one * 10 < (goes.len() - 1) * 7;
        let mut ups: Vec<(usize, V3)> = part.iter().zip(&eyes).map(|(p, e)| (p.key - start, e.up)).collect();
        if lost {
            goes.fill(Go::STILL);
            ups.truncate(1);
        }
        let reach = eyes[0].reach();
        let far = f64::from(if reach[1].is_finite() { reach[1] } else if reach[2].is_finite() { reach[2] } else { 5.0 });
        let own = chain(&goes);
        let path = path(first_up(&own.rot, &ups), &own, part[base].key - start, f64::from(high));
        let wide = f64::from(fov(lens, w, h));
        let keys = keys(&path, [far * eyes[0].half[0] * 2.0 * LOOSE, wide * LOOSE]);
        let goes = if keys.len() > 1 { said(&path, wide, far) } else { String::new() };
        Ok(Shot { parts, lens, off, eyes, path, keys, goes, lost })
    }

    /// Lens, height, tilt and roll at a frame of it.
    fn stands(&self, i: usize) -> String {
        let r = &self.path.rot[i];
        let ahead = turned(r, [0.0, 0.0, -1.0]);
        let tilt = ahead[2].clamp(-1.0, 1.0).asin().to_degrees();
        // how far its right side is up
        let roll = r[2][0].atan2(r[2][1]).to_degrees();
        let mut t = format!("{:.0} mm", self.lens);
        if self.off > 0.0 {
            let _ = write!(t, " +-{:.0}", (self.lens * self.off).max(1.0));
        }
        let _ = write!(t, ", {} m high", short(self.path.pos[i][2] as f32));
        match tilt.round() as i32 {
            0 => t += ", level",
            n => { let _ = write!(t, ", {} {}", n.abs(), if n > 0 { "up" } else { "down" }); }
        }
        if roll.abs() >= 1.0 {
            // the picture leans the other way than the camera
            let _ = write!(t, ", rolled {:.0} to the {}", roll.abs(), if roll < 0.0 { "right" } else { "left" });
        }
        t
    }

    fn moves(&self) -> &str {
        if self.lost { "moves, not told" } else if self.keys.len() == 1 { "stands" } else if self.goes.is_empty() { "shakes a little" } else { &self.goes }
    }
}

/// `3`, and `3b` for the second part of shot 3.
pub fn name(shot: usize, part: usize) -> String {
    let mut t = String::new();
    let mut k = part;
    while k > 0 {
        t.insert(0, char::from(b'a' + (k % 26) as u8));
        k /= 26;
    }
    format!("{}{t}", shot + 1)
}

/// The name its files have.
pub fn file(shot: usize, part: usize) -> String {
    let n = name(shot, part);
    if shot < 9 { format!("shot_0{n}") } else { format!("shot_{n}") }
}

fn list(v: V3, k: f64) -> String {
    let [x, y, z] = v.map(|x| (x * k).round() / k + 0.0);
    format!("{x},{y},{z}")
}

/// Every shot's camera with its lens and its way, cut as the film is cut.
pub fn cams(scan: &Scan, shots: &[Shot], film: &str, scene: &str) -> String {
    let end = scan.parts.last().map_or(0, |p| p.b);
    let [w, h] = scan.size(usize::MAX);
    let mut t = format!(
        "kiln 1\n# {film}: its cameras as `kiln ref` reads them from the pictures. Estimates: ref.md says how sure.\n# Each shot has a place: \
         z=0 is the ground under its camera, +y is ahead. Two shots in one set: move and turn the place,\n# as `obj Place2 pos=4,2,0 rot=0,0,90`.\n\
         scene {scene}\ntimeline fps={} frames={}..{}\nrender res={w}x{h}\n",
        (scan.fps * 1000.0).round() / 1000.0,
        scan.first,
        end.max(scan.first + 1) - 1
    );
    let mut tracks = String::new();
    for (i, s) in shots.iter().enumerate() {
        let n = i + 1;
        let (a, b) = (scan.parts[s.parts.start].a, scan.parts[s.parts.end - 1].b);
        let (_, pos, rot) = s.keys[0];
        let _ = writeln!(t, "obj Place{n}\ncam Shot{n} parent=Place{n} lens={:.1} sensor=36 pos={} rot={}", s.lens, list(pos, 1e3), list(rot, 1e2));
        if scan.film {
            let _ = writeln!(t, "shot s{n} frames={a}..{} cam=Shot{n}", b - 1);
        }
        for (prop, k) in [("pos", 1e3), ("rot", 1e2)] {
            let of = |x: &(usize, V3, V3)| list(if prop == "pos" { x.1 } else { x.2 }, k);
            let first = of(&s.keys[0]);
            if s.keys.iter().any(|x| of(x) != first) {
                let _ = write!(tracks, "track ref Shot{n}.{prop} linear");
                s.keys.iter().for_each(|x| { let _ = write!(tracks, " {}:{}", a + x.0, of(x)); });
                tracks.push('\n');
            }
        }
    }
    if !tracks.is_empty() {
        let _ = write!(t, "clip ref\n{tracks}");
    }
    t
}

/// `ref.md`: all that is known of each part.
pub fn page(scan: &Scan, shots: &[Shot], looks: &[Look], film: &str) -> String {
    let mut t = format!(
        "# {film}, shot by shot\n\nWritten by `kiln ref`. Lens, tilt and metres are estimates from the pictures. Places are x,y,z in metres at the place of the shot in \
         cams.kiln: z=0 is the ground under its camera, +y ahead, +x to the right. The .npz files hold the distance of every pixel (`depth`, metres along the \
         view, sky nan), `fovx` and `up`.\n"
    );
    for (i, s) in shots.iter().enumerate() {
        (0..s.eyes.len()).for_each(|k| t += &about(scan, s, &looks[s.parts.start + k], i, k));
    }
    t
}

/// New pictures a second of a shot that is drawn or moves in steps ([`frames::beat`]).
pub fn rhythm(scan: &Scan, parts: Range<usize>) -> Option<f64> {
    let (a, b) = (scan.parts[parts.start].a - scan.first, scan.parts[parts.end - 1].b - scan.first);
    frames::beat(scan.frames.get(a..b)?, scan.fps)
}

/// All that is known of part `k` of shot `i`.
pub fn about(scan: &Scan, s: &Shot, look: &Look, i: usize, k: usize) -> String {
    let (p, e) = (&scan.parts[s.parts.start + k], &s.eyes[k]);
    let sec = |f: usize| f as f64 / scan.fps;
    let mut t = format!("\n## Shot {}{}\n", name(i, k), if k > 0 { ", which goes on" } else { "" });
    if scan.film {
        let _ = writeln!(t, "- {:.2} to {:.2} s, frames {}..{}; the numbers below are of frame {} ({:.2} s)", sec(p.a), sec(p.b), p.a, p.b - 1, p.key, sec(p.key));
    }
    let at = p.key - scan.parts[s.parts.start].a;
    let _ = writeln!(t, "- camera: {}; {}", s.stands(at), s.moves());
    let [level, roll] = e.horizon();
    let ground = e.floor.map_or_else(
        || format!("no ground found, metres are {}", if e.guess { "a guess" } else { "those of the part beside it" }),
        |f| format!("ground on {:.0}% of the picture", f.share * 100.0),
    );
    let _ = writeln!(t, "- eye level at {level:.3} of the height (0 upper edge), falls {roll:.1} degrees to the right; {ground}");
    let [near, mid, far] = e.reach().map(short);
    let _ = writeln!(t, "- metres: nearest {near}, middle {mid}, farthest {far}; sky {:.0}%", e.sky() * 100.0);
    let (pos, rot) = (s.path.pos[at], &s.path.rot[at]);
    let spots = e.fields();
    for row in 0..3 {
        let one = |c: usize| {
            let i = row * 4 + c;
            spots[i].map_or(format!("{} sky", place(i)), |z| {
                let z = f64::from(z);
                let v = [((2 * c + 1) as f64 / 4.0 - 1.0) * e.half[0] * z, (1.0 - (2 * row + 1) as f64 / 3.0) * e.half[1] * z, -z];
                let v = turned(rot, v);
                format!("{} {} m ({})", place(i), short(z as f32), list([0, 1, 2].map(|k| pos[k] + v[k]), 1e1))
            })
        };
        let _ = writeln!(t, "- {}", (0..4).map(one).collect::<Vec<_>>().join("; "));
    }
    look.text().lines().for_each(|l| { let _ = writeln!(t, "- {l}"); });
    let glass = p.glass.map_or(vec![], |g| glass::said(&[&g]));
    if !glass.is_empty() {
        let _ = writeln!(t, "- lens and film add {}", glass.join("; "));
    }
    if let Some(b) = rhythm(scan, s.parts.clone()).filter(|_| k == 0) {
        let _ = writeln!(t, "- rhythm: {}", frames::paced(Some(b), scan.fps));
    }
    let f = file(i, k);
    let high = e.floor.map_or(pos[2], |_| f64::from(e.high()));
    let _ = writeln!(t, "- the picture itself, standing in depth: `world photo={f}.jpg depth={f}.npz lens={:.1} horizon={level:.3} roll={roll:.1} ground={high:.2}`", s.lens);
    t
}

/// The lines of the answer, `colors` of each part.
pub fn lines(scan: &Scan, shots: &[Shot], looks: &[Look], colors: usize) -> Vec<String> {
    let mut out = vec![];
    for (i, r) in scan.shots().into_iter().enumerate() {
        let a = scan.parts[r.start].a;
        for (k, j) in r.enumerate() {
            let p = &scan.parts[j];
            let mut t = name(i, k);
            if scan.film {
                let _ = write!(t, " {:.2}-{:.2}", p.a as f64 / scan.fps, p.b as f64 / scan.fps);
            }
            if let Some(s) = shots.get(i) {
                let e = &s.eyes[k];
                let _ = write!(t, " | {}; {}", s.stands(p.key - a), if k == 0 { s.moves() } else { "goes on" });
                let [near, mid, far] = e.reach().map(|x| if x.is_finite() { short(x) } else { "sky".into() });
                let _ = write!(t, " | {near} {mid} {far}{}", if e.guess { "?" } else { "" });
                if e.sky() > 0.0 {
                    let _ = write!(t, " sky {:.0}%", e.sky() * 100.0);
                }
            }
            let l = &looks[j];
            let light = [0.1, 0.5, 0.9].map(|q| format!("{:.0}", p.graph.under(0, q) * 100.0));
            let c: Vec<String> = l.colors.iter().take(colors).map(|(n, c)| format!("#{:02x}{:02x}{:02x} {:.0}%", c[0], c[1], c[2], n * 100.0)).collect();
            let _ = write!(t, " | {} {} | {}", light.join("/"), lean(l.tint[1]), c.join(" "));
            out.push(t);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::eye::Raw;
    use crate::frames::{Frame, Graph};
    use crate::scan::Part;
    use kiln_depth::{Depth, Sight};

    /// A film of two shots over flat ground: the first pans to the right, the second stands. The networks see a level camera of 40 mm
    /// that has 0.7 of their metres under it.
    fn film() -> (Scan, Vec<Shown>) {
        let (w, h) = (504, 280);
        let half = f64::from(fov(40.0, w, h) / 2.0).to_radians().tan();
        let down = |i: usize| ((2 * (i / w) + 1) as f64 / h as f64 - 1.0) * half * h as f64 / w as f64;
        let z = (0..w * h).map(|i| if down(i) > 0.03 { (0.7 / down(i)) as f32 } else { 24.0 }).collect();
        let depth = Depth { w, h, z, sure: vec![1.4; w * h], fov: fov(40.0, w, h) };
        // up is up, and what is seen of it stands level
        let (sw, sh) = (32usize, 18usize);
        let mut v = vec![sw as f32, sh as f32, 16.0];
        (0..sw * sh).for_each(|_| v.extend([0.0, -1.0]));
        v.extend(vec![0.9; sw * sh]);
        v.extend((0..sw * sh).map(|i| {
            let (x, y) = (((i % sw) as f64 + 0.5 - 16.0) / 16.0 * half, (9.0 - (i / sw) as f64 - 0.5) / 16.0 * half);
            (y / (1.0 + x * x + y * y).sqrt()).asin() as f32
        }));
        v.extend(vec![0.9; sw * sh]);
        let raw = Some(Raw { depth, sight: Sight::of(&v).unwrap() });
        let frame = |i: usize| {
            let go = if (1..50).contains(&i) { -4.0 } else { 0.0 };
            Frame { light: [10.0, 40.0, 70.0], tint: [0.0; 2], strength: 9.0, change: 1.0, sharp: 4.0, step: Step { dx: go, share: 0.95, ..Step::STILL } }
        };
        let mut graph = Graph::default();
        (0..100).for_each(|i| graph.add([100, 120, 140], [i as f32, 0.0, 0.0]));
        let part = |a, b, key| Part { a, b, on: false, key, graph: graph.clone(), raw: raw.clone(), glass: None };
        let scan = Scan {
            film: true,
            fps: 25.0,
            full: [1920, 1080],
            keep: kiln_io::seen::WHOLE,
            first: 0,
            frames: (0..80).map(frame).collect(),
            pairs: vec![vec![]; 80],
            parts: vec![part(0, 50, 25), part(50, 80, 65)],
            more: None,
            sound: None,
        };
        let px = (0..w * h).map(|i| if i / w < 140 { [90, 120, 200] } else if i % 2 == 0 { [90, 80, 60] } else { [70, 90, 50] }).collect();
        (scan, vec![Shown { w, h, px }; 2])
    }

    #[test]
    fn two_shots_become_a_scene_a_page_and_lines() {
        let (scan, seen) = film();
        let of = |known| scan.shots().into_iter().map(|r| Shot::of(&scan, r.clone(), &seen[r], known).unwrap()).collect::<Vec<_>>();
        let shots = of(Known::default());
        assert!((shots[0].lens - 40.0).abs() < 0.6 && !shots[0].lost && shots[1].keys.len() == 1, "{} {:?}", shots[0].lens, shots[1].keys);
        // 49 steps of 4 of 640 pixels through 40 mm
        let pan = 49.0 * (4.0f64 / (320.0 / shots[0].eyes[0].half[0])).atan().to_degrees();
        let turned = shots[0].keys[0].2[2] - shots[0].keys.last().unwrap().2[2];
        assert!((turned - pan).abs() < 0.3 && shots[0].goes.contains("to the right"), "{turned} {pan} {}", shots[0].goes);
        let t = cams(&scan, &shots, "real.mp4", "real_ref");
        let s = kiln_lang::parse(&t).unwrap_or_else(|e| panic!("{e:?}\n{t}"));
        assert!(t.contains("shot s2 frames=50..79 cam=Shot2") && t.contains("track ref Shot1.rot linear 0:") && !t.contains("Shot2.rot"), "{t}");
        assert!(s.objects.len() >= 4, "{t}");
        let looks: Vec<Look> = seen.iter().map(|s| Look::of(std::slice::from_ref(s), false)).collect();
        let l = lines(&scan, &shots, &looks, 2);
        assert!(l.len() == 2 && l[0].starts_with("1 0.00-2.00 | 40 mm +-6, 1.5 m high, level; pans ") && l[1].contains("; stands |"), "{l:#?}");
        let p = page(&scan, &shots, &looks, "real.mp4");
        assert!(p.contains(&about(&scan, &shots[1], &looks[shots[1].parts.start], 1, 0)));
        assert!(p.contains("## Shot 2") && p.contains("world photo=shot_02.jpg depth=shot_02.npz lens=") && p.contains("lower left "), "{p}");
        // one known height, one known length: 1.4 m between two marks on the ground is 0.7 of the networks' metres twice
        let low = of(Known { high: Some(0.3), ..Known::default() });
        assert!((low[0].path.pos[0][2] - 0.3).abs() < 1e-6 && low[1].eyes[0].reach()[1] < 0.3 * shots[1].eyes[0].reach()[1], "{:?}", low[0].path.pos[0]);
        let known = of(Known { lens: Some(50.0), ..Known::default() });
        assert!(known[0].lens == 50.0 && known[0].stands(0).starts_with("50 mm, "), "{}", known[0].stands(0));
    }

    #[test]
    fn a_part_without_ground_has_the_metres_of_the_one_beside_it() {
        let (mut scan, seen) = film();
        // one shot of two parts, whose camera stands; the second part's picture shows only what is over the ground, its numbers doubled
        scan.frames.iter_mut().for_each(|f| f.step.dx = 0.0);
        scan.parts[1].on = true;
        let wall = scan.parts[1].raw.as_mut().unwrap();
        wall.depth.z.iter_mut().for_each(|z| *z = 48.0);
        let points = |i: usize| [100.0 + 40.0 * (i % 12) as f32, 20.0 + 30.0 * (i / 12) as f32];
        scan.pairs = vec![(0..60).map(|i| { let [x, y] = points(i); [x, y, x, y] }).collect(); 80];
        let s = Shot::of(&scan, 0..2, &seen[..2], Known::default()).unwrap();
        assert!(s.eyes[1].floor.is_none() && !s.eyes[1].guess && !s.lost, "{:?}", s.eyes[1].floor);
        assert!((s.eyes[1].metres / s.eyes[0].metres - 0.5).abs() < 0.01, "{} {}", s.eyes[0].metres, s.eyes[1].metres);
        // without a common point it stays a guess
        scan.pairs = vec![vec![]; 80];
        assert!(Shot::of(&scan, 0..2, &seen[..2], Known::default()).unwrap().eyes[1].guess);
    }

    #[test]
    fn a_picture_that_does_not_move_as_one_gives_no_way() {
        let (mut scan, seen) = film();
        scan.frames.iter_mut().for_each(|f| f.step.share = 0.3);
        let s = Shot::of(&scan, 0..1, &seen[..1], Known::default()).unwrap();
        assert!(s.lost && s.keys.len() == 1 && s.moves() == "moves, not told");
    }

    #[test]
    fn names() {
        assert_eq!([name(0, 0), name(2, 1), name(11, 27), file(2, 1), file(11, 0)], ["1", "3b", "12bb", "shot_03b", "shot_12"]);
    }
}
