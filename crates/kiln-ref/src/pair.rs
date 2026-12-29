// SPDX-FileCopyrightText: 2026 Hyperbond Studio Pte. Ltd.
// SPDX-License-Identifier: GPL-2.0-or-later
//! A render held against the real film, every frame and every pixel of it: how far each colour is off, how alike the forms are, where
//! it is worst, whether the picture moves the same way and is cut at the same frames.
use crate::frames::{after, beat, read, Film, Frame, Graph, Labs, Read, Want};
use crate::scan::jumps;
use crate::way::Step;
use kiln_io::seen::{place, Shown};
use rayon::prelude::*;
use std::path::Path;

/// Longer side the two are compared at.
pub const SIDE: usize = 480;
/// Lab distances: under the first two colours look the same, over the second they are plainly others.
const SAME: f32 = 5.0;
const OTHER: f32 = 15.0;
/// Points followed both ways.
const POINTS: usize = 14;
/// So many frames beside a real cut ours is looked for.
const NEAR: usize = 12;

/// One frame of both.
#[derive(Clone, Debug)]
pub struct Row {
    /// Mean Lab distance of a pixel.
    pub off: f32,
    /// Shares of the pixels that look the same, and that are plainly another colour.
    pub same: f32,
    pub other: f32,
    /// How alike the forms are, 1 = the same (SSIM of the brightness at half this size).
    pub form: f32,
    /// Ours minus the real one, mean Lab of each of the 3 x 4 fields, and the mean distance of its pixels.
    pub fields: [([f32; 3], f32); 12],
    pub steps: [Step; 2],
}

/// The frame of a shot that is furthest off.
#[derive(Clone, Debug)]
pub struct Worst {
    pub frame: usize,
    pub off: f32,
    pub real: Shown,
    pub mine: Shown,
    /// Lab distance of each pixel.
    pub far: Vec<f32>,
}

/// A stretch of frames, all of one shot.
#[derive(Clone, Debug)]
pub struct Held {
    pub rows: Vec<Row>,
    /// Number of the first of them in the film.
    pub first: usize,
    pub worst: Option<Worst>,
    pub graphs: [Graph; 2],
    /// Frames that ours begins it later than the real film; under 0 earlier.
    pub late: isize,
    /// The frames that were asked for, the real one and ours.
    pub kept: Vec<(usize, [Shown; 2])>,
    /// New pictures a second in the real film and in ours, where not every frame is one ([`beat`]).
    pub beat: [Option<f64>; 2],
}

/// Likeness of two brightness pictures (SSIM, fields of 8 x 8, every 4), L from 0 to 100.
fn form(a: &[f32], b: &[f32], w: usize, h: usize) -> f32 {
    const N: usize = 8;
    let (c1, c2) = (1.0, 9.0);
    let (mut sum, mut n) = (0.0f64, 0);
    for y in (0..h.saturating_sub(N - 1)).step_by(4) {
        for x in (0..w.saturating_sub(N - 1)).step_by(4) {
            let (mut sa, mut sb, mut aa, mut bb, mut ab) = (0.0f32, 0.0f32, 0.0f32, 0.0f32, 0.0f32);
            for r in y..y + N {
                for i in r * w + x..r * w + x + N {
                    let (p, q) = (a[i], b[i]);
                    sa += p;
                    sb += q;
                    aa += p * p;
                    bb += q * q;
                    ab += p * q;
                }
            }
            let k = (N * N) as f32;
            let (ma, mb) = (sa / k, sb / k);
            let (va, vb, c) = (aa / k - ma * ma, bb / k - mb * mb, ab / k - ma * mb);
            sum += f64::from((2.0 * ma * mb + c1) * (2.0 * c + c2) / ((ma * ma + mb * mb + c1) * (va + vb + c2)));
            n += 1;
        }
    }
    (sum / f64::from(n.max(1))) as f32
}

fn half(l: &[[f32; 3]], w: usize, h: usize) -> Vec<f32> {
    let (a, b) = (w / 2, h / 2);
    (0..a * b).map(|i| (i % a * 2, i / a * 2)).map(|(x, y)| (l[y * w + x][0] + l[y * w + x + 1][0] + l[(y + 1) * w + x][0] + l[(y + 1) * w + x + 1][0]) / 4.0).collect()
}

