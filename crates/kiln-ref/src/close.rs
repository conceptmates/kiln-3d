// SPDX-FileCopyrightText: 2026 Hyperbond Studio Pte. Ltd.
// SPDX-License-Identifier: GPL-2.0-or-later
//! The worst shots once more, from near. That a pixel is off does not say why: here the outlines of both are laid on each other at three
//! moments, the networks look at ours as they looked at the real one, and the piece that is furthest off stands beside the real one in
//! its own pixels. And any piece of the picture that somebody asks for.
use crate::eye::{Beside, Eye, Raw};
use crate::frames::{fitted, Film, Labs, Want};
use crate::glass::Glass;
use crate::lay::{self, lay, Lie};
use crate::pair::{self, Held};
use crate::scan::Scan;
use crate::sheet::{self, Page};
use kiln_depth::Nets;
use kiln_io::seen::{Look, Shown, WIDE};
use kiln_track::video::Clip;
use rayon::prelude::*;
use std::path::Path;

/// So many shots are looked at from near, and in so many what lens and film add is measured.
pub const NEAR: usize = 3;
const GLASS: usize = 8;
/// Pixels of the worst piece on the sheet, and how wide it is in parts of the picture's longer side.
const PIECE: [usize; 2] = [237, 202];
const PART: f64 = 0.125;

/// Where the pictures of ours come from.
pub struct Ours<'a> {
    pub path: &'a Path,
    pub clip: Clip,
    /// The part of its frame that shows what the real film shows.
    pub keep: [f64; 4],
    /// Frame of the real film that its first one belongs to.
    pub first: usize,
    /// A film, not one picture.
    pub moving: bool,
}

impl Ours<'_> {
    /// Its picture at frame `f` of the real film, in its own pixels.
    fn frame(&self, fps: f64, f: usize) -> Result<Shown, String> {
        let want = Want { fps, first: f.saturating_sub(self.first), count: 1, keep: self.keep, size: fitted(&self.clip, self.keep, usize::MAX) };
        Film::open(self.path, &want)?.next(1).pop().ok_or_else(|| format!("{}: it has no picture {:.2} s from its start", self.path.display(), f.saturating_sub(self.first) as f64 / fps))
    }
}

/// The frames that are laid on each other: those the scan was made of, and one near the start and the end of each shot.
pub fn moments(scan: &Scan) -> Vec<usize> {
    let shots = scan.shots().into_iter().map(|r| (scan.parts[r.start].a, scan.parts[r.end - 1].b)).filter(|(a, b)| b - a >= 12);
    scan.parts.iter().map(|p| p.key).chain(shots.flat_map(|(a, b)| [a + 2, b - 3])).collect()
}

