// SPDX-FileCopyrightText: 2026 Hyperbond Studio Pte. Ltd.
// SPDX-License-Identifier: GPL-2.0-or-later
//! What is read from a film once and kept: its shots, the numbers of its frames, and what the networks say of one picture of each
//! part. Another lens, another height or a comparison then reads nothing again.
use crate::eye::Raw;
use crate::frames::{fitted, measure, still, Film, Frame, Graph, Want, BINS, NUMBERS, SIDE, TINTS};
use crate::glass::Glass;
use crate::walk::Pairs;
use kiln_depth::{Depth, Nets, Sight};
use kiln_io::photo;
use kiln_io::reel::{shots, From};
use kiln_io::seen::{load_in, whole, window_in, At, Shown, WIDE};
use kiln_track::video::Clip;
use rayon::prelude::*;
use serde_json::{json, Value};
use std::path::Path;

/// Most seconds and most parts that are read at once.
const LONG: f64 = 180.0;
const MOST: usize = 40;
/// What a kept scan holds: another number is read anew.
const KIND: u32 = 2;
/// A piece of a shot that is shorter gets no picture of its own, seconds.
const SHORT: f64 = 0.8;

/// A shot, or a piece of a long one that shows something else.
#[derive(Clone, Debug, PartialEq)]
pub struct Part {
    /// Its first frame, and the one after its last, counted from the start of the film.
    pub a: usize,
    pub b: usize,
    /// The shot of the part before it goes on.
    pub on: bool,
    /// The frame that stands for it: sharp, and near its middle.
    pub key: usize,
    /// The colours of all its frames.
    pub graph: Graph,
    pub raw: Option<Raw>,
    /// What lens and film add to its picture.
    pub glass: Option<Glass>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Scan {
    pub film: bool,
    pub fps: f64,
    /// Pixels of the whole frame, bars and all, and which part of it is the film ([`kiln_io::seen::window`]).
    pub full: [usize; 2],
    pub keep: [f64; 4],
    /// Number of the first frame that was read.
    pub first: usize,
    pub frames: Vec<Frame>,
    /// The points followed into each frame, from the one before it.
    pub pairs: Vec<Pairs>,
    pub parts: Vec<Part>,
    /// From this second on it was not read.
    pub more: Option<f64>,
    /// Whether the film has sound.
    pub sound: Option<bool>,
}

/// The sharpest frame of the inner part that is no dark moment; the middle one if all are alike.
fn key(v: &[Frame]) -> usize {
    let n = v.len();
    let inner = n / 5..(n - n / 5).max(n / 5 + 1);
    let mut light: Vec<f32> = v[inner.clone()].iter().map(|f| f.light[1]).collect();
    light.sort_unstable_by(f32::total_cmp);
    let least = 0.6 * light[light.len() / 2];
    let good = |i: usize| v[i].sharp * (1.0 - 0.3 * (2.0 * i as f32 / n as f32 - 1.0).abs());
    inner.filter(|i| v[*i].light[1] >= least).max_by(|a, b| good(*a).total_cmp(&good(*b))).unwrap_or(n / 2)
}

/// Cuts from one view of a place to another, which small pictures do not show as cuts: all changes at once, no point goes on, and
/// before and after it the film is calm. A flash is none: soon after it all is as it was.
pub fn jumps(v: &[Frame]) -> Vec<usize> {
    let one = |i: &usize| {
        let i = *i;
        let mut near: Vec<f32> = (i.saturating_sub(6).max(1)..(i + 7).min(v.len())).filter(|k| *k != i).map(|k| v[k].change).collect();
        near.sort_unstable_by(f32::total_cmp);
        let calm = near.get(near.len() / 2).copied().unwrap_or(0.0);
        let beside = v.get(i + 1).map_or(0.0, |f| f.change).max(v[i - 1].change);
        // where nothing was followed before it either, only more of a change says it
        let least = if v[i - 1].step.share > 0.3 { 6.0 } else { 12.0 };
        v[i].step.share < 0.15 && v[i].change > (2.5 * calm).max(least) && beside < 0.6 * v[i].change
    };
    let all: Vec<usize> = (2..v.len()).filter(one).collect();
    let flash = |i: usize, j: usize| {
        let (a, b) = (&v[i - 1], &v[j]);
        let light = a.light.iter().zip(&b.light).all(|(a, b)| (a - b).abs() < 3.0);
        j - i <= 8 && light && a.tint.iter().zip(&b.tint).all(|(a, b)| (a - b).abs() < 2.0)
    };
    let alone = |k: usize| !(k > 0 && flash(all[k - 1], all[k])) && !(k + 1 < all.len() && flash(all[k], all[k + 1]));
    (0..all.len()).filter(|k| alone(*k)).map(|k| all[k]).collect()
}

/// The middle of each black moment of three frames or more: what comes out of it is a new shot.
fn blacks(v: &[Frame]) -> Vec<usize> {
    let (mut out, mut i) = (vec![], 0);
    while i < v.len() {
        let end = (i..v.len()).find(|k| v[*k].light[2] >= 1.0).unwrap_or(v.len());
        if end - i >= 3 && i > 0 && end < v.len() {
            out.push((i + end) / 2);
        }
        i = end + 1;
    }
    out
}

/// Where the parts of the frames `v` start, and whether the shot before goes on: `starts` with the cuts `more`, without pieces of a
/// shot under `least` frames, and none that is only black.
fn pieces(mut starts: Vec<(usize, bool)>, more: &[usize], v: &[Frame], least: usize) -> Vec<(usize, bool)> {
    for i in more {
        if !starts.iter().any(|s| !s.1 && s.0.abs_diff(*i) <= 3) {
            starts.push((*i, false));
        }
    }
    starts.sort_unstable();
    starts.dedup_by_key(|s| s.0);
    // black before a shot, and the moment in which its light comes, belong to it; black at the end to the last one
    let dark = |a: usize, b: usize| {
        let mut l: Vec<f32> = v[a..b].iter().map(|f| f.light[2]).collect();
        l.sort_unstable_by(f32::total_cmp);
        let mid = l[l.len() / 2];
        mid < 1.5 || (mid < 5.0 && b - a < least)
    };
    let mut k = 1;
    while k < starts.len() {
        if !starts[k].1 && dark(starts[k - 1].0, starts[k].0) {
            starts[k - 1].1 = false;
            starts.remove(k);
        } else {
            k += 1;
        }
    }
    if starts.len() > 1 && dark(starts[starts.len() - 1].0, v.len()) {
        starts.pop();
    }
    let mut out: Vec<(usize, bool)> = vec![];
    for (k, s) in starts.iter().enumerate() {
        let cut = starts[k + 1..].iter().find(|s| !s.1).map_or(v.len(), |s| s.0);
        let short = s.1 && (cut - s.0 < least || out.last().is_some_and(|o| s.0 - o.0 < least));
        if !short {
            out.push(*s);
        }
    }
    out
}

impl Scan {
    /// Reads a film, or one picture. `at`: only these seconds; `crop`: this part of the frame instead of what lies between bars.
    pub fn new(path: &Path, at: Option<[f64; 2]>, crop: Option<[f64; 4]>, say: &(dyn Fn(&str) + Sync)) -> Result<Scan, String> {
        if !path.to_str().is_some_and(kiln_io::pano::film) {
            let (s, keep) = load_in(path, At(at.map(|[a, b]| (a, b))), crop)?;
            let p = std::fs::read(path).map_err(|e| e.to_string()).and_then(|b| photo::open(&b))?;
            let (frame, graph) = still(&s[0]);
            let part = Part { a: 0, b: 1, on: false, key: 0, graph, raw: None, glass: None };
            return Ok(Scan {
                film: false,
                fps: 25.0,
                full: [p.w, p.h],
                keep,
                first: 0,
                frames: vec![frame],
                pairs: vec![vec![]],
                parts: vec![part],
                more: None,
                sound: None,
            });
        }
        let clip = Clip::of(path).map_err(|e| e.to_string())?;
        let [a, b] = at.unwrap_or([0.0, f64::MAX]);
        let long = if clip.long > 0.0 { clip.long } else { LONG };
        if a >= long {
            return Err(format!("at={a}: the film is {long:.1} s long"));
        }
        let end = b.min(long).min(a + LONG);
        let keep = crop.unwrap_or_else(|| window_in(path, clip.long));
        let first = (a * clip.fps).round() as usize;
        // the length a file tells may be a little short
        let count = ((end - a) * clip.fps).round() as usize + if end == long { 3 } else { 0 };
        let want = Want { fps: clip.fps, first, count: count.max(1), keep, size: fitted(&clip, keep, SIDE) };
        let tell = |n: usize| say(&format!("read {n} of {count} frames"));
        let m = measure(path, &want, &tell)?;
        let n = m.frames.len();
        let mut starts: Vec<(usize, bool)> = vec![(0, false)];
        for (k, begins) in shots(m.small, m.rate).into_iter().skip(1) {
            let frame = |k: f64| ((k * clip.fps / m.rate).round().max(1.0) as usize).min(n - 1);
            let k = k as f64;
            let i = match begins {
                // the small pictures only say it to a twelfth of a second
                From::Cut => (frame(k - 1.5)..=frame(k + 1.0)).max_by(|a, b| m.frames[*a].change.total_cmp(&m.frames[*b].change)).unwrap_or(0),
                _ => frame(k),
            };
            if i > starts[starts.len() - 1].0 {
                starts.push((i, begins == From::On));
            }
        }
        let more = [jumps(&m.frames), blacks(&m.frames)].concat();
        let mut starts = pieces(starts, &more, &m.frames, (SHORT * clip.fps) as usize);
        let mut more = (b.min(long) - end > 0.5).then_some(end);
        let (mut frames, mut pairs) = (m.frames, m.pairs);
        if starts.len() > MOST {
            frames.truncate(starts[MOST].0);
            pairs.truncate(starts[MOST].0);
            more = Some((first + frames.len()) as f64 / clip.fps);
            starts.truncate(MOST);
        }
        let ends: Vec<usize> = starts.iter().skip(1).map(|s| s.0).chain([frames.len()]).collect();
        let part = |(&(a, on), &b): (&(usize, bool), &usize)| {
            let mut graph = Graph::default();
            m.graphs[a..b].iter().for_each(|g| graph.join(g));
            Part { a: first + a, b: first + b, on, key: first + a + key(&frames[a..b]), graph, raw: None, glass: None }
        };
        let parts = starts.iter().zip(&ends).map(part).collect();
        Ok(Scan { film: true, fps: clip.fps, full: clip.full, keep, first, frames, pairs, parts, more, sound: Some(clip.sound) })
    }