struct One {
    row: Row,
    far: Vec<f32>,
    graphs: [Graph; 2],
    both: [Read; 2],
}

fn one(real: &Shown, mine: &Shown, labs: &Labs) -> One {
    let (w, h) = (real.w, real.h);
    let lab = |s: &Shown| s.px.iter().map(|c| labs.of(*c)).collect::<Vec<_>>();
    let (a, b) = (lab(real), lab(mine));
    let far: Vec<f32> = a.iter().zip(&b).map(|(a, b)| (0..3).map(|k| (a[k] - b[k]).powi(2)).sum::<f32>().sqrt()).collect();
    let mut sums = [([0.0f32; 3], 0.0f32, 0.0f32); 12];
    let mut graphs = [Graph::default(), Graph::default()];
    for (i, f) in far.iter().enumerate() {
        let s = &mut sums[(i / w * 3 / h) * 4 + i % w * 4 / w];
        (0..3).for_each(|k| s.0[k] += b[i][k] - a[i][k]);
        s.1 += f;
        s.2 += 1.0;
        if i % 5 == 0 {
            graphs[0].add(real.px[i], a[i]);
            graphs[1].add(mine.px[i], b[i]);
        }
    }
    let n = far.len().max(1) as f32;
    let share = |f: &dyn Fn(f32) -> bool| far.iter().filter(|x| f(**x)).count() as f32 / n;
    One {
        row: Row {
            off: far.iter().sum::<f32>() / n,
            same: share(&|x| x < SAME),
            other: share(&|x| x > OTHER),
            form: form(&half(&a, w, h), &half(&b, w, h), w / 2, h / 2),
            fields: sums.map(|(d, f, n)| (d.map(|x| x / n.max(1.0)), f / n.max(1.0))),
            steps: [Step::STILL; 2],
        },
        both: [read(real, labs), read(mine, labs)],
        graphs,
        far,
    }
}

/// How many frames later than the real film ours begins each shot; 0 when it is the same or cannot be told. Each frame of the real film
/// and of ours, and the first frames of the shots.
fn late(real: &[Frame], mine: &[Frame], starts: &[usize]) -> Vec<isize> {
    let cuts = [jumps(real), jumps(mine)];
    let one = |s: &usize| {
        // a slow change is no cut
        let c = *cuts[0].iter().find(|c| c.abs_diff(*s) <= 2)?;
        let j = *cuts[1].iter().filter(|j| !cuts[0].contains(j)).min_by_key(|j| j.abs_diff(c))?;
        let here = mine.get(c).map_or(0.0, |f| f.change);
        (j.abs_diff(c) <= NEAR && !cuts[1].contains(&c) && here < 0.5 * mine[j].change).then_some(j as isize - c as isize)
    };
    starts.iter().map(|s| one(s).unwrap_or(0)).collect()
}

/// Two single pictures of one size; `frame`: its number in the film.
pub fn picture(real: &Shown, mine: &Shown, frame: usize) -> Held {
    let o = one(real, mine, &Labs::default());
    let worst = Worst { frame, off: o.row.off, real: real.clone(), mine: mine.clone(), far: o.far };
    Held { rows: vec![o.row], worst: Some(worst), graphs: o.graphs, kept: vec![(frame, [real.clone(), mine.clone()])], ..Held::none(frame) }
}