/// One shot seen from near.
pub struct Close {
    pub shot: usize,
    /// The moment the pictures are of, a frame of the real film.
    pub frame: usize,
    both: [Shown; 2],
    lie: Option<Lie>,
    /// How ours lies near the start or the end of the shot, where that is not how it lies at the moment itself.
    ends: Vec<(&'static str, Lie)>,
    /// The real one and ours as the networks see them.
    eyes: Option<([Eye; 2], Beside)>,
    piece: Option<[Shown; 2]>,
}

/// The corner and the size, in parts of the picture, of the piece that is furthest off.
fn worst(real: &Shown, mine: &Shown) -> [f64; 4] {
    let (w, h) = (real.w, real.h);
    let labs = Labs::default();
    let wide = (w.max(h) as f64 * PART) as usize;
    let (a, b) = (wide.clamp(1, w), (wide * PIECE[1] / PIECE[0]).clamp(1, h));
    // each entry: all that is off above it and to the left
    let mut sum = vec![0.0f64; (w + 1) * (h + 1)];
    for y in 0..h {
        let mut row = 0.0;
        for x in 0..w {
            let (p, q) = (labs.of(real.px[y * w + x]), labs.of(mine.px[y * w + x]));
            row += f64::from((0..3).map(|k| (p[k] - q[k]).powi(2)).sum::<f32>().sqrt());
            sum[(y + 1) * (w + 1) + x + 1] = sum[y * (w + 1) + x + 1] + row;
        }
    }
    let off = |x: usize, y: usize| sum[(y + b) * (w + 1) + x + a] + sum[y * (w + 1) + x] - sum[y * (w + 1) + x + a] - sum[(y + b) * (w + 1) + x];
    let all = (0..=h - b).step_by(4).flat_map(|y| (0..=w - a).step_by(4).map(move |x| (x, y)));
    let (x, y) = all.max_by(|p, q| off(p.0, p.1).total_cmp(&off(q.0, q.1))).unwrap_or((0, 0));
    [x as f64 / w as f64, y as f64 / h as f64, a as f64 / w as f64, b as f64 / h as f64]
}

/// Looks at the shots `order` of what was compared, the worst first. Also what lens and film add to some of them, the real one and ours.
#[allow(clippy::type_complexity)]
pub fn look(scan: &Scan, film: &Path, ours: &Ours, nets: Option<&Nets>, held: &[Held], order: &[usize]) -> Result<(Vec<Close>, Vec<(Glass, Glass)>), String> {
    let shots = scan.shots();
    let one = |(n, k): (usize, &usize)| -> Result<Option<(Option<Close>, usize, Option<Glass>, [Shown; 2])>, String> {
        let h = &held[*k];
        let at = h.worst.as_ref().map_or(h.first, |w| w.frame);
        // the piece of the shot that is furthest off, at the moment that stands for it
        let j = shots[*k].clone().find(|j| (scan.parts[*j].a..scan.parts[*j].b).contains(&at)).unwrap_or(shots[*k].start);
        let key = scan.parts[j].key;
        let Some((frame, both)) = h.kept.iter().min_by_key(|(f, _)| (*f != key, f.abs_diff(at))) else { return Ok(None) };
        let own = ours.frame(scan.fps, *frame)?;
        // what lens and film add was measured in the real film at that moment alone
        let glass = (*frame == key).then(|| Glass::of(&own));
        if n >= NEAR {
            return Ok(Some((None, j, glass, both.clone())));
        }
        let real = scan.frame(film, *frame, usize::MAX)?;
        let lie = lay(&both[0], &both[1]);
        let mut ends = vec![];
        let (a, b) = (scan.parts[shots[*k].start].a, scan.parts[shots[*k].end - 1].b);
        for (f, name) in [(a + 2, "its start"), (b.saturating_sub(3), "its end")] {
            let there = h.kept.iter().find(|p| p.0 == f && f != *frame).and_then(|p| lay(&p.1[0], &p.1[1]));
            ends.extend(there.filter(|l| lie.as_ref().is_none_or(|o| l.other(o))).map(|l| (name, l)));
        }
        let place = worst(&both[0], &both[1]);
        let piece = Some([real.cut(place), own.cut(place)]);
        let wide = [real, own].map(|s| s.fit(scan.size(WIDE)[0]));
        Ok(Some((Some(Close { shot: *k, frame: *frame, both: both.clone(), lie, ends, eyes: None, piece }), j, glass, wide)))
    };
    let mut all: Vec<_> = order.iter().take(GLASS).enumerate().collect::<Vec<_>>().into_par_iter().map(one).collect::<Result<Vec<_>, _>>()?.into_iter().flatten().collect();
    let glass = all.iter().filter_map(|a| scan.parts[a.1].glass.zip(a.2)).collect();
    if let Some(nets) = nets {
        // the networks know the real one already, at the frame its scan was made of
        let seen: Vec<usize> = (0..all.len()).filter(|i| all[*i].0.as_ref().is_some_and(|c| c.frame == scan.parts[all[*i].1].key) && scan.parts[all[*i].1].raw.is_some()).collect();
        let mine: Vec<&Shown> = seen.iter().map(|i| &all[*i].3[1]).collect();
        let raws = Raw::of(nets, &mine, &|_| ())?;
        for (i, raw) in seen.into_iter().zip(raws) {
            let Some(real) = &scan.parts[all[i].1].raw else { continue };
            // each with the lens it seems to have: what the networks get wrong they get wrong twice
            let [r, m] = &all[i].3;
            let (one, two) = (real.lens(r.w, r.h), raw.lens(m.w, m.h));
            let eyes = [Eye::of(real, r, one[0])?, Eye::of(&raw, m, two[0])?];
            let mut beside = Beside::of(&eyes[0], &eyes[1], one[1].max(two[1]));
            if let Some(c) = &mut all[i].0 {
                let h = &held[c.shot];
                if let Some(row) = c.frame.checked_sub(h.first).and_then(|k| h.rows.get(k)) {
                    beside.trust(|k| row.fields[k].1);
                }
                c.eyes = Some((eyes, beside));
            }
        }
    }
    Ok((all.into_iter().filter_map(|a| a.0).collect(), glass))
}

impl Close {
    /// Another place, turn or lens of the camera makes far more of the outlines meet.
    pub fn aside(&self) -> bool {
        self.lie.as_ref().is_some_and(|l| l.meet[1] > l.meet[0] + 0.1)
    }