    fn clip(&self) -> Clip {
        Clip { full: self.full, fps: self.fps, long: 0.0, sound: false }
    }

    /// Size of the film without the bars around it, the longer side at most `side`.
    pub fn size(&self, side: usize) -> [usize; 2] {
        fitted(&self.clip(), self.keep, side)
    }

    /// Frame `i` of the film, its longer side at most `side`.
    pub fn frame(&self, path: &Path, i: usize, side: usize) -> Result<Shown, String> {
        if !self.film {
            return if side == WIDE { Ok(load_in(path, At(None), Some(self.keep))?.0.remove(0)) } else { Ok(whole(path)?.cut(self.keep).fit(self.size(side)[0])) };
        }
        let want = Want { fps: self.fps, first: i, count: 1, keep: self.keep, size: self.size(side) };
        Film::open(path, &want)?.next(1).pop().ok_or_else(|| format!("{}: there is no picture at frame {i}", path.display()))
    }

    /// The pictures that stand for these parts. What lens and film add is seen only in the film's own pixels, so it is measured here.
    pub fn keys(&mut self, path: &Path, parts: std::ops::Range<usize>) -> Result<Vec<Shown>, String> {
        let me = &*self;
        let one = |p: &Part| -> Result<(Shown, Option<Glass>), String> {
            let full = if p.glass.is_none() { me.frame(path, p.key, usize::MAX).ok() } else { None };
            let glass = p.glass.or_else(|| full.as_ref().map(Glass::of));
            let seen = match full {
                Some(s) if me.film => s.fit(me.size(WIDE)[0]),
                _ => me.frame(path, p.key, WIDE)?,
            };
            Ok((seen, glass))
        };
        let all: Vec<(Shown, Option<Glass>)> = self.parts[parts.clone()].par_iter().map(one).collect::<Result<_, _>>()?;
        Ok(self.parts[parts].iter_mut().zip(all).map(|(p, (s, g))| { p.glass = g; s }).collect())
    }