/// All frames that both have. `shots`: first and end frame of each; `wants`: which frames of the two belong together; `keep`: the frames
/// that are kept as pictures.
pub fn films(files: [&Path; 2], wants: [&Want; 2], shots: &[(usize, usize)], keep: &[usize], say: &(dyn Fn(usize) + Sync)) -> Result<Vec<Held>, String> {
    let mut films = [Film::open(files[0], wants[0])?, Film::open(files[1], wants[1])?];
    let labs = Labs::default();
    let batch = 2 * rayon::current_num_threads().clamp(2, 16);
    let mut out: Vec<Held> = shots.iter().map(|a| Held::none(a.0.max(wants[0].first))).collect();
    let mut inner: Vec<Option<Worst>> = vec![None; shots.len()];
    let mut frames = [vec![], vec![]];
    let mut last: Option<One> = None;
    let mut at = wants[0].first;
    loop {
        let [a, b] = &mut films;
        let (real, mine) = rayon::join(|| a.next(batch), || b.next(batch));
        let n = real.len().min(mine.len());
        if n == 0 {
            break;
        }
        let mut all: Vec<One> = real[..n].par_iter().zip(&mine[..n]).map(|(a, b)| one(a, b, &labs)).collect();
        let steps: Vec<[(f32, Step); 2]> = (0..n)
            .into_par_iter()
            .map(|i| match if i == 0 { last.as_ref() } else { all.get(i - 1) } {
                Some(p) => [0, 1].map(|k| {
                    let (change, step, _) = after(&p.both[k], &all[i].both[k], POINTS);
                    (change, step)
                }),
                None => [(0.0, Step::STILL); 2],
            })
            .collect();
        for (o, s) in all.iter_mut().zip(steps) {
            for (k, (change, step)) in s.into_iter().enumerate() {
                o.row.steps[k] = step;
                frames[k].push(Frame { change, step, ..o.both[k].frame });
            }
        }
        for (i, o) in all.iter().enumerate() {
            let f = at + i;
            let Some(k) = shots.iter().position(|s| (s.0..s.1).contains(&f)) else { continue };
            let held = &mut out[k];
            held.rows.push(o.row.clone());
            (0..2).for_each(|g| held.graphs[g].join(&o.graphs[g]));
            let this = || Some(Worst { frame: f, off: o.row.off, real: real[i].clone(), mine: mine[i].clone(), far: o.far.clone() });
            // a frame beside a cut may be of the other shot in one of the two
            let beside = (f - shots[k].0).min(shots[k].1 - 1 - f);
            if held.worst.as_ref().is_none_or(|w| beside >= 2 && o.row.off > w.off) {
                held.worst = this();
            }
            if beside >= NEAR && inner[k].as_ref().is_none_or(|w| o.row.off > w.off) {
                inner[k] = this();
            }
            if keep.contains(&f) {
                held.kept.push((f, [real[i].clone(), mine[i].clone()]));
            }
        }
        at += n;
        last = all.pop();
        say(at - wants[0].first);
        if n < batch {
            break;
        }
    }
    let starts: Vec<usize> = shots.iter().map(|s| s.0.saturating_sub(wants[0].first)).collect();
    out.iter_mut().zip(late(&frames[0], &frames[1], &starts)).for_each(|(h, n)| h.late = n);
    // where ours is still in the shot before or already in the next one, a frame tells nothing of this shot
    for k in 0..out.len() {
        if (out[k].late > 0 || out.get(k + 1).is_some_and(|h| h.late < 0)) && inner[k].is_some() {
            out[k].worst = inner[k].take();
        }
        let a = starts[k].min(frames[0].len());
        let b = (a + out[k].rows.len()).min(frames[0].len());
        out[k].beat = [0, 1].map(|i| beat(&frames[i][a..b], wants[0].fps));
    }
    Ok(out)
}

/// Means over a shot.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Sum {
    pub off: f32,
    pub same: f32,
    pub other: f32,
    pub form: f32,
}

impl Sum {
    pub fn text(&self) -> String {
        format!("pixels {:.1} off, {:.0}% the same, {:.0}% plainly other, form {:.2}", self.off, self.same * 100.0, self.other * 100.0, self.form)
    }
}

impl Held {
    /// Nothing compared yet, from this frame on.
    pub fn none(first: usize) -> Held {
        Held { rows: vec![], first, worst: None, graphs: [Graph::default(), Graph::default()], late: 0, kept: vec![], beat: [None; 2] }
    }

    pub fn sum(&self) -> Option<Sum> {
        let n = self.rows.len() as f32;
        let mean = |f: fn(&Row) -> f32| self.rows.iter().map(f).sum::<f32>() / n;
        (n > 0.0).then(|| Sum { off: mean(|r| r.off), same: mean(|r| r.same), other: mean(|r| r.other), form: mean(|r| r.form) })
    }