    /// What there is to say, a line each. `at`: the second it is about.
    pub fn text(&self, at: Option<f64>) -> Vec<String> {
        let high = self.both[0].h as f32 / self.both[0].w as f32;
        let beside = self.eyes.as_ref().map(|e| &e.1);
        let half = self.eyes.as_ref().map(|e| e.0[0].half[0] as f32);
        let mut t = at.map_or(String::new(), |s| format!("at {s:.2} s "));
        t += &self.lie.as_ref().map_or("the outlines have too little in common to lay ours on the real ones".into(), |l| l.text(half, high, beside.is_none_or(|b| !b.lens())));
        for (name, l) in &self.ends {
            let off = l.off(high);
            t += &format!("; near {name} {}", if off.is_empty() { "it lies where it must".into() } else { format!("it is {}", off.join(", ")) });
        }
        let mut out = vec![t];
        out.extend(beside.map(|b| b.text(self.lie.as_ref().map(|l| l.large), self.lie.as_ref().is_some_and(|l| l.met(high)))).filter(|t| !t.is_empty()));
        out
    }

    /// Its row on the sheet, pictures of `w` x `h`.
    pub fn row(&self, w: usize, h: usize) -> (String, Vec<Page>) {
        let mut t = format!("SHOT {} FROM NEAR: OUTLINES, REAL CYAN, OURS RED, BOTH WHITE", self.shot + 1);
        let mut v = vec![lay::sheet(&self.both[0], &self.both[1], w, h)];
        if let Some(([r, m], beside)) = &self.eyes {
            let k = beside.metres;
            let metres = |z: &[f32], k: f32| z.iter().map(|z| z * k).collect::<Vec<_>>();
            let (a, b) = (metres(&r.deep.z, r.metres), metres(&m.deep.z, k));
            // both in the metres and the colours of the real one
            let from = sheet::reach(&a);
            v.push(sheet::depth(&a, r.deep.w, r.deep.h, w, h, &r.fields(), from));
            v.push(sheet::depth(&b, m.deep.w, m.deep.h, w, h, &m.deep.fields().map(|z| z.map(|z| z * k)), from));
            t += " | METRES, REAL | OURS";
        }
        if let Some(p) = &self.piece {
            v.extend(p.iter().map(|s| sheet::picture(s, PIECE[0], PIECE[1])));
            t += " | WORST PIECE, REAL | OURS";
        }
        (t, v)
    }
}

/// The piece `at` of the picture at frame `f`, large, and ours beside it when there is one: the words, and rows for the sheet.
#[allow(clippy::type_complexity)]
pub fn zoom(scan: &Scan, film: &Path, ours: Option<&Ours>, f: usize, at: [f64; 4]) -> Result<(String, Vec<(String, Vec<Page>)>), String> {
    let real = scan.frame(film, f, usize::MAX)?.cut(at);
    let own = format!("{} x {} pixels of the real picture", real.w, real.h);
    let big = |most: [usize; 2]| {
        let k = (most[0] as f64 / real.w as f64).min(most[1] as f64 / real.h as f64);
        [real.w, real.h].map(|n| ((n as f64 * k) as usize).max(2))
    };
    let Some(o) = ours else {
        let [w, h] = big([1200, 1100]);
        let look = Look::of(std::slice::from_ref(&real), false);
        return Ok((format!("{own}\n{}", look.text()), vec![("THIS PIECE OF IT, LARGE".into(), vec![sheet::picture(&real, w, h)])]));
    };
    let mine = o.frame(scan.fps, f)?.cut(at);
    let [w, h] = big([780, 700]);
    let (a, b) = (sheet::picture(&real, w, h), sheet::picture(&mine, w, h));
    let [r, m] = [&a, &b].map(|p| Shown { w: p.w, h: p.h, px: p.px.clone() });
    let held = pair::picture(&r, &m, f);
    let mut t = own;
    if let Some(s) = held.sum() {
        t += &format!("; {}", s.text());
    }
    if let Some(l) = lay(&r, &m) {
        t += &format!("\n{}", l.text(None, h as f32 / w as f32, false));
    }
    let of = |s: &Shown| Look::of(std::slice::from_ref(s), false);
    let how = kiln_io::seen::against(&of(&r), &of(&m), None, None);
    if !how.is_empty() {
        t += &format!("\nto bring it nearer: {}", how.into_iter().take(4).collect::<Vec<_>>().join("; "));
    }
    let far = held.worst.map_or(vec![], |w| w.far);
    let rows = vec![
        ("THIS PIECE: REAL | OURS".into(), vec![a, b]),
        ("OFF: BLUE LITTLE, RED FAR | OUTLINES: REAL CYAN, OURS RED, BOTH WHITE".into(), vec![sheet::apart(&far, w, h, w, h), lay::sheet(&r, &m, w, h)]),
    ];
    Ok((t, rows))
}

/// How many pictures of this height over width go beside each other, for `ways` (columns, rows) to choose from, and how wide each is
/// when they fill one sheet.
fn laid(ways: impl Iterator<Item = [usize; 2]>, high: f64) -> ([usize; 2], usize) {
    let wide = |[c, r]: [usize; 2]| (1560.0 / c as f64 - 6.0).min((1490.0 / r as f64 - 26.0) / high);
    let best = ways.max_by(|a, b| wide(*a).total_cmp(&wide(*b))).unwrap_or([1, 1]);
    (best, (wide(best) as usize).max(24))
}

/// Several moments on one sheet, all of the picture or the piece `at` of it: the real one, ours and how the outlines of both lie. A line
/// of words for each when there is one of ours.
#[allow(clippy::type_complexity)]
pub fn several(scan: &Scan, film: &Path, ours: Option<&Ours>, frames: &[usize], at: [f64; 4]) -> Result<(String, Vec<(String, Vec<Page>)>), String> {
    let n = frames.len();
    let [w, h] = scan.size(WIDE);
    let high = (h as f64 * at[3]) / (w as f64 * at[2]);
    // each moment a row, or a column where the pictures are upright
    let ([across, _], wide) = if ours.is_some() { laid([[3, n], [n, 3]].into_iter(), high) } else { laid((1..=n).map(|c| [c, n.div_ceil(c)]), high) };
    let draw = |s: &Shown, w: usize| sheet::picture(s, w, ((w as f64 * high) as usize).max(2));
    let one = |f: &usize| -> Result<(String, Vec<Page>), String> {
        let real = scan.frame(film, *f, usize::MAX)?.cut(at);
        let Some(o) = ours else { return Ok((String::new(), vec![draw(&real, wide)])) };
        let mine = o.frame(scan.fps, *f)?.cut(at);
        let [r, m] = [&real, &mine].map(|s| draw(s, 640)).map(|p| Shown { w: p.w, h: p.h, px: p.px });
        let mut t = format!("{:.2} s: {}", *f as f64 / scan.fps, pair::picture(&r, &m, *f).sum().map_or(String::new(), |s| s.text()));
        if let Some(l) = lay(&r, &m) {
            t += &format!("; {}", l.text(None, high as f32, false));
        }
        Ok((t, vec![draw(&real, wide), draw(&mine, wide), lay::sheet(&r, &m, wide, ((wide as f64 * high) as usize).max(2))]))
    };
    let (words, all): (Vec<String>, Vec<Vec<Page>>) = frames.par_iter().map(one).collect::<Result<Vec<_>, _>>()?.into_iter().unzip();
    let sec = |v: &[usize]| v.iter().map(|f| format!("{:.2}", *f as f64 / scan.fps)).collect::<Vec<_>>().join(" | ");
    const OURS: [&str; 3] = ["REAL", "OURS", "OUTLINES: REAL CYAN, OURS RED, BOTH WHITE"];
    let rows = if ours.is_none() {
        let mut all: Vec<Page> = all.into_iter().flatten().collect();
        frames.chunks(across).map(|f| (format!("AT {} S", sec(f)), all.drain(..f.len()).collect())).collect()
    } else if across == 3 {
        frames.iter().zip(all).map(|(f, v)| (format!("AT {} S: {}", sec(&[*f]), OURS.join(" | ")), v)).collect()
    } else {
        let mut all: Vec<_> = all.into_iter().map(Vec::into_iter).collect();
        OURS.iter().map(|t| (format!("{t}, AT {} S", sec(frames)), all.iter_mut().filter_map(Iterator::next).collect())).collect()
    };
    Ok((words.into_iter().filter(|t| !t.is_empty()).map(|t| format!("\n{t}")).collect(), rows))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_sheet_is_filled_as_well_as_it_can_be() {
        let ours = |n: usize, high: f64| laid([[3, n], [n, 3]].into_iter(), high);
        // wide ones under each other, upright ones beside each other
        assert_eq!(ours(4, 9.0 / 16.0), ([3, 4], 514));
        assert_eq!(ours(4, 16.0 / 9.0), ([4, 3], 264));
        // four alone: two and two
        assert_eq!(laid((1..=4).map(|c| [c, 4usize.div_ceil(c)]), 9.0 / 16.0), ([2, 2], 774));
    }

    #[test]
    fn the_piece_that_is_furthest_off_is_found() {
        let flat = |c: u8| Shown { w: 480, h: 270, px: vec![[c; 3]; 480 * 270] };
        let mut mine = flat(100);
        for y in 150..190 {
            for x in 300..350 {
                mine.px[y * 480 + x] = [220, 40, 40];
            }
        }
        let [x, y, w, h] = worst(&flat(100), &mine);
        assert!((x * 480.0) <= 300.0 && ((x + w) * 480.0) >= 350.0 && (y * 270.0) <= 150.0 && ((y + h) * 270.0) >= 190.0, "{x} {y} {w} {h}");
        assert!((w - 0.125).abs() < 1e-9 && (h * 270.0 - 51.0).abs() < 1.0);
        // an upright picture has its pieces as large
        let tall = Shown { w: 270, h: 480, px: vec![[9; 3]; 270 * 480] };
        assert!((worst(&tall, &tall)[2] * 270.0 - 60.0).abs() < 1.0);
    }
}