    /// Asks the networks about every part they have not seen yet.
    pub fn ask(&mut self, nets: &Nets, keys: &[Shown], say: &(dyn Fn(&str) + Sync)) -> Result<(), String> {
        let (mut new, all): (Vec<&mut Part>, Vec<&Shown>) = self.parts.iter_mut().zip(keys).filter(|p| p.0.raw.is_none()).unzip();
        let n = all.len();
        let raw = Raw::of(nets, &all, &|i| say(&format!("depth and camera of {i} of {n} pictures")))?;
        new.iter_mut().zip(raw).for_each(|(p, r)| p.raw = Some(r));
        Ok(())
    }

    /// The shots: which parts each has.
    pub fn shots(&self) -> Vec<std::ops::Range<usize>> {
        let starts: Vec<usize> = (0..self.parts.len()).filter(|i| *i == 0 || !self.parts[*i].on).collect();
        starts.iter().zip(starts.iter().skip(1).chain([&self.parts.len()])).map(|(a, b)| *a..*b).collect()
    }

    /// Keeps it in a file. `of`: what it is about; only the same opens it again.
    pub fn save(&self, to: &Path, of: &Value) -> Result<(), String> {
        let parts: Vec<Value> = self.parts.iter().map(|p| json!([p.a, p.b, p.on, p.key])).collect();
        let head = json!({"scan": KIND, "of": of, "film": self.film, "fps": self.fps, "full": self.full, "keep": self.keep, "first": self.first, "more": self.more, "sound": self.sound, "parts": parts});
        let mut b = format!("{head}\n").into_bytes();
        let mut put = |v: &[f32]| {
            b.extend((v.len() as u32).to_le_bytes());
            v.iter().for_each(|x| b.extend(x.to_le_bytes()));
        };
        put(self.frames.iter().map(Frame::numbers).collect::<Vec<_>>().as_flattened());
        put(&self.pairs.iter().map(|p| p.len() as f32).collect::<Vec<_>>());
        put(self.pairs.concat().as_flattened());
        for p in &self.parts {
            put(&p.graph.curves.as_flattened().iter().chain(&p.graph.tints).map(|n| *n as f32).collect::<Vec<_>>());
            put(&p.raw.as_ref().map_or(vec![], |r| r.depth.numbers()));
            put(&p.raw.as_ref().map_or(vec![], |r| r.sight.numbers()));
            put(&p.glass.map_or(vec![], |g| g.numbers()));
        }
        // whole or not at all
        let part = to.with_extension(format!("part{}", std::process::id()));
        std::fs::write(&part, b).and_then(|()| std::fs::rename(&part, to)).map_err(|e| format!("{}: {e}", to.display()))
    }