    /// The field that is furthest off over the shot, and how ours is there.
    fn place(&self) -> Option<(usize, String)> {
        let n = self.rows.len() as f32;
        let mean = |k: usize| self.rows.iter().map(|r| r.fields[k].1).sum::<f32>() / n;
        let k = (0..12).max_by(|a, b| mean(*a).total_cmp(&mean(*b)))?;
        let d: [f32; 3] = std::array::from_fn(|c| self.rows.iter().map(|r| r.fields[k].0[c]).sum::<f32>() / n);
        let mut how = vec![];
        if d[0].abs() > 2.0 {
            how.push(format!("{:.0} {}", d[0].abs(), if d[0] > 0.0 { "lighter" } else { "darker" }));
        }
        let [a, b] = [d[1], d[2]];
        if a.hypot(b) > 3.0 {
            let what = if b.abs() > a.abs() { if b > 0.0 { "yellower" } else { "bluer" } } else if a > 0.0 { "redder" } else { "greener" };
            how.push(format!("{:.0} {what}", a.hypot(b)));
        }
        if how.is_empty() {
            how.push("the same colours in other places".into());
        }
        Some((k, how.join(", ")))
    }

    /// How the picture of each moved over the shot: parts of the width and the height, and how much it grew. Only the frames that can be
    /// told in both count, so dust or a flash in one does not pass for a move; none when that is less than two of three.
    fn went(&self, w: usize, h: usize) -> Option<[[f64; 3]; 2]> {
        let clear: Vec<&[Step; 2]> = self.rows.iter().skip(1).map(|r| &r.steps).filter(|s| s[0].share > 0.5 && s[1].share > 0.5).collect();
        let sum = |k: usize, of: fn(&Step) -> f64| clear.iter().map(|s| of(&s[k])).sum::<f64>();
        (!clear.is_empty() && clear.len() * 3 > (self.rows.len() - 1) * 2)
            .then(|| [0, 1].map(|k| [sum(k, |s| s.dx) / w as f64, sum(k, |s| s.dy) / h as f64, sum(k, |s| s.scale.ln()).exp()]))
    }

    /// One line. `was`: the same numbers of the run before, how far off and how alike.
    pub fn text(&self, no: usize, fps: f64, was: Option<[f32; 2]>) -> Option<String> {
        let s = self.sum()?;
        let mut t = format!("{no}: {}", s.text());
        if let Some([off, form]) = was {
            let better = s.off < off - 0.15;
            let worse = s.off > off + 0.15;
            t += &format!(" ({}, was {off:.1}, form {form:.2})", if better { "better" } else if worse { "worse" } else { "as before" });
        }
        if self.late != 0 {
            let n = self.late.unsigned_abs();
            t += &format!("; ours begins {n} frame{} {}", if n == 1 { "" } else { "s" }, if self.late > 0 { "late" } else { "early" });
        }
        if let Some((k, how)) = self.place() {
            t += &format!("; most in the {}: ours {how}", place(k));
        }
        if let Some(w) = self.worst.as_ref().filter(|_| self.rows.len() > 1) {
            t += &format!("; worst at {:.2} s ({:.1})", w.frame as f64 / fps, w.off);
            if let Some([a, b]) = self.went(w.real.w, w.real.h) {
                let mut other = vec![];
                for (i, (plus, minus)) in [("right", "left"), ("down", "up")].into_iter().enumerate() {
                    if (a[i] - b[i]).abs() > 0.03 {
                        let say = |x: f64| format!("{:.0}% {}", x.abs() * 100.0, if x > 0.0 { plus } else { minus });
                        other.push(format!("moves {}, ours {}", say(a[i]), say(b[i])));
                    }
                }
                if (a[2] / b[2]).ln().abs() > 0.04 {
                    other.push(format!("grows {:.2}x, ours {:.2}x", a[2], b[2]));
                }
                if !other.is_empty() {
                    t += &format!("; the real picture {}", other.join(", "));
                }
            }
        }
        Some(t)
    }
}

/// `vs.csv`: a line for every frame.
pub fn table(all: &[Held], fps: f64) -> String {
    let mut t = String::from("frame,second,shot,pixels_off,same,other,form,light_off,worst_field,worst_field_off\n");
    for (k, h) in all.iter().enumerate() {
        for (i, r) in h.rows.iter().enumerate() {
            let light = r.fields.iter().map(|f| f.0[0]).sum::<f32>() / 12.0;
            let worst = (0..12).max_by(|a, b| r.fields[*a].1.total_cmp(&r.fields[*b].1)).unwrap_or(0);
            t += &format!(
                "{},{:.3},{},{:.2},{:.3},{:.3},{:.3},{:.1},{},{:.1}\n",
                h.first + i, (h.first + i) as f64 / fps, k + 1, r.off, r.same, r.other, r.form, light, place(worst), r.fields[worst].1
            );
        }
    }
    t
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wall(shift: usize, dark: u8) -> Shown {
        let (w, h) = (480, 270);
        let px = (0..w * h).map(|i| {
            let (x, y) = (i % w + shift, i / w);
            let k = 60 + ((x / 17 * 37 + y / 13 * 53 + (x / 17) * (y / 13) * 11) % 120) as u8;
            if x < 240 + shift && y > 180 { [k.saturating_sub(dark), k.saturating_sub(dark), k.saturating_sub(dark)] } else { [k; 3] }
        });
        Shown { w, h, px: px.collect() }
    }

    #[test]
    fn the_same_picture_is_the_same_and_a_dark_corner_is_named() {
        let a = wall(0, 0);
        let s = picture(&a, &a, 0).sum().unwrap();
        assert!(s.off == 0.0 && s.same == 1.0 && s.other == 0.0 && s.form > 0.999, "{s:?}");
        let h = picture(&a, &wall(0, 50), 0);
        let t = h.text(1, 25.0, Some([9.0, 0.5])).unwrap();
        let s = h.sum().unwrap();
        assert!((1.0..5.0).contains(&s.off) && s.other > 0.1 && s.same > 0.8, "{s:?}");
        assert!(t.contains("better, was 9.0") && t.contains("most in the lower") && t.contains("left") && t.contains("darker"), "{t}");
        assert!(picture(&a, &wall(9, 0), 0).sum().unwrap().form < 0.6);
        assert!(table(&[h], 25.0).lines().nth(1).unwrap().starts_with("0,0.000,1,"));
    }

    #[test]
    fn a_camera_that_goes_the_wrong_way_is_told() {
        let labs = Labs::default();
        let mut rows = vec![];
        let mut last: Option<One> = None;
        for i in 0..14 {
            let mut o = one(&wall(i * 3, 0), &wall(0, 0), &labs);
            if let Some(p) = &last {
                o.row.steps = [0, 1].map(|k| after(&p.both[k], &o.both[k], POINTS).1);
            }
            rows.push(o.row.clone());
            last = Some(o);
        }
        // a frame full of dust does not count
        rows[5].steps[1] = Step { dx: 300.0, share: 0.2, ..Step::STILL };
        let worst = Worst { frame: 9, off: 9.0, real: wall(0, 0), mine: wall(0, 0), far: vec![] };
        let h = Held { worst: Some(worst), rows, late: 3, ..Held::none(0) };
        let t = h.text(2, 25.0, None).unwrap();
        assert!(t.contains("the real picture moves") && t.contains("% left, ours 0%") && t.contains("; ours begins 3 frames late; "), "{t}");
    }

    #[test]
    fn a_cut_at_another_frame_is_told() {
        let film = |cuts: &[usize]| -> Vec<Frame> {
            let one = |i| if cuts.contains(&i) { (18.0, 0.0) } else { (1.5, 0.9) };
            let still = read(&wall(0, 0), &Labs::default()).frame;
            // each shot has another light, or a cut would be a flash
            let light = |i| [20.0 * cuts.iter().filter(|c| **c <= i).count() as f32; 3];
            (0..200).map(|i| (light(i), one(i))).map(|(light, (change, share))| Frame { light, change, step: Step { share, ..Step::STILL }, ..still }).collect()
        };
        let real = film(&[50, 100, 150]);
        let at = [0, 50, 100, 150];
        assert_eq!(late(&real, &real, &at), [0; 4]);
        assert_eq!(late(&real, &film(&[53, 100, 146]), &at), [0, 3, 0, -4]);
        // no cut of ours is near, or the real one has none there
        assert_eq!(late(&real, &film(&[80]), &at), [0; 4]);
        assert_eq!(late(&film(&[50, 100]), &film(&[50, 100, 144]), &at), [0; 4]);
    }
}