    pub fn open(from: &Path, of: &Value) -> Option<Scan> {
        let b = std::fs::read(from).ok()?;
        let end = b.iter().position(|c| *c == b'\n')?;
        let head: Value = serde_json::from_slice(&b[..end]).ok()?;
        if head["of"] != *of || head["scan"] != KIND {
            return None;
        }
        let mut rest = &b[end + 1..];
        let mut next = || -> Option<Vec<f32>> {
            let (n, b) = rest.split_first_chunk::<4>()?;
            let (v, b) = b.split_at_checked(u32::from_le_bytes(*n) as usize * 4)?;
            rest = b;
            Some(v.as_chunks::<4>().0.iter().map(|x| f32::from_le_bytes(*x)).collect())
        };
        let num = |v: &Value| v.as_u64().map(|n| n as usize);
        let frames: Vec<Frame> = next()?.as_chunks::<NUMBERS>().0.iter().map(Frame::of).collect();
        let (counts, all) = (next()?, next()?);
        let mut all = all.as_chunks::<4>().0;
        let mut pairs = Vec::with_capacity(counts.len());
        for n in counts {
            let (a, b) = all.split_at_checked(n as usize)?;
            pairs.push(a.to_vec());
            all = b;
        }
        if pairs.len() != frames.len() {
            return None;
        }
        let mut parts = vec![];
        for p in head["parts"].as_array()? {
            let g = next()?;
            if g.len() != 4 * BINS + TINTS * TINTS {
                return None;
            }
            let count = |x: &f32| *x as u32;
            let graph = Graph { curves: std::array::from_fn(|k| std::array::from_fn(|i| count(&g[k * BINS + i]))), tints: g[4 * BINS..].iter().map(count).collect() };
            let raw = Depth::of(&next()?).zip(Sight::of(&next()?)).map(|(depth, sight)| Raw { depth, sight });
            let glass = Glass::from(&next()?);
            parts.push(Part { a: num(&p[0])?, b: num(&p[1])?, on: p[2].as_bool()?, key: num(&p[3])?, graph, raw, glass });
        }
        let full = &head["full"];
        let keep: Vec<f64> = head["keep"].as_array()?.iter().filter_map(Value::as_f64).collect();
        Some(Scan {
            film: head["film"].as_bool()?,
            fps: head["fps"].as_f64()?,
            full: [num(&full[0])?, num(&full[1])?],
            keep: keep.try_into().ok()?,
            first: num(&head["first"])?,
            frames,
            pairs,
            parts,
            more: head["more"].as_f64(),
            sound: head["sound"].as_bool(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::way::Step;

    fn frame(light: f32, sharp: f32) -> Frame {
        Frame { light: [light / 2.0, light, light * 1.5], tint: [0.0; 2], strength: 5.0, change: 1.0, sharp, step: Step::STILL }
    }

    #[test]
    fn a_sharp_frame_near_the_middle_stands_for_a_part() {
        let mut v = vec![frame(40.0, 5.0); 50];
        assert_eq!(key(&v), 25);
        v[31].sharp = 8.0;
        assert_eq!(key(&v), 31);
        // sharper, but a dark moment, and at the edge
        (v[20], v[2]) = (frame(9.0, 30.0), frame(40.0, 30.0));
        assert_eq!(key(&v), 31);
        assert_eq!([key(&v[..1]), key(&v[..2])], [0, 1]);
    }

    /// Frames that change this much, `share` of their points followed.
    fn film(v: &[(f32, f64)]) -> Vec<Frame> {
        v.iter().map(|(change, share)| Frame { change: *change, step: Step { share: *share, ..Step::STILL }, ..frame(40.0, 5.0) }).collect()
    }

    #[test]
    fn a_cut_that_keeps_the_place_is_found_and_a_flash_is_none() {
        // measured: a pan, then a step ahead in the same yard
        let mut v = vec![(4.8, 1.0); 60];
        v.push((17.8, 0.0));
        v.extend([(1.7, 0.64); 30]);
        assert_eq!(jumps(&film(&v)), [60]);
        // a fast pan changes all of the picture for some frames and loses its points
        let mut v = vec![(2.0, 1.0); 30];
        v.extend([(9.0, 0.5), (17.0, 0.0), (21.0, 0.0), (19.0, 0.0), (8.0, 0.4)]);
        v.extend([(2.0, 1.0); 30]);
        assert_eq!(jumps(&film(&v)), [0; 0]);
        // one bright frame, and three of them: all is as it was
        for n in [1, 3] {
            let mut v = vec![(1.0, 1.0); 30];
            v.push((40.0, 0.0));
            v.extend(vec![(0.5, 0.0); n - 1]);
            v.push((40.0, 0.0));
            v.extend([(1.0, 1.0); 30]);
            assert_eq!(jumps(&film(&v)), [0; 0], "{n}");
        }
        // the same, but it is darker afterwards: two cuts, with a short picture between them
        let mut v = film(&[&[(1.0, 1.0); 30][..], &[(40.0, 0.0), (0.5, 1.0), (0.5, 1.0), (40.0, 0.0)], &[(1.0, 1.0); 30]].concat());
        v[33..].iter_mut().for_each(|f| f.light = [5.0, 11.0, 20.0]);
        assert_eq!(jumps(&v), [30, 33]);
    }

    #[test]
    fn pieces_that_a_cut_leaves_short_go() {
        let on = |i| (i, true);
        let cut = |i| (i, false);
        // the yard: pieces at 70 and 178 of a shot, cuts at 60 and 180 that were missed, one at 120 that is known
        let v = vec![frame(40.0, 5.0); 240];
        assert_eq!(pieces(vec![cut(0), on(70), cut(120), on(178)], &[60, 121, 180], &v, 19), [cut(0), cut(60), cut(120), cut(180)]);
        // a long piece stays, one just before the end does not
        assert_eq!(pieces(vec![cut(0), on(50), on(100), on(230)], &[], &v, 19), [cut(0), on(50), on(100)]);
        assert_eq!(pieces(vec![cut(0), on(50)], &[50], &v, 19), [cut(0), cut(50)]);
    }

    #[test]
    fn black_belongs_to_the_shot_that_comes_out_of_it() {
        let cut = |i| (i, false);
        let film = |v: &[(f32, usize)]| -> Vec<Frame> { v.iter().flat_map(|(light, n)| vec![frame(*light, 5.0); *n]).collect() };
        // a shot whose light comes in four frames: the small pictures see a second cut in it
        let v = film(&[(40.0, 76), (2.0, 4), (15.0, 160)]);
        assert_eq!(pieces(vec![cut(0), cut(76), cut(80)], &blacks(&v), &v, 24), [cut(0), cut(76)]);
        // out into black and in again: a new shot though no cut was seen
        let v = film(&[(40.0, 100), (9.0, 5), (0.0, 11), (9.0, 5), (40.0, 119)]);
        assert_eq!(blacks(&v), [110]);
        assert_eq!(pieces(vec![cut(0)], &blacks(&v), &v, 24), [cut(0), cut(110)]);
        // a cut to black, then the light comes: it starts with the black
        let v = film(&[(40.0, 100), (0.0, 16), (9.0, 7), (40.0, 117)]);
        assert_eq!(pieces(vec![cut(0), cut(100), cut(123)], &blacks(&v), &v, 24), [cut(0), cut(100)]);
        // black at both ends is no shot, and a dark one that lasts is one
        let v = film(&[(0.0, 30), (40.0, 100), (2.5, 80), (0.0, 30)]);
        assert_eq!(blacks(&v), [0; 0]);
        assert_eq!(pieces(vec![cut(0), cut(30), cut(130), cut(210)], &blacks(&v), &v, 24), [cut(0), cut(130)]);
    }

    #[test]
    fn a_kept_scan_is_the_same_and_only_about_its_film() {
        let mut graph = Graph::default();
        graph.add([200, 30, 90], [44.0, 60.0, 5.0]);
        let depth = Depth { w: 2, h: 1, z: vec![1.5, 2.5], sure: vec![1.0, 1.2], fov: 60.0 };
        let sight = Sight::of(&[1.0, 1.0, 0.5, 0.0, -1.0, 0.9, 0.1, 0.8]).unwrap();
        let one = Part { a: 10, b: 30, on: false, key: 21, graph: graph.clone(), raw: Some(Raw { depth, sight }), glass: Some(Glass { corners: [0.5, 0.25, 0.0, 0.125], ..Glass::default() }) };
        let parts = vec![one, Part { a: 30, b: 35, on: true, key: 32, graph, raw: None, glass: None }];
        let mut pairs = vec![vec![[1.5, 2.0, 3.25, 4.0]; 3]; 25];
        pairs[4].clear();
        let keep = [0.0, 0.125, 1.0, 0.75];
        let s = Scan { film: true, fps: 24000.0 / 1001.0, full: [1920, 1080], keep, first: 10, frames: vec![frame(40.0, 5.0); 25], pairs, parts, more: Some(3.5), sound: Some(false) };
        let to = std::env::temp_dir().join(format!("kiln-ref-scan-{}", std::process::id()));
        let of = json!({"film": "a.mp4", "bytes": 12});
        s.save(&to, &of).unwrap();
        assert_eq!(Scan::open(&to, &of), Some(s.clone()));
        assert_eq!(Scan::open(&to, &json!({"film": "a.mp4", "bytes": 13})), None);
        assert!(s.shots().len() == 1 && s.shots()[0] == (0..2) && Scan { parts: vec![], ..s.clone() }.shots().is_empty());
        let b = std::fs::read(&to).unwrap();
        std::fs::write(&to, &b[..b.len() - 9]).unwrap();
        assert_eq!(Scan::open(&to, &of), None);
        std::fs::remove_file(&to).unwrap();
    }
}
